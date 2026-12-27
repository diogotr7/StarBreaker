//! `.blend` bytes as Zstandard, the format of Blender 5.x, and back: [`compress_blend_bytes`],
//! [`compress_scene_bytes`], [`decompress_blend_bytes_if_needed`].
//!
//! A large file is more than one frame, one after the other, as Blender itself saves it; the frames
//! are made on all cores. In a scene a match can lie far back: it has more than one mesh from the
//! same source, with the same megabytes in most of their arrays. The reader of a file holds that
//! window in memory while the file is open, and Blender has all the libraries of a scene open at
//! the same time. So a library keeps the small window of the level (WOR-3979).

use std::io::{Error, Read, Write};

use rayon::prelude::*;
use structured_zstd::decoding::StreamingDecoder;
use structured_zstd::encoding::{CompressionLevel, CompressionParameters, StreamingEncoder};

use crate::BLEND_MAGIC;

/// The default level of zstd: a higher one takes much longer for files that are a little smaller.
const LEVEL: i32 = 3;
/// The largest window that a reader of zstd takes without a special option, Blender too: 128 MiB.
const WINDOW_LOG: u32 = 27;
/// The bytes in one frame: two windows. Half as many make the scene of the Polaris 4 % larger.
const FRAME: usize = 2 << WINDOW_LOG;
/// The sizes of the two match tables, 8 times those of the level: with those of the level the scene of
/// the Polaris is 22 % larger.
const HASH_LOG: u32 = 20;
const CHAIN_LOG: u32 = 19;
/// The window of the level. In a smaller file nothing lies farther back than that.
const LEVEL_WINDOW: usize = 1 << 21;

/// How far back a match can lie, so also what a reader holds in memory while the file is open.
#[derive(Clone, Copy, Debug)]
enum Window {
    /// [`LEVEL_WINDOW`].
    Level,
    /// [`WINDOW_LOG`].
    Far,
}

/// Compress the raw bytes of a `.blend` that a scene links. If compression fails, the result is the
/// input, which is a valid uncompressed `.blend` file.
pub fn compress_blend_bytes(raw_blend: &[u8]) -> Vec<u8> {
    compress_frames(raw_blend, FRAME, Window::Level).unwrap_or_else(|_| raw_blend.to_vec())
}

/// [`compress_blend_bytes`] for a scene, which no other file links: smaller, but its reader takes
/// 128 MiB.
pub fn compress_scene_bytes(raw_blend: &[u8]) -> Vec<u8> {
    compress_frames(raw_blend, FRAME, Window::Far).unwrap_or_else(|_| raw_blend.to_vec())
}

fn compress_frames(raw: &[u8], size: usize, window: Window) -> Result<Vec<u8>, Error> {
    if raw.len() <= size {
        return compress_frame(raw, window);
    }
    let frames: Vec<Vec<u8>> =
        raw.par_chunks(size).map(|frame| compress_frame(frame, window)).collect::<Result<_, _>>()?;
    Ok(frames.concat())
}

fn compress_frame(raw: &[u8], window: Window) -> Result<Vec<u8>, Error> {
    let level = CompressionLevel::from_level(LEVEL);
    let mut encoder = StreamingEncoder::new(Vec::new(), level);
    if matches!(window, Window::Far) && raw.len() > LEVEL_WINDOW {
        let far = CompressionParameters::builder(level)
            .window_log(WINDOW_LOG)
            .hash_log(HASH_LOG)
            .chain_log(CHAIN_LOG)
            .enable_long_distance_matching(true);
        encoder.set_parameters(&far.build().map_err(Error::other)?)?;
    }
    encoder.write_all(raw)?;
    encoder.finish()
}

/// Return uncompressed `.blend` bytes.
///
/// Generated StarBreaker `.blend` files are stored as Zstandard frames, but tests and some tools may
/// pass raw `.blend` bytes directly.
pub fn decompress_blend_bytes_if_needed(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
    if !bytes.starts_with(BLEND_MAGIC) && bytes.starts_with(&ZSTD_MAGIC) {
        let mut out = Vec::new();
        StreamingDecoder::new(bytes).read_to_end(&mut out)?;
        return Ok(out);
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes that do not compress.
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()
        };
        std::iter::repeat_with(next).flatten().take(len).collect()
    }

    #[test]
    fn a_file_of_more_than_one_frame_reads_as_one() {
        let raw = noise(1000);
        for size in [100, 999, 1000, 4096] {
            for window in [Window::Level, Window::Far] {
                let compressed = compress_frames(&raw, size, window).unwrap();
                assert_eq!(decompress_blend_bytes_if_needed(&compressed).unwrap(), raw, "{window:?}, frames of {size} bytes");
            }
        }
    }

    #[test]
    fn a_copy_far_back_takes_no_place() {
        let mesh = noise(3 * LEVEL_WINDOW);
        let raw = [&mesh[..], &mesh[..]].concat();
        let compressed = compress_scene_bytes(&raw);
        assert!(compressed.len() < mesh.len() + mesh.len() / 10, "{} bytes for a mesh of {}", compressed.len(), mesh.len());
        assert_eq!(decompress_blend_bytes_if_needed(&compressed).unwrap(), raw);
    }

    /// The window that the header of the first frame asks a reader to hold (RFC 8878, 3.1.1.1.2).
    fn declared_window(compressed: &[u8]) -> usize {
        let (descriptor, window) = (compressed[4], compressed[5]);
        assert_eq!(descriptor & 0x20, 0, "a single-segment frame has no window");
        let base = 1usize << (10 + (window >> 3));
        base + base / 8 * usize::from(window & 7)
    }

    #[test]
    fn a_library_asks_for_a_small_window() {
        let raw = noise(3 * LEVEL_WINDOW);
        assert_eq!(declared_window(&compress_scene_bytes(&raw)), 1 << WINDOW_LOG);
        let library = declared_window(&compress_blend_bytes(&raw));
        assert!(library <= LEVEL_WINDOW, "a library asks for {library} bytes");
    }
}
