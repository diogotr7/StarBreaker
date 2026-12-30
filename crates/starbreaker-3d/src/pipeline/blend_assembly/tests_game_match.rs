//! Tests of the materials of the Game match lighting mode in `scene.blend` (`game_match`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, ptr_at, BlendFile, Block};

use super::package_files::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::tests_paint_table::registry_group;
use super::tests_scene_materials::{file, text_with};
use super::tests_scene_state::{every_pass, passes};
use super::*;

const CUBE: &str = "Data/Ships/room_cm.exr";
const DIFFUSE_CUBE: &str = "Data/Ships/room_cm_diff.exr";
/// In another folder, with the name of `CUBE`.
const OTHER_CUBE: &str = "Data/Ships/hall/room_cm.exr";
const OTHER_DIFFUSE_CUBE: &str = "Data/Ships/hall/room_cm_diff.exr";

fn probe(name: &str, x: f64, priority: u32) -> Value {
    json!({
        "name": name, "entity_id": format!("id of {name}"), "position": [x, 0.0, 0.0], "rotation": [1.0, 0.0, 0.0, 0.0],
        "box_size_m": [2.0, 2.0, 2.0], "active": true, "runtime": false, "global": false, "sort_priority": priority,
        "attenuation_falloff_max": 0.25, "intensity": 2.0, "color": [1.0, 1.0, 1.0], "specular_multiplier": 1.0,
        "specular_cube": CUBE, "diffuse_cube": DIFFUSE_CUBE, "cube_layout": "dds_faces_stacked_y",
    })
}

fn fog(name: &str, x: f64) -> Value {
    json!({
        "name": name, "entity_id": format!("id of {name}"), "position": [x, 0.0, 0.0], "rotation": [1.0, 0.0, 0.0, 0.0],
        "params": {"active": true, "volumeType": 1, "size": {"x": 1.0, "y": 1.0, "z": 1.0}, "color": {"r": 0.5, "g": 0.5, "b": 0.5}, "globalDensity": 1.0},
    })
}

fn ambient(x: f64) -> Value {
    json!({
        "name": "glow", "light_type": "Ambient", "position": [x, 0.0, 0.0], "radius": 3.0, "active_state": "on",
        "states": {"on": {"intensity_raw": 1.0, "color": [2.0, 1.0, 1.0]}},
    })
}

fn cube() -> Vec<u8> {
    crate::decomposed::float_rgb_to_exr(2, 12, &[0.5; 72], true).unwrap()
}

/// The scene of one room, with a seat in it.
fn write(room: Value, cubes: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut interior = json!({"name": "cabin", "parent_entity_name": null});
    interior.as_object_mut().unwrap().extend(room.as_object().unwrap().clone());
    let scene = json!({"root_entity": {"entity_name": "Ship", "palette_id": null}, "children": [], "interiors": [interior]});
    let mut files = vec![
        file("Packages/Ship/scene.json", scene.to_string()),
        file("Packages/Ship/palettes.json", json!({"palettes": []}).to_string()),
    ];
    files.extend(cubes.iter().map(|(path, bytes)| file(path, bytes.clone())));
    let seat = LinkedMeshInstance { parent_empty_name: Some("interior_cabin_000".into()), is_interior: true, ..scene_instance() };
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Ship", "Ship", &[seat], &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
}

fn table(bytes: &[u8]) -> Option<Value> {
    text_with(bytes, "\"fog_volumes\": [").map(|text| serde_json::from_str(&text).unwrap())
}

fn names(bytes: &[u8], code: &'static [u8; 2]) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let mut names: Vec<_> = blend.ids(code).map(|block| block.id_name().to_string()).filter(|name| name.starts_with("SB ")).collect();
    names.sort();
    names
}

fn property_name(property: &Block) -> String {
    cstr(property.data, layout("IDProperty").offset("name"), 64).to_string()
}

