//! Texture loading, DDS pass-through, PNG encode/decode, and material assembly.
//!
//! Provides `PngCache` for deduplicated DDS→PNG transcoding, texture-transform
//! helpers (`apply_transform`, `apply_stencil`, etc.), the layered/fallback
//! texture-tag builders (`build_fallback_texture_tags`), and the top-level
//! `load_material_textures` function that drives the full material texture pipeline.
//! Public exports: `PngCache`, `cached_load`, `load_diffuse_texture`,
//! `load_normal_texture`, `load_roughness_texture`, `load_package_texture_dds`, `decode_png`.

use starbreaker_dds::{DdsError, DdsFile, DxgiFormat, SelectedDds};
use starbreaker_gfx::uimesh_look::linear_to_srgb;
use starbreaker_p4k::MappedP4k;

use crate::glass::{self, GlassMaps};
use crate::layer_paint;
use crate::mtl;
use crate::relief_shade;
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::stencil_decal;
use crate::types::{LayerGloss, LayerGlossMap, MaterialTextures, TextureTransformInfo};

use super::palette::{layer_specular_texture, srgb_to_linear};
use super::{TextureContainer, P4kSiblingReader, datacore_path_to_p4k, try_load_mtl};

pub(crate) type PngCache = std::collections::HashMap<String, Option<Vec<u8>>>;

/// Prewarm cache for DDNA→roughness decodes, keyed by RAW source path (matching
/// the writer's `source_path` key semantics). Holds ONLY the pure decode result
/// so the serial writer keeps every `files`/`texture_cache`/`ddna_status_cache`
/// bookkeeping insert; a hit clones cheaply (`RoughnessTextureLoad: Clone`,
/// `RoughnessTextureLoadError: Copy`).
pub(crate) type RoughnessCache =
    std::collections::HashMap<String, Result<RoughnessTextureLoad, RoughnessTextureLoadError>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoughnessTextureLoadError {
    MissingSourceDds,
    ReadSourceDds,
    InvalidDds,
    MissingAlphaMips,
    DecodeAlphaMip,
    EncodePng,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoughnessTextureLoad {
    pub(crate) png: Vec<u8>,
    /// DDS smoothness or PNG grayscale roughness for decomposed export.
    pub(crate) package_bytes: Vec<u8>,
    pub(crate) container: TextureContainer,
    pub(crate) requested_mip: u32,
    pub(crate) selected_mip: u32,
    pub(crate) mip_selection: &'static str,
    pub(crate) alpha_mip_format: &'static str,
    pub(crate) alpha_mip_layout: &'static str,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) alpha_mip_count: u32,
    pub(crate) smoothness_min: Option<u8>,
    pub(crate) smoothness_max: Option<u8>,
    pub(crate) smoothness_mean: Option<u8>,
    pub(crate) roughness_min: Option<u8>,
    pub(crate) roughness_max: Option<u8>,
    pub(crate) roughness_mean: Option<u8>,
}

impl RoughnessTextureLoadError {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::MissingSourceDds => "missing_source_dds",
            Self::ReadSourceDds => "read_source_dds",
            Self::InvalidDds => "invalid_dds",
            Self::MissingAlphaMips => "missing_alpha_mips",
            Self::DecodeAlphaMip => "decode_alpha_mip",
            Self::EncodePng => "encode_png",
        }
    }
}

pub(super) fn empty_material_textures(len: usize) -> MaterialTextures {
    MaterialTextures {
        diffuse: Vec::with_capacity(len),
        normal: Vec::with_capacity(len),
        roughness: Vec::with_capacity(len),
        emissive: Vec::with_capacity(len),
        occlusion: Vec::with_capacity(len),
        diffuse_transform: Vec::with_capacity(len),
        normal_transform: Vec::with_capacity(len),
        roughness_transform: Vec::with_capacity(len),
        emissive_transform: Vec::with_capacity(len),
        occlusion_transform: Vec::with_capacity(len),
        layered_base: Vec::with_capacity(len),
        layer_gloss: Vec::with_capacity(len),
        glass_maps: Vec::with_capacity(len),
        bundled_fallbacks: Vec::with_capacity(len),
        alpha: vec![None; len],
    }
}

pub(super) fn push_fallback_tag(tags: &mut Vec<String>, tag: &str) {
    if !tags.iter().any(|existing| existing == tag) {
        tags.push(tag.to_string());
    }
}

pub(super) fn make_texture_transform(
    scale: [f32; 2],
    tex_coord: u32,
) -> Option<TextureTransformInfo> {
    if tex_coord == 0 && (scale[0] - 1.0).abs() <= 1e-4 && (scale[1] - 1.0).abs() <= 1e-4 {
        None
    } else {
        Some(TextureTransformInfo { scale, tex_coord })
    }
}

pub(super) fn material_uses_secondary_uv(material: &mtl::SubMaterial) -> bool {
    material
        .public_param_f32(&["UseUV2ForStencil"])
        .is_some_and(|value| value > 0.0)
        || material.string_gen_mask.contains("SECOND_UVS")
        || material.string_gen_mask.contains("EMISSIVE_SECOND_UVS")
}

pub(super) fn uniform_scale_transform(
    material: &mtl::SubMaterial,
    names: &[&str],
) -> Option<[f32; 2]> {
    material
        .public_param_f32(names)
        .map(|value| value.abs())
        .filter(|value| *value > f32::EPSILON)
        .map(|value| [value, value])
}

pub(super) fn simple_texture_transform(
    material: &mtl::SubMaterial,
    role: Option<mtl::TextureSemanticRole>,
) -> Option<TextureTransformInfo> {
    use mtl::TextureSemanticRole;

    let tex_coord = if material_uses_secondary_uv(material) {
        1
    } else {
        0
    };
    let scale = match role {
        Some(TextureSemanticRole::ScreenPixelLayout) => {
            let sx = material
                .public_param_f32(&["PixelGridTilingX"])
                .unwrap_or(1.0)
                .abs();
            let sy = material
                .public_param_f32(&["PixelGridTilingY"])
                .unwrap_or(1.0)
                .abs();
            [sx.max(1.0), sy.max(1.0)]
        }
        Some(TextureSemanticRole::Breakup) => uniform_scale_transform(
            material,
            &["StencilBreakupTiling", "BreakupTiling", "Tiling"],
        )
        .or_else(|| material.primary_uv_tiling().map(|value| [value, value]))
        .unwrap_or([1.0, 1.0]),
        Some(TextureSemanticRole::BlendMask) => {
            uniform_scale_transform(material, &["BlendMaskTiling", "Tiling", "LayerTiling"])
                .or_else(|| material.primary_uv_tiling().map(|value| [value, value]))
                .unwrap_or([1.0, 1.0])
        }
        Some(TextureSemanticRole::ScreenMask)
        | Some(TextureSemanticRole::WearGloss)
        | Some(TextureSemanticRole::Dirt)
        | Some(TextureSemanticRole::PatternMask) => {
            uniform_scale_transform(material, &["GlassTiling", "Tiling", "LayerTiling"])
                .or_else(|| material.primary_uv_tiling().map(|value| [value, value]))
                .unwrap_or([1.0, 1.0])
        }
        Some(TextureSemanticRole::WearMask) | Some(TextureSemanticRole::HalControl) => {
            uniform_scale_transform(material, &["Tiling", "LayerTiling"])
                .or_else(|| material.primary_uv_tiling().map(|value| [value, value]))
                .unwrap_or([1.0, 1.0])
        }
        _ => uniform_scale_transform(
            material,
            &[
                "StencilTiling",
                "GlassTiling",
                "Tiling",
                "LayerTiling",
                "MacroTiling",
            ],
        )
        .or_else(|| material.primary_uv_tiling().map(|value| [value, value]))
        .unwrap_or([1.0, 1.0]),
    };

    make_texture_transform(scale, tex_coord)
}

pub(crate) fn decode_png(bytes: &[u8]) -> Option<image::RgbaImage> {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .ok()
        .map(|image| image.to_rgba8())
}

/// The PNG file of `image`. A picture that is grey and opaque in every pixel has
/// one channel in the file: Blender then keeps one byte per pixel on the GPU, not
/// four, and shows the same picture.
pub(crate) fn encode_png(image: &image::RgbaImage) -> Option<Vec<u8>> {
    let mut png_buf = Vec::new();
    let mut out = std::io::Cursor::new(&mut png_buf);
    if image.pixels().all(|pixel| matches!(pixel.0, [r, g, b, 255] if r == g && g == b)) {
        let grey = image.pixels().map(|pixel| pixel.0[0]).collect();
        image::GrayImage::from_raw(image.width(), image.height(), grey)?
            .write_to(&mut out, image::ImageFormat::Png)
            .ok()?;
    } else {
        image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    }
    Some(png_buf)
}

/// The sRGB byte of a linear colour channel.
pub(crate) fn srgb_byte(linear: f32) -> u8 {
    (linear_to_srgb(linear) * 255.0).round() as u8
}

/// An image of one linear colour.
pub(super) fn make_solid_image(
    width: u32,
    height: u32,
    color: [f32; 3],
    alpha: u8,
) -> image::RgbaImage {
    let [red, green, blue] = color.map(srgb_byte);
    image::RgbaImage::from_pixel(
        width.max(1),
        height.max(1),
        image::Rgba([red, green, blue, alpha]),
    )
}

pub(super) fn sample_pixel(
    image: &image::RgbaImage,
    x: u32,
    y: u32,
    target_width: u32,
    target_height: u32,
) -> image::Rgba<u8> {
    let src_x = if target_width <= 1 || image.width() <= 1 {
        0
    } else {
        x.saturating_mul(image.width().saturating_sub(1)) / target_width.saturating_sub(1)
    };
    let src_y = if target_height <= 1 || image.height() <= 1 {
        0
    } else {
        y.saturating_mul(image.height().saturating_sub(1)) / target_height.saturating_sub(1)
    };
    *image.get_pixel(
        src_x.min(image.width().saturating_sub(1)),
        src_y.min(image.height().saturating_sub(1)),
    )
}

