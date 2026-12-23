//! Tests for `blend_link_data_from_bytes` on a damaged library file: an export
//! may reuse a `.blend` that is already in the output folder, so a parent
//! cycle or a short block must not hang or panic it.

use super::*;

fn block(code: &[u8; 4], old_ptr: u64, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 32];
    out[0..4].copy_from_slice(code);
    out[8..16].copy_from_slice(&old_ptr.to_le_bytes());
    out[16..20].copy_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// A mesh object block with only the fields the reader needs.
fn mesh_object(old_ptr: u64, name: &str, parent_ptr: u64, mesh_ptr: u64) -> Vec<u8> {
    let mut data = vec![0u8; OBJECT_SIZE];
    data[42..42 + name.len()].copy_from_slice(name.as_bytes());
    data[416..418].copy_from_slice(&1i16.to_le_bytes());
    data[496..504].copy_from_slice(&parent_ptr.to_le_bytes());
    data[552..560].copy_from_slice(&mesh_ptr.to_le_bytes());
    block(b"OB\0\0", old_ptr, &data)
}

fn ancestor_names(mesh_ref: &LinkedMeshRef) -> Vec<&str> {
    mesh_ref.ancestors.iter().map(|ancestor| ancestor.name.as_str()).collect()
}

#[test]
fn a_parent_cycle_ends_the_ancestor_list() {
    let bytes = [
        BLEND_MAGIC.to_vec(),
        mesh_object(1, "a", 2, 0),
        mesh_object(2, "b", 1, 0),
        mesh_object(3, "own_parent", 3, 0),
        mesh_object(4, "child", 1, 0),
    ]
    .concat();
    let refs = blend_link_data_from_bytes(&bytes).0;
    assert_eq!(refs.len(), 4);
    assert_eq!(ancestor_names(&refs[0]), ["b"]);
    assert_eq!(ancestor_names(&refs[1]), ["a"]);
    assert!(refs[2].ancestors.is_empty());
    assert_eq!(ancestor_names(&refs[3]), ["b", "a"]);
}

#[test]
fn a_short_mesh_block_is_skipped() {
    // 1620 bytes is the end of the last field that the reader takes.
    for (len, expected_name) in [(300, "object"), (1619, "object"), (1620, "mesh")] {
        let mut mesh = vec![0u8; len];
        mesh[42..46].copy_from_slice(b"mesh");
        let bytes = [BLEND_MAGIC.to_vec(), block(b"ME\0\0", 9, &mesh), mesh_object(1, "object", 0, 9)].concat();
        let refs = blend_link_data_from_bytes(&bytes).0;
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].mesh_name, expected_name, "mesh block of {len} bytes");
    }
}