/// The names of the materials that the registry of the package root points at.
fn registry(bytes: &[u8]) -> Vec<(String, String)> {
    let blend = BlendFile::parse(bytes).unwrap();
    let root = blend.ids(b"OB").find(|object| object.id_name() == "StarBreaker Ship").unwrap();
    let properties = blend.block(ptr_at(root.data, layout("Object").offset("id.properties"))).unwrap();
    let members = |group: Block| blend.list(group.data, layout("IDProperty").offset("data.group"));
    let registry = members(properties).into_iter().find(|property| property_name(property) == "starbreaker_game_match_registry").unwrap();
    let target = |property: &Block| blend.block(ptr_at(property.data, layout("IDProperty").offset("data.pointer"))).unwrap().id_name().to_string();
    members(registry_group(&blend, &registry)).iter().map(|property| (property_name(property), target(property))).collect()
}

fn node_types(bytes: &[u8], material: &str) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let material = blend.ids(b"MA").find(|block| block.id_name() == material).unwrap();
    let tree = blend.block(ptr_at(material.data, layout("Material").offset("nodetree"))).unwrap();
    let nodes = blend.list(tree.data, layout("bNodeTree").offset("nodes"));
    nodes.iter().map(|node| cstr(node.data, layout("bNode").offset("idname"), 64).to_string()).collect()
}

fn count(types: &[String], wanted: &str) -> usize {
    types.iter().filter(|name| *name == wanted).count()
}

#[test]
fn the_file_has_a_table_of_the_materials_that_no_object_uses() {
    let room = json!({
        "environment_probes": [probe("back", 1.75, 0), probe("front", 0.0, 5), probe("far", 50.0, 0)],
        "fog_volumes": [fog("mist", 0.0), fog("dry", 20.0)],
        "lights": [ambient(3.0)],
    });
    let bytes = write(room, &[(CUBE, cube()), (DIFFUSE_CUBE, cube())]);
    // The probe with the highest priority is first. The fog is from -0.5 to 0.5, so of the two near
    // boxes only the front one reaches it. No probe reaches the other fog.
    let mut table = table(&bytes).unwrap();
    let places = table.as_object_mut().unwrap().remove("places").unwrap();
    assert_eq!((places.as_array().unwrap().len(), &places[0][0]), (1, &json!(0)), "one interior: {places}");
    assert_eq!(places[0][1].as_array().unwrap().len(), 12);
    assert_eq!(table, json!({
        "schema": 2, "moves_with_ship": true, "environment_probes": [["0:id of front", 0], ["0:id of back", 1], ["0:id of far", 2]], "fog_volumes": [["0:id of mist", 3]],
    }));
    let wanted = ["SB Env Probe Fill front", "SB Env Probe Fill back", "SB Env Probe Fill far", "SB Fog Volume mist.001"];
    assert_eq!(registry(&bytes), (0..).zip(wanted).map(|(number, name): (usize, _)| (number.to_string(), name.to_string())).collect::<Vec<_>>());
    assert_eq!(names(&bytes, b"IM"), [
        "SB Env Probe room_cm probe_axes diffuse", "SB Env Probe room_cm probe_axes specular", "SB Env Probe room_cm_diff probe_axes fog",
    ]);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert!(!blend.ids(b"OB").any(|object| object.id_name().starts_with("env_probe")), "the Realistic mode has no box");
    assert_eq!(passes(&bytes), every_pass());

    // The two near boxes overlap, and the light reaches both and not the far one.
    for (material, probes, lights) in [("front", 2, 1), ("back", 2, 1), ("far", 1, 0)] {
        let types = node_types(&bytes, &format!("SB Env Probe Fill {material}"));
        assert_eq!((count(&types, "ShaderNodeTexEnvironment"), count(&types, "ShaderNodeMapping")), (2 * probes, 2 * (probes - 1)), "{material}");
        // Two for the ray, twelve for a probe and one to add it to the probes before it, eight for a light
        // and one for the ray of all lights.
        assert_eq!(count(&types, "ShaderNodeVectorMath"), 2 + 12 * probes + (probes - 1) + 8 * lights + lights.min(1), "{material}");
    }
    assert_eq!(count(&node_types(&bytes, "SB Fog Volume mist.001"), "ShaderNodeTexEnvironment"), 1);
    assert_eq!(count(&node_types(&bytes, "SB Fog Volume mist"), "ShaderNodeTexEnvironment"), 0);
}

