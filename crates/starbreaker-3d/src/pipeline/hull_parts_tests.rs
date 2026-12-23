//! Tests for the hull parts that come from another mesh of the ship.
use super::*;
use crate::types::SubMesh;

fn materials(names: &[&str]) -> MtlFile {
    let list: String = names.iter().map(|name| format!(r#"<Material Name="{name}" Shader="Illum"/>"#)).collect();
    let xml = format!("<Material><SubMaterials>{list}</SubMaterials></Material>");
    crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).expect("test material")
}

fn node(name: &str, parent_index: Option<u16>, position: [f32; 3]) -> NmcNode {
    let local = Mat4::from_translation(position.into());
    NmcNode {
        name: name.into(),
        parent_index,
        world_to_bone: mat3x4_from_mat4(local.inverse()),
        bone_to_world: mat3x4_from_mat4(local),
        scale: [1.0; 3],
        geometry_type: 0,
        properties: Default::default(),
    }
}

/// A flat square facing +Z, one submesh, from (x, y) at height z.
fn square(x: f32, y: f32, z: f32, size: f32, material_id: u32, node: u16) -> Mesh {
    let mut mesh = Mesh::empty();
    mesh.positions = vec![[x, y, z], [x + size, y, z], [x + size, y + size, z], [x, y + size, z]];
    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 4]);
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    mesh.submeshes = vec![SubMesh {
        material_name: None,
        material_id,
        source_material_id: None,
        first_index: 0,
        num_indices: 6,
        first_vertex: 0,
        num_vertices: 4,
        node_parent_index: node,
        zone: None,
    }];
    mesh
}

fn entry() -> HullEntry {
    serde_json::from_value(serde_json::json!({
        "hull": "Data/Ship/Hull.cga", "source": "Data/Ship/dmg/Hull.cga", "evidence": "test",
        "parts": [{"name": "Fin_Right", "node": "Prong", "min": [10.0, 20.0, 3.0], "max": [14.0, 24.0, 3.0]}],
        "mirrored": [{"name": "Fin_Left", "of": "Fin_Right", "without_materials": ["text"], "evidence": "test"}]
    }))
    .unwrap()
}

/// The source hull: one fin, two decals on it, an old hull panel and its decal.
fn source() -> (Mesh, MtlFile, NodeMeshCombo) {
    // Node "Prong" sits at (0, 20, 0), so its vertices are 20 m further back.
    let mut mesh = square(10.0, 0.0, 3.0, 4.0, 1, 1);
    mesh.merge_from(square(11.0, 1.0, 3.01, 1.0, 0, 1)); // text on the fin
    mesh.merge_from(square(12.5, 1.0, 3.01, 1.0, 2, 1)); // decal on the fin
    mesh.merge_from(square(-5.0, -5.0, 0.0, 9.0, 1, 1)); // old hull panel
    mesh.merge_from(square(12.0, 1.0, 9.0, 1.0, 2, 1)); // decal of something else
    let nodes = vec![node("ship", None, [0.0; 3]), node("Prong", Some(0), [0.0, 20.0, 0.0])];
    (mesh, materials(&["text", "panel", "decal"]), NodeMeshCombo { nodes, material_indices: Vec::new() })
}

fn repaired(hull_nodes: Vec<NmcNode>, names: &[&str]) -> (Mesh, NodeMeshCombo) {
    let (source, source_materials, source_nodes) = source();
    let mut mesh = square(0.0, 0.0, 0.0, 1.0, 0, 0);
    let mut hull = NodeMeshCombo { nodes: hull_nodes, material_indices: Vec::new() };
    add_parts(&entry(), &source, &source_materials, &source_nodes, Some(&materials(names)), &mut mesh, &mut hull);
    (mesh, hull)
}

/// The submeshes of node `name` and its triangles in ship space.
fn drawn(mesh: &Mesh, hull: &NodeMeshCombo, name: &str) -> (Vec<SubMesh>, Vec<[Vec3; 3]>) {
    let index = hull.nodes.iter().position(|node| node.name == name).expect(name);
    let to_ship = compute_nmc_world_transforms(hull)[index];
    let submeshes: Vec<SubMesh> =
        mesh.submeshes.iter().filter(|s| s.node_parent_index as usize == index).cloned().collect();
    let triangles = submeshes
        .iter()
        .flat_map(|s| mesh.indices[s.first_index as usize..(s.first_index + s.num_indices) as usize].chunks_exact(3))
        .map(|t| [t[0], t[1], t[2]].map(|i| to_ship.transform_point3(mesh.positions[i as usize].into())))
        .collect();
    (submeshes, triangles)
}

fn ship_box(triangles: &[[Vec3; 3]]) -> (Vec3, Vec3) {
    triangles.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
}

const HULL_NAMES: [&str; 5] = ["proxy", "Decal", "Text", "glass", "Panel"];

