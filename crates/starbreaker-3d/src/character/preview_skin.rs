//! The skin of the character preview (WOR-1747, WOR-1754): `HumanSkin_V2`'s
//! albedo baked into the base colour texture, ported from the game's shader
//! source (`shader_source` of the StarBreaker MCP), in the shader's order
//! (`GetMaterialAttribs`):
//!
//! 1. the diffuse times `MatDifColor`;
//! 2. `%TONE_ADJUSTMENT`: the skin tone ([`super::preview_tint::skin_tone`]);
//! 3. `%CUSTOMISATION_ADVANCED`: freckles and sun spots
//!    (`CalculateSkinBlemishes`, [`blemishes`]), the tattoo ink times the
//!    albedo (`GetTattooInkColor`, [`tattoo_ink`]), and the three makeup
//!    layers (`GetMakeupAttribs`, [`makeup`]).
//!
//! [`bake_skin`] reads the textures and parameters ([`ShaderFacts`]) and runs
//! the steps per texel of the diffuse map. It also gives the skin's mean
//! smoothness ([`Skin::smoothness`]): the preview GLB has no gloss map, and
//! the bare `Shininess` (255 on heads) is a mirror that draws the sun as
//! white specks. The makeup's own smoothness, metalness and glitter are left
//! out (per texel, and the GLB has one roughness per material).

use std::collections::BTreeSet;

use starbreaker_p4k::MappedP4k;

use super::preview_inputs::{Image, encode_srgb};
use super::preview_tint::{Params, ShaderFacts, SkinTone, luminance, saturate, skin_tone};
use crate::mtl::SubMaterial;

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// `CalculateSkinBlemishes`' melanin colours: the palest and the darkest
/// freckle (shader constants).
const PALE_MELANIN: [f32; 3] = [0.539_479_6, 0.158_960_86, 0.068_478_175];
const DARK_MELANIN: [f32; 3] = [0.004_391_442_5, 0.003_035_27, 0.001_821_162_1];

/// The `HumanSkin_V2` blemish parameters (`Blemish Controls`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Blemishes {
    pub freckles_amount: f32,
    pub freckles_opacity: f32,
    pub sunspots_amount: f32,
    pub sunspots_opacity: f32,
}

/// `CalculateSkinBlemishes`: freckles (mask and ID red) and sun spots
/// (green) over `albedo`.
pub(crate) fn blemishes(albedo: [f32; 3], mask: [f32; 2], id: [f32; 2], b: &Blemishes) -> [f32; 3] {
    if b.freckles_opacity + b.sunspots_opacity <= 0.0 {
        return albedo;
    }
    let inv_luminance = 1.0 - saturate((luminance(albedo) - 0.004) / (0.4 - 0.004));
    let mut albedo = albedo;
    for (opacity, amount, mask, id) in [(b.freckles_opacity, b.freckles_amount, mask[0], id[0]), (b.sunspots_opacity, b.sunspots_amount, mask[1], id[1])] {
        let opacity = mask * opacity;
        if opacity > 0.0 {
            // `step(id, amount)`.
            let blend = if amount >= id { opacity } else { 0.0 };
            let melanin = (inv_luminance + (1.0 - id) * 0.2).min(1.0);
            albedo = lerp3(albedo, lerp3(PALE_MELANIN, DARK_MELANIN, melanin), blend);
        }
    }
    albedo
}

/// `HumanSkinMakeup`'s UDIM grid: `NUM_TILES` tiles a side.
const NUM_TILES: f32 = 8.0;

/// Where a tattoo or makeup mask sits on the UDIM grid (`NumTilesU`, ...).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tiles {
    pub num_u: f32,
    pub num_v: f32,
    pub offset_u: f32,
    pub offset_v: f32,
}

