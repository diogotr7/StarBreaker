//! The CHF colours on the character preview's textures, the way the engine
//! shaders apply them (WOR-1747). The preview GLB has one base colour per
//! material (texture × factor), so each customized family's albedo is baked
//! into its base colour texture on the CPU, ported from the game's own
//! shader source (`shader_source` of the StarBreaker MCP):
//!
//! - `HumanSkin_V2` with `%TONE_ADJUSTMENT`: the skin tone
//!   (`GetMaterialAttribs`: `FinalSkinTone`, `SourceAverageColor`,
//!   `SourceDetail` and the tone adjustment mask), [`skin_tone`].
//! - `Eye`, the eyeball (no overlay flag), not procedural: the iris colour
//!   (`GatherCommonShadingAttribs`: `IrisColor` over the diffuse, the
//!   diffuse alpha is the iris), [`eye_albedo`].
//! - `Eye` overlays: the AO and specular overlays draw no base colour, so
//!   the preview leaves them out (the caruncle blend overlay stays).
//! - `HairPBR`: the hair colour (`GatherShadingAttribs`: melanin, tint and
//!   the dye layer, [`hair_color`]) with the opacity map as alpha. The cap
//!   (`%HAIR_CAP`) is its colour map times `BaseTintColor`.
//!
//! What the shader gets per vertex or per screen pixel has no texture to bake
//! into: the dye fades in along the hair length (vertex colour red,
//! `VertexData_HairLength`), so a card material takes the mean fade over its
//! vertices ([`dye_weight`]); a hair ID from the noise map takes the noise's
//! middle value, and the dye map of a hair card (read on its second UV set)
//! takes its mean. Each place says so.
//!
//! Which material texture a shader texture reads is the binding table's
//! (`starbreaker_shadergraph::binding::tables`); an empty slot reads the
//! engine's default texture of its declaration
//! ([`starbreaker_shadergraph::binding::declaration_default`]). Parameters
//! take the material's value, else the shader's default (the decoded source,
//! [`starbreaker_shadercache::defaults::param_defaults`]). [`ShaderFacts`]
//! ([`super::preview_inputs`]) caches both and reads the textures. Makeup, tattoo and blemishes (`%CUSTOMISATION_ADVANCED`) are
//! not baked.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use starbreaker_p4k::MappedP4k;

pub(crate) use super::preview_inputs::ShaderFacts;
use super::preview_inputs::{Image, encode_srgb};
use crate::mtl::{AlphaConfig, MtlFile, SubMaterial};
use crate::types::MaterialTextures;

/// A shader parameter by name: its lanes.
pub(crate) type Params = BTreeMap<String, Vec<f32>>;

/// `GetLuminance` (shader include `common`).
pub(crate) fn luminance(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

pub(super) fn saturate(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = saturate((x - e0) / (e1 - e0));
    t * t * (3.0 - 2.0 * t)
}

/// The skin tone inputs of `HumanSkin_V2` `%TONE_ADJUSTMENT`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SkinTone {
    pub final_tone: [f32; 3],
    pub source_average: [f32; 3],
    pub source_detail: f32,
}

