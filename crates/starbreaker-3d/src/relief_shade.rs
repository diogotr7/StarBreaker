//! The relief decals (vents, panel lines, rivets) of a bundled GLB.
//!
//! The sheet of such a decal ([`is_relief_multiply`]) is a light-grey shading map
//! that the game multiplies over the surface below. glTF has no multiply blend.
//! Black with the alpha `cover * (1 - sheet)` darkens the surface by the same
//! amount where the sheet is grey, as these sheets are; a coloured sheet is
//! only close. [`base_color_png`] makes that texture.
//!
//! [`is_relief_multiply`]: crate::shader_graph::relief_decal::is_relief_multiply

use crate::pipeline::{decode_png, encode_png, is_srgb_png, srgb_to_linear};

/// The base colour texture of a relief decal from its sheet.
pub(crate) fn base_color_png(sheet: &[u8]) -> Option<Vec<u8>> {
    let srgb = is_srgb_png(sheet);
    let linear: [f32; 256] = std::array::from_fn(|byte| {
        let value = byte as f32 / 255.0;
        if srgb { srgb_to_linear(value) } else { value }
    });
    let mut image = decode_png(sheet)?;
    for pixel in image.pixels_mut() {
        let [red, green, blue, cover] = pixel.0;
        let brightness = [red, green, blue].iter().map(|&byte| linear[usize::from(byte)]).sum::<f32>() / 3.0;
        pixel.0 = [0, 0, 0, (f32::from(cover) * (1.0 - brightness)).round() as u8];
    }
    encode_png(&image)
}
