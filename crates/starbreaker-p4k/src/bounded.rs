//! Resource-limited positional reads and decompression for P4K members.

use std::fs::File;

use structured_zstd::decoding::{
    FrameDecoder, errors::ReadFrameHeaderError, find_frame_compressed_size, read_frame_header_info,
};

use crate::posread::pread_exact;
use crate::{P4kEntry, P4kError};

const MAX_ZSTD_WINDOW_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) fn read_payload(
    file: &File,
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
    pread_exact(file, &mut raw, offset)?;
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