/// `HumanSkin_V2` `GetMaterialAttribs`, the `%TONE_ADJUSTMENT` block: the
/// albedo (`diffuse × MatDifColor`) moved to the file's skin tone, `mask` the
/// tone adjustment mask (red: tone, green: detail).
pub(crate) fn skin_tone(albedo: [f32; 3], mask: [f32; 3], t: &SkinTone) -> [f32; 3] {
    let src = t.source_average;
    let fin = t.final_tone;
    let col_delta1 = (0..3).map(|i| (albedo[i] - src[i]).abs()).fold(0.0, f32::max);
    let col_delta2 = luminance(fin) - luminance(src);
    let mut detail = lerp(t.source_detail, t.source_detail.min(1.0), saturate(col_delta1 * 4.0));
    detail *= if col_delta2 < 0.0 { 1.0 + saturate(2.0 * col_delta2.abs()) } else { 1.0 / (1.0 + saturate(col_delta2)) };
    detail *= mask[1];
    let mut details = [0.0; 3];
    for i in 0..3 {
        details[i] = albedo[i] / src[i].max(1e-6);
    }
    let gb = details[1] * 0.7 + details[2] * 0.3;
    let k = saturate(4.0 * (src[1] - fin[1]).abs());
    details[1] = lerp(details[1], gb, k);
    details[2] = lerp(details[2], gb, k);
    let mut adjusted = [0.0; 3];
    for i in 0..3 {
        adjusted[i] = details[i].powf(detail) * fin[i];
    }
    if fin.iter().copied().fold(f32::MAX, f32::min) == 1.0 {
        // The shader's debug view of a white skin tone.
        adjusted = if col_delta1 < 0.025 { [1.0, 1.0, 0.0] } else { lerp3([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], saturate(col_delta1 * 10.0)) };
    }
    lerp3(albedo, adjusted.map(saturate), mask[0])
}

/// `Eye` `GatherShadingAttribs`, a non-procedural eyeball: the iris colour
/// over the diffuse `d` (its alpha is the iris), before `× MatDifColor`.
pub(crate) fn eye_albedo(d: [f32; 4], iris: [f32; 3]) -> [f32; 3] {
    let tinted = [saturate(2.0 * iris[0] * d[0]), saturate(2.0 * iris[1] * d[1]), saturate(2.0 * iris[2] * d[2])];
    lerp3(tinted, [d[0], d[1], d[2]], (1.0 - d[3]).powi(8))
}

/// `HairPBR` `GetHairColor`: the colour of hair with `melanin` and its
/// share of red pigment `redness`.
pub(crate) fn melanin_color(melanin: f32, redness: f32) -> [f32; 3] {
    let sigma_eu = [0.419 * 1.2, 0.697 * 1.2, 1.37 * 1.2];
    let sigma_pheo = [(0.187f32 * 2.4).powf(1.35), (0.4f32 * 2.4).powf(1.35), (1.05f32 * 2.4).powf(1.35)];
    let quantity = -(1.0 - melanin * melanin).max(0.0001).ln();
    let (eu, pheo) = (quantity * (1.0 - redness), quantity * redness);
    // `ColorFromAbsorption(sigma, 0.3)`.
    let beta = 0.3f32;
    let denom = ((((0.245 * beta + 5.574) * beta - 10.73) * beta + 2.532) * beta - 0.215) * beta + 5.969;
    [0, 1, 2].map(|i| (-(eu * sigma_eu[i] + pheo * sigma_pheo[i]).sqrt() * denom).exp())
}

/// The `HairPBR` parameters of the hair colour.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hair {
    pub melanin: f32,
    pub redness: f32,
    pub variation: f32,
    pub tint: [f32; 3],
    /// `%CARD_ID_MAP`: the melanin varies around the hair ID's middle.
    pub card_id_map: bool,
    /// The material has the dye layer (cards or strands with baked data, or
    /// the coat): amount, colour, pigment variation and fade, else `None`.
    pub dye: Option<Dye>,
}

/// The `HairPBR` dye layer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dye {
    pub amount: f32,
    pub color: [f32; 3],
    pub pigment_variation: f32,
    pub shift: f32,
    pub fadeout: f32,
}

/// `HairPBR` `GatherShadingAttribs`: how far the dye has faded in at the
/// hair length `length` (`dyeShiftWeight`).
pub(crate) fn dye_weight(d: &Dye, length: f32) -> f32 {
    smoothstep(0.0, d.fadeout.max(0.001), saturate(length.max(0.001) - d.shift))
}

