//! Tests of the raised sheets of `scene.blend` (`raised_sheets`), read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{ptr_at, BlendFile};

use super::tests_paint_table::{object_with, Properties};
use super::tests_scene_materials::{file, finished, instance, package_files, record, slot, slot_materials, GRAPH};
use super::tests_scene_state::passes;
use super::*;
use crate::types::SubMesh;

pub(super) const HULL: &str = "Data/Objects/hull.blend";
pub(super) const COPY: &str = "seat:stripe__raised_sheet";

/// A panel (slot 0) and a stripe at `height` above it (slot 1).
pub(super) fn hull(height: f32) -> Vec<u8> {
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

pub(super) fn object(name: &str, slots: [&str; 2]) -> LinkedMeshInstance {
    let id = |name: &str| if name == "hull" { 1 } else { 2 };
    LinkedMeshInstance {
        name: name.into(), source_object_name: name.into(), mesh_name: "Hull".into(), mesh_asset: HULL.into(), blend_path: format!("//../../{HULL}"),
        ..instance(slots.map(|name| slot(name, id(name))).to_vec())
    }
}

fn scene(height: f32, stripe: Value, objects: &[LinkedMeshInstance]) -> Vec<u8> {
    let mut files = package_files(GRAPH, vec![record("hull", 1), stripe]);
    files.push(file(HULL, hull(height)));
    write(&files, objects)
}

fn write(files: &[ExportedFile], objects: &[LinkedMeshInstance]) -> Vec<u8> {
    let refs = HashSet::from([(HULL.to_ascii_lowercase(), "Hull".to_string())]);
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", objects, &[], &HashMap::new(), &HashSet::new(), &refs, LARGE_HULL_DECAL_LIFT, None,
        Some(&package_files::PackageFiles::new(files, None, None, None)),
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

/// The other sheets keep their copies, and the pass has no mark (WOR-4285).
#[test]
fn a_stripe_that_is_not_finished_costs_only_its_own_copy() {
    let mut open = record("stripe", 2);
    open["record_key"] = json!("");
    let bytes = scene(0.006, open.clone(), &[object("Hull", ["hull", "stripe"])]);
    assert_eq!(passes(&bytes).get("raised_sheets"), None);
    assert!(finished(&bytes).iter().all(|name| !name.contains("raised")));
    assert_eq!(passes(&bytes)["projected_decals"], 1);
    let bytes = scene(0.006, open.clone(), &[object("Hull", ["hull", "stripe"]), object("Other", ["stripe", "hull"])]);
    assert_eq!((passes(&bytes).get("raised_sheets"), &slot_materials(&bytes)[1][1]), (None, &"seat:hull__raised_sheet".to_string()));
    // The panel under a sheet need not be finished.
    let bytes = scene(0.006, open, &[object("Hull", ["stripe", "hull"])]);
    assert_eq!(passes(&bytes)["raised_sheets"], 1);
    assert!(finished(&bytes).contains(&"seat:hull__raised_sheet".to_string()));
}

/// The hull with a stripe of its own in the paint `red`. That paint has another sidecar, so its panel is another material.
fn painted(stripe: Value, red: Value) -> Vec<u8> {
    const RED: &str = "Data/Objects/hull_red.materials.json";
    let mut files = package_files(GRAPH, vec![record("hull", 1), stripe]);
    files.retain(|file| file.relative_path != "Packages/Seat/scene.json");
    let mut panel = record("hull", 1);
    panel["blender_material_name"] = json!("seat:red hull");
    let paint = json!({"palette_id": "palette/red", "equipped": false, "parts": [], "exterior_material_sidecar": RED});
    files.extend([
        file(HULL, hull(0.006)),
        file("Packages/Seat/scene.json", json!({"root_entity": {"mesh_asset": HULL, "palette_id": null}}).to_string()),
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint]}).to_string()),
        file(RED, json!({"normalized_export_relative_path": RED, "submaterials": [panel, red]}).to_string()),
    ]);
    write(&files, &[object("Hull", ["hull", "stripe"])])
}

/// The stripe with another name, and in another family.
fn stripe(name: &str, family: &str) -> Value {
    let mut stripe = record("stripe", 2);
    stripe["blender_material_name"] = json!(name);
    stripe["shader_family"] = json!(family);
    stripe
}

fn sheets(bytes: &[u8]) -> (bool, [Vec<Option<String>>; 2], [Option<Vec<Option<String>>>; 2]) {
    let blend = BlendFile::parse(bytes).unwrap();
    let properties = Properties { blend: &blend };
    let root = object_with(&blend, "starbreaker_paints").unwrap();
    let header: Value = serde_json::from_str(&properties.text(&root, "starbreaker_paints").unwrap()).unwrap();
    let row = |name: &str, paint: usize| properties.row(&root, "starbreaker_paint_registry", "Hull", &format!("starbreaker_paint_{name}_{paint}"));
    (header["sheets"] == true, [0, 1].map(|paint| row("slots", paint).unwrap()), [0, 1].map(|paint| row("sheets", paint)))
}

#[test]
fn the_table_has_the_sheets_of_each_paint() {
    let some = |name: &str| Some(name.to_string());
    let (blue, red, nothing) = (stripe("seat:stripe", "Illum"), stripe("seat:red", "Illum"), stripe("seat:nothing", "NoDraw"));
    let rows = |own: &str, red: &str| [vec![some("seat:hull"), some(own)], vec![some("seat:red hull"), some(red)]];
    let (copy, red_copy) = (Some(vec![None, some(COPY)]), Some(vec![None, some("seat:red__raised_sheet")]));

    let bytes = painted(blue.clone(), red.clone());
    assert_eq!(sheets(&bytes), (true, rows("seat:stripe", "seat:red"), [copy.clone(), red_copy.clone()]));
    assert_eq!(slot_materials(&bytes), [["seat:hull", COPY]]);
    assert_eq!(finished(&bytes), ["seat:hull", "seat:red", "seat:red hull", "seat:red__raised_sheet", "seat:stripe", COPY], "the table keeps the originals");
    // Only one of the paints has a sheet.
    assert_eq!(sheets(&painted(blue, nothing.clone())), (true, rows("seat:stripe", "seat:nothing"), [copy, None]));
    let bytes = painted(nothing, red);
    assert_eq!(sheets(&bytes), (true, rows("seat:nothing", "seat:red"), [None, red_copy]));
    assert_eq!(slot_materials(&bytes), [["seat:hull", "seat:nothing"]]);
}

/// The other paints keep their sheets (WOR-4285). The add-on refuses the paint, whose slot is not finished.
#[test]
fn a_paint_whose_stripe_is_not_finished_costs_only_its_own_sheet() {
    let mut open = stripe("seat:red", "Illum");
    open["record_key"] = json!("");
    let bytes = painted(record("stripe", 2), open);
    assert_eq!(passes(&bytes).get("raised_sheets"), None);
    assert_eq!(slot_materials(&bytes), [["seat:hull", COPY]]);
    let (has_sheets, _, rows) = sheets(&bytes);
    assert_eq!((has_sheets, rows), (true, [Some(vec![None, Some(COPY.to_string())]), None]));
}
