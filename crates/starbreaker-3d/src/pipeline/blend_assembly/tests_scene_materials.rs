//! Tests of the finished materials (`scene_materials`): which slots get one, and what the
//! add-on reads of it. The graph is the hand-made one of `starbreaker-nodes`.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{ptr_at, BlendFile};

use super::scene_materials::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::*;

const GRAPH: &str = include_str!("../../../../starbreaker-nodes/tests/fixtures/two_stages.json");
const VARIANT: &str = "0123456789abcdef0123456789abcdef";
const SIDECAR: &str = "Data/Objects/seat.materials.json";
const TEXTURES: [&str; 4] = ["Mask", "Colour", "Bumps", "Table"];

fn record(name: &str, index: u32) -> Value {
    let textures: serde_json::Map<_, _> = TEXTURES.iter().map(|t| (t.to_string(), json!(format!("Data/{t}.png")))).collect();
    json!({
        "submaterial_name": name, "blender_material_name": format!("seat:{name}"), "index": index, "record_key": format!("key {name}"),
        "shader_family": "Illum", "activation_state": {"state": "active", "reason": "visible"},
        "alpha_config": {"cull_back": true},
        "decoded_feature_flags": {"has_decal": false, "has_stencil_map": false, "has_parallax_occlusion_mapping": false},
        "shader_graph": {"variant_key": VARIANT, "values": {"Tint": [0.25, 0.5, 1.0], "Tiling": 4.0}, "textures": textures},
    })
}

/// A slot as `blend_material_slots` names it, at place `id` of its mesh.
fn slot(name: &str, id: u32) -> BlendMaterialSlot {
    slot_at(name, id, id)
}

fn slot_at(name: &str, id: u32, place: u32) -> BlendMaterialSlot {
    BlendMaterialSlot { name: material_slot_name("seat", name, place), source_id: Some(id) }
}

fn file(path: &str, bytes: impl Into<Vec<u8>>) -> ExportedFile {
    ExportedFile { relative_path: path.to_string(), bytes: bytes.into(), kind: ExportedFileKind::PackageManifest }
}

/// The scene file of a package with these records and objects.
fn scene_blend(records: Vec<Value>, instances: &[LinkedMeshInstance]) -> Vec<u8> {
    let mut files = vec![
        file("Packages/Seat/scene.json", json!({"root_entity": {"palette_id": null}}).to_string()),
        file("Packages/Seat/palettes.json", json!({"palettes": [
            {"id": "palette/blue"}, {"id": "palette/neutral", "role": "no_palette_default"},
        ]}).to_string()),
        file(SIDECAR, json!({"normalized_export_relative_path": SIDECAR, "submaterials": records}).to_string()),
        file(&format!("Data/ShaderGraphs/{VARIANT}.json"), GRAPH),
    ];
    files.extend(TEXTURES.map(|texture| file(&format!("Data/{texture}.png"), Vec::new())));
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(&files, None, None)),
    )
    .unwrap()
}

fn instance(slots: Vec<BlendMaterialSlot>) -> LinkedMeshInstance {
    LinkedMeshInstance { material_slots: slots, material_sidecar: Some(SIDECAR.to_string()), ..scene_instance() }
}

/// The names of the materials that have a node tree.
fn finished(bytes: &[u8]) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let tree = layout("Material").offset("nodetree");
    let mut names: Vec<String> = blend.ids(b"MA").filter(|block| ptr_at(block.data, tree) != 0).map(|block| block.id_name().to_string()).collect();
    names.sort();
    names
}

/// The texts of the file that hold `part`: the string properties are blocks of their own.
fn text_with(bytes: &[u8], part: &str) -> Option<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let found = blend.blocks().find_map(|block| {
        let text = std::str::from_utf8(block.data.strip_suffix(&[0])?).ok()?;
        (&block.code[..4] == b"DATA" && text.contains(part)).then(|| text.to_string())
    });
    found
}