/// `HairPBR` `GatherShadingAttribs`: the colour of one hair with the ID
/// `hair_id`, `dye_hair_id` (the ID the dye reads), the dye map texel
/// `dye_map` (RGB colour, alpha amount) and the dye's fade-in `weight`
/// ([`dye_weight`]).
pub(crate) fn hair_color(h: &Hair, hair_id: f32, dye_hair_id: f32, dye_map: [f32; 4], weight: f32) -> [f32; 3] {
    let melanin = if h.card_id_map {
        h.melanin + (hair_id - 0.5) * h.variation * 0.5
    } else {
        h.melanin + hair_id * hair_id * h.variation
    };
    let base = melanin_color(saturate(melanin), h.redness);
    let mut color = [base[0] * h.tint[0], base[1] * h.tint[1], base[2] * h.tint[2]];
    if let Some(d) = h.dye.filter(|d| d.amount > 0.0) {
        let alpha = dye_map[3] * dye_map[3];
        let dyed = [0, 1, 2].map(|i| {
            let c = saturate((d.color[i] * dye_map[i]).sqrt() + (0.5 - hair_id) * 0.75 * d.pigment_variation);
            c * c
        });
        let per_hair = saturate((d.amount * alpha - dye_hair_id) * 2.0).sqrt();
        let full = (d.amount * alpha) * (d.amount * alpha);
        let color_dyed = lerp3(color, dyed, lerp(per_hair, 1.0, full));
        color = lerp3(color, color_dyed, weight);
    }
    color
}

fn rgb(p: &Params, name: &str) -> Option<[f32; 3]> {
    p.get(name).filter(|v| v.len() >= 3).map(|v| [v[0], v[1], v[2]])
}

fn scalar(p: &Params, name: &str) -> Option<f32> {
    p.get(name).and_then(|v| v.first().copied())
}

/// Bake the CHF colours of each customized family of `mtl` into
/// `textures` (and set the submaterial's factor and alpha to match), see the
/// module docs. Textures read at `mip`. `lengths`: the hair lengths
/// (`VertexData_HairLength`) of the vertices that draw each submaterial.
pub(crate) fn apply(
    p4k: &MappedP4k,
    shaders: &mut ShaderFacts,
    mtl: &mut MtlFile,
    textures: &mut MaterialTextures,
    mip: u32,
    lengths: &HashMap<usize, Vec<f32>>,
) {
    for (i, sub) in mtl.materials.iter_mut().enumerate() {
        let flags: BTreeSet<String> = sub.decoded_string_gen_mask().tokens.into_iter().collect();
        let has = |f: &str| flags.contains(f);
        if sub.shader.eq_ignore_ascii_case("Eye") && (has("EYE_AO_OVERLAY") || has("EYE_SPECULAR_OVERLAY")) {
            // These overlays draw no base colour: the AO overlay's forward
            // pass discards (`EyePS`) and it has no Z pass; the specular
            // overlay adds specular only (`diffuseScalar = 0`).
            sub.is_nodraw = true;
            continue;
        }
        let baked = match sub.shader.as_str() {
            s if s.eq_ignore_ascii_case("HumanSkin_V2") && has("TONE_ADJUSTMENT") => bake_skin(p4k, shaders, sub, &flags, mip),
            s if s.eq_ignore_ascii_case("Eye")
                && !has("EYE_PROCEDURAL_EYEBALL")
                && !has("EYE_AO_OVERLAY")
                && !has("EYE_SPECULAR_OVERLAY")
                && !has("EYE_CARUNCLE_BLEND_OVERLAY") =>
            {
                bake_eye(p4k, shaders, sub, &flags, mip)
            }
            s if s.eq_ignore_ascii_case("HairPBR") => bake_hair(p4k, shaders, sub, &flags, mip, lengths.get(&i).map(Vec::as_slice)),
            _ => None,
        };
        let Some(baked) = baked else { continue };
        if let Some(png) = baked.png {
            textures.diffuse[i] = Some(png);
        }
        textures.alpha[i] = baked.alpha;
        sub.diffuse = baked.factor;
    }
}

