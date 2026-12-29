//! Zstandard packing of `.blend` files: [`compress_blend_bytes`] packs a buffer,
//! [`PackedBlendWriter`] packs as a file is written, and
//! [`decompress_blend_bytes_if_needed`] reads one back.
//!
//! The layout is the one Blender saves: a zstd frame for each MiB of the file, then a seek
//! table in a skippable frame. With the table, Blender reads a block only when it needs it.
//! Without it, Blender cannot seek and first reads the content of every block into RAM
//! (`get_bhead` in `readfile.cc`).

use std::io::Read;

use rayon::prelude::*;
use structured_zstd::decoding::StreamingDecoder;
use structured_zstd::encoding::{CompressionLevel, FrameCompressor};

use crate::BLEND_MAGIC;

/// zstd level of generated `.blend` files, the one Blender saves with. A higher level is much
/// slower and makes the package only a little smaller.
const BLEND_ZSTD_LEVEL: i32 = 3;

/// Raw bytes in each frame, as in Blender (`ZSTD_CHUNK_SIZE` in `writefile.cc`).
const FRAME_BYTES: usize = 1 << 20;

/// Marks of the zstd seekable format: the skippable frame of the table, and the end of the table.
const SEEK_TABLE_FRAME: u32 = 0x184D_2A5E;
const SEEK_TABLE_END: u32 = 0x8F92_EAB1;

/// An in-memory destination for sequential Blender block writes.
pub trait BlendSink {
    fn extend_from_slice(&mut self, bytes: &[u8]);
}

impl BlendSink for Vec<u8> {
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        Vec::extend_from_slice(self, bytes);
    }
}

/// Give Rayon several frames per batch while bounding the raw staging buffer to 16 MiB.
const BATCH_BYTES: usize = 16 * FRAME_BYTES;

/// Packs a continuous stream of raw Blender bytes and keeps the packed file in memory.
pub struct PackedBlendWriter {
    raw: Vec<u8>,
    packed: Vec<u8>,
    sizes: Vec<(u32, u32)>,
    raw_len: usize,
}

impl Default for PackedBlendWriter {
    fn default() -> Self {
        Self {
            raw: Vec::with_capacity(BATCH_BYTES),
            packed: Vec::new(),
            sizes: Vec::new(),
            raw_len: 0,
        }
    }
}

impl BlendSink for PackedBlendWriter {
    fn extend_from_slice(&mut self, mut bytes: &[u8]) {
        self.raw_len += bytes.len();
        while !bytes.is_empty() {
            let take = bytes.len().min(BATCH_BYTES - self.raw.len());
            let (part, rest) = bytes.split_at(take);
            self.raw.extend_from_slice(part);
            bytes = rest;
            if self.raw.len() == BATCH_BYTES {
                self.pack_batch();
            }
        }
    }
}

impl PackedBlendWriter {
    /// The total number of bytes written before compression.
    pub fn raw_len(&self) -> usize {
        self.raw_len
    }

    fn pack_batch(&mut self) {
        let frames = compress_frames(&self.raw);
        self.raw.clear();
        for (frame, raw_len) in frames {
            self.sizes.push((frame.len() as u32, raw_len));
            self.packed.extend(frame);
        }
    }

    /// Pack any remaining bytes and append the seek table.
    pub fn finish(mut self) -> Vec<u8> {
        if !self.raw.is_empty() {
            self.pack_batch();
        }
        write_seek_table(&mut self.packed, self.sizes.into_iter());
        self.packed
    }
}

fn compress_frames(raw: &[u8]) -> Vec<(Vec<u8>, u32)> {
    raw.par_chunks(FRAME_BYTES)
        .map_init(
            || -> FrameCompressor { FrameCompressor::new(CompressionLevel::from_level(BLEND_ZSTD_LEVEL)) },
            |compressor, raw| (compressor.compress_independent_frame(raw), raw.len() as u32),
        )
        .collect()
}

fn write_seek_table(out: &mut Vec<u8>, sizes: impl ExactSizeIterator<Item = (u32, u32)>) {
    let count = sizes.len() as u32;
    out.extend(SEEK_TABLE_FRAME.to_le_bytes());
    out.extend((count * 8 + 9).to_le_bytes());
    for (packed_len, raw_len) in sizes {
        out.extend(packed_len.to_le_bytes());
        out.extend(raw_len.to_le_bytes());
    }
    out.extend(count.to_le_bytes());
    out.push(0); // flags: the table has no checksums
    out.extend(SEEK_TABLE_END.to_le_bytes());
}