/// `CalculateTileUV`: the mask's coordinates at `uv`. `mirror` is
/// `TattooMirror` (0 none, 1 both, 2 left, 3 right).
pub(crate) fn tile_uv(uv: [f32; 2], t: &Tiles, mirror: i32) -> [f32; 2] {
    let size = 1.0 / NUM_TILES;
    let half = size * 0.5;
    let mut u = uv[0] - half * (NUM_TILES - t.num_u + t.num_u % 2.0);
    let mut v = uv[1] - half * (NUM_TILES - t.num_v - t.num_v % 2.0);
    u -= size * t.offset_u;
    v += size * t.offset_v;
    u /= size * t.num_u;
    v /= size * t.num_v;
    if mirror != 0 {
        u = if mirror == 2 { u } else { 1.0 - u };
        u = if mirror == 1 { (u * 2.0 - 1.0).abs() } else { u * 2.0 - 1.0 };
    }
    [u, v]
}

/// The mask covers `uv` (`abs(floor(uv))` sums to 0: inside the unit tile).
fn in_tile(uv: [f32; 2]) -> bool {
    uv[0].floor().abs() + uv[1].floor().abs() == 0.0
}

/// `ApplyHueRotation`: `col` turned by `angle` radians round the grey axis
/// (in the square root of the colour).
pub(crate) fn hue_rotation(col: [f32; 3], angle: f32) -> [f32; 3] {
    if angle == 0.0 {
        return col;
    }
    let (s, c) = angle.sin_cos();
    let third = (1.0 - c) / 3.0;
    let k = (1.0f32 / 3.0).sqrt() * s;
    let m = [[c + third, third - k, third + k], [third + k, c + third, third - k], [third - k, third + k, c + third]];
    let r = col.map(f32::sqrt);
    m.map(|row| saturate(row[0] * r[0] + row[1] * r[1] + row[2] * r[2]).powi(2))
}

/// The `HumanSkinMakeup` tattoo parameters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tattoo {
    pub tiles: Tiles,
    pub hue_rotation: f32,
    pub age: f32,
    pub mirror: i32,
}

/// `GetTattooInkColor`: the ink colour at `uv` (white off the tattoo's
/// tile), `map` the tattoo map (alpha: the hue rotation mask).
pub(crate) fn tattoo_ink(uv: [f32; 2], t: &Tattoo, map: &Image) -> [f32; 3] {
    let tuv = tile_uv(uv, &t.tiles, t.mirror);
    if !in_tile(tuv) {
        return [1.0; 3];
    }
    let tex = map.sample(tuv);
    let rgb = [tex[0], tex[1], tex[2]];
    let mut ink = lerp3(rgb, hue_rotation(rgb, t.hue_rotation * 2.0 * std::f32::consts::PI), tex[3]);
    ink[0] = saturate(ink[0] + 0.1 * t.age);
    ink[1] = saturate(ink[1] + 0.1 * t.age);
    lerp3([1.0; 3], ink, saturate(1.0 - t.age * 0.3))
}

/// One `HumanSkinMakeup` layer (`MakeupParams`): the colour of each mask
/// channel and its opacity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MakeupLayer {
    pub tiles: Tiles,
    pub cavity_weight: f32,
    pub opacity: [f32; 3],
    pub albedo: [[f32; 3]; 3],
}

/// `CalculateMakeupLayer`, the albedo: the layer's colours over `albedo` by
/// the mask (read at the layer's tile coordinates) and `cavity`, the
/// luminance of the specular (cavity) map.
pub(crate) fn makeup(albedo: [f32; 3], uv: [f32; 2], cavity: f32, l: &MakeupLayer, mask: &Image) -> [f32; 3] {
    let muv = tile_uv(uv, &l.tiles, 0);
    if l.opacity.iter().copied().fold(f32::MIN, f32::max) == 0.0 || !in_tile(muv) {
        return albedo;
    }
    let m = mask.sample(muv);
    let mut alpha = [0, 1, 2].map(|i| m[i] * l.opacity[i]);
    let mut prev_inv = 1.0;
    let mut sum = 0.0;
    for a in &mut alpha {
        *a *= prev_inv;
        prev_inv -= *a;
        *a *= (1.0 - l.cavity_weight) + l.cavity_weight * cavity;
        sum += *a;
    }
    let mut out = albedo.map(|c| c * (1.0 - sum));
    for (a, colour) in alpha.iter().zip(&l.albedo) {
        if *a > 0.0 {
            let k = saturate(0.45 / (colour[0] * 0.1 + colour[1] * 0.7 + colour[2] * 0.2).max(0.01));
            for i in 0..3 {
                out[i] += colour[i] * k * a;
            }
        }
    }
    out
}