/// A baked base colour: the texture (`None`: keep the loaded one), the
/// factor it is multiplied by, and the alpha mode.
struct Baked {
    png: Option<Vec<u8>>,
    factor: [f32; 3],
    alpha: Option<AlphaConfig>,
}

fn bake_skin(p4k: &MappedP4k, shaders: &mut ShaderFacts, sub: &SubMaterial, flags: &BTreeSet<String>, mip: u32) -> Option<Baked> {
    let p = shaders.params(sub, flags);
    let tone = SkinTone {
        final_tone: rgb(&p, "FinalSkinTone")?,
        source_average: rgb(&p, "SourceAverageColor")?,
        source_detail: scalar(&p, "SourceDetail")?,
    };
    let diffuse = shaders.image(p4k, sub, flags, "diffuseMap", mip)?;
    let mask = shaders.image(p4k, sub, flags, "toneAdjustmentMaskTex", mip)?;
    let (w, h) = (diffuse.w, diffuse.h);
    let mut px = Vec::with_capacity(diffuse.px.len());
    for y in 0..h {
        for x in 0..w {
            let d = diffuse.px[(y * w + x) as usize];
            let albedo = [d[0] * sub.diffuse[0], d[1] * sub.diffuse[1], d[2] * sub.diffuse[2]];
            let m = mask.at(x, y, w, h);
            let c = skin_tone(albedo, [m[0], m[1], m[2]], &tone);
            px.push([c[0], c[1], c[2], d[3]]);
        }
    }
    Some(Baked { png: encode_srgb(w, h, &px), factor: [1.0; 3], alpha: None })
}

fn bake_eye(p4k: &MappedP4k, shaders: &mut ShaderFacts, sub: &SubMaterial, flags: &BTreeSet<String>, mip: u32) -> Option<Baked> {
    let p = shaders.params(sub, flags);
    let iris = rgb(&p, "IrisColor")?;
    let diffuse = shaders.image(p4k, sub, flags, "DiffuseTex", mip)?;
    let px: Vec<[f32; 4]> = diffuse
        .px
        .iter()
        .map(|&d| {
            let c = eye_albedo(d, iris);
            [c[0] * sub.diffuse[0], c[1] * sub.diffuse[1], c[2] * sub.diffuse[2], 1.0]
        })
        .collect();
    Some(Baked { png: encode_srgb(diffuse.w, diffuse.h, &px), factor: [1.0; 3], alpha: None })
}

/// `HairPBR`'s forward pass discards a hair card's pixel whose opacity is
/// under this (`alphaRef` in `HairPBR`'s forward pixel shader).
const HAIR_CARD_ALPHA_REF: f32 = 0.25;