pub(super) fn sample_luma(
    image: &image::RgbaImage,
    x: u32,
    y: u32,
    target_width: u32,
    target_height: u32,
) -> f32 {
    let pixel = sample_pixel(image, x, y, target_width, target_height);
    (f32::from(pixel[0]) + f32::from(pixel[1]) + f32::from(pixel[2])) / (255.0 * 3.0)
}

/// The sRGB image times a linear colour.
pub(super) fn tint_image(image: &image::RgbaImage, color: [f32; 3]) -> image::RgbaImage {
    if color == [1.0; 3] {
        return image.clone();
    }
    let table = color.map(|factor| -> [u8; 256] {
        std::array::from_fn(|byte| srgb_byte(srgb_to_linear(byte as f32 / 255.0) * factor))
    });
    let mut tinted = image.clone();
    for pixel in tinted.pixels_mut() {
        for (channel, table) in table.iter().enumerate() {
            pixel[channel] = table[usize::from(pixel[channel])];
        }
    }
    tinted
}

pub(super) fn first_role_path(
    material: &mtl::SubMaterial,
    roles: &[mtl::TextureSemanticRole],
) -> Option<String> {
    roles
        .iter()
        .find_map(|role| material.first_texture_path_for_role(*role))
}

pub(super) fn load_texture_png(
    p4k: &MappedP4k,
    path: &str,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    cached_load(p4k, path, mip, png_cache, load_diffuse_texture)
}

pub(super) fn load_semantic_texture_png(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    roles: &[mtl::TextureSemanticRole],
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    let path = first_role_path(material, roles)?;
    load_texture_png(p4k, &path, mip, png_cache)
}

/// The texture with the colour of a layer: its diffuse texture, or for a bare
/// metal its specular colour texture.
pub(super) fn load_layer_colour_png(
    p4k: &MappedP4k,
    layer: &mtl::MatLayer,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    if layer.path.is_empty() {
        return None;
    }

    let p4k_path = datacore_path_to_p4k(&layer.path);
    let layer_mtl = try_load_mtl(p4k, &p4k_path)?;
    let layer_material = mtl::resolve_layer_submaterial(&layer_mtl, &layer.sub_material)?;
    let texture_path = if layer_paint::shows_specular(layer) {
        layer_specular_texture(layer_material)?
    } else {
        layer_material.diffuse_tex.as_deref()?
    };
    load_texture_png(p4k, texture_path, mip, png_cache)
}

/// The normal map of a layer. Its alpha is the gloss texture.
fn layer_normal_gloss_path(p4k: &MappedP4k, layer: &mtl::MatLayer) -> Option<String> {
    if layer.path.is_empty() {
        return None;
    }
    let layer_mtl = try_load_mtl(p4k, &datacore_path_to_p4k(&layer.path))?;
    material_normal_gloss_path(mtl::resolve_layer_submaterial(&layer_mtl, &layer.sub_material)?)
}

/// The large normal map that the shader adds over the mesh to that of the layer
/// (`LayerAttribs_AddMacroSurface`), and its repeat.
fn large_normal_map(material: &mtl::SubMaterial) -> Option<(String, Option<TextureTransformInfo>)> {
    let flags = material.decoded_string_gen_mask();
    let has = |flag: &str| flags.tokens.iter().any(|token| token.eq_ignore_ascii_case(flag));
    let large_repeat = match material.shader_family() {
        mtl::ShaderFamily::HardSurface if has("MACRO_NORMAL_MAP") => {
            let tiling = material.public_param_f32(&["MacroTiling"]).unwrap_or(1.0);
            Some(make_texture_transform([tiling; 2], u32::from(has("USE_UV2_FOR_MACRO_MAPS"))))
        }
        mtl::ShaderFamily::LayerBlendV2 if has("NORMAL_MAP") => Some(None),
        _ => None,
    };
    let map = material.texture_slots.iter().find(|slot| !slot.is_virtual && slot.slot == "TexSlot3")?;
    Some((map.path.clone(), large_repeat?))
}

/// The normal map of a layered paint, and its repeat.
///
/// The shader shows the large normal map and that of the layer, both in full.
/// They repeat differently and glTF has one normal map, so a material with the
/// large one shows that one: it holds the shape of the part.
fn layered_normal_map(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    layer: &mtl::MatLayer,
) -> Option<(String, Option<TextureTransformInfo>)> {
    large_normal_map(material).or_else(|| Some((layer_normal_gloss_path(p4k, layer)?, layer_repeat(layer))))
}

/// The repeat of the textures of a layer, which the shader reads with the first UV set.
fn layer_repeat(layer: &mtl::MatLayer) -> Option<TextureTransformInfo> {
    make_texture_transform([layer_paint::uv_tiling(layer); 2], 0)
}

/// The gloss of a layered paint: the alpha of the normal map of its layer, and the
/// mean of that of the large normal map. The two repeat differently and glTF has
/// one roughness texture, so the large one gives no picture. With `include_picture`
/// false that of the layer gives its mean too.
fn load_layer_gloss(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    layer: &mtl::MatLayer,
    mip: u32,
    png_cache: &mut PngCache,
    include_picture: bool,
) -> Option<LayerGloss> {
    let path = layer_normal_gloss_path(p4k, layer)?;
    let map = if include_picture {
        LayerGlossMap::Picture(cached_load_keyed(p4k, &path, mip, "@gloss", png_cache, |p4k, path, mip| {
            let loaded = load_roughness_texture_status_result(p4k, path, mip, TextureContainer::Png).ok()?;
            Some(loaded.package_bytes)
        })?)
    } else {
        LayerGlossMap::Mean(mean_smoothness(p4k, &path, mip, png_cache)?)
    };
    // A map with no gloss changes none (`MacroGlossMap` in the shader graph data).
    let large_map = large_normal_map(material)
        .and_then(|(path, _)| mean_smoothness(p4k, &path, mip, png_cache))
        .unwrap_or(1.0);
    Some(LayerGloss { map, large_map })
}

/// The means of the textures that the glass shader reads. A texture that is
/// missing has the value that changes nothing.
fn load_glass_maps(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    mip: u32,
    png_cache: &mut PngCache,
) -> GlassMaps {
    let path = |flag: &str, slot: &str| {
        let texture = material.texture_slots.iter().find(|texture| !texture.is_virtual && texture.slot == slot);
        texture.filter(|_| glass::has_flag(material, flag)).map(|texture| texture.path.clone())
    };
    let whole = GlassMaps::default();
    let mut picture = |path: Option<String>| decode_png(&load_texture_png(p4k, &path?, mip, png_cache)?);
    let thickness = picture(path("HEIGHT_MAP", "TexSlot8"))
        .map_or(whole.thickness, |image| mean_channel(&image, 0, |value| f32::from(value) / 255.0));
    let tint = picture(path("TINT_MAP", "TexSlot4")).map_or(whole.tint, |image| {
        std::array::from_fn(|channel| mean_channel(&image, channel, |value| srgb_to_linear(f32::from(value) / 255.0)))
    });
    let gloss = path("NORMAL_MAP", "TexSlot2").and_then(|path| mean_smoothness(p4k, &path, mip, png_cache));
    GlassMaps { gloss: gloss.unwrap_or(whole.gloss), thickness, tint }
}

fn mean_channel(image: &image::RgbaImage, channel: usize, value: impl Fn(u8) -> f32) -> f32 {
    let sum: f64 = image.pixels().map(|texel| f64::from(value(texel.0[channel]))).sum();
    (sum / f64::from(image.width() * image.height())) as f32
}

/// The mean smoothness (0 to 1) in the alpha of a normal map.
fn mean_smoothness(p4k: &MappedP4k, path: &str, mip: u32, png_cache: &mut PngCache) -> Option<f32> {
    let mean = cached_load_keyed(p4k, path, mip, "@gloss_mean", png_cache, |p4k, path, mip| {
        let loaded = load_roughness_texture_status_result(p4k, path, mip, TextureContainer::Png).ok()?;
        loaded.smoothness_mean.map(|mean| vec![mean])
    })?;
    Some(f32::from(mean[0]) / 255.0)
}

/// The layer that covers a part of the first layer on a new ship.
fn overlay_layer(material: &mtl::SubMaterial) -> Option<&mtl::MatLayer> {
    material.layers.get(1).filter(|layer| !layer_paint::is_wear_layer(layer))
}

pub(super) fn build_layer_source_image(
    p4k: &MappedP4k,
    layer: &mtl::MatLayer,
    mip: u32,
    png_cache: &mut PngCache,
    canvas_size: Option<(u32, u32)>,
) -> Option<image::RgbaImage> {
    let color = layer_paint::own_colour(layer);
    if let Some(layer_png) = load_layer_colour_png(p4k, layer, mip, png_cache) {
        return decode_png(&layer_png).map(|image| tint_image(&image, color));
    }

    let (width, height) = canvas_size.unwrap_or((64, 64));
    Some(make_solid_image(width, height, color, 255))
}