fn rgb(p: &Params, name: &str) -> Option<[f32; 3]> {
    p.get(name).filter(|v| v.len() >= 3).map(|v| [v[0], v[1], v[2]])
}

fn scalar(p: &Params, name: &str) -> Option<f32> {
    p.get(name).and_then(|v| v.first().copied())
}

fn tiles(p: &Params, prefix: &str) -> Option<Tiles> {
    Some(Tiles {
        num_u: scalar(p, &format!("{prefix}NumTilesU"))?,
        num_v: scalar(p, &format!("{prefix}NumTilesV"))?,
        offset_u: scalar(p, &format!("{prefix}OffsetU"))?,
        offset_v: scalar(p, &format!("{prefix}OffsetV"))?,
    })
}

/// The `%CUSTOMISATION_ADVANCED` inputs of one material.
struct Customisation {
    blemishes: Blemishes,
    blemish_mask: Image,
    blemish_id: Image,
    tattoo: Tattoo,
    tattoo_map: Image,
    makeup: Vec<(MakeupLayer, Image)>,
    specular: Image,
}

fn customisation(p4k: &MappedP4k, shaders: &mut ShaderFacts, sub: &SubMaterial, flags: &BTreeSet<String>, p: &Params, mip: u32) -> Option<Customisation> {
    let mut image = |name: &str| shaders.image(p4k, sub, flags, name, mip);
    let blemishes = Blemishes {
        freckles_amount: scalar(p, "FrecklesAmount")?,
        freckles_opacity: scalar(p, "FrecklesOpacity")?,
        sunspots_amount: scalar(p, "SunSpotsAmount")?,
        sunspots_opacity: scalar(p, "SunSpotsOpacity")?,
    };
    let tattoo = Tattoo {
        tiles: tiles(p, "Tattoo")?,
        hue_rotation: scalar(p, "TattooHueRotation")?,
        age: scalar(p, "TattooAge")?,
        mirror: scalar(p, "TattooMirror")? as i32,
    };
    let mut makeup = Vec::new();
    for n in 1..=3 {
        let layer = format!("Makeup{n}");
        let colour = |c: &str| rgb(p, &format!("{layer}Diffuse{c}"));
        let opacity = |c: &str| scalar(p, &format!("{layer}Opacity{c}"));
        let l = MakeupLayer {
            tiles: tiles(p, &layer)?,
            cavity_weight: scalar(p, &format!("{layer}CavityWeight"))?,
            opacity: [opacity("R")?, opacity("G")?, opacity("B")?],
            albedo: [colour("R")?, colour("G")?, colour("B")?],
        };
        makeup.push((l, image(&format!("MakeupLayer{n}MaskMap"))?));
    }
    Some(Customisation {
        blemishes,
        blemish_mask: image("BlemishMaskMap")?,
        blemish_id: image("BlemishIDMap")?,
        tattoo,
        tattoo_map: image("TattooMap")?,
        makeup,
        specular: image("specularMap")?,
    })
}

/// `GetMaterialAttribs` scales the skin's smoothness by this (shader
/// constant: `fSmoothness *= 0.8`).
const SKIN_SMOOTHNESS_SCALE: f32 = 0.8;

/// A baked skin: the albedo as an sRGB PNG, and its smoothness.
pub(crate) struct Skin {
    pub png: Vec<u8>,
    /// `GetMaterialAttribs`: `MatSpecColor.w` (`Shininess / 255`) times the
    /// smoothness map (the gloss attached to the normal map) times 0.8, the
    /// map's mean: the preview has one roughness per material. The makeup's
    /// and the micro detail's change to it is per texel and left out.
    pub smoothness: f32,
}

