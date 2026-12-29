//! Tests of the lamps of `scene.blend` in the Realistic lighting mode (`lamp_state`, `lamp_blockers`): the
//! blocker collections, the visibility of the lamps and the muted links, read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{i16_at, i32_at, ptr_at, Block, BlendFile};
use starbreaker_blend::{LightWindow, OB_HIDE_CAMERA, OB_HIDE_GLOSSY};

use super::tests_5a_scene_blend::test_light;
use super::tests_projected_decals::{object, projector, room_with, room_with_wall};
use super::tests_scene_materials::{record, text_with};
use super::tests_scene_state::passes;
use super::*;

/// A lamp of the room, `height` metres above its hull. The hull is in the plane z = 0.
pub(super) fn lamp(name: &str, height: f32) -> ExtractedLight {
    ExtractedLight { parent_empty_name: Some("interior_cabin_000".into()), position_blend: [0.1, 0.2, height], ..test_light(name) }
}

/// The room with these lamps. The game has no shadow for those with `false`.
fn lit(lamps: Vec<(ExtractedLight, bool)>, hull: Value, projectors: Vec<Value>) -> Vec<u8> {
    let records: Vec<_> = lamps.iter().map(|(lamp, has_shadow)| json!({"name": lamp.name, "shadow_casting": has_shadow})).collect();
    let lamps: Vec<_> = lamps.into_iter().map(|(lamp, _)| lamp).collect();
    room_with(hull, projectors, true, &lamps, records)
}

fn field(name: &str, field: &str) -> usize {
    layout(name).offset(field)
}

/// The blocker collection of a lamp: its name, and each object in it with its state.
pub(super) fn blockers(blend: &BlendFile, lamp: &str) -> Option<(String, Vec<(String, u8)>)> {
    let linking = ptr_at(object(blend, lamp).data, field("Object", "light_linking"));
    let linking = blend.block(linking)?;
    let collection: Block = blend.block(ptr_at(linking.data, field("LightLinking", "blocker_collection"))).expect("a collection");
    let member = |entry: &Block| {
        let object = blend.block(ptr_at(entry.data, field("CollectionObject", "ob"))).expect("an object");
        (object.id_name().to_string(), entry.data[field("CollectionObject", "light_linking.link_state")])
    };
    Some((collection.id_name().to_string(), blend.list(collection.data, field("Collection", "gobject")).iter().map(member).collect()))
}

fn report(bytes: &[u8]) -> Option<Value> {
    text_with(bytes, "\"lamps_with_shadow_exclusions\"").map(|text| serde_json::from_str(&text).unwrap())
}

#[test]
fn a_lamp_on_its_fixture_leaves_the_fixture_out_of_its_shadows() {
    let lamps = vec![(lamp("near", 0.01), false), (lamp("beside", 0.015), false), (lamp("far", 0.5), false), (lamp("shadow", 0.01), true)];
    let bytes = lit(lamps, record("hull", 1), Vec::new());
    assert_eq!(passes(&bytes)["area_lights"], 1);
    let blend = BlendFile::parse(&bytes).unwrap();
    let hull = Some(("SB Shadow Exclusions near".to_string(), vec![("Hull".to_string(), 1)]));
    assert_eq!(["near", "beside", "far", "shadow"].map(|lamp| blockers(&blend, lamp)), [hull.clone(), hull, None, None]);
    // The add-on finds its collections by the package root in this property.
    let collection = blend.ids(b"GR").find(|group| group.id_name() == "SB Shadow Exclusions near").unwrap();
    let group = blend.block(ptr_at(collection.data, field("Collection", "id.properties"))).unwrap();
    let owner = blend.list(group.data, field("IDProperty", "data.group"))[0];
    let root = blend.block(ptr_at(owner.data, field("IDProperty", "data.pointer"))).unwrap();
    assert_eq!(ptr_at(root.data, field("Object", "parent")), 0);
    assert_eq!(&root.code[..2], b"OB");
    assert_eq!(report(&bytes).unwrap(), json!({
        "lighting_mode": "REALISTIC", "shadow_on": 4, "shadow_off": 0, "lamps_linked": 0, "lamps_with_shadow_exclusions": 2,
        "game_term_links_muted": 0, "glossy_copies_hidden": 0, "lamps_glossy_shown": 0,
    }));
}

