//! Submeshes whose authored slot is past their material list keep their faces in
//! the decomposed view, on the slot the engine draws them with (WOR-3064).
use super::tests::{sample_mesh, sample_submaterial};
use super::*;
use crate::material_slots::resolve_material_slots;

fn submaterial(name: &str) -> SubMaterial {
    SubMaterial { name: name.into(), ..sample_submaterial() }
}

fn mtl(names: &[&str], sub_materials: bool) -> MtlFile {
    MtlFile {
        materials: names.iter().map(|name| submaterial(name)).collect(),
        source_path: Some("Data/Materials/Test/override.mtl".into()),
        merged: None,
        paint_override: None,
        material_set: crate::mtl::MaterialSetAuthoredData { sub_materials, ..Default::default() },
    }
}

/// One triangle per authored slot, as the mesh reader fills them in: the
/// authored slot in both `material_id` and `source_material_id`.
fn parsed_mesh(slots: &[u32]) -> Mesh {
    let submeshes = slots
        .iter()
        .zip(0u32..)
        .map(|(&slot, triangle)| crate::types::SubMesh {
            zone: None,
            material_name: None,
            material_id: slot,
            source_material_id: Some(slot),
            first_index: triangle * 3,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        })
        .collect();
    sample_mesh(submeshes)
}

/// The resolved view: indices kept, and each submesh's source slot and material.
fn view_of(slots: &[u32], mut materials: MtlFile) -> (usize, Vec<(u32, String)>) {
    let mut mesh = parsed_mesh(slots);
    resolve_material_slots(&mut mesh, &mut materials, || Ok(submaterial("material_default"))).unwrap();
    let view =
        build_decomposed_material_view(&mesh, Some(&materials), None, false, true, &BTreeSet::new());
    let drawn = view
        .mesh
        .submeshes
        .iter()
        .map(|s| (s.source_material_id.unwrap(), s.material_name.clone().unwrap()))
        .collect();
    (view.mesh.indices.len(), drawn)
}

#[test]
fn a_single_material_keeps_the_faces_of_every_authored_slot() {
    let (indices, drawn) = view_of(&[0, 1, 2], mtl(&["only"], false));
    assert_eq!(indices, 9);
    assert_eq!(drawn, vec![(0, "only".to_owned()); 3]);
}

/// Slot 2 is the index the default lands on; slot 5 is past that too.
#[test]
fn slots_past_a_multi_material_keep_their_faces_on_the_engine_default() {
    let (indices, drawn) = view_of(&[0, 1, 2, 5], mtl(&["a", "b"], true));
    assert_eq!(indices, 12);
    let expected = [(0, "a"), (1, "b"), (2, "material_default"), (2, "material_default")];
    assert_eq!(drawn, expected.map(|(slot, name)| (slot, name.to_owned())));
}
