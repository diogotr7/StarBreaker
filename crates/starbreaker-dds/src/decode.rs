//! Decodes block-compressed pixels: [`decode_block_compressed`] to RGBA8, and
//! [`decode_bc5_to_float_rg`] and [`decode_bc6h_to_float_rgb`] to floats that are not rounded.

use crate::error::DdsError;

/// Block-compressed format variants for decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockFormat {
    BC1,
    BC3,
    BC4,
    BC5,
    BC6H,
    BC7,
}

/// Decode block-compressed texture data into RGBA8 pixels.
///
/// Returns a `Vec<u8>` with 4 bytes per pixel (R, G, B, A) in row-major order.
/// All formats decoded via `bcdec_rs`.
pub fn decode_block_compressed(
    data: &[u8],
    width: u32,
    height: u32,
    format: BlockFormat,
    is_snorm: bool,
) -> Result<Vec<u8>, DdsError> {
    match format {
        BlockFormat::BC1 => decode_4bpp(data, width, height, bcdec_rs::bc1),
        BlockFormat::BC3 => decode_4bpp(data, width, height, bcdec_rs::bc3),
        BlockFormat::BC4 => decode_bc4(data, width, height, is_snorm),
        BlockFormat::BC5 => Ok(decode_bc5(data, width, height, is_snorm)),
        BlockFormat::BC6H => decode_bc6h_to_rgba8(data, width, height),
        BlockFormat::BC7 => decode_4bpp(data, width, height, bcdec_rs::bc7),
    }
}

/// Decode a format that outputs 4 bytes per pixel (RGBA) with 4×4 blocks.
/// Used for BC1 (8 bytes/block), BC3 (16 bytes/block), BC7 (16 bytes/block).
fn decode_4bpp(
    data: &[u8],
    width: u32,
    height: u32,
    decode_block: fn(&[u8], &mut [u8], usize),
) -> Result<Vec<u8>, DdsError> {
    let w = width as usize;
    let h = height as usize;
    let bw = (w + 3) / 4;
    let bh = (h + 3) / 4;
    let block_size = if data.len() / (bw * bh) == 8 { 8 } else { 16 };
    let pitch = 4 * 4; // 4 pixels × 4 bytes (RGBA)
    let mut out = vec![0u8; w * h * 4];
    let mut block_buf = [0u8; 4 * 4 * 4]; // 4×4 × RGBA

    for by in 0..bh {
        for bx in 0..bw {
            let offset = (by * bw + bx) * block_size;
            if offset + block_size > data.len() {
                break;
            }

            decode_block(&data[offset..], &mut block_buf, pitch);

            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= w || y >= h {
                        continue;
                    }
                    let src = (py * 4 + px) * 4;
                    let dst = (y * w + x) * 4;
                    out[dst..dst + 4].copy_from_slice(&block_buf[src..src + 4]);
                }
            }
        }
    }
    Ok(out)
}

/// Decode BC4 (single channel). Expand to RGBA: (R, R, R, 255).
fn decode_bc4(data: &[u8], width: u32, height: u32, is_snorm: bool) -> Result<Vec<u8>, DdsError> {
    let w = width as usize;
    let h = height as usize;
    let bw = (w + 3) / 4;
    let bh = (h + 3) / 4;
    let mut out = vec![0u8; w * h * 4];
    let mut block_buf = [0u8; 4 * 4]; // 4×4 × 1 byte
    let pitch = 4; // 4 pixels × 1 byte

    for by in 0..bh {
        for bx in 0..bw {
            let offset = (by * bw + bx) * 8;
            if offset + 8 > data.len() {
                break;
            }

            bcdec_rs::bc4(&data[offset..], &mut block_buf, pitch, is_snorm);

            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= w || y >= h {
                        continue;
                    }
                    let r = block_buf[py * 4 + px];
                    let dst = (y * w + x) * 4;
                    out[dst] = r;
                    out[dst + 1] = r;
                    out[dst + 2] = r;
                    out[dst + 3] = 255;
                }
            }
        }
    }
    Ok(out)
}

