//! The paint of a layered material in a bundled GLB, which has one flat
//! surface: the first layer of the material, as on a new ship.
//!
//! The rules are those of the game's `HardSurface` and `LayerBlend_V2` shaders
//! (`LayerAttribs_ApplyTintsAndPalette`) and of the packer of their layers
//! (`docs/shader-graph-contract.md`, "Palette tint of a layer", `metal_tint`
//! and "Diffuse tint of a layer"). The surface colour is the layer's texture
//! times two linear factors: [`own_colour`], which the base colour texture
//! holds, and [`palette_colour`], which the base colour factor holds. The
//! roughness factor is [`roughness`], and [`has_clear_coat`] gives the coat. All
//! textures of the layer repeat [`uv_tiling`] times over the first UV set.

use crate::mtl::{MatLayer, TintPalette, TintPaletteFinishEntry};

/// The packer tints a specular colour above this value by hue only.
const METAL_SPECULAR: f32 = 0.25;
/// The `ShadingModel` with which the packer tints the specular colour in full.
const FULL_SPECULAR_TINT_MODEL: f32 = 4.0;

/// The layer shows only where wear takes the paint off: nowhere on a new ship.
pub(crate) fn is_wear_layer(layer: &MatLayer) -> bool {
    layer.name.get(..4).is_some_and(|name| name.eq_ignore_ascii_case("wear"))
}

pub(crate) fn metallic(layer: &MatLayer) -> f32 {
    layer.snapshot.as_ref().map_or(0.0, |snapshot| snapshot.metallic)
}

/// The colour of a metal is its specular colour. A metal with a diffuse colour
/// that is as bright holds its colour in the diffuse texture.
pub(crate) fn shows_specular(layer: &MatLayer) -> bool {
    layer.snapshot.as_ref().is_some_and(|s| s.metallic > 0.5 && largest(s.specular) > largest(s.diffuse))
}

/// The layer's own colour, with no palette. White for a layer whose palette
/// takes the place of this colour ([`palette_colour`]).
pub(crate) fn own_colour(layer: &MatLayer) -> [f32; 3] {
    if palette_replaces_specular(layer) { [1.0; 3] } else { authored_colour(layer) }
}

/// The factor that the palette of the instance gives the layer.
pub(crate) fn palette_colour(layer: &MatLayer, palette: Option<&TintPalette>) -> [f32; 3] {
    let entry = palette_entry(layer, palette);
    if palette_replaces_specular(layer) {
        return entry.and_then(|(_, finish)| finish.specular).unwrap_or_else(|| authored_colour(layer));
    }
    match entry {
        Some((diffuse, _)) if !shows_specular(layer) && tint_mode(layer) != 2.0 => diffuse,
        _ => [1.0; 3],
    }
}

/// The perceptual roughness of the layer. `texture_gloss` is the smoothness in
/// its gloss texture. The shader multiplies it by the gloss of the layer and, in
/// every tint mode, by that of the palette entry.
pub(crate) fn roughness(layer: &MatLayer, palette: Option<&TintPalette>, texture_gloss: f32) -> Option<f32> {
    let layer_gloss = layer.snapshot.as_ref()?.shininess / 255.0 * layer.gloss_mult;
    // An entry with no gloss of its own changes nothing.
    let palette_gloss = palette_entry(layer, palette).and_then(|(_, finish)| finish.glossiness).unwrap_or(1.0);
    // The packer holds the gloss of a layer in 8 bits, 0 to 1.
    let smoothness = texture_gloss * layer_gloss.clamp(0.0, 1.0) * palette_gloss;
    Some((1.0 - smoothness).sqrt())
}

/// `layerLib` gives a full clear coat to the shading models 1 (ClearCoat) and
/// 3 (ClearCoat Paint), and none to the others.
pub(crate) fn has_clear_coat(layer: &MatLayer) -> bool {
    matches!(param(layer, "ShadingModel"), Some(1.0 | 3.0))
}

/// How often the textures of the layer repeat: the packer multiplies the two
/// (`docs/shader-graph-contract.md`, "Detail tiling of a layer").
pub(crate) fn uv_tiling(layer: &MatLayer) -> f32 {
    param(layer, "LayerTiling").unwrap_or(1.0) * layer.uv_tiling
}

fn palette_entry<'a>(
    layer: &MatLayer,
    palette: Option<&'a TintPalette>,
) -> Option<([f32; 3], &'a TintPaletteFinishEntry)> {
    let palette = palette?;
    match layer.palette_tint {
        1 => Some((palette.primary, &palette.finish.primary)),
        2 => Some((palette.secondary, &palette.finish.secondary)),
        3 => Some((palette.tertiary, &palette.finish.tertiary)),
        _ => None,
    }
}

fn palette_replaces_specular(layer: &MatLayer) -> bool {
    layer.palette_tint > 0 && shows_specular(layer) && tint_mode(layer) != 1.0
}

fn authored_colour(layer: &MatLayer) -> [f32; 3] {
    let (diffuse, specular) =
        layer.snapshot.as_ref().map_or(([1.0; 3], [0.0; 3]), |s| (s.diffuse, s.specular));
    let (tint, mode) = (layer.tint_color, tint_mode(layer));
    let (colour, factor) = if shows_specular(layer) {
        let factor = if mode == 1.0 {
            [1.0; 3]
        } else if param(layer, "ShadingModel") == Some(FULL_SPECULAR_TINT_MODEL) {
            tint
        } else if largest(specular) > METAL_SPECULAR && largest(tint) > 0.0 {
            tint.map(|c| c / largest(tint))
        } else {
            [1.0; 3]
        };
        (specular, factor)
    } else {
        (diffuse, if mode == 0.0 || mode == 1.0 { tint } else { [1.0; 3] })
    };
    std::array::from_fn(|i| colour[i] * factor[i])
}