#[test]
fn a_part_comes_alone_with_its_decals_and_the_hull_materials() {
    let (mesh, hull) = repaired(vec![node("ship", None, [0.0, 5.0, 0.0])], &HULL_NAMES);
    let (submeshes, triangles) = drawn(&mesh, &hull, "Fin_Right");
    assert_eq!(submeshes.iter().map(|s| s.material_id).collect::<Vec<_>>(), [4, 2, 1]);
    assert!(submeshes.iter().all(|s| s.source_material_id == Some(s.material_id)));
    assert_eq!(triangles.len(), 6, "the fin and its two decals only");
    let (lo, hi) = ship_box(&triangles);
    assert!(lo.abs_diff_eq(Vec3::new(10.0, 20.0, 3.0), 1e-4), "{lo}");
    assert!(hi.abs_diff_eq(Vec3::new(14.0, 24.0, 3.01), 1e-4), "{hi}");
    assert_eq!(mesh.positions[..4], square(0.0, 0.0, 0.0, 1.0, 0, 0).positions[..], "the hull stays");
}

#[test]
fn a_mirrored_part_faces_outward_and_has_no_text() {
    let (mesh, hull) = repaired(vec![node("ship", None, [0.0; 3])], &HULL_NAMES);
    let (submeshes, triangles) = drawn(&mesh, &hull, "Fin_Left");
    assert_eq!(submeshes.iter().map(|s| s.material_id).collect::<Vec<_>>(), [4, 1]);
    let (lo, hi) = ship_box(&triangles);
    assert!(lo.abs_diff_eq(Vec3::new(-14.0, 20.0, 3.0), 1e-4) && hi.x == -10.0, "{lo} {hi}");
    assert!(triangles.iter().all(|[a, b, c]| (*b - *a).cross(*c - *a).z > 0.0));
}

#[test]
fn an_entry_the_data_no_longer_needs_or_fits_is_skipped() {
    let own = vec![node("ship", None, [0.0; 3]), node("fin_right", Some(0), [0.0; 3])];
    let (_, hull) = repaired(own, &HULL_NAMES);
    assert_eq!(hull.nodes.len(), 3, "only the mirrored part is new");
    let (mesh, hull) = repaired(vec![node("ship", None, [0.0; 3])], &["proxy"]);
    assert_eq!((mesh.submeshes.len(), hull.nodes.len()), (1, 1), "no material of that name");
}

#[test]
fn a_hull_is_found_with_or_without_the_data_folder() {
    assert!(same_path("Data/Ship/Hull.cga", "ship\\HULL.cga"));
    assert!(!same_path("Data/Ship/Hull.cga", "Data/Ship/dmg/Hull.cga"));
}

/// Live check of the checked-in entries: every part is found, in its box.
#[test]
#[ignore = "requires Data.p4k; set STARBREAKER_TEST_P4K"]
fn the_checked_in_entries_fit_the_live_game_data() {
    let path = std::env::var("STARBREAKER_TEST_P4K").expect("set STARBREAKER_TEST_P4K");
    let p4k = MappedP4k::open(std::path::Path::new(&path)).expect("open Data.p4k");
    let opts = super::super::ExportOptions { material_mode: super::super::MaterialMode::Colors, ..Default::default() };
    for entry in built_in().hulls {
        let (mut mesh, materials, _, nodes) = super::super::entity_export::load_single_mesh(
            &p4k, &entry.hull, "", &opts, &mut super::super::PngCache::new(), false,
        )
        .expect("load the hull");
        let (before, mut hull) = (mesh.clone(), nodes.expect("hull nodes"));
        add_missing_hull_parts(&p4k, &entry.hull, materials.as_ref(), &mut mesh, &mut hull);

        let count = before.submeshes.len();
        assert_eq!(mesh.positions[..before.positions.len()], before.positions[..]);
        assert_eq!(mesh.indices[..before.indices.len()], before.indices[..]);
        assert_eq!(mesh.tangents.is_some(), before.tangents.is_some());
        assert_eq!(mesh.submeshes[..count].iter().map(|s| s.material_id).collect::<Vec<_>>(),
            before.submeshes.iter().map(|s| s.material_id).collect::<Vec<_>>());

        let mut boxes: Vec<(&str, Vec3, Vec3)> =
            entry.parts.iter().map(|p| (p.name.as_str(), p.min.into(), p.max.into())).collect();
        for mirror in &entry.mirrored {
            let (_, lo, hi) = *boxes.iter().find(|(name, ..)| *name == mirror.of).expect("mirror source");
            boxes.push((&mirror.name, Vec3::new(-hi.x, lo.y, lo.z), Vec3::new(-lo.x, hi.y, hi.z)));
        }
        for (name, lo, hi) in boxes {
            let (submeshes, triangles) = drawn(&mesh, &hull, name);
            let (min, max) = ship_box(&triangles);
            println!("{name}: {} triangles, {min} to {max}", triangles.len());
            for submesh in &submeshes {
                println!("  {} x{}", submesh.material_name.as_deref().unwrap_or("?"), submesh.num_indices / 3);
            }
            assert!(min.abs_diff_eq(lo, DECAL_GAP_M) && max.abs_diff_eq(hi, DECAL_GAP_M), "{name}: {min} {max}");
        }
    }
}
