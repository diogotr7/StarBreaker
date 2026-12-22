//! Exercises bounded reads from synthetic ZIP hosts through the mapped archive API.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use starbreaker_p4k::{MappedP4k, P4kError};

const MEMBER: &str = "member";

fn zip(members: &[(&str, u16, &[u8], u32, u32)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for &(name, method, payload, compressed, decoded) in members {
        let offset = bytes.len() as u32;
        let name_len = name.len() as u16;
        // CIG signature and zero local sizes exercise host header compatibility.
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x14");
        local[8..10].copy_from_slice(&method.to_le_bytes());
        local[26..28].copy_from_slice(&name_len.to_le_bytes());
        bytes.extend(local);
        bytes.extend(name.bytes());
        bytes.extend(payload);

        let mut central = [0; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        central[10..12].copy_from_slice(&method.to_le_bytes());
        central[20..24].copy_from_slice(&compressed.to_le_bytes());
        central[24..28].copy_from_slice(&decoded.to_le_bytes());
        central[28..30].copy_from_slice(&name_len.to_le_bytes());
        central[42..46].copy_from_slice(&offset.to_le_bytes());
        directory.extend(central);
        directory.extend(name.bytes());
    }
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    let count = (members.len() as u16).to_le_bytes();
    end[8..10].copy_from_slice(&count);
    end[10..12].copy_from_slice(&count);
    end[12..16].copy_from_slice(&(directory.len() as u32).to_le_bytes());
    end[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    bytes.extend(directory);
    bytes.extend(end);
    bytes
}

fn with_zip(bytes: &[u8], test: impl FnOnce(&MappedP4k) + std::panic::UnwindSafe) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "starbreaker-bounded-{}-{}.p4k",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    let result = std::panic::catch_unwind(|| test(&MappedP4k::open(&path).unwrap()));
    std::fs::remove_file(path).unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn bounded_zip_rejects_reads_past_the_member_record() {
    for following_member in [false, true] {
        let mut members = vec![(MEMBER, 0, &b"a"[..], 2, 2)];
        if following_member {
            members.push(("next", 0, b"b", 1, 1));
        }
        with_zip(&zip(&members), |archive| {
            let result = archive.read_file_bounded(MEMBER, 2, 2);
            assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
        });
    }
}

#[test]
fn bounded_zip_checks_byte_limits_and_deflate_output_size() {
    let payload = b"synthetic deflate payload";
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(payload).unwrap();
    let compressed = encoder.finish().unwrap();
    let stored_size = compressed.len() as u32;
    let decoded_size = payload.len() as u32;

    with_zip(&zip(&[(MEMBER, 8, &compressed, stored_size, decoded_size)]), |archive| {
        let stored = compressed.len();
        let decoded = payload.len();
        assert_eq!(archive.read_file_bounded(MEMBER, stored, decoded).unwrap(), payload);
        assert!(matches!(
            archive.read_file_bounded(MEMBER, stored - 1, decoded),
            Err(P4kError::ResourceLimit("compressed entry bytes"))
        ));
        assert!(matches!(
            archive.read_file_bounded(MEMBER, stored, decoded - 1),
            Err(P4kError::ResourceLimit("decoded entry bytes"))
        ));
    });
    for declared in [decoded_size - 1, decoded_size + 1] {
        with_zip(&zip(&[(MEMBER, 8, &compressed, stored_size, declared)]), |archive| {
            assert!(matches!(
                archive.read_file_bounded(MEMBER, compressed.len(), payload.len() + 1),
                Err(P4kError::ArchiveBounds("decoded entry size differs from directory"))
            ));
        });
    }
}

#[test]
fn bounded_zip_reads_member_with_signature_bytes_in_comment() {
    let mut bytes = zip(&[(MEMBER, 0, b"x", 1, 1)]);
    let comment = [b"PK\x05\x06".as_slice(), &[b'x'; 22]].concat();
    let comment_length = bytes.len() - size_of::<u16>();
    bytes[comment_length..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    bytes.extend(comment);

    with_zip(&bytes, |archive| {
        assert_eq!(archive.read_file_bounded(MEMBER, 1, 1).unwrap(), b"x");
    });
}

#[test]
fn bounded_zip_deflate_requires_exact_input_length() {
    let payload = b"synthetic deflate payload";
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(payload).unwrap();
    let mut compressed = encoder.finish().unwrap();
    compressed.push(0);
    let stored_size = compressed.len() as u32;
    let decoded_size = payload.len() as u32;

    with_zip(&zip(&[(MEMBER, 8, &compressed, stored_size, decoded_size)]), |archive| {
        let result = archive.read_file_bounded(MEMBER, compressed.len(), payload.len());
        assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
    });
}

#[test]
fn bounded_zip_checks_zstd_window() {
    // Synthetic frame with a one-byte raw block. Only the window descriptor varies.
    let mut frame = [0x28, 0xb5, 0x2f, 0xfd, 0, 0, 9, 0, 0, b'x'];
    let stored_size = frame.len() as u32;
    frame[5] = (24 - 10) << 3; // 16 MiB
    with_zip(&zip(&[(MEMBER, 100, &frame, stored_size, 1)]), |archive| {
        assert_eq!(archive.read_file_bounded(MEMBER, frame.len(), 1).unwrap(), b"x");
    });
    let first = frame;
    frame[5] += 1; // First representable window above 16 MiB.
    for (stream, decoded_size) in [(frame.to_vec(), 1), ([first, frame].concat(), 2)] {
        let stored_size = stream.len() as u32;
        with_zip(&zip(&[(MEMBER, 100, &stream, stored_size, decoded_size)]), |archive| {
            let result = archive.read_file_bounded(MEMBER, stream.len(), decoded_size as usize);
            assert!(matches!(result, Err(P4kError::ResourceLimit("Zstd window bytes"))), "{result:?}");
        });
    }
}
