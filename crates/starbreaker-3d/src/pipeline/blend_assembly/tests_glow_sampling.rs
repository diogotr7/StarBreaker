//! Tests of the emission sampling of the materials that the later passes make from a glow (`glow_sampling`):
//! the relief decals over other objects, the projected decals and the raised sheets. Each copy is judged by
//! the faces that it has in the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{ptr_at, BlendFile};

use super::tests_paint_decals::{named, not_drawn};
use super::tests_projected_decals::{decal_file, projector};
use super::tests_relief_hosts::relief;
use super::tests_scene_materials::{file, instance, package_files, record, slot, GRAPH};
use super::tests_scene_state::{glow_files, passes};
use super::*;
use crate::types::SubMesh;

/// The part of the texture of [`glow_files`] that is lit, and all of it. A glow that shows all is mostly dark.
const LIT: f32 = 0.1;
const ALL: f32 = 1.0;
const PROJECTOR: &str = "projector_cabin_c3_o16";

/// A square around `center` that looks up, and how much of the width of the texture it shows.
struct Part {
    center: f32,
    half: f32,
    height: f32,
    shows: f32,
}

fn part(center: f32, half: f32, height: f32, shows: f32) -> Part {
    Part { center, half, height, shows }
}

/// A mesh with one slot for each part.
fn mesh(parts: &[Part]) -> Mesh {
    let mut mesh = Mesh::empty();
    let mut uvs = Vec::new();
    for (place, Part { center, half, height, shows }) in (0u32..).zip(parts) {
        mesh.positions.extend([[-half, -half], [*half, -half], [*half, *half], [-half, *half]].map(|[x, y]| [center + x, y, *height]));
        uvs.extend([[0.0, 0.0], [*shows, 0.0], [*shows, 1.0], [0.0, 1.0]]);
        mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|corner| 4 * place + corner));
        mesh.submeshes.push(SubMesh {
            zone: None, material_name: Some(format!("own{place}")), material_id: place, source_material_id: None, first_index: 6 * place,
            num_indices: 6, first_vertex: 4 * place, num_vertices: 4, node_parent_index: 0,
        });
    }
    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; mesh.positions.len()]);
    mesh.uvs = Some(uvs);
    mesh
}