/// The layers' own colours. The palette colour is not in them: the base colour
/// factor holds it (`layer_paint::palette_colour`).
pub(super) fn build_layered_base_color_texture(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    let base_layer = material.layers.first()?;
    let base_image =
        build_layer_source_image(p4k, base_layer, mip, png_cache, None)?;
    let mut output = base_image.clone();

    if let Some(overlay_layer) = overlay_layer(material) {
        let overlay_image = build_layer_source_image(
            p4k,
            overlay_layer,
            mip,
            png_cache,
            Some((output.width(), output.height())),
        )?;
        let blend_mask = load_semantic_texture_png(
            p4k,
            material,
            &[
                mtl::TextureSemanticRole::BlendMask,
                mtl::TextureSemanticRole::WearMask,
                mtl::TextureSemanticRole::Breakup,
                mtl::TextureSemanticRole::Dirt,
            ],
            mip,
            png_cache,
        )
        .and_then(|png| decode_png(&png));
        let blend_factor = material
            .public_param_f32(&["BlendFactor", "WearBlendBase"])
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);

        for y in 0..output.height() {
            for x in 0..output.width() {
                let base_pixel = *output.get_pixel(x, y);
                let overlay_pixel =
                    sample_pixel(&overlay_image, x, y, output.width(), output.height());
                let mask = blend_mask
                    .as_ref()
                    .map(|image| sample_luma(image, x, y, output.width(), output.height()))
                    .unwrap_or(blend_factor)
                    .clamp(0.0, 1.0);
                let inv = 1.0 - mask;
                output.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        (f32::from(base_pixel[0]) * inv + f32::from(overlay_pixel[0]) * mask)
                            .round() as u8,
                        (f32::from(base_pixel[1]) * inv + f32::from(overlay_pixel[1]) * mask)
                            .round() as u8,
                        (f32::from(base_pixel[2]) * inv + f32::from(overlay_pixel[2]) * mask)
                            .round() as u8,
                        255,
                    ]),
                );
            }
        }
    }

    encode_png(&output)
}

pub(super) fn build_illum_blend_texture(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    base_color_png: Option<&Vec<u8>>,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    let base_image = base_color_png.and_then(|png| decode_png(png))?;
    let alternate_path = first_role_path(
        material,
        &[
            mtl::TextureSemanticRole::AlternateBaseColor,
            mtl::TextureSemanticRole::DecalSheet,
        ],
    )?;
    let alternate_png = load_texture_png(p4k, &alternate_path, mip, png_cache)?;
    let alternate_image = decode_png(&alternate_png)?;
    let blend_mask = load_semantic_texture_png(
        p4k,
        material,
        &[mtl::TextureSemanticRole::BlendMask],
        mip,
        png_cache,
    )
    .and_then(|png| decode_png(&png));
    let blend_factor = material
        .public_param_f32(&["BlendFactor"])
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);

    let mut output = base_image.clone();
    for y in 0..output.height() {
        for x in 0..output.width() {
            let base_pixel = sample_pixel(&base_image, x, y, output.width(), output.height());
            let alternate_pixel =
                sample_pixel(&alternate_image, x, y, output.width(), output.height());
            let mask = blend_mask
                .as_ref()
                .map(|image| sample_luma(image, x, y, output.width(), output.height()))
                .unwrap_or(blend_factor)
                .clamp(0.0, 1.0);
            let inv = 1.0 - mask;
            output.put_pixel(
                x,
                y,
                image::Rgba([
                    (f32::from(base_pixel[0]) * inv + f32::from(alternate_pixel[0]) * mask).round()
                        as u8,
                    (f32::from(base_pixel[1]) * inv + f32::from(alternate_pixel[1]) * mask).round()
                        as u8,
                    (f32::from(base_pixel[2]) * inv + f32::from(alternate_pixel[2]) * mask).round()
                        as u8,
                    255,
                ]),
            );
        }
    }

    encode_png(&output)
}

