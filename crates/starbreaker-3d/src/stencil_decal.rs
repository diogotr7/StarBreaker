//! The stencil of a `MeshDecal` in a bundled GLB: the picture that a paint
//! palette or the material puts on a card over the hull (rings, names, emblems).
//!
//! The rules are those of the game's shader: `GetDecalAttribs_StencilOnly` in
//! `MeshDecal`, `CalcStencilParams` and `GetStencilLayer_Premultiplied` in
//! `stencilLib`, and `GetPaletteStencilColors` in `paletteLib`, on a new ship
//! (no wear). [`base_color_png`] makes the base colour texture. The shader never
//! multiplies the material's `Diffuse` in ([`ignores_diffuse`]).

use starbreaker_p4k::MappedP4k;

use crate::mtl::{ShaderFamily, SubMaterial, TintPalette};
use crate::pipeline::{PngCache, cached_load, decode_png, encode_png, is_srgb_png, load_diffuse_texture, srgb_byte, srgb_to_linear};

/// The value of the mask, a distance field, at the edge of a shape (`edgeThreshold`).
const EDGE: f32 = 0.5;

/// The shader draws the stencil with its own colours and does not read `Diffuse`.
pub(crate) fn ignores_diffuse(material: &SubMaterial) -> bool {
    material.shader_family() == ShaderFamily::MeshDecal && material.decoded_string_gen_mask().has_stencil_map
}

/// The stencil is all that the decal draws: it has no colour sheet of its own.
pub(crate) fn is_stencil_only(material: &SubMaterial) -> bool {
    ignores_diffuse(material) && !has_diffuse_map(material)
}

fn slot<'a>(material: &'a SubMaterial, name: &str) -> Option<&'a str> {
    material.texture_slots.iter().find(|binding| binding.slot.eq_ignore_ascii_case(name)).map(|binding| binding.path.as_str())
}

/// The decal has a colour sheet of its own.
pub(crate) fn has_diffuse_map(material: &SubMaterial) -> bool {
    material.decoded_string_gen_mask().tokens.iter().any(|token| token.eq_ignore_ascii_case("DIFFUSE_MAP"))
}

/// The file of the mask in `TexSlot7`, and whether it is the picture of the palette.
fn mask<'a>(material: &'a SubMaterial, palette: Option<&'a TintPalette>) -> Option<(&'a str, bool)> {
    let path = slot(material, "TexSlot7")?;
    if !path.starts_with('$') {
        return Some((path, false));
    }
    let picture = palette?.decal_texture.as_deref()?.trim();
    (path.eq_ignore_ascii_case("$TintPaletteDecal") && !picture.is_empty()).then_some((picture, true))
}

/// The linear colours of the red, green and blue channel of the mask.
fn colours(material: &SubMaterial, palette: Option<&TintPalette>, from_palette: bool) -> [[f32; 3]; 3] {
    // White: the default of these parameters in the shader.
    let own = ["StencilDiffuseColor", "StencilDiffuseColor2", "StencilDiffuseColor3"]
        .map(|name| material.public_param_rgb(&[name]).unwrap_or([1.0; 3]));
    let Some(palette) = palette else { return own };
    let tint_override = material.public_param_f32(&["StencilTintOverride"]);
    if from_palette || tint_override == Some(2.0) {
        let decal = [palette.decal_color_r, palette.decal_color_g, palette.decal_color_b];
        std::array::from_fn(|channel| decal[channel].unwrap_or(own[channel]))
    } else if tint_override == Some(1.0) {
        [palette.primary, palette.secondary, palette.tertiary]
    } else {
        own
    }
}

/// The breakup map, which makes the colour of a stencil uneven.
struct Breakup {
    image: image::RgbaImage,
    srgb: bool,
    /// `StencilDiffuseBreakup`.
    strength: f32,
    /// Repeats of the map in one repeat of the mask.
    repeats: f32,
}