/// The decal mesh is nearer than the hull and throws no shadow: the rays go through it.
#[test]
fn a_decal_mesh_does_not_hide_the_blocker_behind_it() {
    let bytes = lit(vec![(lamp("near", 0.01), false)], record("hull", 1), vec![projector(16, json!(1.0))]);
    assert_eq!((passes(&bytes)["projected_decals"].clone(), passes(&bytes)["area_lights"].clone()), (json!(1), json!(1)));
    let hull = ("SB Shadow Exclusions near".to_string(), vec![("Hull".to_string(), 1)]);
    assert_eq!(blockers(&BlendFile::parse(&bytes).unwrap(), "near"), Some(hull));
}

#[test]
fn a_lamp_near_an_object_that_the_add_on_builds_leaves_the_pass_to_it() {
    let mut open = record("hull", 1);
    open["record_key"] = json!("");
    let bytes = lit(vec![(lamp("near", 0.01), false)], open.clone(), Vec::new());
    assert_eq!((passes(&bytes).get("area_lights"), report(&bytes)), (None, None));
    assert_eq!(blockers(&BlendFile::parse(&bytes).unwrap(), "near"), None);
    for (what, height, has_shadow) in [("far away", 0.5, false), ("no search", 0.01, true)] {
        assert_eq!(passes(&lit(vec![(lamp("near", height), has_shadow)], open.clone(), Vec::new()))["area_lights"], 1, "{what}");
    }
}

/// The placeholder of an object that names no material file is its last material (WOR-4284).
#[test]
fn a_lamp_near_an_object_with_no_material_file_finds_its_blockers() {
    let records = vec![json!({"name": "near", "shadow_casting": false})];
    let bytes = room_with_wall(record("hull", 1), Vec::new(), &[lamp("near", 0.01)], records);
    assert_eq!(passes(&bytes)["area_lights"], 1);
    let (_, objects) = blockers(&BlendFile::parse(&bytes).unwrap(), "near").expect("a collection");
    assert_eq!(objects, [("Hull".to_string(), 1)]);
}

#[test]
fn the_terms_that_only_the_game_has_are_off() {
    let window = LightDistance::Punctual(LightWindow { radius_m: 5.0, bulb_radius_m: 0.05, fade_fraction: 0.2, attenuation_tweak: 1.0 });
    let copy = ExtractedLight { specular_multiplier: Some(2.0), ..lamp("copy", 1.0) };
    let own = ExtractedLight { hidden_rays: OB_HIDE_CAMERA | OB_HIDE_GLOSSY, window: Some(window), ..lamp("own", 1.0) };
    let bytes = lit(vec![(copy, true), (own, true), (lamp("plain", 1.0), true)], record("hull", 1), Vec::new());
    let blend = BlendFile::parse(&bytes).unwrap();
    let flags = |name: &str| i16_at(object(&blend, name).data, field("Object", "restrictflag"));
    assert_eq!(["copy", "own", "plain"].map(flags), [OB_HIDE_CAMERA | 1 << 2, OB_HIDE_CAMERA, OB_HIDE_CAMERA]);
    let is_marked = |name: &str| {
        let group = blend.block(ptr_at(object(&blend, name).data, field("Object", "id.properties"))).unwrap();
        let own = blend.list(group.data, field("IDProperty", "data.group"));
        own.iter().any(|property| property.data[field("IDProperty", "name")..].starts_with(b"starbreaker_realistic_changed\0"))
    };
    assert_eq!(["copy", "own", "plain"].map(is_marked), [true, true, false]);
    let is_muted = |link: &Block| i32_at(link.data, field("bNodeLink", "flag")) & 1 << 4 != 0;
    let lamp = blend.block(ptr_at(object(&blend, "own").data, field("Object", "data"))).unwrap();
    let tree = blend.block(ptr_at(lamp.data, field("Lamp", "nodetree"))).unwrap();
    let muted = blend.list(tree.data, field("bNodeTree", "links")).iter().filter(|link| is_muted(link)).count();
    let report = report(&bytes).unwrap();
    assert_eq!((muted, &report["game_term_links_muted"]), (1, &json!(1)));
    assert_eq!((&report["glossy_copies_hidden"], &report["lamps_glossy_shown"]), (&json!(1), &json!(1)));
}
