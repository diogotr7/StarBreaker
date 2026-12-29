//! Resource-limited positional reads and decompression for P4K members.
//!
//! `read_payload` applies a caller's byte limits. `decode_zstd` and
//! `decode_deflate` serve the general reads: they have no fixed size limit, but
//! treat the declared decoded size as a bound to check, never as an allocation.

use std::io::{ErrorKind, Read};

use structured_zstd::decoding::{
    FrameDecoder, errors::ReadFrameHeaderError, find_frame_compressed_size, read_frame_header_info,
};

use crate::posread::ReadAt;
use crate::{P4kEntry, P4kError};

const MAX_ZSTD_WINDOW_BYTES: u64 = 16 * 1024 * 1024;

/// First reservation of a general read. The output grows from here.
const INITIAL_OUTPUT_BYTES: u64 = 64 * 1024;
/// The smallest Zstd block that fills the 128 KiB block limit takes 4 bytes:
/// a 3-byte header and one repeated byte (RFC 8878, 3.1.1.2).
const MAX_ZSTD_RATIO: u64 = 128 * 1024 / 4;
/// A Deflate match yields at most 258 bytes from at least 2 bits (RFC 1951, 3.2.5).
const MAX_DEFLATE_RATIO: u64 = 258 * 8 / 2;

pub(crate) fn read_payload(
    source: &dyn ReadAt,
    entry: &P4kEntry,
    offset: u64,
    compressed_limit: usize,
    output_limit: usize,
) -> Result<Vec<u8>, P4kError> {
    let compressed_size = usize::try_from(entry.compressed_size)
        .ok()
        .filter(|&size| size <= compressed_limit)
        .ok_or(P4kError::ResourceLimit("compressed entry bytes"))?;
    let output_size = usize::try_from(entry.uncompressed_size)
        .ok()
        .filter(|&size| size <= output_limit)
        .ok_or(P4kError::ResourceLimit("decoded entry bytes"))?;

    if entry.compression_method == 0 && compressed_size != output_size {
        return Err(P4kError::ArchiveBounds("stored entry sizes differ"));
    }
    let mut raw = buffer(compressed_size)?;
    source.read_at_exact(&mut raw, offset)?;
    let decoded = match (entry.is_encrypted, entry.compression_method) {
        (false, 0) => raw,
        (false, 8) => {
            let mut decoder = flate2::Decompress::new(false);
            let buffer_size = output_size
                .checked_add(1)
                .ok_or(P4kError::ResourceLimit("deflate output buffer"))?;
            let mut output = buffer(buffer_size)?;
            let status = decoder
                .decompress(&raw, &mut output, flate2::FlushDecompress::Finish)
                .map_err(|e| P4kError::Decompression(format!("deflate: {e}")))?;
            if status != flate2::Status::StreamEnd {
                return Err(P4kError::Decompression(
                    "deflate stream did not end within its output range".into(),
                ));
            }
            if decoder.total_in() != entry.compressed_size {
                return Err(P4kError::ArchiveBounds(
                    "deflate stream size differs from directory",
                ));
            }
            output.truncate(decoder.total_out() as usize);
            output
        }
        (encrypted, 100) => {
            let raw = if encrypted { crate::crypto::decrypt(&raw)? } else { raw };
            check_zstd_windows(&raw)?;
            let mut output = buffer(output_size)?;
            let actual = FrameDecoder::new()
                .decode_all(&raw, &mut output)
                .map_err(|e| P4kError::Decompression(format!("zstd: {e}")))?;
            output.truncate(actual);
            output
        }
        (true, method) => return Err(P4kError::EncryptedNonZstd(method)),
        (_, method) => return Err(P4kError::UnsupportedCompression(method)),
    };
    if decoded.len() != output_size {
        return Err(P4kError::ArchiveBounds(
            "decoded entry size differs from directory",
        ));
    }
    Ok(decoded)
}