impl Breakup {
    /// The factor for the colour at a place in the mask (0 to 1).
    fn factor(&self, u: f32, v: f32) -> f32 {
        let texel = |at: f32, size: u32| (((at * self.repeats).fract() * size as f32) as u32).min(size - 1);
        let red = f32::from(self.image.get_pixel(texel(u, self.image.width()), texel(v, self.image.height()))[0]) / 255.0;
        let red = if self.srgb { srgb_to_linear(red) } else { red };
        1.0 + (red * 2.0 - 1.0) * self.strength
    }
}

/// The base colour texture of a decal that is [`is_stencil_only`]: the colours of
/// the mask in RGB, its cover in alpha. `None` when no picture is there to draw.
pub(crate) fn base_color_png(
    p4k: &MappedP4k,
    material: &SubMaterial,
    palette: Option<&TintPalette>,
    mip: u32,
    cache: &mut PngCache,
) -> Option<Vec<u8>> {
    let (path, from_palette) = mask(material, palette)?;
    // A small mip closes thin gaps when it is cut at the edge, so the full mask is
    // cut and then made small.
    let full = decode_png(&cached_load(p4k, path, 0, cache, load_diffuse_texture)?)?;
    let size = decode_png(&cached_load(p4k, path, mip, cache, load_diffuse_texture)?)?.dimensions();
    let param = |name: &str, shader_default: f32| material.public_param_f32(&[name]).unwrap_or(shader_default);
    // With no map the colour stays as it is.
    let breakup = slot(material, "TexSlot8")
        .and_then(|path| cached_load(p4k, path, mip, cache, load_diffuse_texture))
        .and_then(|png| {
            Some(Breakup {
                image: decode_png(&png)?,
                srgb: is_srgb_png(&png),
                strength: param("StencilDiffuseBreakup", 0.5),
                repeats: param("StencilBreakupTiling", 10.0) / param("StencilTiling", 1.0),
            })
        });
    let colours = colours(material, palette, from_palette);
    encode_png(&card(&full, size, colours, param("StencilOpacity", 1.0), breakup.as_ref()))
}

/// The mask cut at its edge and coloured, each pixel the mean of the part of the
/// mask that it covers.
fn card(mask: &image::RgbaImage, size: (u32, u32), colours: [[f32; 3]; 3], opacity: f32, breakup: Option<&Breakup>) -> image::RgbaImage {
    let (width, height) = mask.dimensions();
    let mut sums = vec![[0.0f32; 5]; size.0 as usize * size.1 as usize];
    for (x, y, texel) in mask.enumerate_pixels() {
        let sum = &mut sums[(y * size.1 / height * size.0 + x * size.0 / width) as usize];
        sum[4] += 1.0;
        // Red covers green, and green covers blue.
        let Some(channel) = (0..3).find(|&channel| f32::from(texel[channel]) / 255.0 > EDGE) else { continue };
        let factor = breakup.map_or(1.0, |b| b.factor((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32));
        for (total, colour) in sum.iter_mut().zip(colours[channel]) {
            *total += colour * factor;
        }
        sum[3] += 1.0;
    }
    image::RgbaImage::from_fn(size.0, size.1, |x, y| {
        let [red, green, blue, covered, all] = sums[(y * size.0 + x) as usize];
        // A pixel with no cover has the first colour, so that a viewer that blends
        // it with its neighbour makes no dark edge.
        let colour = if covered > 0.0 { [red, green, blue].map(|total| total / covered) } else { colours[0] };
        let [red, green, blue] = colour.map(srgb_byte);
        image::Rgba([red, green, blue, (covered / all * opacity.clamp(0.0, 1.0) * 255.0).round() as u8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that is thinner than a pixel of the small texture stays, as a part of
    /// the cover, and keeps its full colour.
    #[test]
    fn a_small_texture_keeps_a_thin_line() {
        let mask = image::RgbaImage::from_fn(8, 2, |x, _| image::Rgba([if x == 1 { 255 } else { 0 }, 0, 0, 255]));
        let card = card(&mask, (2, 1), [[1.0, 0.0, 0.0], [0.0; 3], [0.0; 3]], 1.0, None);
        assert_eq!(card.get_pixel(0, 0).0, [255, 0, 0, 64]);
        assert_eq!(card.get_pixel(1, 0).0[3], 0);
    }
}
