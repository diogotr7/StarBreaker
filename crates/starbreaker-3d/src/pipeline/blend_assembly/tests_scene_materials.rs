//! Tests of the finished materials (`scene_materials`): which slots get one, and what the
//! add-on reads of it. The graph is the hand-made one of `starbreaker-nodes`.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{i16_at, i32_at, ptr_at, BlendFile};

use super::package_files::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::tests_paint_table::Properties;
use super::tests_scene_state::every_pass;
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
    BlendMaterialSlot { name: material_slot_name("seat", name, place), source_id: Some(id), host_slot: None, is_cards: false }
}

pub(super) fn file(path: &str, bytes: impl Into<Vec<u8>>) -> ExportedFile {
    ExportedFile { relative_path: path.to_string(), bytes: bytes.into(), kind: ExportedFileKind::PackageManifest }
}

/// The scene file of a package with these records and objects.
pub(super) fn scene_blend(records: Vec<Value>, instances: &[LinkedMeshInstance]) -> Vec<u8> {
    write_scene(&package_files(GRAPH, records), instances, None)
}

pub(super) fn package_files(graph: &str, records: Vec<Value>) -> Vec<ExportedFile> {
    let mut files = vec![
        file("Packages/Seat/scene.json", json!({"root_entity": {"palette_id": null}}).to_string()),
        file("Packages/Seat/palettes.json", json!({"palettes": [
            {"id": "palette/blue", "primary": [0.0, 0.25, 1.0]}, {"id": "palette/neutral", "role": "no_palette_default"},
        ]}).to_string()),
        file(SIDECAR, json!({"normalized_export_relative_path": SIDECAR, "submaterials": records}).to_string()),
        file(&format!("Data/ShaderGraphs/{VARIANT}.json"), graph),
    ];
    files.extend(TEXTURES.map(|texture| file(&format!("Data/{texture}.png"), Vec::new())));
    files
}

pub(super) fn write_scene(files: &[ExportedFile], instances: &[LinkedMeshInstance], export_root: Option<&std::path::Path>) -> Vec<u8> {
    write_scene_of(&PackageFiles::new(files, None, None, export_root), instances)
}