/// Decode BC5 (two-channel normal map) with Z reconstruction.
/// Output: RGBA8 where R,G = normal XY in [0..255] (128=zero), B = reconstructed Z, A = 255.
/// The block decodes to floats, so each value is rounded once: a byte in between
/// makes a flat map noisy (WOR-3580).
fn decode_bc5(data: &[u8], width: u32, height: u32, is_snorm: bool) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    for_each_bc5_pixel(data, width, height, is_snorm, |pixel, [r, g]| {
        // Signed values are [-1..1] already; unsigned ones are [0..1].
        let (nr, ng) = if is_snorm { (r, g) } else { (r * 2.0 - 1.0, g * 2.0 - 1.0) };

        // Reconstruct Z from unit normal constraint
        let nz_sq = 1.0 - nr * nr - ng * ng;
        let nz = if nz_sq > 0.0 { nz_sq.sqrt() } else { 0.0 };

        // Convert to unsigned [0..255] where 128 = zero (game order, not glTF order)
        let byte = |value: f32| ((value * 0.5 + 0.5) * 255.0).round() as u8;
        out[pixel * 4..][..4].copy_from_slice(&[byte(nr), byte(ng), byte(nz), 255]);
    });
    out
}

/// Decode BC5 to its two stored channels with no rounding, 2 floats per pixel
/// in row-major order: `[0..1]`, or `[-1..1]` when signed.
pub fn decode_bc5_to_float_rg(data: &[u8], width: u32, height: u32, is_snorm: bool) -> Vec<f32> {
    let mut out = vec![0f32; width as usize * height as usize * 2];
    for_each_bc5_pixel(data, width, height, is_snorm, |pixel, channels| {
        out[pixel * 2..][..2].copy_from_slice(&channels);
    });
    out
}

/// Decode unsigned BC4 to its stored channel with no rounding, 1 float `[0..1]` per pixel in row-major order.
pub fn decode_bc4_to_float(data: &[u8], width: u32, height: u32) -> Vec<f32> {
    let (w, h) = (width as usize, height as usize);
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let mut out = vec![0f32; w * h];
    for (block, bytes) in data.chunks_exact(8).take(bw * bh).enumerate() {
        let mut texels = [0f32; 4 * 4];
        bcdec_rs::bc4_float(bytes, &mut texels, 4, false);
        for (index, texel) in texels.into_iter().enumerate() {
            let (x, y) = (block % bw * 4 + index % 4, block / bw * 4 + index / 4);
            if x < w && y < h {
                out[y * w + x] = texel;
            }
        }
    }
    out
}

/// Calls `visit(row-major pixel index, [red, green])` for each pixel of a BC5 image.
fn for_each_bc5_pixel(data: &[u8], width: u32, height: u32, is_snorm: bool, mut visit: impl FnMut(usize, [f32; 2])) {
    let (w, h) = (width as usize, height as usize);
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let pitch = 4 * 2;
    for (block, bytes) in data.chunks_exact(16).take(bw * bh).enumerate() {
        let mut texels = [0f32; 4 * 4 * 2]; // 4×4 × 2 floats (RG)
        bcdec_rs::bc5_float(bytes, &mut texels, pitch, is_snorm);
        for (index, texel) in texels.chunks_exact(2).enumerate() {
            let (x, y) = (block % bw * 4 + index % 4, block / bw * 4 + index / 4);
            if x < w && y < h {
                visit(y * w + x, [texel[0], texel[1]]);
            }
        }
    }
}