/// 0 "Diffuse and Specular", 1 "Diffuse only", 2 "Specular only". A layer with
/// no file has mode 0 in the engine.
fn tint_mode(layer: &MatLayer) -> f32 {
    param(layer, "TintMode").unwrap_or(0.0)
}

fn param(layer: &MatLayer, name: &str) -> Option<f32> {
    let params = &layer.resolved_material.as_ref()?.public_params;
    params.iter().find(|p| p.name.eq_ignore_ascii_case(name))?.value.parse().ok()
}

fn largest(colour: [f32; 3]) -> f32 {
    colour.into_iter().fold(0.0, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mtl::{MatLayerSnapshot, PublicParam, ResolvedLayerMaterial, TintPaletteFinish, TintPaletteFinishEntry};

    fn layer(diffuse: [f32; 3], specular: [f32; 3], metallic: f32, tint_mode: &str) -> MatLayer {
        MatLayer {
            name: "Primary".into(),
            path: "layers/x.mtl".into(),
            sub_material: String::new(),
            tint_color: [0.5, 0.25, 0.25],
            wear_tint: [1.0; 3],
            palette_tint: 1,
            gloss_mult: 1.0,
            wear_gloss: 1.0,
            uv_tiling: 1.0,
            height_bias: 0.0,
            height_scale: 1.0,
            authored_attributes: Vec::new(),
            authored_child_blocks: Vec::new(),
            snapshot: Some(MatLayerSnapshot {
                shader: "Layer".into(),
                diffuse,
                specular,
                shininess: 255.0,
                wear_specular_color: None,
                wear_glossiness: None,
                surface_type: None,
                metallic,
            }),
            resolved_material: Some(ResolvedLayerMaterial {
                name: String::new(),
                shader: "Layer".into(),
                shader_family: "Layer".into(),
                authored_attributes: Vec::new(),
                public_params: vec![PublicParam { name: "TintMode".into(), value: tint_mode.into() }],
                authored_child_blocks: Vec::new(),
            }),
            file_missing: false,
        }
    }

    fn palette() -> TintPalette {
        TintPalette {
            primary: [0.1, 0.2, 0.3],
            finish: TintPaletteFinish {
                primary: TintPaletteFinishEntry { specular: Some([0.6, 0.5, 0.4]), glossiness: None },
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn paint_is_diffuse_times_tint_times_palette() {
        let paint = layer([0.5; 3], [0.04; 3], 0.0, "0");
        assert_eq!(own_colour(&paint), [0.25, 0.125, 0.125]);
        assert_eq!(palette_colour(&paint, Some(&palette())), [0.1, 0.2, 0.3]);
        assert_eq!(palette_colour(&paint, None), [1.0; 3]);
        let untinted = layer([0.5; 3], [0.04; 3], 0.0, "2");
        assert_eq!(own_colour(&untinted), [0.5; 3]);
        assert_eq!(palette_colour(&untinted, Some(&palette())), [1.0; 3]);
    }

    /// The palette specular takes the place of the specular of a metal layer;
    /// without a palette the layer keeps its own, tinted by hue.
    #[test]
    fn bare_metal_shows_its_specular_colour() {
        let mut metal = layer([0.0; 3], [0.8; 3], 1.0, "0");
        assert_eq!(own_colour(&metal), [1.0; 3]);
        assert_eq!(palette_colour(&metal, Some(&palette())), [0.6, 0.5, 0.4]);
        assert_eq!(palette_colour(&metal, None), [0.8, 0.4, 0.4]);
        metal.palette_tint = 0;
        assert_eq!(own_colour(&metal), [0.8, 0.4, 0.4]);
        assert_eq!(palette_colour(&metal, Some(&palette())), [1.0; 3]);
    }

    /// 125a hull paint: `GlossMult` 0.98 and a palette gloss of 1.
    #[test]
    fn roughness_is_texture_times_layer_times_palette_gloss() {
        let mut paint = layer([0.5; 3], [0.04; 3], 0.0, "0");
        paint.gloss_mult = 0.98;
        let mut palette = palette();
        palette.finish.primary.glossiness = Some(1.0);
        let near = |found: Option<f32>, smoothness: f32| {
            assert!((found.unwrap() - (1.0 - smoothness).sqrt()).abs() < 1e-6, "{found:?}");
        };
        near(roughness(&paint, Some(&palette), 0.9), 0.9 * 0.98);
        palette.finish.primary.glossiness = Some(0.5);
        near(roughness(&paint, Some(&palette), 0.9), 0.9 * 0.98 * 0.5);
        paint.palette_tint = 0;
        near(roughness(&paint, Some(&palette), 0.9), 0.9 * 0.98);
        paint.snapshot.as_mut().unwrap().shininess = 51.0;
        near(roughness(&paint, None, 0.9), 0.9 * 0.98 * 0.2);
        paint.snapshot = None;
        assert_eq!(roughness(&paint, None, 0.9), None);
    }

    #[test]
    fn a_wear_layer_is_known_by_the_name_of_its_slot() {
        let mut wear = layer([1.0; 3], [1.0; 3], 1.0, "0");
        assert!(!is_wear_layer(&wear));
        for name in ["Wear", "WearLayer1"] {
            wear.name = name.into();
            assert!(is_wear_layer(&wear));
        }
    }
}
