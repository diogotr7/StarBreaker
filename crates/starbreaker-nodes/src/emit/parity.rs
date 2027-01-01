//! The groups of each graph in `tests/fixtures/emitted_groups.json` are the ones that the old
//! add-on made. `blender_addon/tests/test_graph_plan_parity.py` at the tag `last-material-builder`
//! wrote the file. WOR-4109 added the nodes with the label "Scene value or default" to it,
//! and WOR-5028 changed the order and the mix of the `SB Mip` groups.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::{Driven, Node, NodeGroup, NodeTree, SocketValue, SOCK_HIDDEN};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::parse_graph_value;

use super::stage_groups;
use crate::builder::{Builder, Setting};
use crate::controls::FaceControls;
use crate::library::Library;
use crate::plan::plan_graph;

fn json_value(value: SocketValue) -> Value {
    match value {
        SocketValue::Float(value) => json!(value),
        SocketValue::Vector(value) => json!(value),
        SocketValue::Color(value) => json!(value),
        other => panic!("the emitter sets no {other:?}"),
    }
}

/// The numbers of the file with the precision of a socket.
fn rounded(value: &Value) -> Value {
    let number = |value: &Value| json!(value.as_f64().unwrap() as f32);
    value.as_array().map_or_else(|| number(value), |items| items.iter().map(number).collect())
}

fn storage(node: &Node) -> Option<Vec<u8>> {
    let mut node = node.clone();
    node.storage_mut().map(|storage| {
        let mut bytes = Vec::new();
        storage.write(&mut bytes, b"DATA", 0);
        bytes
    })
}

/// A new node of this type with the settings of the file.
fn with_settings(row: &Map<String, Value>) -> Node {
    let (mut ptrs, mut tree) = (PtrAlloc::new(0x1000), NodeTree::default());
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let node = builder.add(row["type"].as_str().unwrap());
    for (name, value) in row.get("settings").and_then(Value::as_object).into_iter().flatten() {
        let setting = match value {
            Value::String(text) => Setting::Text(text),
            Value::Bool(value) => Setting::Bool(*value),
            other => panic!("setting {name} is {other}"),
        };
        builder.set(node, name, setting);
    }
    tree.node_ref(node).clone()
}

fn check(place: &str, group: &NodeGroup, library: &Library, want: &Map<String, Value>) {
    let sockets = |side: &str, sockets: Vec<_>| -> Vec<Value> {
        let row = |(name, value)| {
            let kind = match value {
                SocketValue::Float(_) => "NodeSocketFloat",
                SocketValue::Color(_) => "NodeSocketColor",
                _ => "NodeSocketVector",
            };
            json!([side, name, kind])
        };
        sockets.into_iter().map(row).collect()
    };
    let mut interface = sockets("INPUT", group.inputs().map(|s| (s.name.to_string(), s.value)).collect());
    interface.extend(sockets("OUTPUT", group.outputs().map(|s| (s.name.to_string(), s.value)).collect()));
    assert_eq!(json!(interface), want["interface"], "{place}: interface");

    let rows: Vec<&Map<String, Value>> = want["nodes"].as_array().unwrap().iter().map(|row| row.as_object().unwrap()).collect();
    let nodes = group.tree.nodes();
    let types: Vec<_> = nodes.iter().map(Node::idname).collect();
    assert_eq!(types, rows.iter().map(|row| row["type"].as_str().unwrap()).collect::<Vec<_>>(), "{place}: nodes in their order");
    let links: Vec<_> = group.tree.links().collect();
    for (index, (node, row)) in nodes.iter().zip(&rows).enumerate() {
        let place = format!("{place}, node {index} {}", node.idname());
        assert_eq!(node.label, row.get("label").and_then(Value::as_str).unwrap_or_default(), "{place}");
        let made = with_settings(row);
        assert_eq!((node.custom1, node.custom2), (made.custom1, made.custom2), "{place}: settings");
        assert_eq!(storage(node), storage(&made), "{place}: settings");
        let user = library.groups.iter().find(|other| other.ptr() == node.id_ptr).map(NodeGroup::name);
        assert_eq!(user, row.get("group").and_then(Value::as_str), "{place}: its group");

        let values = |side: &str, socket: usize| row.get(side).and_then(|values| values.get(socket.to_string())).map(rounded);
        for (socket, spec) in node.inputs().enumerate() {
            if links.iter().any(|(_, to)| *to == (index, socket)) || spec.value == SocketValue::Extension {
                continue;
            }
            match values("inputs", socket) {
                Some(value) => assert_eq!(json_value(spec.value), value, "{place}: input {socket}"),
                // A value that is not in the file is Blender's own.
                None => assert_eq!(Some(spec.value), made.inputs().nth(socket).map(|s| s.value), "{place}: input {socket}"),
            }
        }
        for (socket, spec) in node.outputs().enumerate() {
            if let Some(value) = values("outputs", socket) {
                assert_eq!(json_value(spec.value), value, "{place}: output {socket}");
            }
        }
    }

    let mut links: Vec<_> = links.into_iter().map(|((from, output), (to, input))| [from, output, to, input]).collect();
    links.sort_unstable();
    assert_eq!(json!(links), want["links"], "{place}: links");
    let shown = nodes[0].outputs().enumerate().filter(|(_, socket)| socket.value != SocketValue::Extension);
    let hidden: Vec<_> = shown.filter(|(_, socket)| socket.flag & SOCK_HIDDEN != 0).map(|(index, _)| index).collect();
    assert_eq!(json!(hidden), want["hidden"], "{place}: hidden inputs");

    let drivers: Vec<_> = group
        .tree
        .drivers()
        .map(|(driven, expression, variables)| {
            let Driven::Output(socket) = driven else { panic!("{place}: a driver of {driven:?}") };
            let variables: Vec<_> = variables.iter().map(|v| json!([v.name, v.data_path, v.fallback])).collect();
            json!({"socket": socket, "expression": expression, "variables": variables})
        })
        .collect();
    assert_eq!(json!(drivers), want.get("drivers").cloned().unwrap_or(json!([])), "{place}: drivers");
}

