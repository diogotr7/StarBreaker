//! A character's material in the tree: the inputs that a face control gives, and the texture slots
//! that a pattern control switches. `emit/parity.rs` compares the controls group with the recorded
//! one.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::{NodeTree, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{FaceControls, Library, MaterialInputs, TextureSlot};
use starbreaker_shadergraph::parse_graph;

/// The tree of a material with a control of `Tint`, one of the slot of `Mask`, and one that no input has.
fn tree(library: &mut Library, pattern_on: bool) -> NodeTree {
    let graph = parse_graph(include_str!("fixtures/two_stages.json")).unwrap();
    let Value::Object(values) = json!({"Tint": [0.25, 0.5, 1], "Tiling": 4.0}) else { unreachable!() };
    let textures = ["Mask", "Colour", "Bumps", "Table"].into_iter().map(|name| (name, Some(format!("//{name}.png")))).collect();
    let target = json!([{"material": "me/head.mtl", "submaterials": [3]}]);
    let Value::Object(character) = json!({"controls": [
        {"id": "Skin/Gloss", "input": "Gloss", "type": "float", "value": 1.0, "targets": target},
        {"id": "Skin/Tone", "input": "Tint", "type": "colour", "value": [1.0, 0.0, 0.0], "targets": target},
        {"id": "Skin/Mask", "input": "TexSlot5", "type": "pattern", "value": pattern_on, "targets": target},
    ]}) else { unreachable!() };
    let face = FaceControls::parse("Me", &character).unwrap();
    let face = face.of_material("Data/Me/head.mtl", 3).unwrap();
    let slots: FxHashMap<_, _> = [
        ("Mask", TextureSlot { name: "TexSlot5", default: Some("//White.png".into()) }),
        ("Colour", TextureSlot { name: "TexSlot9", default: Some("//White.png".into()) }),
    ].into_iter().collect();
    let inputs = MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &slots, face: Some(&face),
    };
    library.material_tree(&mut PtrAlloc::new(0x1000), &graph, inputs)
}

#[test]
fn a_control_gives_the_input_in_place_of_the_value() {
    let mut library = Library::default();
    let tree = tree(&mut library, true);
    let controls: Vec<_> = tree.nodes().iter().enumerate().filter(|(_, node)| node.name() == "SB Character Controls").collect();
    let [(node, stored)] = controls[..] else { panic!("one node for all inputs, not {}", controls.len()) };
    assert_eq!(stored.label, "SB Character Controls");
    let used: Vec<_> = tree
        .links()
        .filter(|((from, _), _)| *from == node)
        .map(|((_, output), (to, input))| {
            (stored.outputs().nth(output).unwrap().name.to_string(), tree.node_ref(to).inputs().nth(input).unwrap().name.to_string())
        })
        .collect();
    assert!(!used.is_empty() && used.iter().all(|link| *link == ("Skin/Tone".to_string(), "Tint".to_string())), "{used:?}");
    // The number of `Tiling` has no control.
    let tilings: Vec<_> = tree.nodes().iter().flat_map(|node| node.inputs()).filter(|input| input.name == "Tiling").map(|input| input.value).collect();
    assert!(!tilings.is_empty() && tilings.iter().all(|value| *value == SocketValue::Float(4.0)), "{tilings:?}");
    // The free name goes to the next group node, as in Blender.
    let groups: Vec<_> = tree.nodes().iter().filter(|node| node.idname() == "ShaderNodeGroup").map(|node| node.name()).collect();
    assert_eq!(groups, ["Group", "Group.001", "SB Character Controls", "Group.002"]);
}

#[test]
fn a_pattern_control_keeps_both_images_and_shows_the_one_of_its_state() {
    for (on, path) in [(true, "//Mask.png"), (false, "//White.png")] {
        let mut library = Library::default();
        let tree = tree(&mut library, on);
        let kept: Vec<_> = library.images().filter(|image| image.fake_user).map(|image| &*image.path).collect();
        assert_eq!(kept, ["//Mask.png", "//White.png"], "only the images of the pattern");
        let mask = tree.nodes().iter().find(|node| node.label == "Mask").unwrap();
        let shown = library.images().find(|image| image.ptr() == mask.id_ptr).unwrap();
        assert_eq!(shown.path, path);

        let mut out = Vec::new();
        tree.write_embedded(&mut out, 1, 2).unwrap();
        let has = |text: &str| out.windows(text.len()).any(|bytes| bytes == text.as_bytes());
        for text in ["TexSlot5\0", "TexSlot9\0", "Skin/Mask\0", "SB Character Controls Me\0", "Mask.png (stored)\0", "White.png (stored)\0"] {
            assert!(has(text), "{text} is not on a node");
        }
    }
}

#[test]
fn a_name_that_blender_cuts_is_refused() {
    let controls = |kind: &str, value: Value| -> Map<String, Value> {
        let id = "x".repeat(50);
        json!({"controls": [{"id": id, "input": "A", "type": kind, "value": value}]}).as_object().unwrap().clone()
    };
    assert!(FaceControls::parse("Me", &controls("float", json!(1.0))).is_ok());
    // The property of a pattern has a prefix.
    assert!(FaceControls::parse("Me", &controls("pattern", json!(true))).unwrap_err().contains("a name that Blender cuts"));
}
