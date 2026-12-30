//! Exercises bounded reads from synthetic ZIP hosts through the mapped archive API.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use starbreaker_p4k::{EmbeddedZip, MappedP4k, P4kArchive, P4kError};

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
    with_zip_file(bytes, |path| test(&MappedP4k::open(path).unwrap()));
}

fn stored_zip(name: &str, payload: &[u8]) -> Vec<u8> {
    let size = payload.len() as u32;
    let mut bytes = zip(&[(name, 0, payload, size, size)]);
    // Embedded reads check the local header against the central directory.
    bytes[..4].copy_from_slice(b"PK\x03\x04");
    bytes[18..22].copy_from_slice(&size.to_le_bytes());
    bytes[22..26].copy_from_slice(&size.to_le_bytes());
    bytes
}

fn with_zip_file(bytes: &[u8], test: impl FnOnce(&std::path::Path) + std::panic::UnwindSafe) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "starbreaker-bounded-{}-{}.p4k",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    let result = std::panic::catch_unwind(|| test(&path));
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

fn assert_zip_member(bytes: &[u8]) {
    assert!(P4kArchive::from_bytes(bytes).unwrap().entry(MEMBER).is_some());
    // Exercise member-relative offsets, including the CIG padding boundary.
    let prefix = b"host prefix";
    let host = [prefix.as_slice(), bytes].concat();
    with_zip_file(&host, |path| {
        let embedded = EmbeddedZip::open(
            std::fs::File::open(path).unwrap(),
            prefix.len() as u64,
            bytes.len() as u64,
        ).unwrap();
        assert!(embedded.entries().iter().any(|entry| entry.name == MEMBER));
    });
    with_zip(bytes, |archive| assert!(archive.entry(MEMBER).is_some()));
}

