//! Tests of the finished materials (`scene_materials`): which slots get one, and what the
//! add-on reads of it. The graph is the hand-made one of `starbreaker-nodes`.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{ptr_at, BlendFile};

use super::package_files::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::*;

pub(super) const GRAPH: &str = include_str!("../../../../starbreaker-nodes/tests/fixtures/two_stages.json");
pub(super) const VARIANT: &str = "0123456789abcdef0123456789abcdef";
pub(super) const SIDECAR: &str = "Data/Objects/seat.materials.json";
pub(super) const TEXTURES: [&str; 4] = ["Mask", "Colour", "Bumps", "Table"];

pub(super) fn record(name: &str, index: u32) -> Value {
    let textures: serde_json::Map<_, _> = TEXTURES.iter().map(|t| (t.to_string(), json!(format!("Data/{t}.png")))).collect();
    json!({
        "submaterial_name": name, "blender_material_name": format!("seat:{name}"), "index": index, "record_key": format!("key {name}"),
        "shader_family": "Illum", "activation_state": {"state": "active", "reason": "visible"},
        "alpha_config": {"cull_back": true},
        "texture_slots": [{"role": "base_color"}],
        "decoded_feature_flags": {"has_decal": false, "has_stencil_map": false, "has_parallax_occlusion_mapping": false},
        "shader_graph": {"variant_key": VARIANT, "values": {"Tint": [0.25, 0.5, 1.0], "Tiling": 4.0}, "textures": textures},
    })
}

/// A slot as `blend_material_slots` names it, at place `id` of its mesh.
pub(super) fn slot(name: &str, id: u32) -> BlendMaterialSlot {
    slot_at(name, id, id)
}

fn slot_at(name: &str, id: u32, place: u32) -> BlendMaterialSlot {
    BlendMaterialSlot { name: material_slot_name("seat", name, place), source_id: Some(id) }
}

pub(super) fn file(path: &str, bytes: impl Into<Vec<u8>>) -> ExportedFile {
    ExportedFile { relative_path: path.to_string(), bytes: bytes.into(), kind: ExportedFileKind::PackageManifest }
}

/// The scene file of a package with these records and objects.
fn scene_blend(records: Vec<Value>, instances: &[LinkedMeshInstance]) -> Vec<u8> {
    write_scene(&package_files(records), instances, None)
}

pub(super) fn package_files(records: Vec<Value>) -> Vec<ExportedFile> {
    let mut files = vec![
        file("Packages/Seat/scene.json", json!({"root_entity": {"palette_id": null}}).to_string()),
        file("Packages/Seat/palettes.json", json!({"palettes": [
            {"id": "palette/blue"}, {"id": "palette/neutral", "role": "no_palette_default"},
        ]}).to_string()),
        file(SIDECAR, json!({"normalized_export_relative_path": SIDECAR, "submaterials": records}).to_string()),
        file(&format!("Data/ShaderGraphs/{VARIANT}.json"), GRAPH),
    ];
    files.extend(TEXTURES.map(|texture| file(&format!("Data/{texture}.png"), Vec::new())));
    files
}

fn write_scene(files: &[ExportedFile], instances: &[LinkedMeshInstance], export_root: Option<&std::path::Path>) -> Vec<u8> {
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(files, None, None, export_root)),
    )
    .unwrap()
}

pub(super) fn instance(slots: Vec<BlendMaterialSlot>) -> LinkedMeshInstance {
    LinkedMeshInstance { material_slots: slots, material_sidecar: Some(SIDECAR.to_string()), ..scene_instance() }
}

/// The names of the materials that have a node tree.
pub(super) fn finished(bytes: &[u8]) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let tree = layout("Material").offset("nodetree");
    let mut names: Vec<String> = blend.ids(b"MA").filter(|block| ptr_at(block.data, tree) != 0).map(|block| block.id_name().to_string()).collect();
    names.sort();
    names
}