pub(super) fn write_scene_of(files: &PackageFiles, instances: &[LinkedMeshInstance]) -> Vec<u8> {
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(files),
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

/// The names of the materials in the slots of each mesh object, in the order of the file.
pub(super) fn slot_materials(bytes: &[u8]) -> Vec<Vec<String>> {
    let blend = BlendFile::parse(bytes).unwrap();
    let names: HashMap<u64, String> = blend.ids(b"MA").map(|block| (block.old_ptr, block.id_name().to_string())).collect();
    let slots = layout("Object").offset("mat");
    let slots = blend.ids(b"OB").map(|object| ptr_at(object.data, slots)).filter(|slots| *slots != 0);
    slots.map(|slots| blend.ptr_array(slots).iter().map(|material| names[material].clone()).collect()).collect()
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
fn a_surface_is_finished_and_one_with_no_key_stays_for_the_add_on() {
    let mut left = record("left", 3);
    left["record_key"] = json!("");
    let bytes = scene_blend(vec![record("leather", 1), left], &[instance(vec![slot("leather", 1), slot("left", 3)])]);
    assert_eq!(finished(&bytes), ["seat:leather"]);

    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(blend.ids(b"MA").count(), 2, "the other slot keeps its placeholder");
    let groups: Vec<_> = blend.ids(b"NT").map(|block| block.id_name().to_string()).collect();
    for group in ["SB Test 01234567 [1/2]", "SB Test 01234567 [2/2]", "SB To Principled Standard", "StarBreaker Runtime Backface Cull"] {
        assert!(groups.iter().any(|name| name == group), "{group} is not in {groups:?}");
    }
    assert_eq!(blend.ids(b"IM").count(), TEXTURES.len());
    assert!(text_with(&bytes, "//../../Data/Mask.png").is_none(), "a path is in the image");

    assert_eq!(text_with(&bytes, "exporter:").as_deref(), Some("exporter:1"));
    let ready: Value = serde_json::from_str(&text_with(&bytes, "\"passes\"").unwrap()).unwrap();
    assert_eq!(ready, json!({"material_version": 1, "passes": every_pass(), "schema": 1}));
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
    let mut files = package_files(GRAPH, vec![head, record("teeth", 2)]);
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

/// The add-on changes these counts at a paint change (`with_paint_counts`).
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
fn a_file_with_no_finished_material_reports_none() {
    let mut left = record("leather", 1);
    left["record_key"] = json!("");
    let bytes = scene_blend(vec![left], &[instance(vec![slot("leather", 1)])]);
    assert!(finished(&bytes).is_empty());
    assert_eq!(text_with(&bytes, "\"translated\""), None);
    assert_eq!(text_with(&bytes, "exporter:"), None);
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
    assert_eq!(change("/index", json!(2)), ["seat:slot_1"], "the file has no record for the slot, so nothing draws it");
    assert_eq!(change("/shader_graph/slot_defaults", json!({})), ["seat:leather"], "a character with no texture slot");
    for (path, value) in [
        ("/blender_material_name", json!("")),
        ("/record_key", json!("")),
        ("/missing_data", json!({"cause": "retired"})), // beside its graph
        ("/shader_graph/variant_key", json!("another")),
        ("/shader_graph/values/Tiling", json!([1.0, 2.0, 3.0])),
        ("/shader_graph/textures/Mask", json!("$TintPaletteDecal")),
    ] {
        assert!(change(path, value.clone()).is_empty(), "{path} = {value}");
    }
}

/// The names of the node groups that are not of a graph.
pub(super) fn fixed_groups(bytes: &[u8]) -> Vec<String> {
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
    // The translation refused the shader, or a later game patch adds a family (`MISSING_DATA_REFUSED`).
    let mut refused = record("cloth", 2);
    refused["shader_graph"] = Value::Null;
    let bytes = scene_blend(vec![refused], &[instance(vec![slot("cloth", 2)])]);
    assert_eq!(finished(&bytes), ["seat:cloth"]);
    assert_eq!(text_with(&bytes, "|key cloth|").unwrap().split('|').count(), 5, "the record has no missing data");
    assert_eq!(
        text_with(&bytes, "\"translated\"").as_deref(),
        Some(r#"{"fallbacks": [], "missing_data": {"refused": 1}, "missing_data_examples": {"refused": "cloth: the package has no graph for this material"}, "translated": 0}"#)
    );
    // With no cause the material is not finished.
    missing["missing_data"] = json!({});
    assert!(finished(&scene_blend(vec![missing], &[instance(vec![slot("cloth", 2)])])).is_empty());
}

/// What the template gives: the key, `surface_render_method`, `blend_method`.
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
        (vec![flags(true, false)], "decal_stencil", opaque),
        (vec![family("MeshDecal"), flags(false, true)], "decal_stencil", opaque),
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
/// slots of one record differently. They share one material.
#[test]
fn slots_of_one_record_share_one_material() {
    let second = LinkedMeshInstance { name: "Second".into(), ..instance(vec![slot_at("leather", 1, 5)]) };
    let bytes = scene_blend(vec![record("leather", 1)], &[instance(vec![slot("leather", 1)]), second]);
    assert_eq!(finished(&bytes), ["seat:leather"]);
    assert_eq!(BlendFile::parse(&bytes).unwrap().ids(b"MA").count(), 1);
}

/// Two meshes can give one slot name to different records.
#[test]
fn a_slot_name_with_two_records_gets_both_materials() {
    let second = LinkedMeshInstance { name: "Second".into(), ..instance(vec![slot_at("leather", 2, 1)]) };
    let bytes = scene_blend(vec![record("leather", 1), record("cloth", 2)], &[instance(vec![slot("leather", 1)]), second]);
    assert_eq!(finished(&bytes), ["seat:cloth", "seat:leather"]);
    assert_eq!(slot_materials(&bytes), [["seat:leather"], ["seat:cloth"]]);
}

/// The first material of a record has the record's name and the next one a `#` name.
#[test]
fn objects_with_different_palettes_get_different_materials() {
    let records = || vec![record("leather", 1)];
    let one = instance(vec![slot("leather", 1)]);
    let same = LinkedMeshInstance { name: "Second".into(), ..one.clone() };
    assert_eq!(finished(&scene_blend(records(), &[one.clone(), same.clone()])), ["seat:leather"]);

    let blue = LinkedMeshInstance { name: "Third".into(), palette_id: Some("palette/blue".into()), ..same.clone() };
    let bytes = scene_blend(records(), &[one, same, blue]);
    let identity = |palette: &str| {
        let scopes: Value = serde_json::from_str(&text_with(&bytes, "{\"palette/").unwrap()).unwrap();
        format!("runtime_material_v15|{SIDECAR}|1|key leather|{}", scopes[palette].as_str().unwrap())
    };
    for palette in ["palette/neutral", "palette/blue"] {
        assert!(text_with(&bytes, &identity(palette)).is_some(), "{palette}");
    }
    let digest = Sha256::digest(identity("palette/blue"));
    let second = format!("seat:leather#{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]);
    assert_eq!(finished(&bytes), ["seat:leather", &second]);
    assert_eq!(slot_materials(&bytes), [["seat:leather"], ["seat:leather"], [&*second]]);
}

/// An object gets the name of its palette with its slots. A mesh with no slot has only what `scene.json` names,
/// also when the package has no such palette (WOR-4164).
#[test]
fn an_object_with_no_slot_wears_only_the_palette_of_its_own() {
    let object = |name: &str, slots: Vec<BlendMaterialSlot>, palette: Option<&str>| {
        LinkedMeshInstance { name: name.into(), palette_id: palette.map(str::to_string), ..instance(slots) }
    };
    let leather = || vec![slot("leather", 1)];
    let objects = [
        object("Chair", leather(), None),
        object("Unknown", leather(), Some("palette/unknown")),
        object("Helper", vec![], None),
        object("Unknown helper", vec![], Some("palette/unknown")),
    ];
    let bytes = scene_blend(vec![record("leather", 1)], &objects);
    let blend = BlendFile::parse(&bytes).unwrap();
    let palettes = objects.each_ref().map(|object| Properties { blend: &blend }.text(&object.name, "starbreaker_palette_id"));
    let [neutral, unknown] = ["palette/neutral", "palette/unknown"].map(|palette| Some(palette.to_string()));
    assert_eq!(palettes, [neutral.clone(), neutral, None, unknown]);
}

/// The identity has the picture after `|ui:`, and the slots of one picture share a material.
#[test]
fn a_screen_shows_the_ui_of_its_object() {
    let picture = |name: &str| format!("Data/UI/{name}.png");
    let mut screen = record("leather", 1);
    screen["shader_family"] = json!("DisplayScreen");
    screen["shader_graph"]["textures"]["Colour"] = json!("$RenderToTexture");
    let object = |name: &str, bindings: Vec<Value>| LinkedMeshInstance {
        name: name.into(), mesh_asset: format!("Data/{name}.blend"), ui_bindings: bindings, ..instance(vec![slot("leather", 1)])
    };
    let shows = |name: &str| vec![json!({"generated_image_path": picture(name)})];
    let mut files = package_files(GRAPH, vec![screen]);
    files.extend(["map", "radar"].map(|name| file(&picture(name), Vec::new())));
    let objects = [object("A", shows("map")), object("B", shows("radar")), object("C", shows("map")), object("D", Vec::new())];
    let bytes = write_scene(&files, &objects, None);

    let slots = slot_materials(&bytes);
    assert_eq!(finished(&bytes).len(), 3, "{slots:?}");
    assert_eq!(slots[0], slots[2]);
    assert!(slots[0] != slots[1] && slots[1] != slots[3] && slots[0] != slots[3], "{slots:?}");
    for name in ["map", "radar"] {
        assert!(text_with(&bytes, &format!("|ui:{}", picture(name))).is_some_and(|text| text.starts_with("runtime_material_")), "{name}");
    }

    // The object with no UI: one pixel of 0 that Blender makes.
    let blend = BlendFile::parse(&bytes).unwrap();
    let mut images: Vec<_> = blend.ids(b"IM").map(|block| block.id_name().to_string()).collect();
    images.sort();
    let wanted = ["Bumps.png (stored)", "Mask.png (stored)", "SB Render Target No Image", "Table.png (stored)", "map.png (stored)", "radar.png (stored)"];
    assert_eq!(images, wanted);
    let none = blend.ids(b"IM").find(|block| block.id_name() == "SB Render Target No Image").unwrap();
    let (image, tile) = (layout("Image"), layout("ImageTile"));
    assert_eq!([i16_at(none.data, image.offset("source")), i16_at(none.data, image.offset("type"))], [4, 2]);
    let made = blend.block(ptr_at(none.data, image.offset("tiles"))).unwrap().data;
    assert_eq!([i32_at(made, tile.offset("gen_x")), i32_at(made, tile.offset("gen_y"))], [1, 1]);
    assert_eq!((made[tile.offset("gen_type")], i16_at(made, tile.offset("gen_depth"))), (0, 32));
    assert_eq!(made[tile.offset("gen_color")..][..16], [0; 16]);
}

/// A UI changes no other surface: its objects share the material with the ones that have no UI.
#[test]
fn a_ui_changes_no_plain_surface() {
    let with_ui = LinkedMeshInstance { name: "Screen".into(), ui_bindings: vec![json!({"generated_image_path": "Data/x.png"})], ..instance(vec![slot("leather", 1)]) };
    let bytes = scene_blend(vec![record("leather", 1)], &[instance(vec![slot("leather", 1)]), with_ui]);
    assert_eq!(slot_materials(&bytes), [["seat:leather"], ["seat:leather"]]);
}

/// The record of a screen whose glow the game sets: on an object with a UI it is another material,
/// and the package root counts it as missing data (`submaterial_for_ui_object`).
#[test]
fn a_ui_object_with_missing_data_has_a_material_of_its_own() {
    let mut no_glow = record("leather", 1);
    no_glow["shader_graph"]["ui_image_missing_data"] = json!({"cause": "runtime_value", "reason": "no glow"});
    let with_ui = LinkedMeshInstance {
        name: "Screen".into(), mesh_asset: "Data/screen.blend".into(), ui_bindings: vec![json!({})], ..instance(vec![slot("leather", 1)])
    };
    let bytes = scene_blend(vec![no_glow.clone()], &[instance(vec![slot("leather", 1)]), with_ui.clone()]);
    let slots = slot_materials(&bytes);
    assert_eq!(finished(&bytes).len(), 2);
    assert_ne!(slots[0], slots[1]);
    assert!(text_with(&bytes, "|missing_data").is_some_and(|text| text.starts_with("runtime_material_")));
    let report = r#"{"fallbacks": [], "missing_data": {"runtime_value": 1}, "missing_data_examples": {"runtime_value": "leather: no glow"}, "translated": 1}"#;
    assert_eq!(text_with(&bytes, "\"translated\"").as_deref(), Some(report));

    // The UI is not known for an object whose mesh another one shows a UI on.
    let same_mesh = LinkedMeshInstance { name: "Second".into(), ui_bindings: Vec::new(), ..with_ui.clone() };
    let bytes = scene_blend(vec![no_glow], &[with_ui, same_mesh]);
    assert_eq!(finished(&bytes), ["seat:leather"]);
    assert_ne!(slot_materials(&bytes)[0], slot_materials(&bytes)[1]);
}

/// The stencil of a paint: its decal texture, or an image of 0 for a paint that has none.
#[test]
fn a_surface_reads_the_decal_of_its_paint() {
    let images = |decal: Value| {
        let mut stencil = record("leather", 1);
        stencil["shader_graph"]["textures"]["Mask"] = json!("$TintPaletteDecal");
        let mut files = package_files(GRAPH, vec![stencil]);
        files.retain(|file| !file.relative_path.ends_with("palettes.json"));
        let palettes = json!({"palettes": [{"id": "palette/blue", "decal": decal}]});
        files.extend([file("Packages/Seat/palettes.json", palettes.to_string()), file("Data/stripe.png", Vec::new())]);
        let painted = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..instance(vec![slot("leather", 1)]) };
        let bytes = write_scene(&files, &[painted], None);
        let blend = BlendFile::parse(&bytes).unwrap();
        let names: Vec<_> = blend.ids(b"IM").map(|block| block.id_name().to_string()).collect();
        names
    };
    assert!(images(json!({"export_path": "Data/stripe.png"})).contains(&"stripe.png (stored)".to_string()));
    assert!(images(json!({"source_path": ""})).contains(&"SB Render Target No Image".to_string()));
    for left in [json!({}), json!({"source_path": "Data/lost.png"})] {
        assert!(images(left.clone()).is_empty(), "{left}");
    }
}

/// Two ships share the graphs and textures of one export root: the second export does not
/// write again what the first one wrote.
#[test]
fn a_file_of_an_earlier_export_counts() {
    let root = tempfile::tempdir().unwrap();
    let (shared, own): (Vec<_>, Vec<_>) =
        package_files(GRAPH, vec![record("leather", 1)]).into_iter().partition(|file| file.relative_path.starts_with("Data/") && file.relative_path != SIDECAR);
    let instances = [instance(vec![slot("leather", 1)])];
    assert!(finished(&write_scene(&own, &instances, Some(root.path()))).is_empty());
    for file in &shared {
        let path = root.path().join(&file.relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &file.bytes).unwrap();
    }
    assert_eq!(finished(&write_scene(&own, &instances, Some(root.path()))), ["seat:leather"]);
}

/// The test graph with the first colour of the palette in place of `Tint`.
pub(super) fn palette_graph() -> String {
    let mut graph: Value = serde_json::from_str(GRAPH).unwrap();
    let input = json!({"name": "Paint", "class": "palette_entry", "type": "vector", "entry": 1, "part": "diffuse"});
    graph["inputs"].as_array_mut().unwrap().push(input);
    let tinted = graph["ops"].as_array_mut().unwrap().iter_mut().find(|op| op["id"] == "tinted").unwrap();
    tinted["args"][1] = json!({"input": "Paint"});
    graph.to_string()
}

/// The palette colours are in one group, and the material reads them from it.
#[test]
fn a_palette_input_gets_the_colours_of_the_palette() {
    let slots = || instance(vec![slot("leather", 1)]);
    let painted = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..slots() };
    let bytes = write_scene(&package_files(&palette_graph(), vec![record("leather", 1)]), &[painted], None);
    assert_eq!(finished(&bytes), ["seat:leather"]);
    let blend = BlendFile::parse(&bytes).unwrap();
    let group = blend.ids(b"NT").find(|block| block.id_name().starts_with("StarBreaker Palette Seat ")).expect("the palette group");
    let scope = group.id_name().rsplit(' ').next().unwrap().to_string();
    assert!(text_with(&bytes, &format!("|key leather|{scope}")).is_some(), "{scope}");
    assert!(finished(&write_scene(&package_files(&palette_graph(), vec![record("leather", 1)]), &[slots()], None)).is_empty(), "neutral has no colour");
}

/// The name of the group has the folder of the package only (`PackageBundle.package_name`).
#[test]
fn a_package_in_a_subfolder_has_the_palette_group_of_the_add_on() {
    let mut files = package_files(&palette_graph(), vec![record("leather", 1)]);
    for file in &mut files {
        file.relative_path = file.relative_path.replace("Packages/Seat/", "Packages/tag/Seat/");
    }
    let painted = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..instance(vec![slot("leather", 1)]) };
    let bytes = create_scene_blend_package_with_instances_and_decal_offsets(
        "tag/Seat", "Seat", &[painted], &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap();
    assert_eq!(finished(&bytes), ["seat:leather"]);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert!(blend.ids(b"NT").any(|block| block.id_name().starts_with("StarBreaker Palette Seat ")));
}

/// The exporter writes a texture to disk as soon as it has it, and keeps an empty file for it.
#[test]
fn the_decal_of_a_palette_keeps_the_colour_space_that_its_file_names() {
    let (stage, chunk) = (tempfile::tempdir().unwrap(), |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat());
    std::fs::create_dir(stage.path().join("Data")).unwrap();
    let png = [&b"\x89PNG\r\n\x1a\n"[..], &chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]), &chunk(b"gAMA", &100_000_u32.to_be_bytes())].concat();
    std::fs::write(stage.path().join("Data/stripe.png"), png).unwrap();
    let mut files = package_files(&palette_graph(), vec![record("leather", 1)]);
    files.retain(|file| !file.relative_path.ends_with("palettes.json"));
    let palette = json!({"id": "palette/blue", "primary": [0.0, 0.25, 1.0], "decal": {"export_path": "Data/stripe.png"}});
    files.extend([file("Packages/Seat/palettes.json", json!({"palettes": [palette]}).to_string()), file("Data/stripe.png", Vec::new())]);
    let streamed = HashSet::from(["Data/stripe.png".to_string()]);
    let painted = LinkedMeshInstance { palette_id: Some("palette/blue".into()), ..instance(vec![slot("leather", 1)]) };
    let bytes = write_scene_of(&PackageFiles::new(&files, None, None, None).with_streamed(&streamed, Some(stage.path())), &[painted]);
    let blend = BlendFile::parse(&bytes).unwrap();
    let image = blend.ids(b"IM").find(|block| block.id_name() == "stripe.png").expect("the decal");
    let space = layout("Image").offset("colorspace_settings");
    assert_eq!(starbreaker_blend::reader::cstr(image.data, space, 64), "Linear Rec.709");
}

/// A user who reports a slot that is not finished can send the reason: it is in the normal log (WOR-4285).
#[test]
fn the_reason_for_an_unfinished_slot_is_a_warning() {
    let mut left = record("left", 3);
    left["record_key"] = json!("");
    let (_, warnings) =
        crate::test_log::warnings_of(|| scene_blend(vec![record("leather", 1), left], &[instance(vec![slot("leather", 1), slot("left", 3)])]));
    let reasons: Vec<_> = warnings.iter().filter(|warning| warning.contains("not finished: material")).collect();
    assert_eq!(reasons.len(), 1, "{warnings:?}");
    assert!(reasons[0].contains("seat:left") && reasons[0].contains("the record has no key"), "{reasons:?}");
}