/// Compress raw `.blend` bytes into the frames and the seek table of the module docs.
pub fn compress_blend_bytes(raw_blend: &[u8]) -> Vec<u8> {
    let frames = compress_frames(raw_blend);
    let mut table = Vec::with_capacity(frames.len() * 8 + 17);
    let sizes = frames.iter().map(|(frame, raw_len)| (frame.len() as u32, *raw_len));
    write_seek_table(&mut table, sizes);
    let packed_len = frames.iter().map(|(frame, _)| frame.len()).sum::<usize>() + table.len();
    let mut out = Vec::with_capacity(packed_len);
    // Each frame is freed when it is copied, so a large file is not in RAM twice.
    for (frame, _) in frames {
        out.extend(frame);
    }
    out.extend(table);
    out
}

/// Return uncompressed `.blend` bytes.
///
/// Generated StarBreaker `.blend` files are zstd frames with a seek table, which the decoder
/// steps over, but tests and some tools may pass raw `.blend` bytes directly.
pub fn decompress_blend_bytes_if_needed(bytes: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
    if bytes.starts_with(BLEND_MAGIC) {
        return Ok(bytes.to_vec());
    }
    if bytes.starts_with(&ZSTD_MAGIC) {
        let mut out = Vec::new();
        StreamingDecoder::new(bytes).read_to_end(&mut out)?;
        return Ok(out);
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little over three frames of bytes that compress, but not to nothing.
    fn sample() -> Vec<u8> {
        let words = (0..(3 << 20) / 4 + 25u32).flat_map(|i| (i.wrapping_mul(2_654_435_761) >> 12).to_le_bytes());
        [BLEND_MAGIC.to_vec(), words.collect()].concat()
    }

    fn u32_at(bytes: &[u8], at: usize) -> usize {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
    }

    /// Reads the table from the end of the file, as `zstd_read_seek_table` of Blender does
    /// (`BLI_filereader_zstd.cc`), and unpacks each frame alone from the sizes in it.
    #[test]
    fn the_file_ends_with_a_seek_table_for_its_frames() {
        let raw = sample();
        let packed = compress_blend_bytes(&raw);
        let end = packed.len();
        assert_eq!(u32_at(&packed, end - 4), 0x8F92_EAB1, "seek table mark");
        assert_eq!(packed[end - 5], 0, "flags: no checksums");
        let frames = u32_at(&packed, end - 9);
        assert_eq!(frames, 4);
        let table = end - 9 - frames * 8;
        assert_eq!(u32_at(&packed, table - 8), 0x184D_2A5E, "skippable frame");
        assert_eq!(u32_at(&packed, table - 4), frames * 8 + 9, "length of the table");

        let (mut at, mut unpacked) = (0, Vec::new());
        for entry in (table..end - 9).step_by(8) {
            let (packed_len, raw_len) = (u32_at(&packed, entry), u32_at(&packed, entry + 4));
            let frame = decompress_blend_bytes_if_needed(&packed[at..at + packed_len]).unwrap();
            assert_eq!(frame.len(), raw_len);
            unpacked.extend(frame);
            at += packed_len;
        }
        assert_eq!(at, table - 8, "the frames fill the file up to the table");
        assert!(unpacked == raw);
    }

    #[test]
    fn a_file_of_more_than_one_frame_is_read_to_its_end() {
        let raw = sample();
        assert!(decompress_blend_bytes_if_needed(&compress_blend_bytes(&raw)).unwrap() == raw);
    }

    #[test]
    fn streaming_writes_give_the_same_packed_bytes() {
        let sample = sample();
        let many_frames = 2 * BATCH_BYTES + FRAME_BYTES + 1;
        let raw: Vec<u8> = sample.iter().copied().cycle().take(many_frames).collect();
        for len in [0, FRAME_BYTES - 1, FRAME_BYTES, FRAME_BYTES + 1, many_frames] {
            let input = &raw[..len];
            let expected = compress_blend_bytes(input);
            for part_len in [127, BATCH_BYTES + 17] {
                let mut writer = PackedBlendWriter::default();
                for part in input.chunks(part_len) {
                    writer.extend_from_slice(part);
                }
                assert_eq!(writer.raw_len(), len);
                assert!(writer.finish() == expected, "raw length {len}, write size {part_len}");
            }
        }
    }

    #[test]
    fn the_same_bytes_give_the_same_file() {
        let raw = sample();
        assert!(compress_blend_bytes(&raw) == compress_blend_bytes(&raw));
    }
}