/// Decode all Zstd frames in `data`, up to the `declared` decoded size.
///
/// This streams because the decoder's slice API fills only capacity that is
/// already reserved. The streaming decoder refuses windows above 128 MiB.
pub(crate) fn decode_zstd(data: &[u8], declared: u64) -> Result<Vec<u8>, P4kError> {
    // The streaming decoder reports an empty payload as a missing frame.
    if data.is_empty() && declared <= INITIAL_OUTPUT_BYTES {
        return Ok(Vec::new());
    }
    let decoder = structured_zstd::decoding::StreamingDecoder::new(data);
    decode_stream(decoder, data.len(), MAX_ZSTD_RATIO, declared, "zstd")
}

/// Decode the Deflate stream in `data`, up to the `declared` decoded size.
pub(crate) fn decode_deflate(data: &[u8], declared: u64) -> Result<Vec<u8>, P4kError> {
    let decoder = flate2::bufread::DeflateDecoder::new(data);
    decode_stream(decoder, data.len(), MAX_DEFLATE_RATIO, declared, "deflate")
}

// Output shorter than `declared` is accepted; only output beyond it is an error.
fn decode_stream(
    decoder: impl Read,
    input_size: usize,
    max_ratio: u64,
    declared: u64,
    format: &str,
) -> Result<Vec<u8>, P4kError> {
    let reachable = (input_size as u64).saturating_mul(max_ratio);
    if declared > reachable.max(INITIAL_OUTPUT_BYTES) {
        return Err(P4kError::ArchiveBounds(
            "declared decoded size is impossible for the entry's payload",
        ));
    }
    // One byte past the declared size tells a full entry from an oversized one.
    let limit = declared.saturating_add(1);
    let mut output = Vec::new();
    output
        .try_reserve_exact(limit.min(INITIAL_OUTPUT_BYTES) as usize)
        .map_err(|_| P4kError::ResourceLimit("entry buffer allocation"))?;
    // `read_to_end` grows the vector fallibly and reports `OutOfMemory`.
    decoder.take(limit).read_to_end(&mut output).map_err(|e| {
        if e.kind() == ErrorKind::OutOfMemory {
            P4kError::ResourceLimit("entry buffer allocation")
        } else {
            P4kError::Decompression(format!("{format}: {e}"))
        }
    })?;
    if output.len() as u64 > declared {
        return Err(P4kError::ArchiveBounds("decoded entry is larger than declared"));
    }
    Ok(output)
}

// The decoder's slice API uses its own window ceiling. Check each frame
// before decoding while allowing skippable frames in the stream.
fn check_zstd_windows(mut input: &[u8]) -> Result<(), P4kError> {
    while !input.is_empty() {
        match read_frame_header_info(input, false) {
            Ok(header) if header.window_size > MAX_ZSTD_WINDOW_BYTES => {
                return Err(P4kError::ResourceLimit("Zstd window bytes"));
            }
            Ok(_) | Err(ReadFrameHeaderError::SkipFrame { .. }) => {}
            Err(e) => return Err(P4kError::Decompression(format!("zstd: {e}"))),
        }
        let frame_size = find_frame_compressed_size(input)
            .map_err(|e| P4kError::Decompression(format!("zstd frame size: {e:?}")))?;
        input = &input[frame_size..];
    }
    Ok(())
}