#[test]
fn two_cubes_with_one_file_name_have_an_image_each() {
    let mut other = probe("hall", 50.0, 0);
    other["specular_cube"] = json!(OTHER_CUBE);
    let bytes = write(json!({"environment_probes": [probe("room", 0.0, 0), other]}), &[(CUBE, cube()), (OTHER_CUBE, cube())]);
    assert_eq!(names(&bytes, b"IM"), [
        "SB Env Probe room_cm probe_axes diffuse", "SB Env Probe room_cm probe_axes diffuse.001",
        "SB Env Probe room_cm probe_axes specular", "SB Env Probe room_cm probe_axes specular.001",
    ]);
}

#[test]
fn a_probe_that_the_add_on_does_not_draw_has_no_material() {
    for (field, value) in [
        ("active", json!(false)), ("runtime", json!(true)), ("specular_cube", json!(null)), ("specular_cube", json!("Data/missing.exr")),
        ("cube_layout", json!("other")), ("box_size_m", json!([1.0, 0.0, 1.0])),
    ] {
        let mut skipped = probe("skipped", 0.0, 0);
        skipped[field] = value;
        let bytes = write(json!({"environment_probes": [skipped, probe("drawn", 0.0, 0)]}), &[(CUBE, cube())]);
        assert_eq!(table(&bytes).unwrap()["environment_probes"], json!([["0:id of drawn", 0]]), "{field}");
    }
}

/// The steps with a part that the exporter could not make (`UNFINISHED` in the add-on).
fn unfinished(bytes: &[u8]) -> Value {
    serde_json::from_str::<Value>(&text_with(bytes, "\"passes\"").unwrap()).unwrap()["unfinished"].clone()
}

/// The other probes and the other fog volumes keep their materials (WOR-4285). The passes have their marks, which are
/// for the Realistic mode, so the root says what is lost.
#[test]
fn a_cube_that_cannot_be_read_costs_only_its_probe() {
    let mut broken = probe("broken", 0.0, 9);
    (broken["specular_cube"], broken["diffuse_cube"]) = (json!(OTHER_CUBE), json!(OTHER_DIFFUSE_CUBE));
    let mut hall = probe("hall", 50.0, 0);
    hall["diffuse_cube"] = json!(OTHER_DIFFUSE_CUBE);
    let room = json!({
        "environment_probes": [broken, probe("front", 0.0, 0), hall],
        "fog_volumes": [fog("mist", 0.0), fog("hall mist", 50.0)],
    });
    let bad = || b"no image".to_vec();
    let cubes = [(CUBE, cube()), (DIFFUSE_CUBE, cube()), (OTHER_CUBE, bad()), (OTHER_DIFFUSE_CUBE, bad())];
    let (bytes, warnings) = crate::test_log::warnings_of(|| write(room, &cubes));
    let table = table(&bytes).unwrap();
    assert_eq!(table["environment_probes"], json!([["0:id of front", 0], ["0:id of hall", 1]]));
    assert_eq!(table["fog_volumes"], json!([["0:id of mist", 2]]), "only the broken probe reaches the other fog");
    let count_of = |material: &str| count(&node_types(&bytes, material), "ShaderNodeTexEnvironment");
    assert_eq!((count_of("SB Env Probe Fill front"), count_of("SB Fog Volume mist.001")), (2, 1), "without the broken probe");
    assert_eq!((passes(&bytes), unfinished(&bytes)), (every_pass(), json!(["environment_probes", "fog_volumes"])));
    for lost in ["broken", "hall mist"] {
        assert!(warnings.iter().any(|warning| warning.contains("Game match") && warning.contains(lost)), "{lost}: {warnings:?}");
    }
    assert_eq!(unfinished(&write(json!({"environment_probes": [probe("front", 0.0, 0)]}), &cubes)), Value::Null);
}

/// With no material left, the file has no table, and the root still says what is lost.
#[test]
fn a_file_with_no_material_for_the_mode_has_no_table() {
    let room = json!({"environment_probes": [probe("front", 0.0, 0)], "fog_volumes": [fog("mist", 0.0)]});
    let bytes = write(room, &[(CUBE, b"no image".to_vec()), (DIFFUSE_CUBE, b"no image".to_vec())]);
    assert_eq!((table(&bytes), unfinished(&bytes)), (None, json!(["environment_probes", "fog_volumes"])));
    assert_eq!((names(&bytes, b"MA"), names(&bytes, b"IM")), (vec!["SB Fog Volume mist".to_string()], vec![]));
}