/// The scene file of a cabin with these objects: the name, the parts and the material of each. Each material glows.
/// `change` edits the files of the package.
fn cabin(records: Vec<Value>, objects: &[(&str, Vec<Part>, Vec<&str>)], projectors: Vec<Value>, change: impl Fn(&mut Vec<ExportedFile>)) -> Vec<u8> {
    let index = |name: &str| records.iter().find(|record| record["submaterial_name"] == name).unwrap()["index"].as_u64().unwrap() as u32;
    let asset = |name: &str| format!("Data/Objects/{name}.blend");
    let instances: Vec<_> = (0..)
        .zip(objects)
        .map(|(id, (name, _, slots))| LinkedMeshInstance {
            scene_instance_id: id, name: name.to_string(), source_object_name: name.to_string(), mesh_name: name.to_string(), mesh_asset: asset(name),
            blend_path: format!("//../../{}", asset(name)), parent_empty_name: Some("interior_cabin_000".into()), is_interior: true,
            ..instance(slots.iter().map(|name| slot(name, index(name))).collect())
        })
        .collect();
    let scene = json!({"root_entity": {"palette_id": null}, "interiors": [{"name": "cabin", "parent_entity_name": null, "projectors": projectors, "lights": []}]});
    let mut files = package_files(GRAPH, records);
    glow_files(&mut files);
    files.retain(|file| file.relative_path != "Packages/Seat/scene.json");
    files.extend([file("Packages/Seat/scene.json", scene.to_string()), decal_file()]);
    files.extend(objects.iter().map(|(name, parts, _)| file(&asset(name), mesh_to_blend(name, &mesh(parts), &None, None, None, &[], &[]).unwrap())));
    change(&mut files);
    let normals = objects.iter().map(|(name, ..)| (asset(name).to_ascii_lowercase(), name.to_string())).collect();
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", &instances, &[], &HashMap::new(), &HashSet::new(), &normals, LARGE_HULL_DECAL_LIFT, None,
        Some(&package_files::PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
}

fn solid(name: &str, index: u32) -> Value {
    let mut record = record(name, index);
    record["shader_family"] = json!("HardSurface");
    record
}

/// The material with this name, else the one whose name starts with it, is a mesh light: it has no setting of Cycles.
fn is_light(bytes: &[u8], start: &str) -> bool {
    let blend = BlendFile::parse(bytes).unwrap();
    let names: Vec<_> = blend.ids(b"MA").map(|material| material.id_name().to_string()).collect();
    let named = blend.ids(b"MA").find(|material| material.id_name() == start);
    let material = named.or_else(|| blend.ids(b"MA").find(|material| material.id_name().starts_with(start))).unwrap_or_else(|| panic!("no {start} in {names:?}"));
    ptr_at(material.data, layout("Material").offset("id.system_properties")) == 0
}

#[test]
fn a_relief_over_a_glow_of_another_object_has_the_sampling_of_its_own_faces() {
    for (shows, expected) in [(LIT, true), (ALL, false)] {
        let objects = [("Hull", vec![part(0.5, 1.5, 0.0, ALL)], vec!["hull"]), ("Decal", vec![part(0.5, 0.5, 0.0005, shows)], vec!["relief"])];
        let bytes = cabin(vec![solid("hull", 1), relief()], &objects, Vec::new(), |_| {});
        assert_eq!(passes(&bytes)["pom_foreign_hosts"], 1);
        assert_eq!(is_light(&bytes, "seat:relief__host_relief_"), expected, "the decal shows {shows} of the texture");
        assert!(!is_light(&bytes, "seat:hull"));
        assert_eq!(passes(&bytes)["game_match"], 1);
    }
}

#[test]
fn a_projected_decal_on_a_glow_has_the_sampling_of_the_part_that_it_covers() {
    for (x, expected) in [(-1.35, true), (0.0, false)] {
        let mut box_at_x = projector(16, json!(0.1));
        box_at_x["authored"]["position"] = json!([x, 0.0, 0.0]);
        let bytes = cabin(vec![record("hull", 1)], &[("Hull", vec![part(0.0, 1.5, 0.0, ALL)], vec!["hull"])], vec![box_at_x], |_| {});
        assert_eq!(passes(&bytes)["projected_decals"], 1);
        assert_eq!(is_light(&bytes, &format!("seat:hull + {PROJECTOR}")), expected, "the decal is at {x}");
        assert_eq!(passes(&bytes)["game_match"], 1);
    }
}

/// The panel is mostly dark and the stripe above it is lit, in the object and in the decal mesh on it.
#[test]
fn a_raised_sheet_with_a_glow_has_the_sampling_of_its_own_faces() {
    let parts = || vec![part(0.0, 1.5, 0.0, ALL), part(0.0, 0.2, 0.006, LIT)];
    let objects = [("Hull", parts(), vec!["hull", "stripe"]), ("Other", parts(), vec!["stripe", "hull"])];
    let bytes = cabin(vec![record("hull", 1), record("stripe", 2)], &objects, vec![projector(16, json!(1.0))], |_| {});
    assert_eq!(passes(&bytes)["raised_sheets"], 1);
    for (name, expected) in [
        ("seat:stripe__raised_sheet", true), ("seat:hull__raised_sheet", true),
        (&*format!("seat:stripe + {PROJECTOR}__raised_sheet"), true), (&*format!("seat:hull + {PROJECTOR}__raised_sheet"), true),
    ] {
        assert_eq!(is_light(&bytes, name), expected, "{name}");
    }
    // Only the panels show the originals.
    let blend = BlendFile::parse(&bytes).unwrap();
    for name in ["seat:hull".to_string(), "seat:stripe".to_string(), format!("seat:hull + {PROJECTOR}"), format!("seat:stripe + {PROJECTOR}")] {
        let material = blend.ids(b"MA").find(|material| material.id_name() == name).expect("the material");
        assert_ne!(ptr_at(material.data, layout("Material").offset("id.system_properties")), 0, "{name}");
    }
    assert_eq!(passes(&bytes)["game_match"], 1);
}

/// The cabin of one lit hull, which has a material file of its own in the paint `red`.
fn painted_cabin(hull: Value, red: Value) -> Vec<u8> {
    const RED: &str = "Data/Objects/hull_red.materials.json";
    let paint = json!({"palette_id": "palette/red", "equipped": false, "parts": [], "exterior_material_sidecar": RED});
    cabin(vec![hull], &[("Hull", vec![part(0.0, 1.5, 0.0, LIT)], vec!["hull"])], vec![projector(16, json!(1.0))], |files| {
        let scene = files.iter_mut().find(|file| file.relative_path == "Packages/Seat/scene.json").unwrap();
        let mut value: Value = serde_json::from_slice(&scene.bytes).unwrap();
        value["root_entity"]["mesh_asset"] = json!("Data/Objects/Hull.blend");
        scene.bytes = value.to_string().into_bytes();
        files.extend([
            file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint.clone()]}).to_string()),
            file(RED, json!({"normalized_export_relative_path": RED, "submaterials": [red.clone()]}).to_string()),
        ]);
    })
}