/// The texts of the file that hold `part`: the string properties are blocks of their own.
pub(super) fn text_with(bytes: &[u8], part: &str) -> Option<String> {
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
    let passes = r#"{"passes": {"fog_volumes": 1, "holo_volumes": 1, "skin_media": 1}, "schema": 1}"#;
    assert_eq!(text_with(&bytes, "\"passes\"").as_deref(), Some(passes));
    assert_eq!(
        text_with(&bytes, "\"translated\":").as_deref(),
        Some(r#"{"fallbacks": [], "missing_data": {}, "missing_data_examples": {}, "translated": 1}"#)
    );
    let scopes: Value = serde_json::from_str(&text_with(&bytes, "{\"palette/neutral\"").unwrap()).unwrap();
    let scope = scopes["palette/neutral"].as_str().unwrap();
    assert_eq!(
        text_with(&bytes, "runtime_material_"),
        Some(format!("runtime_material_v15|{SIDECAR}|1|key leather|{scope}"))
    );
}

/// The sliders and switches of a character's face write one node group.
#[test]
fn the_materials_of_a_character_have_its_face_controls() {
    let mut head = record("head", 1);
    head["shader_graph"]["slot_defaults"] = json!({"Mask": {"slot": "TexSlot5", "image": "Data/Table.png"}});
    let mut files = package_files(vec![head, record("teeth", 2)]);
    let target = json!([{"material": "Objects/Seat.mtl", "submaterials": [1]}]);
    let controls = json!([
        {"id": "Skin/Tone", "input": "Tint", "type": "colour", "value": [0.5, 0.25, 0.125], "targets": target},
        {"id": "Skin/Mask", "input": "TexSlot5", "type": "pattern", "value": true, "targets": target},
    ]);
    files[0] = file("Packages/Seat/scene.json", json!({"root_entity": {"palette_id": null, "character": {"controls": controls}}}).to_string());
    let mut sidecar: Value = serde_json::from_slice(&files[2].bytes).unwrap();
    sidecar["source_material_path"] = json!("Data\\objects\\seat.mtl");
    files[2] = file(SIDECAR, sidecar.to_string());

    let bytes = write_scene(&files, &[instance(vec![slot("head", 1), slot("teeth", 2)])], None);
    assert_eq!(finished(&bytes), ["seat:head", "seat:teeth"]);
    let blend = BlendFile::parse(&bytes).unwrap();
    let groups = blend.ids(b"NT").filter(|block| block.id_name() == "SB Character Controls Seat").count();
    assert_eq!(groups, 1);
    assert_eq!(text_with(&bytes, "Skin/Tone:").as_deref(), Some("Skin/Tone:colour:(0.5, 0.25, 0.125):None|Skin/Mask:pattern:True:None"));
    // The mark of the slot is a text of its own, not only a part of the record.
    let marks = blend.blocks().filter(|block| block.data == b"TexSlot5\0").count();
    assert_eq!(marks, 1, "one Image Texture node reads the slot");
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
    let mut decal = record("leather", 1);
    decal["shader_family"] = json!("MeshDecal");
    let bytes = scene_blend(vec![decal], &[instance(vec![slot("leather", 1)])]);
    assert!(finished(&bytes).is_empty());
    assert_eq!(text_with(&bytes, "\"passes\""), None);
}

/// The record `leather` with these values, in a scene of its own.
fn scene_with(changes: &[(&str, Value)]) -> Vec<u8> {
    let mut record = record("leather", 1);
    for (path, value) in changes {
        let (parent, field) = path.rsplit_once('/').unwrap();
        record.pointer_mut(parent).unwrap()[field] = value.clone();
    }
    scene_blend(vec![record], &[instance(vec![slot("leather", 1)])])
}

#[test]
fn a_slot_that_needs_a_later_step_is_not_finished() {
    let change = |path: &str, value: Value| finished(&scene_with(&[(path, value)]));
    assert_eq!(change("/index", json!(1)), ["seat:leather"]);
    assert_eq!(change("/shader_graph/slot_defaults", json!({})), ["seat:leather"], "a character with no texture slot");
    for (path, value) in [
        ("/index", json!(2)),
        ("/blender_material_name", json!("")),
        ("/record_key", json!("")),
        ("/shader_family", json!("MeshDecal")),
        ("/missing_data", json!({"cause": "retired"})), // beside its graph
        ("/shader_graph", Value::Null),
        ("/decoded_feature_flags/has_stencil_map", json!(true)),
        ("/shader_graph/variant_key", json!("another")),
        ("/shader_graph/values/Tiling", json!([1.0, 2.0, 3.0])),
        ("/shader_graph/textures/Mask", json!("$RenderToTexture")),
        ("/shader_graph/textures/Mask", json!("$TintPaletteDecal")),
    ] {
        assert!(change(path, value.clone()).is_empty(), "{path} = {value}");
    }
    // The add-on puts the shadowless wrapper around it.
    let stencil = json!({"has_decal": false, "has_stencil_map": true, "has_parallax_occlusion_mapping": true});
    let relief = [("/shader_family", json!("HardSurface")), ("/decoded_feature_flags", stencil)];
    assert!(finished(&scene_with(&relief)).is_empty());
}

/// The names of the node groups that are not of a graph.
fn fixed_groups(bytes: &[u8]) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    let mut names: Vec<_> = blend.ids(b"NT").map(|block| block.id_name().to_string()).filter(|name| !name.starts_with("SB Test")).collect();
    names.sort();
    names
}

