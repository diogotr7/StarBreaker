//! The glass of a bundled GLB: what the game's `GlassPBR` shader does to the
//! light that passes (`GlassPBR_PS`, and `GlassShared` in `glassLib`).
//!
//! - [`transmitted_colour`]: the colour of that light. The shader takes the
//!   material's `Diffuse`, or the glass colour of the palette for a material with
//!   `%USE_TINT_PALETTE`, as a density over the way through the pane.
//! - [`index_of_refraction`]: from the reflectance (`ReflectanceToIOR`).
//! - [`roughness`]: from the smoothness, `Shininess` times the gloss texture.
//! - [`GlassMaps`]: the means of the textures that these rules read.
//!
//! The shader sets the opacity of clean glass to 0 and does not read the
//! material's `Opacity`: all light passes that the surface does not reflect. It
//! draws a pane once, with no regard to its size in metres, so the colour is one
//! factor and not a glTF volume.
//!
//! Not in the GLB: dirt, wear, cracks, thin film, and what the vertex colour says
//! about the tint and the thickness (`%PER_VERTEX_TINT`, `%PER_VERTEX_CURVATURE`).

use crate::mtl::{SubMaterial, TintPalette};

/// `colourDensity` in `GlassShared`: the smallest colour, and the density scale.
const SMALLEST_COLOUR: f32 = 0.01;
const DENSITY_SCALE: f32 = 0.1;

/// The means of the textures of a glass material, each in linear values from 0
/// to 1. A texture that the material does not use has 1, which changes nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassMaps {
    /// The smoothness in the alpha of the normal map (`%NORMAL_MAP`).
    pub gloss: f32,
    /// The thickness (`%HEIGHT_MAP`). 1 is the full thickness.
    pub thickness: f32,
    /// The tint texture (`%TINT_MAP`).
    pub tint: [f32; 3],
}

impl Default for GlassMaps {
    fn default() -> Self {
        Self { gloss: 1.0, thickness: 1.0, tint: [1.0; 3] }
    }
}

pub(crate) fn has_flag(sub: &SubMaterial, flag: &str) -> bool {
    sub.decoded_string_gen_mask().tokens.iter().any(|token| token.eq_ignore_ascii_case(flag))
}

/// The colour of the light that passes, on the straight way through the pane.
pub(crate) fn transmitted_colour(sub: &SubMaterial, palette: Option<&TintPalette>, maps: GlassMaps) -> [f32; 3] {
    // `ScopePBR` multiplies the picture behind it by the diffuse colour.
    if !sub.shader.eq_ignore_ascii_case("GlassPBR") {
        return sub.diffuse;
    }
    let mut colour = sub.diffuse;
    if let Some(palette) = palette.filter(|_| has_flag(sub, "USE_TINT_PALETTE")) {
        // 1 is the default of the parameter in the shader.
        let strength = sub.public_param_f32(&["GlassTintStrength"]).unwrap_or(1.0);
        colour = std::array::from_fn(|i| colour[i] + (palette.glass[i] - colour[i]) * strength);
    }
    std::array::from_fn(|i| {
        let density = (1.0 / (colour[i] * maps.tint[i]).max(SMALLEST_COLOUR) - 1.0) * DENSITY_SCALE;
        // A colour above 1 has a density below 0; a glTF colour ends at 1.
        (-density * maps.thickness).exp().min(1.0)
    })
}

/// `None` for a reflectance of 1, a full mirror, which has no index.
pub(crate) fn index_of_refraction(sub: &SubMaterial) -> Option<f32> {
    let root = sub.specular[0].max(0.0).sqrt();
    (root < 1.0).then(|| (1.0 + root) / (1.0 - root))
}

/// The glTF roughness, whose square is the roughness of the shader:
/// `GlossToRoughness` is the square of 1 - smoothness.
pub(crate) fn roughness(sub: &SubMaterial, maps: GlassMaps) -> f32 {
    1.0 - (sub.shininess / 255.0 * maps.gloss).clamp(0.0, 1.0)
}