/// A PNG file of this size.
fn mip_file(width: u32, height: u32) -> Vec<u8> {
    let mut file = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(width, height).write_to(&mut file, image::ImageFormat::Png).unwrap();
    file.into_inner()
}

#[test]
fn the_groups_are_the_ones_that_the_add_on_makes() {
    let cases: Vec<Map<String, Value>> = serde_json::from_str(include_str!("../../tests/fixtures/emitted_groups.json")).unwrap();
    for case in &cases {
        let graph = parse_graph_value(case["graph"].clone()).unwrap();
        let textures: FxHashMap<&str, Option<String>> = graph.inputs.iter().map(|input| (&*input.name, Some(format!("//{}.png", input.name)))).collect();
        let mut library = Library::default();
        let mut ptrs = PtrAlloc::new(0x1000);
        // The size of the image in the recorded groups.
        let image = || mip_file(4, 2);
        library.add_mips(&mut ptrs, &graph, &textures, |_| Some(image())).unwrap();
        stage_groups(&mut library, &mut ptrs, &graph, &plan_graph(&graph), &textures);
        let groups = case["groups"].as_array().unwrap();
        assert_eq!(library.groups.len(), groups.len(), "{}", graph.variant_key);
        for want in groups.iter().map(|group| group.as_object().unwrap()) {
            let name = want["name"].as_str().unwrap();
            let place = format!("{}, {name}", graph.variant_key);
            let index = library.group(name).unwrap_or_else(|| panic!("{place} is not made"));
            check(&place, &library.groups[index], &library, want);
        }
        library.write(&mut Vec::new()).unwrap_or_else(|error| panic!("{}: {error}", graph.variant_key));
    }
}

#[test]
fn the_controls_group_is_the_one_that_the_add_on_makes() {
    let want: Map<String, Value> = serde_json::from_str(include_str!("../../tests/fixtures/face_controls.json")).unwrap();
    let face = FaceControls::parse("Me", want["character"].as_object().unwrap()).unwrap();
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let index = library.controls_group(&mut ptrs, &face);
    assert_eq!(index, library.controls_group(&mut ptrs, &face), "one group for the character");
    let group = &library.groups[index];
    let expected = want["group"].as_object().unwrap();
    assert_eq!(group.name(), expected["name"]);
    check("controls", group, &library, expected);
    let names: Vec<_> = group.tree.nodes().iter().skip(1).map(Node::name).collect();
    assert_eq!(json!(names), want["node_names"]);

    let mut out = Vec::new();
    library.write(&mut out).unwrap();
    for text in want["texts"].as_array().unwrap() {
        let text = [text.as_str().unwrap().as_bytes(), &[0]].concat();
        assert!(out.windows(text.len()).any(|bytes| bytes == text), "{:?} is not in the file", String::from_utf8_lossy(&text));
    }
    for row in want["materials"].as_array().unwrap() {
        let of_material = face.of_material(row["material"].as_str().unwrap(), row["index"].as_u64().unwrap() as u32);
        for (input, id) in row["controls"].as_object().unwrap() {
            let controls = of_material.as_ref().unwrap_or_else(|| panic!("no controls for {row}"));
            assert_eq!(controls.value(input).or(controls.pattern(input).map(|(id, _)| id)), id.as_str(), "{input} of {row}");
        }
        assert_eq!(of_material.is_some(), !row["controls"].as_object().unwrap().is_empty(), "{row}");
    }
}