fn buffer(size: usize) -> Result<Vec<u8>, P4kError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| P4kError::ResourceLimit("entry buffer allocation"))?;
    bytes.resize(size, 0);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use structured_zstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;
    use crate::P4kArchive;

    const DEFLATE: u16 = 8;
    const ZSTD: u16 = 100;

    /// Read `payload` through both general paths, in memory and from a file.
    fn read_both(
        payload: &[u8],
        method: u16,
        is_encrypted: bool,
        declared: u64,
    ) -> [Result<Vec<u8>, P4kError>; 2] {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        let entry = P4kEntry {
            name: "member".into(),
            compressed_size: payload.len() as u64,
            uncompressed_size: declared,
            compression_method: method,
            is_encrypted,
            offset: 0,
            crc32: 0,
            last_modified: 0,
            has_local_header: false,
        };
        // A following byte keeps the offset of an empty payload inside the data.
        let data = [payload, b"x"].concat();
        let path = std::env::temp_dir().join(format!(
            "starbreaker-general-{}-{}.p4k",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, &data).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let from_file = P4kArchive::read_from_file_at(&file, &entry);
        drop(file);
        std::fs::remove_file(path).unwrap();
        [P4kArchive::read_from_data(&data, &entry), from_file]
    }

    /// Bytes with little repetition, longer than the first reservation.
    fn sample() -> Vec<u8> {
        (0..100_000u32).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect()
    }

    /// The sample in each form that the general reads decode.
    fn forms(bytes: &[u8]) -> [(Vec<u8>, u16, bool); 3] {
        let zstd = compress_to_vec(bytes, CompressionLevel::Fastest);
        let mut deflate =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        deflate.write_all(bytes).unwrap();
        [
            (crate::crypto::encrypt(&zstd), ZSTD, true),
            (zstd, ZSTD, false),
            (deflate.finish().unwrap(), DEFLATE, false),
        ]
    }

    /// A Zstd frame without a content size: `blocks` runs of 128 KiB each.
    fn zstd_run(blocks: usize) -> Vec<u8> {
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, (20 - 10) << 3];
        for index in 0..blocks {
            let last = u32::from(index + 1 == blocks);
            let header = last | (1 << 1) | ((128 * 1024) << 3);
            frame.extend(&header.to_le_bytes()[..3]);
            frame.push(b'a');
        }
        frame
    }

    #[test]
    fn impossible_declared_size_is_an_error() {
        for (payload, method, encrypted) in forms(b"synthetic payload") {
            for declared in [1 << 40, 1 << 46, 1 << 63, u64::MAX] {
                for result in read_both(&payload, method, encrypted, declared) {
                    assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
                }
            }
        }
        for result in read_both(&[], ZSTD, false, 1 << 63) {
            assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
        }
    }

    #[test]
    fn output_larger_than_declared_is_an_error() {
        let bytes = sample();
        for (payload, method, encrypted) in forms(&bytes) {
            for declared in [0, 1, bytes.len() as u64 - 1] {
                for result in read_both(&payload, method, encrypted, declared) {
                    assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
                }
            }
        }
        for result in read_both(&zstd_run(64), ZSTD, false, 1000) {
            assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
        }
    }

    #[test]
    fn valid_entries_decode_to_the_same_bytes() {
        for bytes in [Vec::new(), b"x".to_vec(), sample()] {
            for (payload, method, encrypted) in forms(&bytes) {
                // An empty frame ends in zero bytes, which `decrypt` trims as padding.
                if encrypted && bytes.is_empty() {
                    continue;
                }
                for result in read_both(&payload, method, encrypted, bytes.len() as u64) {
                    assert!(result.unwrap() == bytes);
                }
            }
        }
        // The highest expansion the format allows, and two frames in one entry.
        let run = zstd_run(64);
        let decoded = vec![b'a'; 64 * 128 * 1024];
        for result in read_both(&run, ZSTD, false, decoded.len() as u64) {
            assert!(result.unwrap() == decoded);
        }
        let frames = [zstd_run(1), zstd_run(2)].concat();
        for result in read_both(&frames, ZSTD, false, 3 * 128 * 1024) {
            assert!(result.unwrap() == decoded[..3 * 128 * 1024]);
        }
        for result in read_both(&[], ZSTD, false, 0) {
            assert!(result.unwrap().is_empty());
        }
    }

    #[test]
    fn short_output_is_accepted_without_reserving_the_declared_size() {
        let bytes = sample();
        for (payload, method, encrypted) in forms(&bytes) {
            for declared in [bytes.len() as u64 + 1, bytes.len() as u64 * 500] {
                for result in read_both(&payload, method, encrypted, declared) {
                    let output = result.unwrap();
                    assert!(output == bytes);
                    assert!(output.capacity() <= bytes.len() * 4, "{}", output.capacity());
                }
            }
        }
    }

    #[test]
    fn truncated_streams_are_errors() {
        let bytes = sample();
        for (payload, method, encrypted) in forms(&bytes) {
            // Whole cipher blocks, so an encrypted payload still decrypts.
            let cut = payload.len() / 2 / 16 * 16;
            for result in read_both(&payload[..cut], method, encrypted, bytes.len() as u64) {
                assert!(matches!(result, Err(P4kError::Decompression(_))), "{result:?}");
            }
        }
    }
}
