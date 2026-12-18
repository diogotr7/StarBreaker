//! Samples DistanceNebula's authored texture and material in scene radiance.
//! An 8-bit DDS declares the RGB transfer function; a half-float DDS is always
//! linear (its format has no sRGB view, whatever the CryEngine flags say).
//! Alpha stays linear.

use glam::{DVec2, Vec3, Vec4};
use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

use super::{read_archive_file, world_error};
use crate::Error;
use crate::mtl::SubMaterial;
use crate::pipeline::{P4kSiblingReader, texture_p4k_path};

/// DistanceNebula converts the authored squared glow to shader radiance.
const DISTANCE_NEBULA_GLOW_GAIN: f32 = 400.0;

pub(super) struct FaceTexture {
    width: u32,
    height: u32,
    texels: Texels,
    gain: Vec3,
    /// Material opacity, which scales the blended alpha (`IN.Color.w`).
    opacity: f32,
    tile_u: bool,
    tile_v: bool,
}

/// The decoded top mip, kept in its stored precision.
enum Texels {
    /// 8-bit RGBA with the table that linearizes RGB.
    Unorm8 { rgba: Vec<u8>, rgb_to_linear: [f32; 256] },
    /// Linear half-float RGBA, widened to `f32`.
    Float(Vec<f32>),
}

impl FaceTexture {
    pub(super) fn load(p4k: &MappedP4k, material: &SubMaterial) -> Result<Self, Error> {
        if !material.shader.eq_ignore_ascii_case("DistanceNebula") {
            return Err(world_error(format!("unsupported skybox shader {}", material.shader)));
        }
        let texture = material.authored_textures.iter()
            .find(|texture| texture.slot.eq_ignore_ascii_case("TexSlot1") && !texture.is_virtual)
            .ok_or_else(|| world_error(format!("missing TexSlot1 of {}", material.name)))?;
        let tiled = |axis| !texture.attributes.iter().any(|attribute| {
            attribute.name.eq_ignore_ascii_case(axis) && attribute.value == "0"
        });
        let path = texture_p4k_path(&texture.path);
        let bytes = read_archive_file(p4k, &path)?;
        let sibling_reader = P4kSiblingReader { p4k, base_path: path.clone() };
        let image = DdsFile::from_split(&bytes, &sibling_reader)
            .map_err(|error| world_error(format!("{path}: {error}")))?;
        let (width, height) = image.dimensions(0);
        let decode_error = |error| world_error(format!("{path}: {error}"));
        // `EIF_SRGBRead` picks the sRGB view of the format. A half-float format
        // has no sRGB view, so the GPU reads it linearly even when flagged.
        let texels = match image.decode_rgba_f32(0).map_err(decode_error)? {
            Some(rgba) => Texels::Float(rgba),
            None => Texels::Unorm8 {
                rgba: image.decode_rgba(0).map_err(decode_error)?,
                rgb_to_linear: transfer_table(image.is_srgb()),
            },
        };
        let channels = match &texels {
            Texels::Unorm8 { rgba, .. } => rgba.len(),
            Texels::Float(rgba) => rgba.len(),
        };
        if channels != width as usize * height as usize * 4 {
            return Err(world_error(format!("unexpected mip size in {path}")));
        }

        let gain = Vec3::from_array(material.diffuse)
            * (DISTANCE_NEBULA_GLOW_GAIN * material.glow.powi(2) * material.opacity);
        if !gain.is_finite() || gain.min_element() < 0.0 {
            return Err(world_error(format!("invalid DistanceNebula radiance gain in {}", material.name)));
        }
        Ok(Self {
            width,
            height,
            texels,
            gain,
            opacity: material.opacity,
            tile_u: tiled("IsTileU"),
            tile_v: tiled("IsTileV"),
        })
    }

    /// Premultiplied scene radiance and the SrcAlpha the engine blends with.
    pub(super) fn sample(&self, uv: DVec2) -> (Vec3, f32) {
        let (x0, x1, fx) = texel_pair(uv.x, self.width, self.tile_u);
        let (y0, y1, fy) = texel_pair(uv.y, self.height, self.tile_v);
        let upper = self.texel(x0, y0).lerp(self.texel(x1, y0), fx);
        let lower = self.texel(x0, y1).lerp(self.texel(x1, y1), fx);
        let rgba = upper.lerp(lower, fy);
        (rgba.truncate() * rgba.w * self.gain, rgba.w * self.opacity)
    }

    fn texel(&self, x: u32, y: u32) -> Vec4 {
        let index = ((y * self.width + x) * 4) as usize;
        match &self.texels {
            Texels::Unorm8 { rgba, rgb_to_linear: rgb } => Vec4::new(
                rgb[rgba[index] as usize],
                rgb[rgba[index + 1] as usize],
                rgb[rgba[index + 2] as usize],
                f32::from(rgba[index + 3]) / 255.0,
            ),
            Texels::Float(rgba) => Vec4::from_slice(&rgba[index..index + 4]),
        }
    }
}

fn texel_pair(uv: f64, size: u32, tiled: bool) -> (u32, u32, f32) {
    let pixel = uv * f64::from(size) - 0.5;
    let lower = pixel.floor() as i64;
    let address = |index: i64| {
        let size = i64::from(size);
        if tiled { index.rem_euclid(size) as u32 } else { index.clamp(0, size - 1) as u32 }
    };
    (address(lower), address(lower + 1), (pixel - pixel.floor()) as f32)
}

fn transfer_table(srgb: bool) -> [f32; 256] {
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if !srgb {
            c
        } else if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linearizes_rgb_before_filtering_and_multiplies_by_filtered_alpha() {
        let texture = FaceTexture {
            width: 2,
            height: 1,
            texels: Texels::Unorm8 {
                rgba: vec![0, 0, 0, 255, 128, 128, 128, 0],
                rgb_to_linear: transfer_table(true),
            },
            gain: Vec3::new(1.0, 2.0, 3.0),
            opacity: 0.5,
            tile_u: false,
            tile_v: false,
        };
        let (color, alpha) = texture.sample(DVec2::splat(0.5));
        assert!(color.abs_diff_eq(texture.gain * 0.053965, 1e-6));
        assert!((alpha - 0.25).abs() < 1e-6);
    }

    #[test]
    fn half_float_texels_are_linear_and_keep_values_above_one() {
        let texture = FaceTexture {
            width: 2,
            height: 1,
            texels: Texels::Float(vec![4.0, 2.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
            gain: Vec3::ONE,
            opacity: 1.0,
            tile_u: false,
            tile_v: false,
        };
        let (color, _) = texture.sample(DVec2::new(0.25, 0.5));
        assert!(color.abs_diff_eq(Vec3::new(4.0, 2.0, 1.0), 1e-6));
    }

    #[test]
    fn address_mode_resolves_texels_across_the_texture_edge() {
        assert_eq!(texel_pair(0.0, 4, true), (3, 0, 0.5));
        assert_eq!(texel_pair(0.0, 4, false), (0, 0, 0.5));
    }
}