#[test]
fn zip_comment_footer_candidates_require_directory_framing() {
    let valid = zip(&[(MEMBER, 0, b"x", 1, 1)]);
    let empty = zip(&[]);
    let mut invalid_range = empty.clone();
    invalid_range[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut wrong_signature = empty.clone();
    wrong_signature[10..12].copy_from_slice(&1u16.to_le_bytes());
    wrong_signature[12..16].copy_from_slice(&46u32.to_le_bytes());
    wrong_signature[16..20].copy_from_slice(&(valid.len() as u32).to_le_bytes());
    let wrong_signature = [&[0; 46][..], &wrong_signature].concat();
    for comment in [empty, invalid_range, wrong_signature] {
        let mut bytes = valid.clone();
        let comment_length = bytes.len() - size_of::<u16>();
        bytes[comment_length..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        bytes.extend(comment);
        assert_zip_member(&bytes);
    }
}

fn zip64_with_comment(comment_len: u16, padding: usize) -> Vec<u8> {
    zip64(zip(&[(MEMBER, 0, b"x", 1, 1)]), 1, comment_len, padding)
}

fn zip64(mut bytes: Vec<u8>, declared_count: u64, comment_len: u16, padding: usize) -> Vec<u8> {
    let mut eocd = bytes.split_off(bytes.len() - 22);
    let dir_size = u32::from_le_bytes(eocd[12..16].try_into().unwrap());
    let dir_offset = u32::from_le_bytes(eocd[16..20].try_into().unwrap());
    // Place synthetic space before the directory to align the padded archive.
    let unpadded_len = bytes.len() + 56 + 20 + eocd.len() + usize::from(comment_len);
    let gap = if padding == 0 { 0 } else { (4096 - (unpadded_len + padding) % 4096) % 4096 };
    bytes.splice(dir_offset as usize..dir_offset as usize, std::iter::repeat_n(0, gap));
    let record_offset = bytes.len() as u64;
    let mut record = [0; 56];
    record[..4].copy_from_slice(b"PK\x06\x06");
    record[4..12].copy_from_slice(&44u64.to_le_bytes());
    record[24..32].copy_from_slice(&declared_count.to_le_bytes());
    record[32..40].copy_from_slice(&declared_count.to_le_bytes());
    record[40..48].copy_from_slice(&u64::from(dir_size).to_le_bytes());
    record[48..56].copy_from_slice(&(u64::from(dir_offset) + gap as u64).to_le_bytes());
    bytes.extend(record);
    let mut locator = [0; 20];
    locator[..4].copy_from_slice(b"PK\x06\x07");
    locator[8..16].copy_from_slice(&record_offset.to_le_bytes());
    locator[16..20].copy_from_slice(&1u32.to_le_bytes());
    bytes.extend(locator);
    eocd[8..12].fill(0xff);
    eocd[20..22].copy_from_slice(&comment_len.to_le_bytes());
    bytes.extend(eocd);
    bytes.resize(bytes.len() + usize::from(comment_len), b'x');
    bytes.resize(bytes.len() + padding, 0);
    bytes
}

#[test]
fn zip64_max_comment_with_and_without_cig_padding() {
    for padding in [0, 4095] {
        assert_zip_member(&zip64_with_comment(u16::MAX, padding));
    }
}

#[test]
fn invalid_zip64_locator_does_not_fall_back_to_local_headers() {
    let mut bytes = zip64_with_comment(0, 0);
    let locator_offset = bytes.len() - 22 - 20;
    bytes[locator_offset..locator_offset + 4].fill(0);
    assert!(matches!(P4kArchive::from_bytes(&bytes), Err(P4kError::ArchiveBounds(_))));
    with_zip_file(&bytes, |path| {
        assert!(matches!(MappedP4k::open(path), Err(P4kError::ArchiveBounds(_))));
        assert!(matches!(
            EmbeddedZip::open(std::fs::File::open(path).unwrap(), 0, bytes.len() as u64),
            Err(P4kError::ArchiveBounds(_))
        ));
    });
}

#[test]
fn zip64_padding_requires_zero_bytes_at_a_member_block_boundary() {
    let mut bytes = zip64_with_comment(7, 4095);
    let size = bytes.len() as u64;
    bytes[size as usize - 1] = 1;
    with_zip_file(&bytes, |path| {
        assert!(matches!(MappedP4k::open(path), Err(P4kError::EocdNotFound)));
        assert!(matches!(
            EmbeddedZip::open(std::fs::File::open(path).unwrap(), 0, size - 1),
            Err(P4kError::EocdNotFound)
        ));
    });
}

#[test]
fn zip64_stale_locator_offset_uses_complete_record() {
    let mut bytes = zip64_with_comment(0, 0);
    let locator_offset = bytes.len() - 22 - 20;
    bytes[locator_offset + 8..locator_offset + 16].fill(0);
    assert_zip_member(&bytes);
}

#[test]
fn zip_directory_requires_all_records_to_be_counted() {
    let mut bytes = zip(&[(MEMBER, 0, b"x", 1, 1), ("next", 0, b"y", 1, 1)]);
    let eocd = bytes.len() - 22;
    bytes[eocd + 8..eocd + 12].copy_from_slice(&[1, 0, 1, 0]);

    assert_invalid_directory(&bytes);
}

#[test]
fn zip_directory_checks_the_last_record_framing() {
    let long_name = "a".repeat(usize::from(u16::MAX));
    let mut bytes = zip(&[(&long_name, 0, b"x", 1, 1), (MEMBER, 0, b"y", 1, 1)]);
    assert_zip_member(&bytes);

    // The last filename must fit inside the declared directory.
    let last_header = bytes.len() - 22 - MEMBER.len() - 46;
    bytes[last_header + 28..last_header + 30]
        .copy_from_slice(&((MEMBER.len() + 1) as u16).to_le_bytes());
    assert_invalid_directory(&bytes);
}

fn assert_invalid_directory(bytes: &[u8]) {
    assert!(matches!(P4kArchive::from_bytes(bytes), Err(P4kError::ArchiveBounds(_))));
    with_zip_file(bytes, |path| {
        assert!(matches!(MappedP4k::open(path), Err(P4kError::ArchiveBounds(_))));
        assert!(matches!(
            EmbeddedZip::open(std::fs::File::open(path).unwrap(), 0, bytes.len() as u64),
            Err(P4kError::ArchiveBounds(_))
        ));
    });
}

#[test]
fn zip64_directory_accepts_an_overstated_record_count() {
    assert_zip_member(&zip64(zip(&[(MEMBER, 0, b"x", 1, 1)]), 2, 0, 0));
}

#[test]
fn zip64_stale_count_preserves_bounded_datacore_member_reads() {
    let member = r"Data\Game2.dcb";
    let payload = b"synthetic DataCore member";
    let size = payload.len() as u32;
    let host = zip64(zip(&[(member, 0, payload, size, size)]), 2, 0, 0);
    with_zip(&host, |archive| {
        assert_eq!(
            archive.read_file_bounded(member, payload.len(), payload.len()).unwrap(),
            payload
        );
        assert!(matches!(
            archive.read_file_bounded(member, payload.len() - 1, payload.len()),
            Err(P4kError::ResourceLimit("compressed entry bytes"))
        ));
    });

    let host = zip64(zip(&[(member, 0, payload, size + 1, size + 1)]), 2, 0, 0);
    with_zip(&host, |archive| {
        let limit = payload.len() + 1;
        assert!(matches!(
            archive.read_file_bounded(member, limit, limit),
            Err(P4kError::ArchiveBounds(_))
        ));
    });
}

#[test]
fn zip64_stale_count_preserves_embedded_archive_reads() {
    let member = "embedded.pak";
    let inner = stored_zip(MEMBER, b"x");
    let host = zip64(stored_zip(member, &inner), 2, 0, 0);
    with_zip(&host, |archive| {
        let embedded = archive.open_embedded_zip(archive.entry(member).unwrap()).unwrap();
        assert_eq!(embedded.entries()[0].name, MEMBER);
        assert_eq!(embedded.read(0, 1).unwrap(), b"x");
    });
}

#[test]
fn data_offset_in_file_requires_the_payload_inside_the_file() {
    let bytes = zip(&[(MEMBER, 0, b"x", 1, 1)]);
    with_zip_file(&bytes, |path| {
        let archive = MappedP4k::open(path).unwrap();
        let file = std::fs::File::open(path).unwrap();
        let entry = archive.entry(MEMBER).unwrap();
        assert_eq!(P4kArchive::data_offset_in_file(&file, entry).unwrap(), 30 + MEMBER.len() as u64);

        // A v2 entry has no local header, so its offset is the payload itself.
        let mut direct = entry.clone();
        direct.has_local_header = false;
        assert_eq!(P4kArchive::data_offset_in_file(&file, &direct).unwrap(), 0);

        for has_local_header in [false, true] {
            for (offset, compressed_size) in [(0, bytes.len() as u64 + 1), (0, u64::MAX), (u64::MAX, 1)] {
                let mut entry = entry.clone();
                entry.has_local_header = has_local_header;
                entry.offset = offset;
                entry.compressed_size = compressed_size;
                let result = P4kArchive::data_offset_in_file(&file, &entry);
                assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
            }
        }
    });
}