pub(super) fn build_stencil_fallback_texture(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    palette: Option<&mtl::TintPalette>,
    base_color_png: Option<&Vec<u8>>,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<Vec<u8>> {
    let decoded = material.decoded_string_gen_mask();
    if !decoded.has_stencil_map && !material.has_virtual_input("$TintPaletteDecal") {
        return None;
    }

    // A decal with a colour sheet and no stencil file shows the sheet.
    let has_file = first_role_path(material, &[mtl::TextureSemanticRole::Stencil]).is_some();
    if stencil_decal::ignores_diffuse(material) && !has_file {
        return None;
    }

    let base_image = base_color_png.and_then(|png| decode_png(png));
    let stencil_image = load_semantic_texture_png(
        p4k,
        material,
        &[
            mtl::TextureSemanticRole::Stencil,
            mtl::TextureSemanticRole::PatternMask,
        ],
        mip,
        png_cache,
    )
    .and_then(|png| decode_png(&png));
    let breakup_image = load_semantic_texture_png(
        p4k,
        material,
        &[
            mtl::TextureSemanticRole::Breakup,
            mtl::TextureSemanticRole::Dirt,
        ],
        mip,
        png_cache,
    )
    .and_then(|png| decode_png(&png));

    let (width, height) = base_image
        .as_ref()
        .map(|image| (image.width(), image.height()))
        .or_else(|| {
            stencil_image
                .as_ref()
                .map(|image| (image.width(), image.height()))
        })
        .or_else(|| {
            breakup_image
                .as_ref()
                .map(|image| (image.width(), image.height()))
        })
        .unwrap_or((64, 64));

    let mut output =
        base_image.unwrap_or_else(|| make_solid_image(width, height, [0.0, 0.0, 0.0], 0));
    let stencil_color = material
        .public_param_rgb(&[
            "StencilDiffuseColor1",
            "StencilDiffuse1",
            "StencilTintColor",
            "TintColor",
        ])
        .or_else(|| material.resolved_palette_color(palette))
        .unwrap_or(material.diffuse);
    let opacity = material
        .public_param_f32(&["StencilOpacity", "DecalAlphaMult"])
        .unwrap_or(if material.is_decal() { 0.85 } else { 0.5 })
        .clamp(0.0, 1.0);
    let color = [
        (stencil_color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (stencil_color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (stencil_color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];

    for y in 0..height {
        for x in 0..width {
            let mask = stencil_image
                .as_ref()
                .map(|image| sample_luma(image, x, y, width, height))
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            let breakup = breakup_image
                .as_ref()
                .map(|image| sample_luma(image, x, y, width, height))
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            let blend = (opacity * mask * (0.35 + 0.65 * breakup)).clamp(0.0, 1.0);
            let mut base_pixel = *output.get_pixel(x, y);

            if material.is_decal() && base_color_png.is_none() {
                base_pixel =
                    image::Rgba([color[0], color[1], color[2], (blend * 255.0).round() as u8]);
            } else {
                let inv = 1.0 - blend;
                base_pixel = image::Rgba([
                    (f32::from(base_pixel[0]) * inv + f32::from(color[0]) * blend).round() as u8,
                    (f32::from(base_pixel[1]) * inv + f32::from(color[1]) * blend).round() as u8,
                    (f32::from(base_pixel[2]) * inv + f32::from(color[2]) * blend).round() as u8,
                    if material.is_decal() {
                        (blend * 255.0).round() as u8
                    } else {
                        255
                    },
                ]);
            }

            output.put_pixel(x, y, base_pixel);
        }
    }

    encode_png(&output)
}

/// A made-up picture and glow for a screen, whose image the game draws at run
/// time. A decal with such an image gets none: with nothing drawn into the
/// image, the decal is empty.
pub(super) fn build_screen_placeholder_textures(
    material: &mtl::SubMaterial,
    support_mask_png: Option<Vec<u8>>,
    pixel_layout_png: Option<Vec<u8>>,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let family = material.shader_family();
    if !matches!(
        family,
        mtl::ShaderFamily::DisplayScreen | mtl::ShaderFamily::UiPlane
    ) && (material.is_decal() || !material.has_virtual_input("$RenderToTexture"))
    {
        return None;
    }

    let support_mask = support_mask_png.as_deref().and_then(decode_png);
    let pixel_layout = pixel_layout_png.as_deref().and_then(decode_png);
    let (width, height) = support_mask
        .as_ref()
        .map(|image| (image.width(), image.height()))
        .or_else(|| {
            pixel_layout
                .as_ref()
                .map(|image| (image.width(), image.height()))
        })
        .unwrap_or((96, 64));

    let back_color = material
        .public_param_rgb(&["BackColour"])
        .or_else(|| {
            let emissive = material.emissive_factor();
            if emissive == [0.0, 0.0, 0.0] {
                None
            } else {
                Some(emissive)
            }
        })
        .unwrap_or([0.08, 0.22, 0.35]);
    let accent_color = [
        (back_color[0] * 1.6 + 0.15).clamp(0.0, 1.0),
        (back_color[1] * 1.5 + 0.15).clamp(0.0, 1.0),
        (back_color[2] * 1.8 + 0.20).clamp(0.0, 1.0),
    ];
    let grid_x = material
        .public_param_f32(&["PixelGridTilingX"])
        .unwrap_or(8.0)
        .abs()
        .max(1.0);
    let grid_y = material
        .public_param_f32(&["PixelGridTilingY"])
        .unwrap_or(6.0)
        .abs()
        .max(1.0);

    let mut diffuse = image::RgbaImage::new(width, height);
    let mut emissive = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let u = if width <= 1 {
                0.0
            } else {
                x as f32 / (width - 1) as f32
            };
            let v = if height <= 1 {
                0.0
            } else {
                y as f32 / (height - 1) as f32
            };

            let stripe = if (u * grid_x * 4.0).fract() < 0.08 || (v * grid_y * 4.0).fract() < 0.08 {
                1.0
            } else {
                0.0
            };
            let scanline = if ((v * height.max(2) as f32 / 2.0).fract()) < 0.5 {
                0.92
            } else {
                0.74
            };
            let support = support_mask
                .as_ref()
                .map(|image| sample_luma(image, x, y, width, height))
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            let pixel_grid = pixel_layout
                .as_ref()
                .map(|image| sample_luma(image, x, y, width, height))
                .unwrap_or(stripe)
                .clamp(0.0, 1.0);

            let base_mix = (0.12 + 0.24 * support + 0.10 * pixel_grid).clamp(0.0, 1.0);
            let emissive_mix = (0.35 + 0.65 * pixel_grid.max(stripe)) * support * scanline;
            diffuse.put_pixel(
                x,
                y,
                image::Rgba([
                    (back_color[0] * base_mix * 255.0 + accent_color[0] * stripe * 28.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    (back_color[1] * base_mix * 255.0 + accent_color[1] * stripe * 28.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    (back_color[2] * base_mix * 255.0 + accent_color[2] * stripe * 28.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    255,
                ]),
            );
            emissive.put_pixel(
                x,
                y,
                image::Rgba([
                    (accent_color[0] * emissive_mix * 255.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    (accent_color[1] * emissive_mix * 255.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    (accent_color[2] * emissive_mix * 255.0)
                        .clamp(0.0, 255.0)
                        .round() as u8,
                    255,
                ]),
            );
        }
    }

    Some((encode_png(&diffuse)?, encode_png(&emissive)?))
}

pub(super) fn build_emissive_texture(
    material: &mtl::SubMaterial,
    base_color_png: Option<&Vec<u8>>,
    screen_emissive_png: Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    if let Some(emissive_png) = screen_emissive_png {
        return Some(emissive_png);
    }

    let emissive = material.emissive_factor();
    if emissive == [0.0, 0.0, 0.0] {
        return None;
    }

    let mut image = base_color_png
        .and_then(|png| decode_png(png))
        .unwrap_or_else(|| make_solid_image(64, 64, material.diffuse, 255));
    let scale = [
        emissive[0].clamp(0.0, 1.0),
        emissive[1].clamp(0.0, 1.0),
        emissive[2].clamp(0.0, 1.0),
    ];
    for pixel in image.pixels_mut() {
        pixel[0] = (f32::from(pixel[0]) * scale[0]).round() as u8;
        pixel[1] = (f32::from(pixel[1]) * scale[1]).round() as u8;
        pixel[2] = (f32::from(pixel[2]) * scale[2]).round() as u8;
    }
    encode_png(&image)
}

pub(super) fn convert_png_to_occlusion(png_bytes: &[u8], invert: bool) -> Option<Vec<u8>> {
    let source = decode_png(png_bytes)?;
    let mut image = image::RgbaImage::new(source.width(), source.height());
    for (x, y, pixel) in source.enumerate_pixels() {
        let luminance =
            ((u16::from(pixel[0]) + u16::from(pixel[1]) + u16::from(pixel[2])) / 3) as u8;
        let occlusion = if invert {
            255u8.saturating_sub(luminance)
        } else {
            luminance
        };
        image.put_pixel(x, y, image::Rgba([occlusion, occlusion, occlusion, 255]));
    }
    encode_png(&image)
}

pub(super) fn build_occlusion_texture(
    p4k: &MappedP4k,
    material: &mtl::SubMaterial,
    mip: u32,
    png_cache: &mut PngCache,
) -> Option<(Vec<u8>, &'static str)> {
    let height_path = first_role_path(material, &[mtl::TextureSemanticRole::Height]);
    if let Some(path) = height_path {
        let png = load_texture_png(p4k, &path, mip, png_cache)?;
        return convert_png_to_occlusion(&png, true).map(|bytes| (bytes, "height"));
    }

    let mask_path = first_role_path(
        material,
        &[
            mtl::TextureSemanticRole::Dirt,
            mtl::TextureSemanticRole::WearMask,
            mtl::TextureSemanticRole::BlendMask,
            mtl::TextureSemanticRole::Breakup,
            mtl::TextureSemanticRole::PatternMask,
            mtl::TextureSemanticRole::ScreenMask,
            mtl::TextureSemanticRole::WearGloss,
        ],
    );
    let path = mask_path?;
    let png = load_texture_png(p4k, &path, mip, png_cache)?;
    convert_png_to_occlusion(&png, false).map(|bytes| (bytes, "mask"))
}

pub(crate) fn load_material_textures(
    p4k: &MappedP4k,
    mtl: &mtl::MtlFile,
    palette: Option<&mtl::TintPalette>,
    mip: u32,
    png_cache: &mut PngCache,
    include_normals: bool,
    experimental_textures: bool,
) -> MaterialTextures {
    #[cfg(test)]
    super::BUNDLED_TEXTURE_LOADS.with(|count| count.set(count.get() + 1));
    let mut textures = empty_material_textures(mtl.materials.len());

    for material in &mtl.materials {
        let mut fallback_tags = Vec::new();

        let screen_mask = load_semantic_texture_png(
            p4k,
            material,
            &[
                mtl::TextureSemanticRole::ScreenMask,
                mtl::TextureSemanticRole::PatternMask,
            ],
            mip,
            png_cache,
        );
        let pixel_layout = load_semantic_texture_png(
            p4k,
            material,
            &[mtl::TextureSemanticRole::ScreenPixelLayout],
            mip,
            png_cache,
        );
        let screen_placeholder =
            build_screen_placeholder_textures(material, screen_mask, pixel_layout);

        let direct_diffuse = material
            .diffuse_tex
            .as_ref()
            .and_then(|path| load_texture_png(p4k, path, mip, png_cache));
        let prefer_layered_base = !material.layers.is_empty()
            && matches!(
                material.shader_family(),
                mtl::ShaderFamily::HardSurface
                    | mtl::ShaderFamily::LayerBlendV2
                    | mtl::ShaderFamily::Layer
                    | mtl::ShaderFamily::Illum
            );
        let layered_base = if prefer_layered_base {
            build_layered_base_color_texture(p4k, material, mip, png_cache)
        } else {
            None
        };
        let used_layered_base = layered_base.is_some();
        // Nothing with a repeat of its own is mixed into the picture of the layer.
        let mut only_layers = used_layered_base;
        let mut diffuse = if used_layered_base {
            layered_base.clone().or(direct_diffuse.clone())
        } else {
            direct_diffuse.clone().or(layered_base.clone())
        };
        if used_layered_base {
            push_fallback_tag(&mut fallback_tags, "layered_base_color");
        }

        if matches!(material.shader_family(), mtl::ShaderFamily::Illum) {
            if let Some(blended) =
                build_illum_blend_texture(p4k, material, diffuse.as_ref(), mip, png_cache)
            {
                diffuse = Some(blended);
                only_layers = false;
                push_fallback_tag(&mut fallback_tags, "illum_blend_fallback");
            }
        }

        let stencil = if stencil_decal::is_stencil_only(material) {
            // With no picture the decal draws nothing, whatever its other slots hold.
            diffuse = None;
            stencil_decal::base_color_png(p4k, material, palette, mip, png_cache)
        } else {
            build_stencil_fallback_texture(p4k, material, palette, diffuse.as_ref(), mip, png_cache)
        };
        if let Some(stencil) = stencil {
            diffuse = Some(stencil);
            only_layers = false;
            push_fallback_tag(&mut fallback_tags, "stencil_fallback");
        }

        // A relief decal only darkens the surface below: no colour, light or
        // occlusion of its own.
        let relief = is_relief_multiply(material);
        if relief {
            diffuse = direct_diffuse.as_deref().and_then(relief_shade::base_color_png);
            push_fallback_tag(&mut fallback_tags, "relief_shade");
        }

        if diffuse.is_none() {
            if let Some((placeholder_diffuse, _)) = screen_placeholder.as_ref() {
                diffuse = Some(placeholder_diffuse.clone());
                push_fallback_tag(&mut fallback_tags, "rtt_placeholder");
            }
        }

        let surface_layer = material.layers.first().filter(|_| used_layered_base);
        let (normal_path, normal_transform) = match surface_layer {
            Some(layer) => layered_normal_map(p4k, material, layer).unzip(),
            None => {
                let path = material_normal_gloss_path(material)
                    .or_else(|| layer_normal_gloss_path(p4k, material.layers.first()?));
                (path, Some(simple_texture_transform(material, Some(mtl::TextureSemanticRole::NormalGloss))))
            }
        };
        let normal_transform = normal_transform.flatten();
        // A layered paint does not show the diffuse map of the material.
        let normal_path = normal_path.filter(|path| {
            let shares_uv_space = experimental_textures
                || used_layered_base
                || material.diffuse_tex.as_ref().is_none_or(|diffuse| textures_share_uv_space(diffuse, path));
            if !shares_uv_space {
                log::debug!("  skipping mismatched normal: diffuse={:?}, normal={path}", material.diffuse_tex);
            }
            include_normals && shares_uv_space
        });
        let normal = normal_path
            .as_ref()
            .and_then(|path| cached_load_keyed(p4k, path, mip, "@ng", png_cache, load_gltf_normal_texture));
        let roughness = normal_path
            .as_ref()
            .filter(|path| surface_layer.is_none() && texture_path_is_ddna_normal_gloss(path))
            .and_then(|path| cached_load_keyed(p4k, path, mip, "@r", png_cache, load_roughness_texture));

        let emissive = if relief {
            None
        } else {
            build_emissive_texture(
                material,
                diffuse.as_ref(),
                screen_placeholder
                    .as_ref()
                    .map(|(_, emissive)| emissive.clone()),
            )
        };
        if emissive.is_some() {
            push_fallback_tag(
                &mut fallback_tags,
                if material.has_virtual_input("$RenderToTexture") {
                    "screen_emissive_placeholder"
                } else {
                    "emissive_texture"
                },
            );
        }

        let occlusion = (!relief)
            .then(|| build_occlusion_texture(p4k, material, mip, png_cache))
            .flatten()
            .map(|(bytes, source)| {
                push_fallback_tag(
                    &mut fallback_tags,
                    if source == "height" {
                        "occlusion_from_height"
                    } else {
                        "occlusion_from_mask"
                    },
                );
                bytes
            });

        textures.diffuse.push(diffuse.clone());
        textures.normal.push(normal.clone());
        textures.roughness.push(roughness.clone());
        textures.emissive.push(emissive.clone());
        textures.occlusion.push(occlusion.clone());
        textures
            .diffuse_transform
            .push(diffuse.as_ref().and_then(|_| match surface_layer {
                Some(layer) if only_layers => layer_repeat(layer),
                _ => simple_texture_transform(material, Some(mtl::TextureSemanticRole::BaseColor)),
            }));
        textures.normal_transform.push(normal_transform.filter(|_| normal.is_some()));
        textures.roughness_transform.push(match surface_layer {
            Some(layer) => layer_repeat(layer),
            None => normal_transform.filter(|_| roughness.is_some()),
        });
        textures
            .emissive_transform
            .push(emissive.as_ref().and_then(|_| {
                if matches!(
                    material.shader_family(),
                    mtl::ShaderFamily::DisplayScreen | mtl::ShaderFamily::UiPlane
                ) || material.has_virtual_input("$RenderToTexture")
                {
                    simple_texture_transform(
                        material,
                        Some(mtl::TextureSemanticRole::ScreenPixelLayout),
                    )
                    .or_else(|| {
                        simple_texture_transform(
                            material,
                            Some(mtl::TextureSemanticRole::ScreenMask),
                        )
                    })
                } else {
                    simple_texture_transform(material, Some(mtl::TextureSemanticRole::BaseColor))
                }
            }));
        textures
            .occlusion_transform
            .push(occlusion.as_ref().and_then(|_| {
                if material
                    .decoded_string_gen_mask()
                    .has_parallax_occlusion_mapping
                {
                    simple_texture_transform(material, Some(mtl::TextureSemanticRole::Height))
                } else {
                    simple_texture_transform(material, Some(mtl::TextureSemanticRole::BlendMask))
                        .or_else(|| {
                            simple_texture_transform(material, Some(mtl::TextureSemanticRole::Dirt))
                        })
                }
            }));
        textures.layered_base.push(used_layered_base);
        textures
            .layer_gloss
            .push(surface_layer.and_then(|layer| load_layer_gloss(p4k, material, layer, mip, png_cache, include_normals)));
        textures.glass_maps.push(material.is_glass().then(|| load_glass_maps(p4k, material, mip, png_cache)));
        textures.bundled_fallbacks.push(fallback_tags);
    }

    textures
}

fn material_normal_gloss_path(material: &mtl::SubMaterial) -> Option<String> {
    if let Some(path) = material
        .normal_tex
        .as_deref()
        .filter(|path| texture_path_looks_normal_gloss(path))
    {
        return Some(path.to_string());
    }

    material
        .semantic_texture_slots()
        .into_iter()
        .find(|binding| {
            matches!(binding.role, mtl::TextureSemanticRole::NormalGloss)
                && texture_path_looks_normal_gloss(&binding.path)
        })
        .map(|binding| binding.path)
}

fn texture_path_is_ddna_normal_gloss(path: &str) -> bool {
    mtl::texture_path_has_file_stem_token(path, &["ddna"])
}

/// Check if a diffuse and normal texture are from the same texture set (same UV space).
///
/// CryEngine materials can pair atlas diffuse textures (unique UV layout per mesh) with
/// tileable normal maps (designed to repeat). These use different UV mappings but we only
/// support one texCoord in glTF. When they don't match, the normal/roughness creates noise.
///
/// Heuristic: extract the filename stem (strip path + suffixes like `_diff`, `_ddna`) and
/// check if they share a common base. E.g., `cockpit_diff.tif` + `cockpit_ddna.tif` → match.
/// `leather_atlas_a_diff.tif` + `leather_base_tilable_ddna.dds` → no match.
pub(super) fn textures_share_uv_space(diffuse_path: &str, normal_path: &str) -> bool {
    fn stem(p: &str) -> &str {
        let filename = p.rsplit(&['/', '\\']).next().unwrap_or(p);
        let base = filename.split('.').next().unwrap_or(filename);
        let base = base.strip_suffix("_diff").unwrap_or(base);
        let base = base.strip_suffix("_ddna").unwrap_or(base);
        let base = base.strip_suffix("_ddn").unwrap_or(base);
        let base = base.strip_suffix("_spec").unwrap_or(base);
        base
    }
    let d = stem(diffuse_path);
    let n = stem(normal_path);
    d == n || d.starts_with(n) || n.starts_with(d)
}

/// Load a texture with caching by path — prevents redundant DDS decode + PNG encode.
pub(crate) fn cached_load(
    p4k: &MappedP4k,
    path: &str,
    mip: u32,
    cache: &mut PngCache,
    loader: fn(&MappedP4k, &str, u32) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    cached_load_keyed(p4k, path, mip, "", cache, loader)
}

/// Like [`cached_load`] but appends `key_discriminator` to the cache key so the
/// same texture path decoded with different loaders (e.g. a Generic albedo vs a
/// Normal-gloss map vs a derived DDNA roughness map) occupies distinct cache
/// slots instead of aliasing to one "first decode wins" entry. The discriminator
/// is `""` for the legacy/Generic key and a short tag (e.g. `"@n"` for Normal,
/// `"@r"` for derived Roughness) for other flavors.
/// Build the canonical `PngCache` key for a texture decode. The SAME format
/// must be used by every writer (the prewarm pass) and reader
/// (`cached_load_keyed`) — a hand-formatted duplicate drifting from this is
/// exactly the silent cache-miss class behind the `@n` flavor-aliasing hunt
/// (review F6).
pub(crate) fn png_cache_key(path: &str, mip: u32, key_discriminator: &str) -> String {
    format!("{path}@mip{mip}{key_discriminator}")
}

pub(crate) fn cached_load_keyed(
    p4k: &MappedP4k,
    path: &str,
    mip: u32,
    key_discriminator: &str,
    cache: &mut PngCache,
    loader: fn(&MappedP4k, &str, u32) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let key = png_cache_key(path, mip, key_discriminator);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let result = loader(p4k, path, mip);
    cache.insert(key, result.clone());
    result
}

/// Consume-once variant of [`cached_load_keyed`] for callers whose repeat
/// touches are short-circuited one layer up (the decomposed writer's
/// `texture_cache` guard): a successful entry is REMOVED on consumption so the
/// prewarmed cache does not keep a second copy of every PNG resident for the
/// whole write (≈2–2.5 GB on a capital ship). Failure entries are kept as a
/// negative cache, and a miss falls back to the identical serial decode —
/// worst case a redundant re-decode of the same bytes, never different output.
pub(crate) fn take_cached_load_keyed(
    p4k: &MappedP4k,
    path: &str,
    mip: u32,
    key_discriminator: &str,
    cache: &mut PngCache,
    loader: fn(&MappedP4k, &str, u32) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let key = png_cache_key(path, mip, key_discriminator);
    match cache.remove(&key) {
        Some(Some(bytes)) => Some(bytes),
        Some(None) => {
            cache.insert(key, None);
            None
        }
        None => {
            let result = loader(p4k, path, mip);
            if result.is_none() {
                cache.insert(key, None);
            }
            result
        }
    }
}

/// [`encode_png`] of the pixels `rgba`. `None` also when their count is not that of the size.
pub(crate) fn encode_png_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    encode_png(&image::RgbaImage::from_raw(width, height, rgba)?)
}

/// PNG signature + IHDR chunk (length, type, 13 data bytes, CRC).
const PNG_IHDR_END: usize = 8 + 4 + 4 + 13 + 4;

/// Record a texture's color encoding in its PNG: an `sRGB` chunk when the
/// source DDS is read through an sRGB format, `gAMA` 1.0 when its values are
/// linear. The pixel values are the stored ones either way; the chunk tells a
/// consumer how the engine samples them (see [`DdsFile::is_srgb`]).
pub(crate) fn tag_png_color_encoding(mut png: Vec<u8>, srgb: bool) -> Vec<u8> {
    let (kind, data): (&[u8; 4], Vec<u8>) = if srgb {
        (b"sRGB", vec![0])
    } else {
        (b"gAMA", 100_000u32.to_be_bytes().to_vec())
    };
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(&data);
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(&data);
    chunk.extend_from_slice(&crc.finalize().to_be_bytes());
    png.splice(PNG_IHDR_END..PNG_IHDR_END, chunk);
    png
}

/// Whether `png` has the chunk of [`tag_png_color_encoding`]. A plain image has
/// it; the image of a normal map does not ([`load_normal_texture`]).
pub(crate) fn has_png_color_encoding(png: &[u8]) -> bool {
    matches!(png.get(PNG_IHDR_END + 4..PNG_IHDR_END + 8), Some(b"sRGB" | b"gAMA"))
}

/// Whether [`tag_png_color_encoding`] marked `png` as sRGB.
pub(crate) fn is_srgb_png(png: &[u8]) -> bool {
    png.get(PNG_IHDR_END + 4..PNG_IHDR_END + 8) == Some(b"sRGB")
}

pub(crate) fn load_diffuse_texture(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
) -> Option<Vec<u8>> {
    let (dds, mip, rgba) = decode_texture(p4k, tif_path, mip_level)?;
    let (w, h) = dds.dimensions(mip);
    encode_png_rgba(w, h, rgba).map(|png| tag_png_color_encoding(png, dds.is_srgb()))
}

/// [`load_diffuse_texture`] with 0 in green and blue, which is what a sampler
/// gives for a file that [`is_one_channel`].
pub(crate) fn load_red_texture(p4k: &MappedP4k, tif_path: &str, mip_level: u32) -> Option<Vec<u8>> {
    let (dds, mip, mut rgba) = decode_texture(p4k, tif_path, mip_level)?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[1..3].fill(0);
    }
    let (w, h) = dds.dimensions(mip);
    encode_png_rgba(w, h, rgba).map(|png| tag_png_color_encoding(png, dds.is_srgb()))
}

/// Whether the file of a texture stores red only ([`DdsFile::is_one_channel`]).
pub(crate) fn is_one_channel(p4k: &MappedP4k, tif_path: &str) -> bool {
    dds_base(p4k, tif_path)
        .and_then(|(_, bytes)| DdsFile::headers_only(&bytes).ok())
        .is_some_and(|dds| dds.is_one_channel())
}

/// The archive path and bytes of the DDS file that a texture path names.
fn dds_base(p4k: &MappedP4k, tif_path: &str) -> Option<(String, Vec<u8>)> {
    if tif_path.starts_with('$') {
        return None;
    }
    let dds_path = tif_path
        .strip_suffix(".tif")
        .map(|base| format!("{base}.dds"))
        .unwrap_or_else(|| tif_path.to_string());
    let p4k_dds_path = datacore_path_to_p4k(&dds_path);
    let base_bytes = p4k.read(p4k.entry_case_insensitive(&p4k_dds_path)?).ok()?;
    Some((p4k_dds_path, base_bytes))
}

/// The file of a texture with its mip nearest to `mip_level`, the index of
/// that mip and its RGBA pixels.
fn decode_texture(p4k: &MappedP4k, tif_path: &str, mip_level: u32) -> Option<(SelectedDds, usize, Vec<u8>)> {
    let (base_path, base_bytes) = dds_base(p4k, tif_path)?;
    let sibling_reader = P4kSiblingReader { p4k, base_path };
    let dds = DdsFile::from_split_selected(&base_bytes, &sibling_reader, |colour, _| {
        let mip = select_available_mip(mip_level as usize, colour);
        (mip..mip + 1, 0..0)
    })
    .ok()?;

    // Use requested mip level, clamped to available levels
    let mip = select_available_mip(mip_level as usize, dds.mip_count());
    let rgba = dds.decode_rgba(mip).ok()?;
    Some((dds, mip, rgba))
}

/// The RGBA pixels (width, height, bytes) of the largest mip of a texture with
/// no side over `max_side`; the smallest mip when all are larger.
pub(crate) fn load_rgba_up_to(p4k: &MappedP4k, path: &str, max_side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let dds_path = path.strip_suffix(".tif").map_or_else(|| path.to_string(), |base| format!("{base}.dds"));
    let base_path = datacore_path_to_p4k(&dds_path);
    let base_bytes = p4k.read(p4k.entry_case_insensitive(&base_path)?).ok()?;
    let dds = DdsFile::from_split(&base_bytes, &P4kSiblingReader { p4k, base_path }).ok()?;
    let fits = |&mip: &usize| {
        let (width, height) = dds.dimensions(mip);
        width.max(height) <= max_side
    };
    let mip = (0..dds.mip_count()).find(fits).or(dds.mip_count().checked_sub(1))?;
    let (width, height) = dds.dimensions(mip);
    Some((width, height, dds.decode_rgba(mip).ok()?))
}

/// Load a normal-gloss texture as a PNG while preserving DDNA smoothness in alpha.
///
/// The RGB channels come from the decoded normal texture. When sibling alpha mips
/// are present, their smoothness values are copied into the PNG alpha channel so
/// downstream consumers can derive roughness without Rust-side reinterpretation.
///
/// The channels stay in the game's order (the decomposed export and the add-on
/// read that order). The GLB path uses [`load_gltf_normal_texture`] instead.
///
/// The game binds the file that the slot names, whatever its format. A file
/// that is not a normal map (a specular image) is the image that any other slot
/// gets, with its encoding tag: both slots write the same package file.
pub(crate) fn load_normal_texture(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
) -> Option<Vec<u8>> {
    match decode_normal_rgba(p4k, tif_path, mip_level) {
        Some((w, h, rgba)) => encode_png_rgba(w, h, rgba),
        None => load_diffuse_texture(p4k, tif_path, mip_level),
    }
}

/// [`load_normal_texture`] with the channels in glTF order, for the GLB export.
///
/// glTF wants red = slope along +U and green = slope along +V (V up). The game
/// stores them the other way: its shader unpacks with
/// `ReconstructNormalZ(c.yx)` and a bitangent that points down V. So
/// red = old green, green = 255 - old red. The game reads every normal map
/// this way, whatever the DDS format, so the swap applies to all of them.
/// Blue and alpha (smoothness) are unchanged.
pub(crate) fn load_gltf_normal_texture(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
) -> Option<Vec<u8>> {
    let (w, h, mut rgba) = decode_normal_rgba(p4k, tif_path, mip_level)?;
    game_normal_to_gltf_order(&mut rgba);
    encode_png_rgba(w, h, rgba)
}

/// Swap RGBA8 normal pixels from the game's channel order to glTF order:
/// red = old green, green = 255 - old red.
fn game_normal_to_gltf_order(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let (r, g) = (px[0], px[1]);
        px[0] = g;
        px[1] = 255 - r;
    }
}

fn accepts_normal_texture(path: &str, format: &Result<DxgiFormat, DdsError>) -> bool {
    // An authored normal slot can reference a BC5 normal without a _ddn or
    // _ddna filename token. Keep accepting existing named formats as well.
    matches!(format, Ok(DxgiFormat::BC5Unorm | DxgiFormat::BC5Snorm))
        || texture_path_looks_normal_gloss(path)
}

/// Whether the file at `tif_path` is a normal map: by its name, or by the
/// format in its header.
pub(crate) fn is_normal_map(p4k: &MappedP4k, tif_path: &str) -> bool {
    texture_path_looks_normal_gloss(tif_path)
        || normal_dds_base(p4k, tif_path)
            .is_some_and(|(_, _, format)| accepts_normal_texture(tif_path, &format))
}

/// The archive path, bytes and format of the DDS file that a normal slot names.
fn normal_dds_base(
    p4k: &MappedP4k,
    tif_path: &str,
) -> Option<(String, Vec<u8>, Result<DxgiFormat, DdsError>)> {
    let (p4k_dds_path, base_bytes) = dds_base(p4k, tif_path)?;
    let header = DdsFile::headers_only(&base_bytes).ok()?;
    let format =
        starbreaker_dds::resolve_format(&header.header.pixel_format, header.dxt10_header.as_ref());
    Some((p4k_dds_path, base_bytes, format))
}

fn decode_normal_rgba(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let (p4k_dds_path, base_bytes, format) = normal_dds_base(p4k, tif_path)?;
    if !accepts_normal_texture(tif_path, &format) {
        log::debug!("  skipping non-normal in TexSlot2: {tif_path}");
        return None;
    }
    let sibling_reader = P4kSiblingReader {
        p4k,
        base_path: p4k_dds_path,
    };
    let dds = DdsFile::from_split_selected(&base_bytes, &sibling_reader, |colour, alpha| {
        let mip = select_normal_texture_mip(mip_level as usize, colour, alpha);
        (mip..mip + 1, mip..mip + 1)
    })
    .ok()?;
    let (dw, dh) = ({ dds.header().width }, { dds.header().height });
    log::debug!("  normal: {tif_path} → {format:?}, {dw}x{dh}");

    let mip = select_normal_texture_mip(
        mip_level as usize,
        dds.mip_count(),
        dds.alpha_mip_count(),
    );
    let (w, h) = dds.dimensions(mip);
    let mut rgba = dds.decode_rgba(mip).ok()?;

    if dds.alpha_mip_count() != 0
        && let Ok(smoothness) = dds.decode_alpha_mip(mip)
        && smoothness.len() * 4 == rgba.len()
    {
        for (index, value) in smoothness.iter().enumerate() {
            rgba[index * 4 + 3] = *value;
        }
    }

    Some((w, h, rgba))
}

/// Extract per-pixel roughness from the alpha mips of a _ddna normal map DDS.
///
/// CryEngine stores smoothness in separate sibling files (.7a, .6a, ...) as BC4 compressed.
/// We convert smoothness → perceptual roughness (`sqrt(1-smoothness)`) and pack into a glTF metallicRoughness
/// texture: R=0, G=roughness, B=metallic neutral(1), A=255.
pub(crate) fn load_roughness_texture(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
) -> Option<Vec<u8>> {
    load_roughness_texture_result(p4k, tif_path, mip_level, TextureContainer::Png)
        .ok()
        .map(|loaded| loaded.png)
}

pub(crate) fn load_roughness_texture_result(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
    container: TextureContainer,
) -> Result<RoughnessTextureLoad, RoughnessTextureLoadError> {
    load_roughness_texture_result_impl(p4k, tif_path, mip_level, container, true)
}

/// Status-path variant of [`load_roughness_texture_result`]: skips the RGBA
/// metallicRoughness PNG encode (`png` left empty). The decomposed sidecar path
/// (`export_ddna_roughness_asset_with_status` and its prewarm) consumes only
/// `grayscale_png` + the statistics fields — the RGBA variant is reachable only
/// from the GLB/bundled `load_material_textures` path, so encoding and holding
/// it per DDNA source there was pure waste (~1 s wall + up to ~1.5 G RSS on a
/// capital ship).
pub(crate) fn load_roughness_texture_status_result(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
    container: TextureContainer,
) -> Result<RoughnessTextureLoad, RoughnessTextureLoadError> {
    load_roughness_texture_result_impl(p4k, tif_path, mip_level, container, false)
}

fn load_roughness_texture_result_impl(
    p4k: &MappedP4k,
    tif_path: &str,
    mip_level: u32,
    container: TextureContainer,
    encode_metallic_png: bool,
) -> Result<RoughnessTextureLoad, RoughnessTextureLoadError> {
    let dds_path = tif_path
        .strip_suffix(".tif")
        .map(|base| format!("{base}.dds"))
        .unwrap_or_else(|| tif_path.to_string());

    let p4k_path = datacore_path_to_p4k(&dds_path);
    let entry = p4k
        .entry_case_insensitive(&p4k_path)
        .ok_or(RoughnessTextureLoadError::MissingSourceDds)?;
    let base_bytes = p4k
        .read(entry)
        .map_err(|_| RoughnessTextureLoadError::ReadSourceDds)?;
    let sibling_reader = P4kSiblingReader {
        p4k,
        base_path: p4k_path,
    };
    let dds = DdsFile::from_split_selected(&base_bytes, &sibling_reader, |_, alpha| {
        let first = select_available_mip(mip_level as usize, alpha);
        let end = if container == TextureContainer::Dds {
            alpha
        } else {
            first + 1
        };
        (0..0, first..end)
    })
    .map_err(|_| RoughnessTextureLoadError::InvalidDds)?;

    if dds.alpha_mip_count() == 0 {
        return Err(RoughnessTextureLoadError::MissingAlphaMips);
    }

    let requested_mip = mip_level as usize;
    let mip = select_available_mip(requested_mip, dds.alpha_mip_count());
    let mip_selection = if mip == requested_mip {
        "requested"
    } else {
        "clamped_to_available_alpha_mip"
    };
    let (w, h) = dds.dimensions(mip);
    let alpha_mip_format = match dds
        .alpha_mip_format_for_mip(mip)
        .unwrap_or(starbreaker_dds::dds_file::AlphaMipFormat::Bc4Unorm)
    {
        starbreaker_dds::dds_file::AlphaMipFormat::Bc4Unorm => "bc4_unorm",
        starbreaker_dds::dds_file::AlphaMipFormat::Bc4Snorm => "bc4_snorm",
        starbreaker_dds::dds_file::AlphaMipFormat::R8Unorm => "r8_unorm",
    };
    let alpha_mip_layout = match dds.alpha_mip_layout_for_mip(mip) {
        Some(starbreaker_dds::dds_file::AlphaMipLayout::NumberedSibling) => "numbered_sibling",
        Some(starbreaker_dds::dds_file::AlphaMipLayout::HeaderedTail) => "headered_tail",
        Some(starbreaker_dds::dds_file::AlphaMipLayout::RawTailSplit) => "raw_tail_split",
        Some(starbreaker_dds::dds_file::AlphaMipLayout::RawSinglePayload) => "raw_single_payload",
        None => "unknown",
    };

    // Pass-through performs no decode or PNG encode, including statistics. Keep
    // structural provenance and omit pixel statistics for compressed smoothness.
    let dds_bytes = (container == TextureContainer::Dds)
        .then(|| dds.write_package_dds(mip_level, true))
        .flatten();
    let (png, package_bytes, container, smoothness_stats, roughness_stats) = if let Some(bytes) =
        dds_bytes
    {
        (Vec::new(), bytes, TextureContainer::Dds, None, None)
    } else {
        let smoothness = dds
            .decode_alpha_mip(mip)
            .map_err(|_| RoughnessTextureLoadError::DecodeAlphaMip)?;
        let smoothness_stats =
            smoothness_statistics(&smoothness).ok_or(RoughnessTextureLoadError::DecodeAlphaMip)?;
        let roughness = smoothness_to_perceptual_roughness(&smoothness);
        let roughness_stats =
            byte_statistics(&roughness).ok_or(RoughnessTextureLoadError::EncodePng)?;
        let png = if encode_metallic_png {
            pack_perceptual_roughness_as_metallic_roughness_png(w, h, &roughness)
                .ok_or(RoughnessTextureLoadError::EncodePng)?
        } else {
            Vec::new()
        };
        let grayscale_png = pack_perceptual_roughness_as_grayscale_roughness_png(w, h, &roughness)
            .ok_or(RoughnessTextureLoadError::EncodePng)?;
        (
            png,
            grayscale_png,
            TextureContainer::Png,
            Some(smoothness_stats),
            Some(roughness_stats),
        )
    };
    Ok(RoughnessTextureLoad {
        png,
        package_bytes,
        container,
        requested_mip: mip_level,
        selected_mip: mip as u32,
        mip_selection,
        alpha_mip_format,
        alpha_mip_layout,
        width: w,
        height: h,
        alpha_mip_count: dds.alpha_mip_count() as u32,
        smoothness_min: smoothness_stats.map(|stats| stats.0),
        smoothness_max: smoothness_stats.map(|stats| stats.1),
        smoothness_mean: smoothness_stats.map(|stats| stats.2),
        roughness_min: roughness_stats.map(|stats| stats.0),
        roughness_max: roughness_stats.map(|stats| stats.1),
        roughness_mean: roughness_stats.map(|stats| stats.2),
    })
}

fn select_normal_texture_mip(
    requested_mip: usize,
    color_mip_count: usize,
    alpha_mip_count: usize,
) -> usize {
    let color_mip = select_available_mip(requested_mip, color_mip_count);
    if alpha_mip_count == 0 {
        color_mip
    } else {
        color_mip.min(alpha_mip_count.saturating_sub(1))
    }
}

fn select_available_mip(requested_mip: usize, mip_count: usize) -> usize {
    requested_mip.min(mip_count.saturating_sub(1))
}

fn smoothness_statistics(smoothness: &[u8]) -> Option<(u8, u8, u8)> {
    byte_statistics(smoothness)
}

fn byte_statistics(values: &[u8]) -> Option<(u8, u8, u8)> {
    let (&first, rest) = values.split_first()?;
    let mut min = first;
    let mut max = first;
    let mut sum = u64::from(first);
    for value in rest {
        min = min.min(*value);
        max = max.max(*value);
        sum += u64::from(*value);
    }
    let mean = ((sum as f64) / (values.len() as f64)).round() as u8;
    Some((min, max, mean))
}

#[cfg(test)]
fn pack_smoothness_as_metallic_roughness_png(
    width: u32,
    height: u32,
    smoothness: &[u8],
) -> Option<Vec<u8>> {
    let roughness = smoothness_to_perceptual_roughness(smoothness);
    pack_perceptual_roughness_as_metallic_roughness_png(width, height, &roughness)
}

#[cfg(test)]
fn pack_smoothness_as_grayscale_roughness_png(
    width: u32,
    height: u32,
    smoothness: &[u8],
) -> Option<Vec<u8>> {
    let roughness = smoothness_to_perceptual_roughness(smoothness);
    pack_perceptual_roughness_as_grayscale_roughness_png(width, height, &roughness)
}

fn smoothness_to_perceptual_roughness(smoothness: &[u8]) -> Vec<u8> {
    smoothness
        .iter()
        .map(|value| smoothness_to_perceptual_roughness_byte(*value))
        .collect()
}

pub(crate) fn pack_perceptual_roughness_as_metallic_roughness_png(
    width: u32,
    height: u32,
    roughness: &[u8],
) -> Option<Vec<u8>> {
    let pixel_count = width.checked_mul(height)? as usize;
    if roughness.len() != pixel_count {
        return None;
    }

    // Pack into glTF metallicRoughness format: R=unused, G=roughness, B=neutral metallic, A=unused.
    // Metallic is left at 1.0 so a metallicFactor authored from CryEngine specular
    // data is not multiplied down to zero by this roughness-only derived texture.
    let mut rgba = vec![0u8; pixel_count * 4];
    for (index, roughness_value) in roughness.iter().enumerate() {
        rgba[index * 4] = 0;
        rgba[index * 4 + 1] = *roughness_value;
        rgba[index * 4 + 2] = 255;
        rgba[index * 4 + 3] = 255;
    }

    encode_png_rgba(width, height, rgba)
}

fn pack_perceptual_roughness_as_grayscale_roughness_png(
    width: u32,
    height: u32,
    roughness: &[u8],
) -> Option<Vec<u8>> {
    let pixel_count = width.checked_mul(height)? as usize;
    if roughness.len() != pixel_count {
        return None;
    }

    let mut rgba = vec![0u8; pixel_count * 4];
    for (index, roughness_value) in roughness.iter().enumerate() {
        rgba[index * 4] = *roughness_value;
        rgba[index * 4 + 1] = *roughness_value;
        rgba[index * 4 + 2] = *roughness_value;
        rgba[index * 4 + 3] = 255;
    }

    encode_png_rgba(width, height, rgba)
}

fn smoothness_to_perceptual_roughness_byte(smoothness: u8) -> u8 {
    let smoothness = f32::from(smoothness) / 255.0;
    ((1.0 - smoothness).sqrt() * 255.0).round() as u8
}

fn texture_path_looks_normal_gloss(path: &str) -> bool {
    mtl::texture_path_looks_normal_gloss(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_normal_to_gltf_order_swaps_red_and_inverted_green() {
        // Two pixels: a flat normal and a tilted one with smoothness in alpha.
        let mut rgba = vec![128, 128, 255, 255, 10, 200, 90, 77];
        game_normal_to_gltf_order(&mut rgba);
        assert_eq!(rgba, vec![128, 127, 255, 255, 200, 245, 90, 77]);
    }

    /// Chunk types of a PNG in file order.
    fn png_chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut chunks = Vec::new();
        let mut at = 8;
        while at + 12 <= png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let kind = String::from_utf8_lossy(&png[at + 4..at + 8]).into_owned();
            chunks.push((kind, png[at + 8..at + 8 + len].to_vec()));
            at += 12 + len;
        }
        chunks
    }

    #[test]
    fn generic_texture_png_records_its_color_encoding() {
        let pixels = vec![10, 20, 30, 255, 200, 100, 50, 128];
        let plain = encode_png_rgba(2, 1, pixels.clone()).unwrap();
        assert!(
            png_chunks(&plain)
                .iter()
                .all(|(kind, _)| kind != "sRGB" && kind != "gAMA"),
            "the encoder writes no color chunk of its own"
        );
        for (srgb, kind, data) in [
            (true, "sRGB", vec![0u8]),
            (false, "gAMA", 100_000u32.to_be_bytes().to_vec()),
        ] {
            let tagged = tag_png_color_encoding(plain.clone(), srgb);
            let chunks = png_chunks(&tagged);
            assert_eq!(chunks[0].0, "IHDR");
            assert_eq!(chunks[1], (kind.to_string(), data));
            assert_eq!(chunks.len(), png_chunks(&plain).len() + 1);
            // A valid PNG (chunk CRC included) whose pixels are the stored values.
            let decoded = decode_png(&tagged).expect("tagged PNG decodes");
            assert_eq!(decoded.into_raw(), pixels);
        }
    }

    #[test]
    fn only_a_grey_and_opaque_picture_is_a_grey_png() {
        // The colour type is the tenth byte of the IHDR data: 0 is grey, 6 is RGBA.
        let color_type = |png: &[u8]| png_chunks(png)[0].1[9];
        let grey = vec![0, 0, 0, 255, 77, 77, 77, 255, 255, 255, 255, 255];
        let png = encode_png_rgba(3, 1, grey.clone()).unwrap();
        assert_eq!(color_type(&png), 0);
        assert_eq!(decode_png(&png).unwrap().into_raw(), grey);
        for srgb in [true, false] {
            let tagged = tag_png_color_encoding(png.clone(), srgb);
            assert!(has_png_color_encoding(&tagged));
            assert_eq!(color_type(&tagged), 0);
            assert_eq!(decode_png(&tagged).unwrap().into_raw(), grey);
        }
        // One channel of the last pixel is not as in a grey and opaque one.
        for channel in 8..12 {
            let mut pixels = grey.clone();
            pixels[channel] = 254;
            let png = encode_png_rgba(3, 1, pixels.clone()).unwrap();
            assert_eq!(color_type(&png), 6, "channel {channel}");
            assert_eq!(decode_png(&png).unwrap().into_raw(), pixels);
        }
    }

    fn test_material() -> mtl::SubMaterial {
        mtl::SubMaterial {
            editable: Default::default(),
            cover: None,
            layers_without_file: Vec::new(),
            decal_alpha: None,
            name: String::new(),
            shader: "HardSurface".to_string(),
            diffuse: [1.0, 1.0, 1.0],
            opacity: 1.0,
            alpha_test: 0.0,
            string_gen_mask: String::new(),
            is_nodraw: false,
            specular: [0.04, 0.04, 0.04],
            shininess: 255.0,
            emissive: [0.0, 0.0, 0.0],
            glow: 0.0,
            surface_type: String::new(),
            diffuse_tex: None,
            normal_tex: None,
            layers: Vec::new(),
            palette_tint: 0,
            texture_slots: Vec::new(),
            public_params: Vec::new(),
            authored_attributes: Vec::new(),
            authored_textures: Vec::new(),
            authored_child_blocks: Vec::new(),
        }
    }

    /// The colour is linear, the bytes are sRGB: half of the light of white is byte 188.
    #[test]
    fn a_layer_tint_multiplies_the_light_of_the_texture() {
        let half = image::Rgba([188, 188, 188, 255]);
        let white = image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]));
        assert_eq!(*tint_image(&white, [0.5; 3]).get_pixel(0, 0), half);
        assert_eq!(*make_solid_image(1, 1, [0.5; 3], 255).get_pixel(0, 0), half);
    }

    #[test]
    fn material_normal_gloss_path_uses_semantic_ddna_slots_when_normal_tex_is_empty() {
        let mut material = test_material();
        material.texture_slots = vec![mtl::TextureSlotBinding {
            slot: "TexSlot1".to_string(),
            path: "objects/fps_weapons/weapons_v7/behr/p6lr/panel_ddna.tif".to_string(),
            is_virtual: false,
        }];

        assert_eq!(
            material_normal_gloss_path(&material),
            Some("objects/fps_weapons/weapons_v7/behr/p6lr/panel_ddna.tif".to_string())
        );
    }

    #[test]
    fn pack_smoothness_as_metallic_roughness_png_writes_perceptual_roughness_to_green() {
        let png = pack_smoothness_as_metallic_roughness_png(2, 2, &[0, 64, 128, 255])
            .expect("smoothness buffer should encode");
        let image = decode_png(&png).expect("encoded PNG should decode");

        assert_eq!(*image.get_pixel(0, 0), image::Rgba([0, 255, 255, 255]));
        assert_eq!(*image.get_pixel(1, 0), image::Rgba([0, 221, 255, 255]));
        assert_eq!(*image.get_pixel(0, 1), image::Rgba([0, 180, 255, 255]));
        assert_eq!(*image.get_pixel(1, 1), image::Rgba([0, 0, 255, 255]));
    }

    #[test]
    fn pack_smoothness_as_grayscale_roughness_png_writes_perceptual_roughness_to_rgb() {
        let png = pack_smoothness_as_grayscale_roughness_png(2, 2, &[0, 64, 128, 255])
            .expect("smoothness buffer should encode");
        let image = decode_png(&png).expect("encoded PNG should decode");

        assert_eq!(*image.get_pixel(0, 0), image::Rgba([255, 255, 255, 255]));
        assert_eq!(*image.get_pixel(1, 0), image::Rgba([221, 221, 221, 255]));
        assert_eq!(*image.get_pixel(0, 1), image::Rgba([180, 180, 180, 255]));
        assert_eq!(*image.get_pixel(1, 1), image::Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn pack_smoothness_as_metallic_roughness_png_rejects_wrong_pixel_count() {
        assert!(pack_smoothness_as_metallic_roughness_png(2, 2, &[0, 128, 255]).is_none());
    }

    #[test]
    fn smoothness_statistics_reports_min_max_and_rounded_mean() {
        assert_eq!(
            smoothness_statistics(&[0, 64, 128, 255]),
            Some((0, 255, 112))
        );
        assert_eq!(smoothness_statistics(&[10, 11]), Some((10, 11, 11)));
        assert_eq!(smoothness_statistics(&[]), None);
    }

    #[test]
    fn normal_texture_mip_clamps_to_alpha_mips_when_smoothness_is_present() {
        assert_eq!(select_normal_texture_mip(8, 10, 6), 5);
        assert_eq!(select_normal_texture_mip(3, 10, 6), 3);
    }

    #[test]
    fn normal_texture_mip_uses_color_mips_when_smoothness_is_missing() {
        assert_eq!(select_normal_texture_mip(8, 10, 0), 8);
        assert_eq!(select_normal_texture_mip(12, 10, 0), 9);
    }

    #[test]
    fn normal_slot_accepts_bc5_with_an_unmarked_filename() {
        let unmarked = "Data/Objects/Test/surface.tif";
        assert!(accepts_normal_texture(unmarked, &Ok(DxgiFormat::BC5Snorm)));
        assert!(accepts_normal_texture(unmarked, &Ok(DxgiFormat::BC5Unorm)));
        assert!(!accepts_normal_texture(unmarked, &Ok(DxgiFormat::BC1Unorm)));
        assert!(accepts_normal_texture("surface_ddn.tif", &Ok(DxgiFormat::BC1Unorm)));
    }

    #[test]
    fn package_normal_rejects_bc1_before_reading_split_mips() {
        struct Siblings {
            reads: std::cell::Cell<usize>,
            mip: Vec<u8>,
        }

        impl starbreaker_dds::ReadSibling for Siblings {
            fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
                self.reads.set(self.reads.get() + 1);
                (suffix == ".1").then(|| self.mip.clone())
            }
        }

        // A split 4×4 DDS with its only mip in the sibling file.
        let mut bytes = [0; 128];
        bytes[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 4),
            (76, 32),
            (80, 4),
            (108, 0x1000),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut siblings = Siblings {
            reads: std::cell::Cell::new(0),
            mip: vec![0; 8],
        };
        bytes[84..88].copy_from_slice(b"DXT1");
        assert!(encode_package_texture_dds(&bytes, &siblings, 0, true, false).is_none());
        assert_eq!(siblings.reads.get(), 0);

        // The same unmarked source can carry a signed BC5 normal.
        bytes[84..88].copy_from_slice(b"BC5S");
        siblings.mip.resize(16, 0);
        let packaged = encode_package_texture_dds(&bytes, &siblings, 0, true, false).unwrap();
        assert!(siblings.reads.get() > 0);
        let dds = DdsFile::headers_only(&packaged).unwrap();
        assert!(matches!(
            starbreaker_dds::resolve_format(&dds.header.pixel_format, dds.dxt10_header.as_ref()),
            Ok(DxgiFormat::BC5Snorm)
        ));
        assert_eq!(&packaged[148..], &[0; 16]);
    }

    #[test]
    fn normal_gloss_filename_detection_uses_file_tokens() {
        assert!(texture_path_looks_normal_gloss(
            "Data/Objects/Test/panel-ddna.tif"
        ));
        assert!(texture_path_looks_normal_gloss(
            "Data/Objects/Test/panel_ddn.tif"
        ));
        assert!(!texture_path_looks_normal_gloss(
            "Data/Objects/Test_ddna_cache/panel_diff.tif"
        ));
    }

    #[test]
    fn ddna_roughness_detection_uses_file_tokens() {
        assert!(texture_path_is_ddna_normal_gloss(
            "Data/Objects/Test/panel-ddna.tif"
        ));
        assert!(!texture_path_is_ddna_normal_gloss(
            "Data/Objects/Test/panel-ddn.tif"
        ));
        assert!(!texture_path_is_ddna_normal_gloss(
            "Data/Objects/Test_ddna_cache/panel_diff.tif"
        ));
    }
}

pub(crate) fn load_package_texture_dds(
    p4k: &MappedP4k,
    source: &str,
    mip: u32,
    normal: bool,
    alpha: bool,
) -> Option<Vec<u8>> {
    if source.starts_with('$') {
        return None;
    }
    let path = source
        .strip_suffix(".tif")
        .map(|s| format!("{s}.dds"))
        .unwrap_or_else(|| source.to_owned());
    let path = crate::pipeline::datacore_path_to_p4k(&path);
    let entry = p4k.entry_case_insensitive(&path)?;
    let bytes = p4k.read(entry).ok()?;
    let siblings = crate::pipeline::P4kSiblingReader {
        p4k,
        base_path: path,
    };
    encode_package_texture_dds(&bytes, &siblings, mip, normal, alpha)
}

fn encode_package_texture_dds(
    bytes: &[u8],
    siblings: &dyn starbreaker_dds::ReadSibling,
    mip: u32,
    normal: bool,
    alpha: bool,
) -> Option<Vec<u8>> {
    if normal {
        let header = DdsFile::headers_only(bytes).ok()?;
        let format = starbreaker_dds::resolve_format(
            &header.header.pixel_format,
            header.dxt10_header.as_ref(),
        );
        if !matches!(format, Ok(DxgiFormat::BC5Unorm | DxgiFormat::BC5Snorm)) {
            return None;
        }
    }
    let dds = DdsFile::from_split_selected(bytes, siblings, |colour, smoothness| {
        if alpha {
            (0..0, select_available_mip(mip as usize, smoothness)..smoothness)
        } else {
            (select_available_mip(mip as usize, colour)..colour, 0..0)
        }
    })
    .ok()?;
    dds.write_package_dds(mip, alpha)
}