/// Decode BC6H (HDR float format) to RGBA8 with tone mapping.
fn decode_bc6h_to_rgba8(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DdsError> {
    let w = width as usize;
    let h = height as usize;
    let bw = (w + 3) / 4;
    let bh = (h + 3) / 4;
    let block_size = 16; // BC6H uses 16 bytes per block
    // bcdec_rs::bc6h_float writes 32-bit RGB floats with pitch in floats/row.
    let pitch = 4 * 3; // 4 pixels × 3 float channels (RGB)
    let mut out = vec![0u8; w * h * 4];
    let mut block_buf_float = vec![0.0f32; 4 * 4 * 3]; // 4×4 × RGB (float)

    // Calculate mean luminance while decoding for gobo compensation
    let mut luminance_sum = 0.0f32;
    let mut pixel_count = 0usize;

    for by in 0..bh {
        for bx in 0..bw {
            let offset = (by * bw + bx) * block_size;
            if offset + block_size > data.len() {
                break;
            }

            // Decode using bc6h_float (returns 3-channel float output)
            // BC6H gobos are typically unsigned (is_signed = false)
            bcdec_rs::bc6h_float(&data[offset..], &mut block_buf_float, pitch, false);

            // Collect luminance and convert float to RGBA8 with simple tone mapping
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= w || y >= h {
                        continue;
                    }

                    let src_idx = (py * 4 + px) * 3;
                    let r = block_buf_float[src_idx];
                    let g = block_buf_float[src_idx + 1];
                    let b = block_buf_float[src_idx + 2];

                    // Calculate perceived luminance (standard weighted average)
                    let lum = r * 0.299 + g * 0.587 + b * 0.114;
                    luminance_sum += lum;
                    pixel_count += 1;

                    // Tone map with clamping + Reinhard for very bright values
                    let r_mapped = if r > 1.0 { r / (1.0 + r) } else { r };
                    let g_mapped = if g > 1.0 { g / (1.0 + g) } else { g };
                    let b_mapped = if b > 1.0 { b / (1.0 + b) } else { b };

                    // Convert to u8
                    let dst = (y * w + x) * 4;
                    out[dst] = (r_mapped.max(0.0).min(1.0) * 255.0) as u8;
                    out[dst + 1] = (g_mapped.max(0.0).min(1.0) * 255.0) as u8;
                    out[dst + 2] = (b_mapped.max(0.0).min(1.0) * 255.0) as u8;
                    out[dst + 3] = 255;
                }
            }
        }
    }

    // Store mean luminance for later use in compensation
    if pixel_count > 0 {
        let _mean_luminance = luminance_sum / pixel_count as f32;
        // Note: This is informational; the actual compensation happens in the decomposed exporter
        // Luminance is printed in debug logs in the decomposed path
    }

    Ok(out)
}

