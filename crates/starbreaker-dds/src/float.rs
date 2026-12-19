//! Half-float RGBA decoding: `DdsFile::decode_rgba_f32`.
//!
//! The legacy D3D FourCC `D3DFMT_A16B16G16R16F` (113) and DXGI
//! `R16G16B16A16_FLOAT` (10) both store four little-endian IEEE half floats per
//! pixel in R, G, B, A order. The values are linear and unclamped (HDR).

use half::f16;

use crate::dds_file::DdsFile;
use crate::error::DdsError;

/// `D3DFMT_A16B16G16R16F`, stored as a numeric FourCC.
pub(crate) const D3DFMT_A16B16G16R16F: u32 = 113;
/// `DXGI_FORMAT_R16G16B16A16_FLOAT`.
const DXGI_R16G16B16A16_FLOAT: u32 = 10;
pub(crate) const BYTES_PER_PIXEL: usize = 8;

impl DdsFile {
    /// True when the texture stores half-float RGBA pixels.
    pub fn is_rgba16_float(&self) -> bool {
        match &self.dxt10_header {
            Some(dx10) => ({ dx10.dxgi_format }) == DXGI_R16G16B16A16_FLOAT,
            None => u32::from_le_bytes(self.header.pixel_format.four_cc) == D3DFMT_A16B16G16R16F,
        }
    }

    /// Decode a half-float RGBA mip to linear `f32` RGBA, 4 floats per pixel.
    ///
    /// Returns `None` when the texture is not half-float RGBA.
    pub fn decode_rgba_f32(&self, mip_level: usize) -> Result<Option<Vec<f32>>, DdsError> {
        if !self.is_rgba16_float() {
            return Ok(None);
        }
        let data = self.mip_data.get(mip_level).ok_or(DdsError::MipOutOfRange {
            level: mip_level,
            max: self.mip_data.len().saturating_sub(1),
        })?;
        let (w, h) = self.dimensions(mip_level);
        let expected = w as usize * h as usize * BYTES_PER_PIXEL;
        if data.len() != expected {
            return Err(DdsError::UnsupportedFormat(format!(
                "half-float RGBA mip {mip_level} has {} bytes; {w}x{h} needs {expected}",
                data.len()
            )));
        }
        Ok(Some(
            data.chunks_exact(2)
                .map(|bits| f16::from_le_bytes([bits[0], bits[1]]).to_f32())
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use zerocopy::IntoBytes;

    use crate::types::{DdsHeader, DdsHeaderDxt10, DdsPixelFormat};

    use super::*;

    /// A half-float DDS with `mips` levels of `pixels` (each level reuses the
    /// leading pixels). `dx10` stores the format in a DX10 header instead of
    /// the legacy FourCC; `rgb_bit_count` is what the legacy header claims.
    fn half_float_dds(width: u32, height: u32, mips: u32, rgb_bit_count: u32, dx10: bool, pixels: &[[f32; 4]]) -> Vec<u8> {
        let four_cc = if dx10 { *b"DX10" } else { D3DFMT_A16B16G16R16F.to_le_bytes() };
        let header = DdsHeader {
            size: 124,
            flags: 0x1007 | if mips > 1 { 0x20000 } else { 0 },
            height,
            width,
            pitch_or_linear_size: 0,
            depth: 0,
            mipmap_count: mips,
            reserved1: [0; 11],
            pixel_format: DdsPixelFormat {
                size: 32,
                flags: 0x4,
                four_cc,
                rgb_bit_count,
                r_bit_mask: 0,
                g_bit_mask: 0,
                b_bit_mask: 0,
                a_bit_mask: 0,
            },
            surface_flags: 0x1000,
            cubemap_flags: 0,
            reserved2: [0; 3],
        };
        let mut bytes = b"DDS ".to_vec();
        bytes.extend_from_slice(header.as_bytes());
        if dx10 {
            let dx10_header = DdsHeaderDxt10 {
                dxgi_format: DXGI_R16G16B16A16_FLOAT,
                resource_dimension: 3,
                misc_flag: 0,
                array_size: 1,
                misc_flags2: 0,
            };
            bytes.extend_from_slice(dx10_header.as_bytes());
        }
        for level in 0..mips {
            let count = ((width >> level).max(1) * (height >> level).max(1)) as usize;
            for value in pixels[..count].iter().flatten() {
                bytes.extend_from_slice(&f16::from_f32(*value).to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn decodes_legacy_half_float_rgba_in_rgba_order_without_clamping() {
        let dds = DdsFile::from_bytes(&half_float_dds(2, 1, 1, 64, false, &[[0.5, 2.0, 16.0, 1.0], [0.0, 0.25, 0.125, 0.75]]))
            .unwrap();
        assert!(dds.is_rgba16_float());
        assert_eq!(
            dds.decode_rgba_f32(0).unwrap().unwrap(),
            vec![0.5, 2.0, 16.0, 1.0, 0.0, 0.25, 0.125, 0.75]
        );
    }

    const PIXELS: [[f32; 4]; 2] = [[0.5, 2.0, 16.0, 1.0], [0.0, 0.25, 0.125, 0.75]];

    /// A legacy header may leave `rgb_bit_count` at 0; the mips still split at 8 bytes per pixel.
    #[test]
    fn legacy_half_float_mips_split_without_rgb_bit_count() {
        let dds = DdsFile::from_bytes(&half_float_dds(2, 1, 2, 0, false, &PIXELS)).unwrap();
        assert_eq!(dds.decode_rgba_f32(0).unwrap().unwrap(), PIXELS.concat());
        assert_eq!(dds.decode_rgba_f32(1).unwrap().unwrap(), PIXELS[0].to_vec());
    }

    #[test]
    fn decodes_dx10_half_float_rgba_mips() {
        let dds = DdsFile::from_bytes(&half_float_dds(2, 1, 2, 0, true, &PIXELS)).unwrap();
        assert!(dds.is_rgba16_float());
        assert_eq!(dds.decode_rgba_f32(0).unwrap().unwrap(), PIXELS.concat());
        assert_eq!(dds.decode_rgba_f32(1).unwrap().unwrap(), PIXELS[0].to_vec());
    }
}
