//! Tests of the materials files of an outfit (`item_materials`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{f32_at, i32_at, ptr_at, BlendFile};
use starbreaker_blend::MDEFORMVERT_SIZE;

use super::package_files::PackageFiles;
use super::tests_foreign_meshes::{numbers, object, pointer_properties, solid, square};
use super::tests_raised_sheets::{hull, COPY, HULL};
use super::tests_relief_hosts::relief;
use super::tests_scene_state::{glowing_panel_files, number};
use super::tests_scene_materials::{file, finished, instance, package_files, record, slot, GRAPH};
use super::*;

/// The outfit block and the item files of a character that wears `outfit`.
fn dress(records: Vec<Value>, outfit: Value, instances: &[LinkedMeshInstance]) -> (Value, Vec<ExportedFile>) {
    dress_with(package_files(GRAPH, records), outfit, instances)
}

/// As [`dress`], for a package with these files.
fn dress_with(mut files: Vec<ExportedFile>, outfit: Value, instances: &[LinkedMeshInstance]) -> (Value, Vec<ExportedFile>) {
    // `controls` has the form of a character with none.
    files[0].bytes = json!({"root_entity": {"palette_id": null, "character": {"outfit": outfit}}}).to_string().into_bytes();
    let (_, materials, foreign, raised) = create_scene_blend_and_materials(
        Vec::<u8>::new(),
        "Seat", "Seat", instances, &[], &HashMap::new(), &HashSet::new(), &paint_lifts::PaintLifts::default(), &paint_splits::PaintSplits::default(), &HashSet::new(), &DecalLifts::of_hull(LARGE_HULL_DECAL_LIFT), None,
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap();
    let items = item_materials::write("Seat", instances, &materials, foreign.as_ref(), raised.as_ref(), &mut files).unwrap();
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

/// WOR-4116: an outfit change shows what a new export of the outfit has.
#[test]
fn a_raised_sheet_of_an_item_draws_the_copy_that_casts_no_shadow() {
    for (height, stripe) in [(0.006, COPY), (0.05, "seat:stripe")] {
        let mut files = package_files(GRAPH, vec![record("hull", 1), record("stripe", 2)]);
        files.push(file(HULL, hull(height)));
        let vest = LinkedMeshInstance { entity_name: "vest".to_string(), ..tests_raised_sheets::object("Hull", ["hull", "stripe"]) };
        let (outfit, items) = dress_with(files, json!({"pieces": [{"object": "vest"}]}), &[vest]);
        assert_eq!(outfit["finished"]["passes"]["raised_sheets"], 1);
        let vest = &outfit["pieces"][0]["finished"];
        assert_eq!((&vest["material_slots"], &vest["left"]), (&json!({"Hull": ["seat:hull", stripe]}), &json!([])), "a stripe {height} m above");
        assert_eq!(finished(&items[0].bytes), ["seat:hull", stripe], "no slot shows the original of a sheet");
    }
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

/// The outfit and the item files of a magazine with a relief decal, with or without the rifle under it.
fn armed(rifle: Option<Value>, magazine_height: f32) -> (Value, Vec<ExportedFile>) {
    let part = |id, name: &str, slot| LinkedMeshInstance { entity_name: name.to_lowercase(), ..object(id, name, &format!("Data/Objects/{name}.blend"), slot) };
    let mut files = package_files(GRAPH, rifle.iter().cloned().chain([relief()]).collect());
    let mut instances = vec![part(1, "Magazine", slot("relief", 2))];
    let mut meshes = vec![("Magazine", square(0.0, 1.0, magazine_height))];
    let mut rigid = json!([{"object": "magazine"}]);
    if rifle.is_some() {
        instances.insert(0, part(0, "Rifle", slot("hull", 1)));
        meshes.push(("Rifle", square(-1.0, 2.0, 0.0)));
        rigid = json!([{"object": "rifle", "loadout": rigid}]);
    }
    for (name, mesh) in meshes {
        let lifted = vec![VertexGroup { name: LIFT.to_string(), vertex_indices: (0..mesh.positions.len()).collect(), weights: HashMap::new() }];
        files.push(file(&format!("Data/Objects/{name}.blend"), mesh_to_blend(name, &mesh, &None, None, Some(&lifted), &[], &[]).unwrap()));
    }
    dress_with(files, json!({"rigid": rigid}), &instances)
}

/// The decal offset modifier lifts the vertices of this group.
const LIFT: &str = "starbreaker_decal_offset";

/// WOR-4058: the host of the decal is in another item.
#[test]
fn an_item_file_has_the_mesh_that_a_relief_over_another_item_cut() {
    let (outfit, items) = armed(Some(solid()), 0.0005);
    assert_eq!(outfit["finished"]["passes"], json!({"pom_foreign_hosts": 1, "raised_sheets": 1}));
    let (rifle, magazine) = (&outfit["rigid"][0]["finished"], &outfit["rigid"][0]["loadout"][0]["finished"]);
    assert_eq!((&rifle["left"], &magazine["left"]), (&json!([]), &json!([])));
    assert_eq!(rifle["relief_meshes"], json!({}), "nothing lies over another object");
    assert_eq!(magazine["skin"], json!(false));
    assert_eq!(magazine["material_slots"], json!({"Magazine": ["seat:relief"]}), "the own slot keeps its material");

    let new = &magazine["relief_meshes"]["Magazine"];
    let copy = new["added_slots"][0].as_str().unwrap();
    assert!(new["added_slots"].as_array().unwrap().len() == 1 && copy.starts_with("seat:relief__host_relief_"), "{new}");
    let bytes = &items.iter().find(|file| magazine["materials_file"] == *file.relative_path).unwrap().bytes;
    assert_eq!(finished(bytes), ["seat:relief", copy]);
    let blend = BlendFile::parse(bytes).unwrap();
    let mesh = blend.ids(b"ME").find(|mesh| mesh.id_name() == new["mesh"]).expect("the new mesh");
    let follow = |data: &[u8], offset| blend.block(ptr_at(data, offset)).expect("the decal keeps its lift").data;
    let vertices = follow(follow(mesh.data, layout("Mesh").offset("vdata.layers")), 96);
    let weights: Vec<_> = vertices.chunks_exact(MDEFORMVERT_SIZE).map(|vertex| follow(vertex, 0)).map(|weight| (i32_at(weight, 0), f32_at(weight, 4))).collect();
    assert!(!weights.is_empty() && weights.iter().all(|weight| *weight == (0, 1.0)), "{weights:?}");
    let slots = blend.ptr_array(ptr_at(mesh.data, layout("Mesh").offset("mat")));
    let slots: Vec<_> = slots.iter().map(|slot| blend.block(*slot).map(|material| material.id_name().to_string())).collect();
    assert_eq!(slots, [None, Some(copy.to_string())], "the add-on has the materials of the linked mesh");
    let properties = pointer_properties(&blend, &mesh);
    assert_eq!(numbers(&properties["starbreaker_decal_foreign_host_slots"]), [1]);
    assert!(properties.contains_key("starbreaker_source_mesh_shape") && !properties.contains_key("starbreaker_source_mesh"));
    assert!([b"LI", b"ID"].iter().all(|code| blend.ids(*code).count() == 0), "no link to another file");
}

/// The add-on takes the materials of a part again when its block is another one.
#[test]
fn the_block_of_an_item_changes_when_the_host_of_its_decal_does() {
    let armed_part = |outfit: &Value| outfit["rigid"][0].get("loadout").map_or(&outfit["rigid"][0], |loadout| &loadout[0])["finished"].clone();
    let with_rifle = armed_part(&armed(Some(solid()), 0.0005).0);
    let (outfit, items) = armed(None, 0.0005);
    let alone = armed_part(&outfit);
    assert_eq!(outfit["finished"]["passes"], json!({"pom_foreign_hosts": 1, "raised_sheets": 1}), "the pass looked, and there is no host");
    assert_eq!((&alone["left"], &alone["relief_meshes"]), (&json!([]), &json!({})));
    assert_eq!(BlendFile::parse(&items[0].bytes).unwrap().ids(b"ME").count(), 0);
    assert_ne!(alone, with_rifle);
    assert_eq!(armed_part(&armed(Some(solid()), 0.0005).0), with_rifle, "the same outfit gives the same file");
    assert_eq!(armed_part(&armed(Some(solid()), 5.0).0)["relief_meshes"], json!({}), "too far for a host");
}

/// The body has no file, so its new mesh would be lost.
#[test]
fn the_add_on_does_the_pass_when_a_mesh_of_no_item_changed() {
    let mut files = package_files(GRAPH, vec![solid(), relief()]);
    for (name, mesh) in [("Rifle", square(-1.0, 2.0, 0.0)), ("Body", square(0.0, 1.0, 0.0005))] {
        files.push(file(&format!("Data/Objects/{name}.blend"), mesh_to_blend(name, &mesh, &None, None, None, &[], &[]).unwrap()));
    }
    let part = |id, name: &str, slot| LinkedMeshInstance { entity_name: name.to_lowercase(), ..object(id, name, &format!("Data/Objects/{name}.blend"), slot) };
    let instances = [part(0, "Rifle", slot("hull", 1)), part(1, "Body", slot("relief", 2))];
    let (outfit, _) = dress_with(files, json!({"body": {"object": "body"}, "rigid": [{"object": "rifle"}]}), &instances);
    assert_eq!(outfit["finished"]["passes"], json!({}));
}
