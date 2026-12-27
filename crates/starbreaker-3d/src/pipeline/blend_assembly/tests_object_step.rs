//! Tests of what the add-on's per-object step (`rebuild_object_materials`) leaves on a mesh object, read back from
//! `scene.blend`: the modifiers for NoDraw faces and glass panes (`face_modifiers`), the palette and the mark
//! of a screen that is off. Then `starbreaker_ready` has the mark of the step (`materials`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, i32_at, ptr_at, BlendFile};

use super::tests_scene_materials::{file, instance, package_files, record, slot, text_with, GRAPH};
use super::*;
use crate::types::SubMesh;

const WINDOW: &str = "Data/Objects/window.blend";

/// A mesh with one square for each of the first two slots. Each other slot has no face.
fn window(slots: u32) -> Vec<u8> {
    let mut mesh = Mesh::empty();
    let square = |z: f32| [[-1.0, -1.0, z], [1.0, -1.0, z], [1.0, 1.0, z], [-1.0, 1.0, z]];
    mesh.positions = [square(0.0), square(4.0)].concat();
    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 8]);
    mesh.indices = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
    mesh.uvs = Some(vec![[0.0, 0.0]; 8]);
    let part = |place: u32| SubMesh {
        zone: None, material_name: Some(format!("own{place}")), material_id: place, source_material_id: None, first_index: 6 * place.min(2),
        num_indices: if place < 2 { 6 } else { 0 }, first_vertex: 4 * place.min(1), num_vertices: 4, node_parent_index: 0,
    };
    mesh.submeshes = (0..slots).map(part).collect();
    mesh_to_blend("Window", &mesh, &None, None, None, &[], &[]).unwrap()
}

fn object(name: &str, slots: &[&str]) -> LinkedMeshInstance {
    let id = |name: &str| if name == "glass" { 1 } else if name == "stencil" { 2 } else { 3 };
    LinkedMeshInstance {
        name: name.into(), source_object_name: name.into(), mesh_name: "Window".into(), mesh_asset: WINDOW.into(), blend_path: format!("//../../{WINDOW}"),
        ..instance(slots.iter().map(|name| slot(name, id(name))).collect())
    }
}