#[test]
fn a_plain_surface_is_finished_and_a_decal_stays_for_the_add_on() {
    let mut decal = record("decal", 3);
    decal["decoded_feature_flags"]["has_decal"] = json!(true);
    let bytes = scene_blend(vec![record("leather", 1), decal], &[instance(vec![slot("leather", 1), slot("decal", 3)])]);
    assert_eq!(finished(&bytes), ["seat:leather"]);

    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(blend.ids(b"MA").count(), 2, "the decal keeps its placeholder");
    let groups: Vec<_> = blend.ids(b"NT").map(|block| block.id_name().to_string()).collect();
    for group in ["SB Test 01234567 [1/2]", "SB Test 01234567 [2/2]", "SB To Principled Standard", "StarBreaker Runtime Backface Cull"] {
        assert!(groups.iter().any(|name| name == group), "{group} is not in {groups:?}");
    }
    assert_eq!(blend.ids(b"IM").count(), TEXTURES.len());
    assert!(text_with(&bytes, "//../../Data/Mask.png").is_none(), "a path is in the image");

    assert_eq!(text_with(&bytes, "exporter:").as_deref(), Some("exporter:1"));
    assert_eq!(text_with(&bytes, "\"passes\"").as_deref(), Some(r#"{"passes": {}, "schema": 1}"#));
    let scopes: Value = serde_json::from_str(&text_with(&bytes, "{\"palette/neutral\"").unwrap()).unwrap();
    let scope = scopes["palette/neutral"].as_str().unwrap();
    assert_eq!(
        text_with(&bytes, "runtime_material_"),
        Some(format!("runtime_material_v15|{SIDECAR}|1|key leather|{scope}"))
    );
}

/// The add-on adds the materials that it builds to these counts (`with_exporter_report`).
#[test]
fn the_package_root_counts_the_finished_materials() {
    let records = vec![record("leather", 1), record("steel", 2)];
    let bytes = scene_blend(records, &[instance(vec![slot("leather", 1), slot("steel", 2)])]);
    assert_eq!(
        text_with(&bytes, "\"translated\"").as_deref(),
        Some(r#"{"fallbacks": [], "missing_data": {}, "missing_data_examples": {}, "translated": 2}"#)
    );
}

#[test]
fn a_file_with_no_finished_material_has_no_mark() {
    let mut inactive = record("leather", 1);
    inactive["activation_state"]["state"] = json!("inactive");
    let bytes = scene_blend(vec![inactive], &[instance(vec![slot("leather", 1)])]);
    assert!(finished(&bytes).is_empty());
    assert_eq!(text_with(&bytes, "\"passes\""), None);
}

#[test]
fn a_slot_that_needs_a_later_step_is_not_finished() {
    let change = |path: &str, value: Value| {
        let mut record = record("leather", 1);
        *record.pointer_mut(path).unwrap() = value;
        finished(&scene_blend(vec![record], &[instance(vec![slot("leather", 1)])]))
    };
    assert_eq!(change("/index", json!(1)), ["seat:leather"]);
    for (path, value) in [
        ("/index", json!(2)),
        ("/blender_material_name", json!("")),
        ("/record_key", json!("")),
        ("/shader_family", json!("GlassPBR")),
        ("/decoded_feature_flags/has_stencil_map", json!(true)),
        ("/shader_graph/variant_key", json!("another")),
        ("/shader_graph/values/Tiling", json!([1.0, 2.0, 3.0])),
        ("/shader_graph/textures/Mask", json!("$RenderToTexture")),
    ] {
        assert!(change(path, value.clone()).is_empty(), "{path} = {value}");
    }
}

/// The place of a material in its mesh is a part of the slot name, so two meshes can name the
/// slots of one record differently. The add-on makes one material of them.
#[test]
fn slots_of_one_record_share_one_material() {
    let second = LinkedMeshInstance { name: "Second".into(), ..instance(vec![slot_at("leather", 1, 5)]) };
    let bytes = scene_blend(vec![record("leather", 1)], &[instance(vec![slot("leather", 1)]), second]);
    assert_eq!(finished(&bytes), ["seat:leather"]);
    assert_eq!(BlendFile::parse(&bytes).unwrap().ids(b"MA").count(), 1);
}

/// One placeholder cannot become two materials.
#[test]
fn a_slot_name_with_two_records_stays_for_the_add_on() {
    let second = LinkedMeshInstance { name: "Second".into(), ..instance(vec![slot_at("leather", 2, 1)]) };
    let records = vec![record("leather", 1), record("cloth", 2)];
    assert!(finished(&scene_blend(records, &[instance(vec![slot("leather", 1)]), second])).is_empty());
}

/// Slots of one record share a datablock, so they must want the same material.
#[test]
fn objects_that_want_different_materials_leave_the_name_to_the_add_on() {
    let records = || vec![record("leather", 1)];
    let one = instance(vec![slot("leather", 1)]);
    let same = LinkedMeshInstance { name: "Second".into(), ..one.clone() };
    assert_eq!(finished(&scene_blend(records(), &[one.clone(), same.clone()])), ["seat:leather"]);
    let blue = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..same.clone() };
    assert!(finished(&scene_blend(records(), &[one.clone(), blue])).is_empty());
    let screen = LinkedMeshInstance { ui_bindings: vec![json!({})], ..same };
    assert!(finished(&scene_blend(records(), &[one, screen])).is_empty());
}
