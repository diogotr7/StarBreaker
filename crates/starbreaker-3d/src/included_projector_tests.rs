//! Synthetic regressions for IncludedObjects projector preservation and section bounds.
use super::*;

// All values here are synthetic, not copied from game data.
pub(crate) fn chunk(record: &[u8], declared_len: usize) -> Vec<u8> {
    let mut data = vec![0; 4];
    data.extend(0u32.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    let mut material = b"synthetic/projector".to_vec();
    material.resize(256, 0);
    data.extend(material);
    data.extend(15u32.to_le_bytes()); // render-node serialization version
    data.extend([0; 24]);
    data.extend((declared_len as u32).to_le_bytes());
    data.extend(record);
    data
}

#[test]
fn truncated_projector_is_an_error() {
    let mut record = vec![0; 135];
    record[..4].copy_from_slice(&16u32.to_le_bytes());
    assert!(IncludedObjects::from_bytes(&chunk(&record, 136)).is_err());
}

#[test]
fn object_section_cannot_extend_past_input() {
    assert!(IncludedObjects::from_bytes(&chunk(&[], 4)).is_err());
}

pub(crate) fn record() -> Vec<u8> {
    let mut data = vec![0; 136];
    data[..4].copy_from_slice(&16u32.to_le_bytes());
    for (i, v) in [-9., -8., -7., 9., 8., 7.].into_iter().enumerate() {
        data[4 + i * 8..12 + i * 8].copy_from_slice(&f64::to_le_bytes(v));
    }
    data[52..64].copy_from_slice(&[91; 12]);
    // Synthetic rotation: 90 degrees around X, then a translation.
    for (i, v) in [0.5f64.sqrt(), 0., 0., 0.5f64.sqrt(), 3.25, -7.5, 2.125, 2.5]
        .into_iter()
        .enumerate()
    {
        data[64 + i * 8..72 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    data[130..136].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    data
}

#[test]
fn projector_preserves_transform_material_unknowns_and_order() {
    let r = record();
    let records: Vec<_> = r.iter().chain(r.iter()).copied().collect();
    let parsed = IncludedObjects::from_bytes(&chunk(&records, records.len())).unwrap();
    assert!(parsed.objects.is_empty()); // a projector never becomes a mesh
    assert_eq!(parsed.projectors.len(), 2);
    let p = &parsed.projectors[0];
    assert_eq!(p.record_offset, 300);
    assert_eq!(parsed.projectors[1].record_offset, p.record_offset + 136);
    assert_eq!(p.rotation_xyzw, [0.5f64.sqrt(), 0., 0., 0.5f64.sqrt()]);
    assert_eq!(p.position, [3.25, -7.5, 2.125]);
    assert_eq!(p.source_size, 2.5);
    assert_eq!(p.authoring_bounds, [[-9., -8., -7.], [9., 8., 7.]]);
    assert_eq!(p.material_index, 0);
    assert_eq!(p.material_path, "synthetic/projector");
    assert_eq!(p.unknown_header, [91; 12]);
    assert_eq!(p.unknown_tail, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn projector_cannot_read_beyond_declared_section_into_file_trailer() {
    let r = record();
    let parsed = IncludedObjects::from_bytes(&chunk(&r, 135)).unwrap();
    assert!(parsed.projectors.is_empty());
    assert!(!parsed.projector_refusals.is_empty());
    for len in 0..136 {
        assert!(
            IncludedObjects::from_bytes(&chunk(&r[..len], 136)).is_err(),
            "length {len}"
        );
    }
}

// Synthetic version-15 type-1 placement, including its full trailer.
fn geometry() -> Vec<u8> {
    let mut r = vec![0; 208];
    r[..4].copy_from_slice(&1u32.to_le_bytes());
    r
}

#[test]
fn invalid_projector_refuses_only_itself_and_preserves_geometry() {
    for (offset, bytes) in [
        (128, 1u16.to_le_bytes().to_vec()),
        (96, f64::NAN.to_le_bytes().to_vec()),
        (64, f64::INFINITY.to_le_bytes().to_vec()),
        (120, 0f64.to_le_bytes().to_vec()),
        (120, (-1f64).to_le_bytes().to_vec()),
        (64, vec![0; 32]),
    ] {
        let mut bad = record();
        bad[offset..offset + bytes.len()].copy_from_slice(&bytes);
        let records = [geometry(), bad, geometry(), record()].concat();
        let parsed = IncludedObjects::from_bytes(&chunk(&records, records.len())).unwrap();
        assert_eq!(parsed.objects.len(), 2, "offset {offset}");
        assert_eq!(parsed.projectors.len(), 1, "offset {offset}");
        assert_eq!(parsed.projector_refusals.len(), 1);
        assert_eq!(parsed.projector_refusals[0].record_offset, Some(300 + 208));
        assert!(
            parsed.projector_refusals[0]
                .reason
                .starts_with("projector_record_invalid:")
        );
    }
}

#[test]
fn unknown_region_preserves_geometry_but_refuses_fake_projectors() {
    let records = [
        record(),
        geometry(),
        0x1234u32.to_le_bytes().to_vec(),
        record(),
        geometry(),
    ]
    .concat();
    let parsed = IncludedObjects::from_bytes(&chunk(&records, records.len())).unwrap();
    assert_eq!(parsed.objects.len(), 2);
    assert!(parsed.projectors.is_empty());
    assert_eq!(parsed.projector_refusals.len(), 1);
    assert!(
        parsed.projector_refusals[0]
            .reason
            .starts_with("projector_section_boundary_unknown:")
    );
}

#[test]
fn projector_material_index_uses_its_own_chunk_table() {
    let mut r = record();
    r[128..130].copy_from_slice(&1u16.to_le_bytes());
    let mut data = chunk(&r, r.len());
    data[8..10].copy_from_slice(&2u16.to_le_bytes());
    let mut second = b"synthetic/second".to_vec();
    second.resize(256, 0);
    data.splice(268..268, second);
    let parsed = IncludedObjects::from_bytes(&data).unwrap();
    assert_eq!(parsed.projectors[0].material_path, "synthetic/second");
    assert_eq!(parsed.projectors[0].record_offset, 556);
}

#[test]
fn malformed_records_refuse_projectors_without_failing_the_chunk() {
    for (tag, len) in [(1u32, 167usize), (7, 151)] {
        let mut r = vec![0; len];
        r[..4].copy_from_slice(&tag.to_le_bytes());
        let parsed = IncludedObjects::from_bytes(&chunk(&r, len)).unwrap();
        assert!(parsed.objects.is_empty());
        assert!(parsed.projectors.is_empty());
        assert!(!parsed.projector_refusals.is_empty());
    }
    let mut data = chunk(&[], 0);
    data[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(IncludedObjects::from_bytes(&data).is_err());
}

#[test]
fn geometry_extension_contains_data_after_byte_184() {
    let mut g = geometry();
    g[160..168].fill(0);
    g.resize(208, 0);
    // Synthetic tail data, including a fake type tag. These are not records.
    g[184..188].copy_from_slice(&16u32.to_le_bytes());
    let records = [g, record(), geometry()].concat();
    let parsed = IncludedObjects::from_bytes(&chunk(&records, records.len())).unwrap();
    assert_eq!(parsed.objects.len(), 2);
    assert_eq!(parsed.projectors.len(), 1);
    assert_eq!(parsed.projectors[0].record_offset, 300 + 208);
}

#[test]
fn render_node_serialization_version_controls_geometry_stride() {
    // Synthetic records for each observed serialized geometry layout.
    for (version, stride) in [
        (8u32, 176),
        (9, 176),
        (10, 176),
        (11, 176),
        (12, 184),
        (13, 192),
        (14, 200),
        (15, 208),
    ] {
        let mut g = geometry();
        g.resize(stride, 0);
        if stride < 184 {
            g[160..168].copy_from_slice(&42u64.to_le_bytes());
        }
        let records = [g, record()].concat();
        let mut data = chunk(&records, records.len());
        data[268..272].copy_from_slice(&version.to_le_bytes());
        let parsed = IncludedObjects::from_bytes(&data).unwrap();
        assert_eq!(parsed.objects.len(), 1, "version {version}");
        assert_eq!(parsed.projectors.len(), 1, "version {version}");
        assert_eq!(parsed.projectors[0].record_offset, 300 + stride);
        assert!(parsed.projector_refusals.is_empty());
    }
}

#[test]
fn unknown_serialization_version_preserves_geometry_with_explicit_refusal() {
    let records = [geometry(), record()].concat();
    let mut data = chunk(&records, records.len());
    data[268..272].copy_from_slice(&99u32.to_le_bytes());
    let parsed = IncludedObjects::from_bytes(&data).unwrap();
    assert_eq!(parsed.objects.len(), 1);
    assert!(parsed.projectors.is_empty());
    assert_eq!(parsed.projector_refusals.len(), 1);
    assert_eq!(parsed.projector_refusals[0].record_offset, None);
}

#[test]
fn truncated_recovered_geometry_marker_does_not_discard_prior_meshes() {
    let records = [
        geometry(),
        0x1234u32.to_le_bytes().to_vec(),
        1u32.to_le_bytes().to_vec(),
    ]
    .concat();
    let parsed = IncludedObjects::from_bytes(&chunk(&records, records.len())).unwrap();
    assert_eq!(parsed.objects.len(), 1);
    assert!(!parsed.projector_refusals.is_empty());
}

#[test]
fn serialized_projector_size_has_no_universal_box_extent_claim() {
    let r = record();
    let parsed = IncludedObjects::from_bytes(&chunk(&r, r.len())).unwrap();
    let value = serde_json::to_value(&parsed.projectors[0]).unwrap();
    assert_eq!(value["source_size"], 2.5);
    assert!(value.get("half_extent").is_none());
}