/// As the add-on: it looks at every object, also at a decal that the paint hides, and a glow in no slot has no faces.
#[test]
fn a_glow_of_another_paint_is_a_mesh_light_only_when_a_hidden_decal_draws_it() {
    let decal = |name: &str| format!("{name} + {PROJECTOR}");
    let bytes = painted_cabin(record("hull", 1), named("seat:red hull"));
    for (name, expected) in [("seat:hull".to_string(), true), (decal("seat:hull"), true), ("seat:red hull".to_string(), false), (decal("seat:red hull"), false)] {
        assert_eq!(is_light(&bytes, &name), expected, "{name}");
    }
    assert_eq!(passes(&bytes)["game_match"], 1);

    let bytes = painted_cabin(not_drawn(), named("seat:red hull"));
    assert_eq!([is_light(&bytes, "seat:red hull"), is_light(&bytes, &decal("seat:red hull"))], [false, true]);
    assert_eq!(passes(&bytes)["game_match"], 1);
}

/// Two objects share a mesh, and each has a material of its own in the same slot: both materials have the faces of the mesh.
#[test]
fn each_material_in_a_slot_of_a_shared_mesh_has_the_faces_of_the_slot() {
    for (shows, expected) in [(LIT, true), (ALL, false)] {
        let panel = |material| ("Hull", vec![part(0.0, 1.5, 0.0, shows)], vec![material]);
        let bytes = cabin(vec![record("hull", 1), record("stripe", 2)], &[panel("hull"), panel("stripe")], Vec::new(), |_| {});
        assert_eq!([is_light(&bytes, "seat:hull"), is_light(&bytes, "seat:stripe")], [expected; 2], "the panels show {shows} of the texture");
        assert_eq!(passes(&bytes)["game_match"], 1);
    }
}

/// The other passes are done, and only this one stays for the add-on.
#[test]
fn a_copy_whose_glow_cannot_be_read_leaves_the_game_match_pass_open() {
    let unreadable = |files: &mut Vec<ExportedFile>| files.iter_mut().find(|file| file.relative_path == "Data/Colour.png").unwrap().bytes.clear();
    let bytes = cabin(vec![solid("hull", 1)], &[("Hull", vec![part(0.0, 1.5, 0.0, ALL)], vec!["hull"])], Vec::new(), unreadable);
    assert_eq!((passes(&bytes)["projected_decals"].clone(), passes(&bytes).get("game_match")), (json!(1), None));
    assert!(is_light(&bytes, "seat:hull"), "no material has a setting");
}