/// Decode BC6H (HDR float format) to raw float RGB preserving HDR values.
///
/// This is used specifically for gobo (projector texture) export to EXR format.
/// Unlike `decode_bc6h_to_rgba8`, this does NOT tone-map or clamp values,
/// so all floating-point values including those >1.0 are preserved.
pub fn decode_bc6h_to_float_rgb(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<f32>, DdsError> {
    let w = width as usize;
    let h = height as usize;
    let bw = (w + 3) / 4;
    let bh = (h + 3) / 4;
    let block_size = 16; // BC6H uses 16 bytes per block
    let pitch = 4 * 3; // 4 pixels × 3 float channels (RGB)
    let mut out = vec![0.0f32; w * h * 3]; // Only RGB, no alpha
    let mut block_buf_float = vec![0.0f32; 4 * 4 * 3]; // 4×4 × RGB (float)

    for by in 0..bh {
        for bx in 0..bw {
            let offset = (by * bw + bx) * block_size;
            if offset + block_size > data.len() {
                break;
            }

            // Decode using bc6h_float; preserves all float values including >1.0
            bcdec_rs::bc6h_float(&data[offset..], &mut block_buf_float, pitch, false);

            // Copy float RGB directly without tone mapping
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= w || y >= h {
                        continue;
                    }

                    let src_idx = (py * 4 + px) * 3;
                    let dst_idx = (y * w + x) * 3;
                    out[dst_idx] = block_buf_float[src_idx];
                    out[dst_idx + 1] = block_buf_float[src_idx + 1];
                    out[dst_idx + 2] = block_buf_float[src_idx + 2];
                }
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4×4 BC5 block: the same end points and the indices 0..=7 (twice) in
    /// both channels, so each palette entry shows up.
    fn bc5_block(end0: u8, end1: u8) -> Vec<u8> {
        let indices = (0..16u64).fold(0, |bits, i| bits | (i % 8) << (3 * i));
        let mut channel = vec![end0, end1];
        channel.extend_from_slice(&indices.to_le_bytes()[..6]);
        channel.repeat(2)
    }

    /// The palette of a BC4 channel with `end0 > end1`, on the -1..1 scale.
    fn palette(end0: f64, end1: f64) -> [f64; 8] {
        std::array::from_fn(|i| match i {
            0 => end0,
            1 => end1,
            _ => ((8 - i) as f64 * end0 + (i - 1) as f64 * end1) / 7.0,
        })
    }

    fn assert_rounded_once(rgba: &[u8], palette: [f64; 8]) {
        let byte = |v: f64| ((v * 0.5 + 0.5) * 255.0).round() as u8;
        for (i, px) in rgba.chunks_exact(4).enumerate() {
            let v = palette[i % 8];
            let z = (1.0 - 2.0 * v * v).max(0.0).sqrt();
            assert_eq!(px, [byte(v), byte(v), byte(z), 255], "palette entry {}", i % 8);
        }
    }

    #[test]
    fn a_signed_bc5_block_between_two_steps_is_rounded_once() {
        // 1/127 and 0: the interpolated values lie between two signed bytes.
        let rgba = decode_block_compressed(&bc5_block(1, 0), 4, 4, BlockFormat::BC5, true).unwrap();
        assert_rounded_once(&rgba, palette(1.0 / 127.0, 0.0));
        // A steep slope, with a negative end point.
        let rgba = decode_block_compressed(&bc5_block(80, -60i8 as u8), 4, 4, BlockFormat::BC5, true).unwrap();
        assert_rounded_once(&rgba, palette(80.0 / 127.0, -60.0 / 127.0));
    }

    #[test]
    fn an_unsigned_bc5_block_is_rounded_once() {
        for (end0, end1) in [(129u8, 127u8), (200, 60)] {
            let rgba = decode_block_compressed(&bc5_block(end0, end1), 4, 4, BlockFormat::BC5, false).unwrap();
            let signed = |byte: u8| f64::from(byte) / 127.5 - 1.0;
            assert_rounded_once(&rgba, palette(signed(end0), signed(end1)));
        }
    }

    #[test]
    fn bc4_floats_are_the_palette_itself() {
        // One channel of a BC5 block is a BC4 block. 3 x 4 pixels: the last column of the block is no part of the image.
        let texels = decode_bc4_to_float(&bc5_block(200, 60)[..8], 3, 4);
        let palette = palette(200.0 / 255.0, 60.0 / 255.0);
        assert_eq!(texels.len(), 12);
        for (index, texel) in texels.iter().enumerate() {
            let wanted = palette[(index / 3 * 4 + index % 3) % 8];
            assert!((f64::from(*texel) - wanted).abs() < 1e-6, "{index}: {texel} is not {wanted}");
        }
    }

    #[test]
    fn bc5_floats_are_the_palette_itself() {
        for (signed, end0, end1, wanted) in [
            (false, 200u8, 60u8, palette(200.0 / 255.0, 60.0 / 255.0)),
            (true, 80, -60i8 as u8, palette(80.0 / 127.0, -60.0 / 127.0)),
        ] {
            let floats = decode_bc5_to_float_rg(&bc5_block(end0, end1), 4, 4, signed);
            assert_eq!(floats.len(), 32);
            for (i, channels) in floats.chunks_exact(2).enumerate() {
                let value = wanted[i % 8];
                assert!(channels.iter().all(|channel| (f64::from(*channel) - value).abs() < 1e-6), "{i}: {channels:?}, not {value}");
            }
        }
    }

    #[test]
    fn a_bc5_image_with_half_a_block_keeps_its_rows() {
        // Two blocks, 6x2 pixels: columns 4 and 5 are of the second block.
        let data = [bc5_block(255, 0), bc5_block(0, 0)].concat();
        let floats = decode_bc5_to_float_rg(&data, 6, 2, false);
        let red: Vec<f32> = floats.chunks_exact(2).map(|channels| channels[0]).collect();
        let near = |value: f32, wanted: f64| (f64::from(value) - wanted).abs() < 1e-6;
        let wanted = palette(1.0, 0.0);
        for (column, wanted) in wanted.iter().enumerate() {
            let row = column / 4;
            assert!(near(red[row * 6 + column % 4], *wanted), "{red:?}");
        }
        assert_eq!([red[4], red[5], red[10], red[11]], [0.0; 4]);
    }

    #[test]
    fn an_unsigned_bc5_end_point_keeps_its_byte() {
        // Equal end points: index 0 and 1 are the stored byte itself.
        for byte in 0..=255u8 {
            let rgba = decode_block_compressed(&bc5_block(byte, byte), 4, 4, BlockFormat::BC5, false).unwrap();
            assert_eq!(rgba[..2], [byte, byte]);
        }
    }
}