fn bake_hair(
    p4k: &MappedP4k,
    shaders: &mut ShaderFacts,
    sub: &SubMaterial,
    flags: &BTreeSet<String>,
    mip: u32,
    lengths: Option<&[f32]>,
) -> Option<Baked> {
    let has = |f: &str| flags.contains(f);
    let p = shaders.params(sub, flags);
    let tint = rgb(&p, "BaseTintColor")?;
    if has("HAIR_CAP") {
        // The colour map times the tint; its alpha blends.
        return Some(Baked { png: None, factor: tint, alpha: Some(AlphaConfig::Blend) });
    }
    let (cards, strands, coat) = (has("HAIR_CARDS"), has("HAIR_STRANDS"), has("HAIR_COAT"));
    let baked_data = !has("NO_BAKED_DATA");
    let dye = if ((cards || strands) && baked_data) || coat {
        Some(Dye {
            amount: scalar(&p, "DyeAmount")?,
            color: rgb(&p, "DyeColor")?,
            pigment_variation: scalar(&p, "DyePigmentVariation")?,
            shift: scalar(&p, "DyeShift")?,
            fadeout: scalar(&p, "DyeFadeout")?,
        })
    } else {
        None
    };
    let hair = Hair {
        melanin: scalar(&p, "BaseMelanin")?,
        redness: scalar(&p, "BaseMelaninRedness")?,
        variation: scalar(&p, "BaseMelaninVariation")?,
        tint,
        card_id_map: has("CARD_ID_MAP"),
        dye,
    };
    let opacity = shaders.image(p4k, sub, flags, "OpacityMap", mip)?;
    let id_map = if hair.card_id_map { Some(shaders.image(p4k, sub, flags, "HairIDMap", mip)?) } else { None };
    let dye_map = if hair.dye.is_some_and(|d| d.amount > 0.0) { Some(shaders.image(p4k, sub, flags, "DyeColorMap", mip)?) } else { None };
    // A card reads its dye map on its second UV set: the map's mean. The
    // coat reads it on the card UVs, per texel.
    let dye_mean = dye_map.as_ref().map(Image::mean).unwrap_or([1.0; 4]);
    // A hair ID from the noise map (no ID map) takes the noise's middle
    // value: `saturate(0.5 * 1.8 - 0.4)`. The coat has none (0).
    let noise_id = saturate(0.5 * 1.8 - 0.4);
    // The dye's fade-in: the coat's hair length is the shader's constant; a
    // card's is per vertex, so the card takes the mean fade of its vertices.
    // A mesh with no vertex colours reads none: no fade data, the fade of
    // the full length (a colour channel of 1).
    let weight = match (&hair.dye, coat, lengths) {
        (None, ..) => 0.0,
        (Some(d), true, _) => dye_weight(d, 0.015),
        (Some(d), false, Some(l)) if !l.is_empty() => l.iter().map(|&len| dye_weight(d, len)).sum::<f32>() / l.len() as f32,
        (Some(d), false, _) => dye_weight(d, 1.0),
    };
    let gamma = scalar(&p, "OpacityMapGamma").unwrap_or(1.0);
    let (w, h) = (opacity.w, opacity.h);
    let mut px = Vec::with_capacity(opacity.px.len());
    for y in 0..h {
        for x in 0..w {
            let hair_id = match &id_map {
                Some(m) => m.at(x, y, w, h)[0],
                None if coat => 0.0,
                None => noise_id,
            };
            let dye_hair_id = if coat || hair.card_id_map { hair_id } else { noise_id };
            let dye_texel = match (&dye_map, coat) {
                (Some(m), true) => m.at(x, y, w, h),
                _ => dye_mean,
            };
            let c = hair_color(&hair, hair_id, dye_hair_id, dye_texel, weight);
            let o = opacity.px[(y * w + x) as usize][0];
            // `ProcessCoatOpacity`: the coat's opacity takes its gamma.
            let a = if coat { o.powf(0.8 / gamma) } else { o };
            px.push([c[0], c[1], c[2], a]);
        }
    }
    // A card is cut at the forward pass's reference; the coat's opacity
    // blends (`reflectance.Opacity`).
    let alpha = if coat { AlphaConfig::Blend } else { AlphaConfig::Mask(HAIR_CARD_ALPHA_REF) };
    Some(Baked { png: encode_srgb(w, h, &px), factor: [1.0; 3], alpha: Some(alpha) })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic values, not game data: they test the ported shader math.

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn a_skin_texel_at_the_source_average_takes_the_final_tone() {
        let t = SkinTone { final_tone: [0.3, 0.2, 0.1], source_average: [0.1, 0.05, 0.04], source_detail: 1.5 };
        // At the source average the details are 1, so any detail power gives the tone.
        assert!(close(skin_tone([0.1, 0.05, 0.04], [1.0, 1.0, 0.0], &t), [0.3, 0.2, 0.1]));
        // No tone mask: the albedo stays.
        assert!(close(skin_tone([0.1, 0.05, 0.04], [0.0, 1.0, 0.0], &t), [0.1, 0.05, 0.04]));
        // Half mask: half way.
        assert!(close(skin_tone([0.1, 0.05, 0.04], [0.5, 1.0, 0.0], &t), [0.2, 0.125, 0.07]));
    }

    #[test]
    fn skin_detail_follows_the_texel_ratio_to_the_source() {
        let t = SkinTone { final_tone: [0.2, 0.2, 0.2], source_average: [0.1, 0.1, 0.1], source_detail: 1.0 };
        // Grey source and tone: details stay per channel; a texel twice the
        // source is twice the tone at detail power 1 / (1 + 0.1) (brighter tone).
        let c = skin_tone([0.2, 0.2, 0.2], [1.0, 1.0, 0.0], &t);
        let expect = 2f32.powf(1.0 / 1.1) * 0.2;
        assert!(close(c, [expect; 3].map(saturate)), "{c:?}");
    }

    #[test]
    fn the_iris_takes_the_eye_colour_and_the_sclera_keeps_its_diffuse() {
        let iris = [0.4, 0.2, 0.1];
        assert!(close(eye_albedo([0.5, 0.5, 0.5, 1.0], iris), [0.4, 0.2, 0.1]));
        assert!(close(eye_albedo([0.8, 0.7, 0.6, 0.0], iris), [0.8, 0.7, 0.6]));
    }

    #[test]
    fn no_melanin_is_white_hair_and_more_is_darker() {
        assert!(close(melanin_color(0.0, 0.5), [1.0, 1.0, 1.0]));
        let (a, b) = (melanin_color(0.5, 0.0), melanin_color(0.9, 0.0));
        assert!(luminance(b) < luminance(a) && luminance(a) < 1.0);
        // Eumelanin absorbs blue most: brown, not grey.
        assert!(a[0] > a[1] && a[1] > a[2]);
    }

    fn hair(dye: Option<Dye>) -> Hair {
        Hair { melanin: 0.5, redness: 0.0, variation: 0.0, tint: [1.0; 3], card_id_map: true, dye }
    }

    #[test]
    fn full_dye_over_the_dyed_length_is_the_dye_colour() {
        let dye = Dye { amount: 1.0, color: [0.6, 0.1, 0.3], pigment_variation: 0.0, shift: 0.0, fadeout: 0.5 };
        let c = hair_color(&hair(Some(dye)), 0.5, 0.5, [1.0; 4], dye_weight(&dye, 0.6));
        assert!(close(c, [0.6, 0.1, 0.3]), "{c:?}");
        // At the root the dye has not faded in: melanin colour.
        let root = hair_color(&hair(Some(dye)), 0.5, 0.5, [1.0; 4], dye_weight(&dye, 0.0));
        assert!(close(root, melanin_color(0.5, 0.0)));
        // Short hair, a long fade: barely dyed (brows with a fade longer than them).
        assert!(dye_weight(&dye, 0.02) < 0.01);
        assert!((dye_weight(&dye, 0.25) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn no_dye_amount_keeps_the_melanin_colour_times_the_tint() {
        let dye = Dye { amount: 0.0, color: [0.6, 0.1, 0.3], pigment_variation: 0.0, shift: 0.0, fadeout: 0.5 };
        let mut h = hair(Some(dye));
        h.tint = [0.5, 1.0, 1.0];
        let m = melanin_color(0.5, 0.0);
        assert!(close(hair_color(&h, 0.5, 0.5, [1.0; 4], 1.0), [m[0] * 0.5, m[1], m[2]]));
    }

    #[test]
    fn the_card_id_map_varies_the_melanin_around_its_middle() {
        let mut h = hair(None);
        h.variation = 0.4;
        assert!(close(hair_color(&h, 0.5, 0.5, [1.0; 4], 1.0), melanin_color(0.5, 0.0)));
        assert!(close(hair_color(&h, 1.0, 1.0, [1.0; 4], 1.0), melanin_color(0.6, 0.0)));
        h.card_id_map = false;
        assert!(close(hair_color(&h, 0.5, 0.5, [1.0; 4], 1.0), melanin_color(0.6, 0.0)));
    }
}
