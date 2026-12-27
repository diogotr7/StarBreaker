//! Tiny synthetic DDS-in-ZIP fixture for decomposed container tests.
use crate::test_archive::{self, SyntheticArchive, put32};

fn synthetic_dds(format: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 148];
    bytes[..4].copy_from_slice(b"DDS ");
    for (o, v) in [
        (4, 124),
        (8, 0xA1007),
        (12, 4),
        (16, 4),
        (20, payload.len() as u32),
        (28, 1),
        (76, 32),
        (80, 4),
        (128, format),
        (132, 3),
        (140, 1),
    ] {
        put32(&mut bytes, o, v);
    }
    bytes[84..88].copy_from_slice(b"DX10");
    bytes.extend_from_slice(payload);
    bytes
}
pub(super) fn archive() -> SyntheticArchive {
    archive_with_extra(Vec::new())
}
pub(super) fn archive_with_extra(extra: Vec<(&str, Vec<u8>)>) -> SyntheticArchive {
    let color = synthetic_dds(
        84,
        &[
            0x81, 0x80, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x40, 0x10, 0, 0, 0, 0, 0, 0,
        ],
    );
    let alpha = synthetic_dds(80, &[200, 100, 0, 0, 0, 0, 0, 0]);
    let mut fallback = color.clone();
    put32(&mut fallback, 36, 0x800);
    put32(&mut fallback, 124, u32::from_le_bytes(*b"FYRC"));
    let mut entries = vec![
        ("Data\\Test\\synthetic_ddna.dds", color),
        ("Data\\Test\\synthetic_ddna.dds.a", alpha),
        ("Data\\Test\\fallback_ddna.dds", fallback),
        ("Data\\Test\\fallback_ddna.dds.a", vec![0; 9]),
    ];
    for (name, width, height) in [
        ("Data\\Test\\small1_ddna.dds", 1, 1),
        ("Data\\Test\\small2_ddna.dds", 2, 2),
        ("Data\\Test\\odd_ddna.dds", 5, 4),
    ] {
        let mut data = synthetic_dds(
            83,
            &vec![0; starbreaker_dds::package::mip_byte_size(83, width, height).unwrap()],
        );
        put32(&mut data, 12, height);
        put32(&mut data, 16, width);
        entries.push((name, data));
    }
    entries.extend(extra);
    test_archive::archive(&entries)
}