/// The smoothness of `sub` ([`Skin::smoothness`]).
fn smoothness(p4k: &MappedP4k, shaders: &mut ShaderFacts, sub: &SubMaterial, flags: &BTreeSet<String>, mip: u32) -> Option<f32> {
    let map = shaders.image(p4k, sub, flags, "smoothnessMap", mip)?;
    Some(saturate(sub.shininess / 255.0 * map.mean()[0] * SKIN_SMOOTHNESS_SCALE))
}

/// `HumanSkin_V2`'s albedo of `sub` at each texel of its diffuse map, and
/// its smoothness (the module docs). `None` when the material has neither
/// the tone nor the customisation, or its diffuse map does not load.
pub(crate) fn bake_skin(p4k: &MappedP4k, shaders: &mut ShaderFacts, sub: &SubMaterial, flags: &BTreeSet<String>, mip: u32) -> Option<Skin> {
    let p = shaders.params(sub, flags);
    let tone = if flags.contains("TONE_ADJUSTMENT") {
        let tone = SkinTone {
            final_tone: rgb(&p, "FinalSkinTone")?,
            source_average: rgb(&p, "SourceAverageColor")?,
            source_detail: scalar(&p, "SourceDetail")?,
        };
        Some((tone, shaders.image(p4k, sub, flags, "toneAdjustmentMaskTex", mip)?))
    } else {
        None
    };
    let custom = if flags.contains("CUSTOMISATION_ADVANCED") {
        let c = customisation(p4k, shaders, sub, flags, &p, mip);
        if c.is_none() {
            log::warn!("preview tint: {}: the makeup, tattoo and blemish inputs do not resolve; the skin keeps its tone only", sub.name);
        }
        c
    } else {
        None
    };
    if tone.is_none() && custom.is_none() {
        return None;
    }
    let diffuse = shaders.image(p4k, sub, flags, "diffuseMap", mip)?;
    let (w, h) = (diffuse.w, diffuse.h);
    let mut px = Vec::with_capacity(diffuse.px.len());
    for y in 0..h {
        for x in 0..w {
            let d = diffuse.px[(y * w + x) as usize];
            let uv = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
            let mut albedo = [d[0] * sub.diffuse[0], d[1] * sub.diffuse[1], d[2] * sub.diffuse[2]];
            if let Some((tone, mask)) = &tone {
                let m = mask.sample(uv);
                albedo = skin_tone(albedo, [m[0], m[1], m[2]], tone);
            }
            if let Some(c) = &custom {
                let (mask, id) = (c.blemish_mask.sample(uv), c.blemish_id.sample(uv));
                albedo = blemishes(albedo, [mask[0], mask[1]], [id[0], id[1]], &c.blemishes);
                let ink = tattoo_ink(uv, &c.tattoo, &c.tattoo_map);
                albedo = [0, 1, 2].map(|i| albedo[i] * ink[i]);
                let s = c.specular.sample(uv);
                let cavity = luminance([s[0], s[1], s[2]]);
                for (layer, mask) in &c.makeup {
                    albedo = makeup(albedo, uv, cavity, layer, mask);
                }
            }
            px.push([albedo[0], albedo[1], albedo[2], d[3]]);
        }
    }
    Some(Skin { png: encode_srgb(w, h, &px)?, smoothness: smoothness(p4k, shaders, sub, flags, mip)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic values, not game data: they test the ported shader math.

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    fn flat(c: [f32; 4]) -> Image {
        Image { w: 1, h: 1, px: vec![c] }
    }

    const FULL: Tiles = Tiles { num_u: NUM_TILES, num_v: NUM_TILES, offset_u: 0.0, offset_v: 0.0 };

    #[test]
    fn the_full_grid_maps_the_texture_onto_itself() {
        let uv = tile_uv([0.3, 0.7], &FULL, 0);
        assert!((uv[0] - 0.3).abs() < 1e-6 && (uv[1] - 0.7).abs() < 1e-6, "{uv:?}");
        // Two tiles a side, centred: the middle quarter of the texture.
        let two = Tiles { num_u: 2.0, num_v: 2.0, ..FULL };
        let uv = tile_uv([0.5, 0.5], &two, 0);
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[1] - 0.5).abs() < 1e-6, "{uv:?}");
        assert!(!in_tile(tile_uv([0.1, 0.5], &two, 0)));
        // Mirror both: the left half reads the right half of the map.
        let m = tile_uv([0.25, 0.5], &FULL, 1);
        assert!((m[0] - 0.5).abs() < 1e-6, "{m:?}");
    }

    #[test]
    fn a_full_freckle_takes_the_melanin_colour_and_an_id_over_the_amount_none() {
        let b = Blemishes { freckles_amount: 0.5, freckles_opacity: 1.0, sunspots_amount: 0.5, sunspots_opacity: 0.0 };
        let skin = [0.3, 0.2, 0.1];
        // ID 1 over the amount 0.5: no freckle.
        assert!(close(blemishes(skin, [1.0, 0.0], [1.0, 0.0], &b), skin));
        // ID 0: a freckle, melanin 1 - lum' + 0.2.
        let inv = 1.0 - saturate((luminance(skin) - 0.004) / 0.396);
        let expect = lerp3(PALE_MELANIN, DARK_MELANIN, (inv + 0.2).min(1.0));
        assert!(close(blemishes(skin, [1.0, 0.0], [0.0, 0.0], &b), expect));
        // No opacity at all: the albedo stays.
        let none = Blemishes { freckles_opacity: 0.0, ..b };
        assert!(close(blemishes(skin, [1.0, 1.0], [0.0, 0.0], &none), skin));
    }

    #[test]
    fn tattoo_ink_multiplies_and_ages_toward_white() {
        let t = Tattoo { tiles: FULL, hue_rotation: 0.0, age: 0.0, mirror: 0 };
        assert!(close(tattoo_ink([0.5, 0.5], &t, &flat([0.2, 0.3, 0.4, 0.0])), [0.2, 0.3, 0.4]));
        let old = Tattoo { age: 1.0, ..t };
        let ink = [0.3, 0.4, 0.4].map(|c| 1.0 + (c - 1.0) * 0.7);
        assert!(close(tattoo_ink([0.5, 0.5], &old, &flat([0.2, 0.3, 0.4, 0.0])), ink));
        // A full turn of hue is no change; grey has no hue.
        assert!(close(hue_rotation([0.25, 0.25, 0.25], 1.3), [0.25; 3]));
    }

    #[test]
    fn a_full_makeup_mask_is_the_clamped_colour_and_none_keeps_the_skin() {
        let l = MakeupLayer { tiles: FULL, cavity_weight: 0.0, opacity: [1.0; 3], albedo: [[0.5, 0.0, 0.0], [0.0; 3], [0.0; 3]] };
        let skin = [0.3, 0.2, 0.1];
        // Red mask full: the skin goes, the colour × saturate(0.45 / 0.05) = × 1.
        assert!(close(makeup(skin, [0.5, 0.5], 1.0, &l, &flat([1.0, 0.0, 0.0, 1.0])), [0.5, 0.0, 0.0]));
        assert!(close(makeup(skin, [0.5, 0.5], 1.0, &l, &flat([0.0; 4])), skin));
        // A bright colour is scaled down to the luminance 0.45.
        let bright = MakeupLayer { albedo: [[1.0, 1.0, 1.0], [0.0; 3], [0.0; 3]], ..l };
        assert!(close(makeup(skin, [0.5, 0.5], 1.0, &bright, &flat([1.0, 0.0, 0.0, 1.0])), [0.45; 3]));
        // Half the mask with full cavity weight in a full cavity (0): no makeup.
        let cavity = MakeupLayer { cavity_weight: 1.0, ..l };
        assert!(close(makeup(skin, [0.5, 0.5], 0.0, &cavity, &flat([0.5, 0.0, 0.0, 1.0])), skin));
    }
}
