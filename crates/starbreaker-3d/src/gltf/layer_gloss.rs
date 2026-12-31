//! The roughness texture of a layered paint in a bundled GLB: [`roughness_png`].
use crate::pipeline::pack_perceptual_roughness_as_metallic_roughness_png;

/// The glTF metallic-roughness texture of a gloss texture whose smoothness the
/// shader multiplies by `factor`. `gloss` is a greyscale PNG of perceptual
/// roughness, the root of 1 - smoothness.
///
/// The factor is in the texture and not in `roughnessFactor`, because that one
/// multiplies the roughness and not the smoothness.
pub(super) fn roughness_png(gloss: &[u8], factor: f32) -> Option<Vec<u8>> {
    let picture = image::load_from_memory(gloss).ok()?.into_luma8();
    let of_texel: Vec<u8> = (0..=u8::MAX)
        .map(|value| {
            let smoothness = 1.0 - (f32::from(value) / 255.0).powi(2);
            ((1.0 - smoothness * factor).sqrt() * 255.0).round() as u8
        })
        .collect();
    let (width, height) = picture.dimensions();
    let roughness: Vec<u8> = picture.into_raw().into_iter().map(|value| of_texel[usize::from(value)]).collect();
    pack_perceptual_roughness_as_metallic_roughness_png(width, height, &roughness)
}
