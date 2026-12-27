//! Tests of the materials files of an outfit (`item_materials`).

use serde_json::{json, Value};
use starbreaker_blend::reader::BlendFile;

use super::package_files::PackageFiles;
use super::tests_relief_hosts::relief;
use super::tests_scene_state::{glowing_panel_files, number};
use super::tests_scene_materials::{finished, instance, package_files, record, slot, GRAPH};
use super::*;

/// The outfit block and the item files of a character that wears `outfit`.
fn dress(records: Vec<Value>, outfit: Value, instances: &[LinkedMeshInstance]) -> (Value, Vec<ExportedFile>) {
    dress_with(package_files(GRAPH, records), outfit, instances)
}

/// As [`dress`], for a package with these files.
fn dress_with(mut files: Vec<ExportedFile>, outfit: Value, instances: &[LinkedMeshInstance]) -> (Value, Vec<ExportedFile>) {
    // `controls` has the form of a character with none.
    files[0].bytes = json!({"root_entity": {"palette_id": null, "character": {"outfit": outfit}}}).to_string().into_bytes();
    let (_, materials) = create_scene_blend_and_materials(
        "Seat", "Seat", instances, &[], &HashMap::new(), &HashSet::new(), &paint_lifts::PaintLifts::default(), &paint_splits::PaintSplits::default(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap();
    let items = item_materials::write("Seat", instances, &materials, &mut files).unwrap();
    let scene: Value = serde_json::from_slice(&files[0].bytes).unwrap();
    (scene["root_entity"]["character"]["outfit"].clone(), items)
}

fn part(name: &str, slots: Vec<BlendMaterialSlot>) -> LinkedMeshInstance {
    LinkedMeshInstance {
        entity_name: name.to_string(),
        source_object_name: format!("{name}_mesh"),
        mesh_asset: format!("Data/Objects/{name}.blend"),
        ..instance(slots)
    }
}

#[test]
fn each_item_gets_its_finished_materials_and_the_rest_is_named() {
    let mut left = record("left", 3);
    left["record_key"] = json!("");
    let records = vec![record("leather", 1), record("steel", 2), left];
    let outfit = json!({
        "body": {"object": "body"},
        "pieces": [{"object": "vest"}, {"object": "scarf"}],
        "rigid": [{"object": "pack", "loadout": [{"object": "clip"}, {"object": "no geometry"}]}],
    });
    let instances = [
        part("body", vec![slot("leather", 1)]),
        part("vest", vec![slot("steel", 2), slot("left", 3), slot("leather", 1), slot("steel", 2)]),
        part("scarf", vec![slot("left", 3)]),
        part("pack", vec![slot("leather", 1)]),
        part("clip", vec![slot("steel", 2)]),
    ];
    let (outfit, items) = dress(records, outfit, &instances);

    let vest = &outfit["pieces"][0]["finished"];
    assert_eq!(vest["material_slots"], json!({"vest_mesh": ["seat:steel", null, "seat:leather", "seat:steel"]}));
    assert_eq!(vest["left"], json!([{"object": "vest_mesh", "slot": 1, "reason": "not_written"}]));
    assert_eq!(vest["skin"], Value::Null, "the slot that is left can be skin");
    let of = |part: &Value| items.iter().find(|file| part["finished"]["materials_file"] == *file.relative_path).map(|file| finished(&file.bytes));
    assert_eq!(of(&outfit["pieces"][0]).unwrap(), ["seat:leather", "seat:steel"]);
    assert!(vest["materials_file"].as_str().unwrap().starts_with("Packages/Seat/item_vest_"));

    assert_eq!(outfit["pieces"][1]["finished"]["materials_file"], Value::Null, "nothing is finished");
    let pack = &outfit["rigid"][0];
    assert_eq!(of(pack).unwrap(), ["seat:leather"]);
    assert_eq!(pack["finished"]["skin"], json!(false));
    assert_eq!(of(&pack["loadout"][0]).unwrap(), ["seat:steel"]);
    assert!(pack["loadout"][1].get("finished").is_none());
    assert!(outfit["body"].get("finished").is_none(), "the body stays in the scene");
    assert_eq!(items.len(), 3);

    let scopes = &outfit["finished"];
    assert_eq!(scopes["schema"], 1);
    assert_eq!(scopes["palette_scopes"]["palette/neutral"].as_str().unwrap().len(), 32);
}

/// WOR-3904: it blends over the surface under it, with or without a host in its object.
#[test]
fn a_decal_with_a_surface_of_its_own_is_finished() {
    let mut decal = relief();
    let slots = || vec![slot("leather", 1), slot("relief", 2), BlendMaterialSlot { host_slot: Some(0), ..slot("relief", 2) }];
    let finished = |decal: Value| {
        let (outfit, _) = dress(vec![record("leather", 1), decal], json!({"pieces": [{"object": "vest"}]}), &[part("vest", slots())]);
        outfit["pieces"][0]["finished"].clone()
    };
    assert_eq!(finished(decal.clone())["left"][0]["reason"], "other_object", "a relief needs a host");
    decal["decoded_feature_flags"]["tokens"] = json!(["PARALLAX_OCCLUSION_MAPPING", "DISABLE_ALPHA_BLEND"]);
    let vest = finished(decal);
    assert_eq!(vest["left"], json!([]));
    assert_eq!(vest["skin"], json!(false));
    assert_eq!(vest["material_slots"]["vest_mesh"], json!(["seat:leather", "seat:relief", "seat:relief"]));
}

#[test]
fn an_item_file_has_all_that_its_materials_use_and_nothing_else() {
    let records = vec![record("leather", 1)];
    let (_, items) = dress(records, json!({"pieces": [{"object": "vest"}]}), &[part("vest", vec![slot("leather", 1)])]);
    let blend = BlendFile::parse(&items[0].bytes).unwrap();
    let mut codes: Vec<_> = blend.blocks().map(|block| block.code).filter(|code| code[2] == 0).collect();
    codes.dedup();
    assert_eq!(codes, [*b"MA\0\0", *b"IM\0\0", *b"NT\0\0"]);
    assert_eq!(blend.ids(b"IM").count(), super::tests_scene_materials::TEXTURES.len());
    assert!(blend.ids(b"NT").any(|group| group.id_name() == "SB Test 01234567 [1/2]"));
}

/// The settings of Cycles are blocks of their own, as `scene.blend` has them (WOR-3846).
#[test]
fn a_mostly_dark_glow_of_an_item_is_no_mesh_light() {
    for (width, sampling) in [(0.1, None), (1.0, Some(0))] {
        let (files, panel) = glowing_panel_files(vec![record("leather", 1)], vec![slot("leather", 1)], width);
        let vest = LinkedMeshInstance { entity_name: "vest".to_string(), ..panel };
        let (_, items) = dress_with(files, json!({"pieces": [{"object": "vest"}]}), &[vest]);
        assert_eq!(number(&items[0].bytes, "emission_sampling"), sampling, "the item shows {width} of the texture");
    }
}

/// A swap back to an outfit, or another outfit with the same piece, writes no new file.
#[test]
fn the_file_of_a_piece_does_not_depend_on_the_other_items() {
    let records = || vec![record("leather", 1), record("steel", 2)];
    let vest = || part("vest", vec![slot("leather", 1)]);
    let (alone, _) = dress(records(), json!({"pieces": [{"object": "vest"}]}), &[vest()]);
    let (with_pack, _) = dress(
        records(), json!({"pieces": [{"object": "vest"}], "rigid": [{"object": "pack"}]}),
        &[part("pack", vec![slot("steel", 2)]), vest()],
    );
    assert_eq!(alone["pieces"][0], with_pack["pieces"][0]);
}