/// A surface that the game does not draw comes before the missing data of its record, and the
/// translation report does not count it.
#[test]
fn a_surface_that_the_game_does_not_draw_gets_the_nodraw_group() {
    let missing = ("/missing_data", json!({"cause": "retired"}));
    for (change, kind) in [
        (vec![("/shader_family", json!("NoDraw"))], ""),
        (vec![("/activation_state/state", json!("inactive"))], ""),
        (vec![("/stencil_only", json!({})), missing], "|missing_data"),
    ] {
        let bytes = scene_with(&change);
        assert_eq!(finished(&bytes), ["seat:leather"], "{change:?}");
        assert_eq!(fixed_groups(&bytes), ["StarBreaker Runtime NoDraw"], "{change:?}");
        assert_eq!(text_with(&bytes, "nodraw").as_deref(), Some("nodraw"));
        assert_eq!(text_with(&bytes, "hand_port").as_deref(), Some("hand_port"));
        let identity = text_with(&bytes, "runtime_material_").unwrap();
        assert!(identity.starts_with(&format!("runtime_material_v15|{SIDECAR}|1|key leather|")), "{identity}");
        assert_eq!(identity.split('|').nth(5), kind.strip_prefix('|'), "{identity}");
        assert_eq!(
            text_with(&bytes, "\"translated\"").as_deref(),
            Some(r#"{"fallbacks": [], "missing_data": {}, "missing_data_examples": {}, "translated": 0}"#)
        );
    }
}

#[test]
fn a_record_with_missing_data_gets_the_shared_group_and_is_counted_apart() {
    let mut missing = record("cloth", 2);
    missing.as_object_mut().unwrap().remove("shader_graph");
    missing["missing_data"] = json!({"cause": "texture_file"});
    let bytes = scene_blend(vec![record("leather", 1), missing.clone()], &[instance(vec![slot("leather", 1), slot("cloth", 2)])]);
    assert_eq!(finished(&bytes), ["seat:cloth", "seat:leather"]);
    assert!(fixed_groups(&bytes).iter().any(|name| name == "SB_MissingData"));
    assert!(text_with(&bytes, "|key cloth|").unwrap().ends_with("|missing_data"));
    assert_eq!(
        text_with(&bytes, "\"translated\"").as_deref(),
        Some(r#"{"fallbacks": [], "missing_data": {"texture_file": 1}, "missing_data_examples": {}, "translated": 1}"#)
    );
    // With no cause the add-on finds one, and a decal has rules of its own.
    for (field, value) in [("missing_data", json!({})), ("shader_family", json!("MeshDecal"))] {
        let mut record = missing.clone();
        record[field] = value;
        assert!(finished(&scene_blend(vec![record], &[instance(vec![slot("cloth", 2)])])).is_empty(), "{field}");
    }
}

/// What the add-on's template gives: the key, `surface_render_method`, `blend_method`.
#[test]
fn a_material_has_the_blend_mode_of_its_template() {
    let blend_fields = |bytes: &[u8]| {
        let blend = BlendFile::parse(bytes).unwrap();
        let field = |name| blend.ids(b"MA").next().unwrap().data[layout("Material").offset(name)];
        (field("surface_render_method"), field("blend_method"))
    };
    let (opaque, blended) = ((0, 4), (1, 5));
    let flags = |decal: bool, relief: bool| {
        ("/decoded_feature_flags", json!({"has_decal": decal, "has_stencil_map": false, "has_parallax_occlusion_mapping": relief}))
    };
    let family = |name: &str| ("/shader_family", json!(name));
    for (changes, key, fields) in [
        (vec![family("HardSurface")], "physical_surface", opaque),
        (vec![family("GlassPBR")], "physical_surface", blended),
        (vec![family("ClothV2")], "physical_surface", opaque),
        (vec![family("Layer")], "layered_wear", opaque),
        (vec![family("LayerBlend_V2"), flags(true, true)], "layered_wear", opaque),
        (vec![flags(false, true)], "parallax_pom", blended),
        (vec![family("Organic")], "biological", opaque),
        (vec![family("HairPBR")], "hair", opaque),
        (vec![family("UIMesh")], "effects", blended),
        (vec![family("VFX_Transparent")], "effects", blended),
    ] {
        let bytes = scene_with(&changes);
        assert_eq!(finished(&bytes), ["seat:leather"], "{changes:?}");
        assert_eq!(text_with(&bytes, key).as_deref(), Some(key), "{changes:?}");
        assert_eq!(blend_fields(&bytes), fields, "{changes:?}");
    }
}

/// The record of a material with parallax also has the graph without it. The scene option that
/// asks for it is off when the add-on opens the file.
#[test]
fn a_graph_without_parallax_in_the_record_is_not_a_reason() {
    let without = json!({"variant_key": "another", "values": {}, "textures": {}});
    assert_eq!(finished(&scene_with(&[("/shader_graph/without_parallax", without)])), ["seat:leather"]);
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
    // The palette of an object that asks for none.
    let neutral = LinkedMeshInstance { palette_id: Some("palette/neutral".into()), ..same.clone() };
    assert_eq!(finished(&scene_blend(records(), &[one.clone(), neutral])), ["seat:leather"]);
    let blue = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..same };
    assert!(finished(&scene_blend(records(), &[one, blue])).is_empty());
}

/// The image of its UI is only for a screen, and for a record that is another one with a UI.
#[test]
fn an_object_with_a_ui_has_finished_materials_too() {
    let with_ui = LinkedMeshInstance { ui_bindings: vec![json!({})], ..instance(vec![slot("leather", 1)]) };
    assert_eq!(finished(&scene_blend(vec![record("leather", 1)], &[with_ui.clone()])), ["seat:leather"]);
    let mut screen = record("leather", 1);
    screen["shader_family"] = json!("DisplayScreen");
    assert!(finished(&scene_blend(vec![screen.clone()], &[with_ui.clone()])).is_empty());
    assert_eq!(finished(&scene_blend(vec![screen], &[instance(vec![slot("leather", 1)])])), ["seat:leather"]);
    let mut no_glow = record("leather", 1);
    no_glow["shader_graph"]["ui_image_missing_data"] = json!({"cause": "no glow"});
    assert!(finished(&scene_blend(vec![no_glow.clone()], &[with_ui])).is_empty());
    assert_eq!(finished(&scene_blend(vec![no_glow], &[instance(vec![slot("leather", 1)])])), ["seat:leather"]);
}

/// Two ships share the graphs and textures of one export root: the second export does not
/// write again what the first one wrote.
#[test]
fn a_file_of_an_earlier_export_counts() {
    let root = tempfile::tempdir().unwrap();
    let (shared, own): (Vec<_>, Vec<_>) =
        package_files(vec![record("leather", 1)]).into_iter().partition(|file| file.relative_path.starts_with("Data/") && file.relative_path != SIDECAR);
    let instances = [instance(vec![slot("leather", 1)])];
    assert!(finished(&write_scene(&own, &instances, Some(root.path()))).is_empty());
    for file in &shared {
        let path = root.path().join(&file.relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &file.bytes).unwrap();
    }
    assert_eq!(finished(&write_scene(&own, &instances, Some(root.path()))), ["seat:leather"]);
}
