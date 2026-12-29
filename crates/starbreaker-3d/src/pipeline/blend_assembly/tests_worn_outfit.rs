//! Tests of what the outfit and the face options of a character hide (`worn_outfit`), read back from the bytes
//! of `scene.blend`: a file that a user opens with no add-on shows the character as after an outfit change.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, i16_at, i32_at, ptr_at, BlendFile};

use super::tests_paint_table::Properties;
use super::tests_scene_materials::{instance, package_files, record, slot, write_scene, GRAPH};
use super::*;

const MARK: &str = "starbreaker_hidden_by_outfit";
/// A zone hash with the top bit set: the face attribute has the same bits as an `i32`.
const HIGH_ZONE: u32 = 0xF000_0001;

/// A character with a body of two meshes, a shirt, a cap and three hair styles.
fn character(outfit: Value) -> Vec<u8> {
    let mut files = package_files(GRAPH, vec![record("skin", 1)]);
    let option = |id: &str, objects: Value| json!({"id": id, "exported": true, "objects": objects});
    let slots = json!([
        {"id": "Hair", "kind": "item", "current": "short", "options": [
            option("", json!([])), option("short", json!(["short", "cap"])), option("long", json!(["long"])),
        ]},
        {"id": "Makeup", "kind": "pattern", "current": "red", "options": [{"id": "blue", "objects": ["shirt"]}]},
    ]);
    let character = json!({"outfit": outfit, "choices": {"slots": slots}});
    files[0].bytes = json!({"root_entity": {"palette_id": null, "character": character}}).to_string().into_bytes();
    let object = |entity: &str, name: &str| LinkedMeshInstance {
        entity_name: entity.into(), name: name.into(), source_object_name: name.into(), ..instance(vec![slot("skin", 1)])
    };
    let objects = [("body", "torso"), ("body", "arms"), ("shirt", "shirt"), ("cap", "cap"), ("short", "short"), ("long", "long")];
    write_scene(&files, &objects.map(|(entity, name)| object(entity, name)), None)
}

fn outfit(body: Value, shirt: Value, covered: Value) -> Value {
    json!({
        "body": {"object": "body", "covered_zones": body}, "pieces": [{"object": "shirt", "covered_zones": shirt}],
        "covered_objects": covered,
    })
}

/// The modifiers of an object: the name, and the node group of a Geometry Nodes modifier.
fn modifiers(blend: &BlendFile, name: &str) -> Vec<(String, String)> {
    let (base, nodes) = (layout("ModifierData"), layout("NodesModifierData"));
    let object = blend.ids(b"OB").find(|block| block.id_name() == name).unwrap();
    let modifier = |data: &[u8]| {
        let is_nodes = i32_at(data, base.offset("type")) == 57;
        let group = if is_nodes { blend.block(ptr_at(data, nodes.offset("node_group"))).unwrap().id_name().to_string() } else { String::new() };
        (cstr(data, base.offset("name"), 64).to_string(), group)
    };
    blend.list(object.data, layout("Object").offset("modifiers")).iter().map(|block| modifier(block.data)).collect()
}

/// (hidden in the render, hidden in the view layer, disabled in the viewport, marked for the add-on).
fn hidden(blend: &BlendFile, name: &str) -> (bool, bool, bool, bool) {
    let object = blend.ids(b"OB").find(|block| block.id_name() == name).unwrap();
    let flags = i16_at(object.data, layout("Object").offset("restrictflag"));
    let scene = blend.ids(b"SC").next().unwrap();
    let view_layer = &blend.list(scene.data, layout("Scene").offset("view_layers"))[0];
    let bases = blend.list(view_layer.data, layout("ViewLayer").offset("object_bases"));
    let base = bases.iter().find(|base| ptr_at(base.data, layout("Base").offset("object")) == object.old_ptr);
    let in_view_layer = base.is_some_and(|base| i16_at(base.data, layout("Base").offset("flag")) & 0x100 != 0);
    let marked = Properties { blend }.has(name, MARK);
    (flags & 4 != 0, in_view_layer, flags & 1 != 0, marked)
}

const HIDDEN: (bool, bool, bool, bool) = (true, true, false, true);
const SHOWN: (bool, bool, bool, bool) = (false, false, false, false);

#[test]
fn the_covered_zones_of_an_item_leave_each_of_its_meshes() {
    let bytes = character(outfit(json!([7, HIGH_ZONE]), json!([]), json!([])));
    let blend = BlendFile::parse(&bytes).unwrap();
    let zones = [("StarBreaker Zones".to_string(), "StarBreaker Zones of body".to_string())];
    assert_eq!(modifiers(&blend, "torso")[..1], zones);
    assert_eq!(modifiers(&blend, "arms")[..1], zones);
    for name in ["shirt", "cap"] {
        assert!(modifiers(&blend, name).iter().all(|(name, _)| *name != "StarBreaker Zones"), "{name} has no covered zone");
    }
    let groups: Vec<_> = blend.ids(b"NT").filter(|group| group.id_name().starts_with("StarBreaker Zones")).collect();
    assert_eq!(groups.len(), 1, "the meshes of an item share the group");
    let compared = |value: i32| blend.blocks().any(|block| block.data.len() == layout("bNodeSocketValueInt").size && i32_at(block.data, layout("bNodeSocketValueInt").offset("value")) == value);
    assert!(compared(7) && compared(HIGH_ZONE as i32));
}

#[test]
fn a_covered_object_and_an_option_that_is_not_chosen_are_hidden_as_the_add_on_hides_them() {
    let bytes = character(outfit(json!([]), json!([]), json!(["cap"])));
    let blend = BlendFile::parse(&bytes).unwrap();
    for name in ["cap", "cap_anchor", "long", "long_anchor"] {
        assert_eq!(hidden(&blend, name), HIDDEN, "{name}");
    }
    for name in ["torso", "arms", "shirt", "short", "short_anchor"] {
        assert_eq!(hidden(&blend, name), SHOWN, "{name}");
    }
}

#[test]
fn a_covered_option_that_is_chosen_is_hidden_too() {
    let bytes = character(outfit(json!([]), json!([]), json!(["cap", "short"])));
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(hidden(&blend, "short"), HIDDEN);
}

#[test]
fn a_package_with_no_character_hides_nothing() {
    let object = LinkedMeshInstance { name: "seat".into(), ..instance(vec![slot("skin", 1)]) };
    let bytes = write_scene(&package_files(GRAPH, vec![record("skin", 1)]), &[object], None);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(hidden(&blend, "seat"), SHOWN);
    assert!(modifiers(&blend, "seat").iter().all(|(name, _)| *name != "StarBreaker Zones"));
}
