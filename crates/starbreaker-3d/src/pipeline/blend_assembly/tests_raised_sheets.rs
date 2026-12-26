//! Tests of the raised sheets of `scene.blend` (`raised_sheets`), read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{ptr_at, BlendFile};

use super::tests_scene_materials::{file, finished, instance, package_files, record, slot, slot_materials, GRAPH};
use super::tests_scene_state::passes;
use super::*;
use crate::types::SubMesh;

const HULL: &str = "Data/Objects/hull.blend";
const COPY: &str = "seat:stripe__raised_sheet";

/// A panel (slot 0) and a stripe at `height` above it (slot 1).
fn hull(height: f32) -> Vec<u8> {
    let mut mesh = Mesh::empty();
    let square = |half: f32, z: f32| [[-half, -half, z], [half, -half, z], [half, half, z], [-half, half, z]];
    mesh.positions = [square(1.5, 0.0), square(0.2, height)].concat();
    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 8]);
    mesh.indices = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
    mesh.uvs = Some(vec![[0.0, 0.0]; 8]);
    let part = |place: u32| SubMesh {
        zone: None, material_name: Some(format!("own{place}")), material_id: place, source_material_id: None, first_index: 6 * place, num_indices: 6,
        first_vertex: 4 * place, num_vertices: 4, node_parent_index: 0,
    };
    mesh.submeshes = vec![part(0), part(1)];
    mesh_to_blend("Hull", &mesh, &None, None, None, &[], &[]).unwrap()
}

fn object(name: &str, slots: [&str; 2]) -> LinkedMeshInstance {
    let id = |name: &str| if name == "hull" { 1 } else { 2 };
    LinkedMeshInstance {
        name: name.into(), source_object_name: name.into(), mesh_name: "Hull".into(), mesh_asset: HULL.into(), blend_path: format!("//../../{HULL}"),
        ..instance(slots.map(|name| slot(name, id(name))).to_vec())
    }
}

fn scene(height: f32, stripe: Value, objects: &[LinkedMeshInstance]) -> Vec<u8> {
    let mut files = package_files(GRAPH, vec![record("hull", 1), stripe]);
    files.push(file(HULL, hull(height)));
    let refs = HashSet::from([(HULL.to_ascii_lowercase(), "Hull".to_string())]);
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", objects, &[], &HashMap::new(), &HashSet::new(), &refs, LARGE_HULL_DECAL_LIFT, None,
        Some(&package_files::PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
}

#[test]
fn a_stripe_above_the_panel_draws_a_copy_that_casts_no_shadow() {
    let bytes = scene(0.006, record("stripe", 2), &[object("Hull", ["hull", "stripe"])]);
    assert_eq!(passes(&bytes)["raised_sheets"], 1);
    assert_eq!(slot_materials(&bytes), [["seat:hull", COPY]]);
    assert_eq!(finished(&bytes), ["seat:hull", COPY], "no slot shows the original");
    let blend = BlendFile::parse(&bytes).unwrap();
    let hull = blend.ids(b"OB").find(|object| object.id_name() == "Hull").unwrap();
    assert_eq!(blend.block(ptr_at(hull.data, layout("Object").offset("matbits"))).unwrap().data[..2], [1, 1]);
    assert_eq!(blend.blocks().filter(|block| block.data == b"exporter:1\0").count(), 1, "the copy has no mark of the exporter");
    assert_eq!(blend.blocks().filter(|block| block.data == b"seat:stripe\0").count(), 1, "the copy names its material");
}

#[test]
fn a_part_that_is_no_sheet_keeps_its_material() {
    let high = scene(0.05, record("stripe", 2), &[object("Hull", ["hull", "stripe"])]);
    assert_eq!((passes(&high)["raised_sheets"].clone(), slot_materials(&high)), (json!(1), vec![vec!["seat:hull".to_string(), "seat:stripe".to_string()]]));
    // On the second object the panel has the material of the stripe.
    let both = scene(0.006, record("stripe", 2), &[object("Hull", ["hull", "stripe"]), object("Other", ["stripe", "hull"])]);
    assert_eq!(slot_materials(&both), [["seat:hull", COPY], ["seat:stripe", "seat:hull__raised_sheet"]]);
}

/// The file then has nothing of the pass, and no mark.
#[test]
fn a_stripe_that_the_add_on_builds_leaves_the_pass_to_it() {
    let mut open = record("stripe", 2);
    open["record_key"] = json!("");
    let bytes = scene(0.006, open.clone(), &[object("Hull", ["hull", "stripe"])]);
    assert_eq!(passes(&bytes).get("raised_sheets"), None);
    assert!(finished(&bytes).iter().all(|name| !name.contains("raised")));
    assert_eq!(passes(&bytes)["projected_decals"], 1);
    // The panel under a sheet can be of the add-on.
    let bytes = scene(0.006, open, &[object("Hull", ["stripe", "hull"])]);
    assert_eq!(passes(&bytes)["raised_sheets"], 1);
    assert!(finished(&bytes).contains(&"seat:hull__raised_sheet".to_string()));
}
