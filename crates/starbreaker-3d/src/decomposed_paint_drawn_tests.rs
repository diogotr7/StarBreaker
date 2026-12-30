//! A submaterial the default `.mtl` hides but a paint `.mtl` draws keeps its
//! faces in the shared mesh and its (NoDraw) entry in the sidecar (WOR-1332).
use super::tests::{sample_mesh, sample_submaterial};
use super::*;
use crate::paint_drawn::PaintDrawnIds;

fn submaterial(name: &str, nodraw: bool) -> SubMaterial {
    let mut material = sample_submaterial();
    material.name = name.into();
    if nodraw {
        material.shader = "NoDraw".into();
        material.is_nodraw = true;
    }
    material
}

fn mtl(path: &str, materials: Vec<SubMaterial>) -> MtlFile {
    MtlFile {
        materials,
        source_path: Some(path.into()),
        merged: None,
        paint_override: None,
        material_set: Default::default(),
    }
}

/// Default: 0 hull, 1 stencil A (NoDraw), 2 stencil B, 3 proxy (NoDraw).
/// Paint: 0 hull, 1 stencil (drawn), 2 NoDraw, 3 proxy (NoDraw).
fn family() -> (MtlFile, crate::mtl::PaintVariant) {
    let default = mtl(
        "Data/Objects/Ships/Test/ship_ext.mtl",
        vec![
            submaterial("hull", false),
            submaterial("stencil_a", true),
            submaterial("stencil_b", false),
            submaterial("proxy", true),
        ],
    );
    let paint = mtl(
        "Data\\Objects\\Ships\\Test\\ship_ext_c.mtl",
        vec![
            submaterial("hull", false),
            submaterial("stencil", false),
            submaterial("stencil_off", true),
            submaterial("proxy", true),
        ],
    );
    let variant = crate::mtl::PaintVariant {
        subgeometry_tag: "Paint_Test".into(),
        palette_id: Some("palette/test".into()),
        palette: None,
        display_name: None,
        material_path: paint.source_path.clone(),
        materials: Some(paint),
        parts: Vec::new(),
        is_equipped: false,
    };
    (default, variant)
}

fn submesh(material_id: u32, first_index: u32) -> crate::types::SubMesh {
    crate::types::SubMesh { zone: None,
        material_name: None,
        material_id,
        source_material_id: None,
        first_index,
        num_indices: 3,
        first_vertex: 0,
        num_vertices: 3,
        node_parent_index: 0,
    }
}

#[test]
fn mesh_keeps_faces_a_paint_draws_where_the_default_mtl_hides_them() {
    let (default, variant) = family();
    let ids = PaintDrawnIds::new(Some(&default), &[], std::slice::from_ref(&variant));
    let mesh = sample_mesh(vec![submesh(0, 0), submesh(1, 3), submesh(2, 6), submesh(3, 9)]);

    let view = build_decomposed_material_view(
        &mesh,
        Some(&default),
        None,
        false,
        true,
        ids.for_materials(Some(&default)),
    );

    let kept: Vec<u32> = view.mesh.submeshes.iter().filter_map(|s| s.source_material_id).collect();
    assert_eq!(kept, vec![0, 1, 2], "stencil A faces stay, the proxy no member draws goes");
    assert_eq!(view.sidecar_original_indices, vec![0, 1, 2]);
    let sidecar = view.sidecar_materials.expect("sidecar");
    assert!(sidecar.materials[1].is_nodraw, "the default sidecar still marks stencil A NoDraw");
    assert_eq!(
        sidecar_material_view(Some(&default), false, ids.for_materials(Some(&default))).1,
        vec![0, 1, 2],
    );
}

#[test]
fn paint_family_is_the_root_mtl_and_the_paint_mtls_only() {
    let (default, variant) = family();
    let ids = PaintDrawnIds::new(Some(&default), &[], std::slice::from_ref(&variant));
    let same_mtl_other_casing = mtl("objects/ships/test/SHIP_EXT.mtl", vec![]);
    let other = mtl("Data/Objects/Ships/Test/interior.mtl", vec![]);

    assert_eq!(ids.for_materials(Some(&same_mtl_other_casing)).iter().copied().collect::<Vec<_>>(), vec![0, 1, 2]);
    assert_eq!(ids.for_materials(variant.materials.as_ref()).len(), 3);
    assert!(ids.for_materials(Some(&other)).is_empty());
    assert!(PaintDrawnIds::new(Some(&default), &[], &[]).for_materials(Some(&default)).is_empty());
}

/// A paint gives an attached part another `.mtl`: the 350r nose fin.
#[test]
fn a_part_keeps_the_faces_that_its_paint_material_draws() {
    let fin = mtl("Data/fin.mtl", vec![submaterial("skin", false), submaterial("stripe", true)]);
    let red = mtl("Data/fin_red.mtl", vec![submaterial("skin", true), submaterial("stripe", false)]);
    let (hull, mut paint) = family();
    paint.parts = vec![crate::mtl::PartPaint { child: 1, material_path: String::new(), materials: Some(red.clone()), palette: None }];
    let other = mtl("Data/gun.mtl", vec![submaterial("proxy", true)]);
    let ids = PaintDrawnIds::new(Some(&hull), &[Some(&other), Some(&fin)], std::slice::from_ref(&paint));

    let kept = |file: &MtlFile| sidecar_material_view(Some(file), false, ids.for_materials(Some(file))).1;
    assert_eq!(kept(&fin), vec![0, 1], "the stripe is hidden in the scene and drawn in red");
    assert_eq!(kept(&red), vec![0, 1]);
    assert_eq!(kept(&hull), vec![0, 1, 2], "the hull's family is its own");
    assert!(kept(&other).is_empty());
}

/// A part on the hull's base file takes a paint file of the hull: one family, because
/// that file has one sidecar.
#[test]
fn families_that_share_a_file_are_one() {
    let (hull, mut paint) = family();
    let hull_paint = paint.materials.clone();
    let door = mtl("Data/door.mtl", vec![submaterial("a", false), submaterial("b", true), submaterial("c", true), submaterial("d", false)]);
    paint.parts = vec![crate::mtl::PartPaint { child: 0, material_path: String::new(), materials: hull_paint, palette: None }];
    let ids = PaintDrawnIds::new(Some(&hull), &[Some(&door)], std::slice::from_ref(&paint));

    for file in [&hull, &door, paint.materials.as_ref().unwrap()] {
        assert_eq!(ids.for_materials(Some(file)).iter().copied().collect::<Vec<_>>(), vec![0, 1, 2, 3]);
    }
}