fn scene(cull_back: bool, with_mesh: bool, objects: &[LinkedMeshInstance]) -> Vec<u8> {
    let (mut glass, mut stencil) = (record("glass", 1), record("stencil", 2));
    glass["shader_family"] = json!("GlassPBR");
    glass["alpha_config"] = json!({"cull_back": cull_back});
    stencil["shader_family"] = json!("NoDraw");
    let mut files = package_files(GRAPH, vec![glass, stencil, record("frame", 3)]);
    if with_mesh {
        files.push(file(WINDOW, window(3)));
    }
    let refs = HashSet::from([(WINDOW.to_ascii_lowercase(), "Pane".to_string())]);
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", objects, &[], &HashMap::new(), &refs, &refs, LARGE_HULL_DECAL_LIFT, None,
        Some(&package_files::PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
}

/// The modifiers of an object in stack order: the name, the name of the node group, and the number of the modifier.
fn modifiers(blend: &BlendFile, name: &str) -> Vec<(String, String, i32)> {
    let (base, nodes) = (layout("ModifierData"), layout("NodesModifierData"));
    let object = blend.ids(b"OB").find(|block| block.id_name() == name).unwrap();
    let list = blend.list(object.data, layout("Object").offset("modifiers"));
    let modifier = |data: &[u8]| {
        let is_nodes = i32_at(data, base.offset("type")) == 57;
        let group = if is_nodes { blend.block(ptr_at(data, nodes.offset("node_group"))).unwrap().id_name().to_string() } else { String::new() };
        (cstr(data, base.offset("name"), 64).to_string(), group, i32_at(data, base.offset("persistent_uid")))
    };
    list.iter().map(|block| modifier(block.data)).collect()
}

fn groups(blend: &BlendFile) -> Vec<String> {
    let mut names: Vec<_> = blend.ids(b"NT").map(|group| group.id_name().to_string()).filter(|name| name.contains("Faces") || name.contains("Panes")).collect();
    names.sort();
    names
}

#[test]
fn nodraw_faces_leave_the_mesh_and_glass_panes_move_apart() {
    let objects = [object("Pane", &["glass", "stencil"]), object("Other", &["glass", "stencil"]), object("Turned", &["stencil", "frame"]), object("Frame", &["frame", "frame"])];
    let bytes = scene(true, true, &objects);
    let blend = BlendFile::parse(&bytes).unwrap();
    let nodraw = |slot: u32| ("StarBreaker NoDraw Faces".to_string(), format!("StarBreaker NoDraw Faces {slot}"));
    let glass = ("StarBreaker Glass Panes".to_string(), "StarBreaker Glass Panes 0".to_string());
    let found = |name: &str| modifiers(&blend, name).into_iter().map(|(name, group, _)| (name, group)).collect::<Vec<_>>();
    let offset = ("StarBreaker Decal Offset".to_string(), String::new());
    assert_eq!(found("Pane"), [nodraw(1), glass.clone(), offset]);
    assert_eq!(found("Other")[..2], [nodraw(1), glass]);
    assert_eq!(found("Turned")[0], nodraw(0));
    assert!(found("Frame").iter().all(|(_, group)| group.is_empty()));
    assert_eq!(groups(&blend), ["StarBreaker Glass Panes 0", "StarBreaker NoDraw Faces 0", "StarBreaker NoDraw Faces 1"], "one group for the same slots");
    let numbers: HashSet<i32> = modifiers(&blend, "Pane").iter().map(|modifier| modifier.2).collect();
    assert_eq!(numbers.len(), 3, "each modifier has a number of its own");
}

#[test]
fn a_slot_with_no_face_and_glass_that_shows_both_sides_change_nothing() {
    let bytes = scene(true, true, &[object("Pane", &["frame", "frame", "glass"])]);
    assert!(groups(&BlendFile::parse(&bytes).unwrap()).is_empty());
    let bytes = scene(false, true, &[object("Pane", &["glass", "frame"])]);
    assert!(groups(&BlendFile::parse(&bytes).unwrap()).is_empty());
}

/// The add-on then makes the modifiers.
#[test]
fn an_object_whose_mesh_is_not_in_the_export_has_no_modifier() {
    let bytes = scene(true, false, &[object("Pane", &["glass", "stencil"])]);
    assert!(groups(&BlendFile::parse(&bytes).unwrap()).is_empty());
}

/// `palettes.json` has the neutral palette for a surface with none.
#[test]
fn an_object_names_the_palette_that_it_wears() {
    // The material names it too, so a second object with the same material counts.
    let named = |palette: Option<&str>, id: &str, objects: &[&str]| {
        let objects: Vec<_> = objects.iter().map(|name| LinkedMeshInstance { palette_id: palette.map(str::to_string), ..object(name, &["frame"]) }).collect();
        let bytes = scene(true, true, &objects);
        let blend = BlendFile::parse(&bytes).unwrap();
        blend.blocks().filter(|block| block.data.strip_suffix(&[0]) == Some(id.as_bytes())).count()
    };
    let of_second = |palette, id| named(palette, id, &["Pane", "Other"]) - named(palette, id, &["Pane"]);
    assert_eq!(of_second(None, "palette/neutral"), 1, "the object");
    assert_eq!(of_second(Some("palette/blue"), "palette/blue"), 2, "the object and its anchor");
    assert_eq!(of_second(Some("palette/blue"), "palette/neutral"), 0);
}

#[test]
fn an_object_with_a_screen_that_is_off_has_the_mark() {
    let with_ui = |is_off: Value| {
        let ui = json!({"generated_image_path": "Data/UI/a.png", "default_state_is_off": is_off});
        scene(true, true, &[LinkedMeshInstance { ui_bindings: vec![ui], ..object("Pane", &["frame"]) }])
    };
    let mark = b"starbreaker_ui_default_state_is_off";
    let has_mark = |bytes: Vec<u8>| bytes.windows(mark.len()).any(|window| window == mark);
    assert!(has_mark(with_ui(json!(true))));
    assert!(!has_mark(with_ui(json!(false))));
}

/// The version of the per-object step on the package root.
fn mark(bytes: &[u8]) -> Option<Value> {
    serde_json::from_str::<Value>(&text_with(bytes, "\"passes\"").unwrap()).unwrap().get("materials").cloned()
}

#[test]
fn the_step_is_finished_when_each_slot_is() {
    assert_eq!(mark(&scene(true, true, &[object("Pane", &["glass", "stencil"]), object("Frame", &["frame"])])), Some(json!(1)));
    // The step does not visit an object with no material file.
    let bare = LinkedMeshInstance { material_sidecar: None, ..object("Bare", &["frame"]) };
    assert_eq!(mark(&scene(true, true, &[object("Pane", &["frame"]), bare])), Some(json!(1)));
}

#[test]
fn one_slot_for_the_add_on_leaves_the_step_open() {
    let mut open = object("Open", &["frame", "frame"]);
    open.material_slots[1].source_id = None;
    assert_eq!(mark(&scene(true, true, &[object("Pane", &["glass"]), open])), None, "a slot with no ID");
}

/// The exporter finishes it: nothing draws it (`unlisted_record`).
#[test]
fn a_slot_whose_id_the_sidecar_does_not_have_is_finished() {
    let mut unlisted = object("Unlisted", &["frame"]);
    unlisted.material_slots[0].source_id = Some(9);
    assert_eq!(mark(&scene(true, true, &[object("Pane", &["glass"]), unlisted])), Some(json!(1)));
}

#[test]
fn modifiers_that_the_add_on_makes_leave_the_step_open() {
    assert_eq!(mark(&scene(true, false, &[object("Pane", &["glass", "stencil"])])), None);
}

/// Only the add-on finds the UI of another object with the same mesh.
#[test]
fn a_mark_from_the_ui_of_another_object_leaves_the_step_open() {
    let marks = |ui: Value, sidecar: Option<&str>| {
        let own = LinkedMeshInstance { ui_bindings: vec![ui], ..object("Pane", &["frame"]) };
        let other = LinkedMeshInstance { material_sidecar: sidecar.map(str::to_string), ..object("Other", &["frame"]) };
        mark(&scene(true, true, &[own, other]))
    };
    let picture = "Data/UI/a.png";
    let sidecar = Some(super::tests_scene_materials::SIDECAR);
    assert_eq!(marks(json!({"generated_image_path": picture, "default_state_is_off": true}), sidecar), None);
    assert_eq!(marks(json!({"generated_image_path": picture, "owner_visibility_tags": ["Vehicle"]}), sidecar), None);
    assert_eq!(marks(json!({"generated_image_path": picture, "default_state_is_off": false}), sidecar), Some(json!(1)));
    assert_eq!(marks(json!({"generated_image_path": picture, "default_state_is_off": true}), None), Some(json!(1)));
}
