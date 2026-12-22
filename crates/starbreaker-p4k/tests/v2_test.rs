//! Exercises direct payload reads and directory validation for P4K v2.

use starbreaker_p4k::{MappedP4k, P4kArchive, P4kError};

const MEMBER: &str = "Data/Objects/test.skin";

fn fixture() -> Vec<u8> {
    v2(&[(MEMBER, b"armor", 5)])
}

fn v2(members: &[(&str, &[u8], u64)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    let mut names = Vec::new();
    for &(name, payload, declared_size) in members {
        let mut entry = [0; 204];
        entry[10..18].copy_from_slice(&declared_size.to_le_bytes());
        entry[18..26].copy_from_slice(&declared_size.to_le_bytes());
        entry[26..34].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        entry[34..42].copy_from_slice(&(names.len() as u64).to_le_bytes());
        bytes.extend_from_slice(payload);
        directory.extend(entry);
        names.extend(name.bytes().chain([0]));
    }

    let mut footer = [0; 175];
    for (field, value) in [
        (0, members.len()),
        (16, bytes.len()),
        (24, directory.len()),
        (40, bytes.len() + directory.len()),
        (48, names.len()),
    ] {
        footer[field..field + 8].copy_from_slice(&(value as u64).to_le_bytes());
    }
    footer[169..171].copy_from_slice(&2u16.to_le_bytes());
    footer[171..175].copy_from_slice(&0x696A694Au32.to_le_bytes());
    bytes.extend(directory);
    bytes.extend(names);
    bytes.extend(footer);
    bytes
}

#[test]
fn v2_reads_direct_payload_in_memory_and_from_file() {
    let bytes = fixture();
    let archive = P4kArchive::from_bytes(&bytes).unwrap();
    assert_eq!(archive.entries()[0].name, "Data\\Objects\\test.skin");
    assert_eq!(archive.read(&archive.entries()[0]).unwrap(), b"armor");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("starbreaker-v2-{}-{stamp}.p4k", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let archive = MappedP4k::open(&path).unwrap();
    assert_eq!(archive.read(&archive.entries()[0]).unwrap(), b"armor");
    let name = &archive.entries()[0].name;
    assert_eq!(archive.read_file_bounded(name, 5, 5).unwrap(), b"armor");
    for (compressed, decoded, expected) in [
        (4, 5, "compressed entry bytes"),
        (5, 4, "decoded entry bytes"),
    ] {
        assert!(matches!(
            archive.read_file_bounded(name, compressed, decoded),
            Err(P4kError::ResourceLimit(section)) if section == expected
        ));
    }
    drop(archive);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn v2_rejects_invalid_names_and_directory_ranges() {
    let valid = fixture();
    for (offset, value) in [
        (5 + 34, u64::MAX),
        (valid.len() - 175 + 16, u64::MAX),
        (valid.len() - 175, u64::MAX),
    ] {
        let mut bytes = valid.clone();
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        assert!(P4kArchive::from_bytes(&bytes).is_err());
    }
    let mut bytes = valid;
    let terminator = bytes.len() - 176;
    bytes[terminator] = b'x';
    assert!(P4kArchive::from_bytes(&bytes).is_err());
}

#[test]
fn bounded_v2_rejects_reads_past_the_member_record() {
    let path =
        std::env::temp_dir().join(format!("starbreaker-v2-bounds-{}.p4k", std::process::id()));
    let members = [(MEMBER, &b"armor"[..], 6), ("next", &b"b"[..], 1)];
    for members in [&members[..1], &members[..]] {
        let bytes = v2(members);
        std::fs::write(&path, &bytes).unwrap();
        let archive = MappedP4k::open(&path).unwrap();
        let result = archive.read_file_bounded("Data\\Objects\\test.skin", 6, 6);
        drop(archive);
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(result, Err(P4kError::ArchiveBounds(_))), "{result:?}");
    }
}
