//! The node group of a skin medium is the one that the add-on makes.
//!
//! `blender_addon/tests/test_skin_medium_blender.py` writes `fixtures/skin_medium.json` with
//! Blender 5.1 and checks it. The host `body` has the sources `head` and `teeth`.

use serde_json::{json, Value};
use starbreaker_blend::node_tree::{Driven, NodeGroup, SocketSpec, SocketValue, SOCK_HIDE_VALUE, SOCK_UNAVAILABLE};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{skin_medium_group, type_scatters, SkinSource};
use starbreaker_shadergraph::LightingType::*;

const NAMES: [(u64, &str); 4] = [(1, "head"), (2, "teeth"), (3, "head"), (4, "teeth")];

fn group() -> NodeGroup {
    let source = |name, object, materials| SkinSource { name, object, hidden: false, materials };
    skin_medium_group(&mut PtrAlloc::new(0x1000), "body", &[source("head", 1, &[3]), source("teeth", 2, &[4])])
}

fn name_of(address: u64) -> Value {
    NAMES.iter().find(|(known, _)| *known == address).map_or(Value::Null, |(_, name)| json!(name))
}

fn value(value: SocketValue) -> Value {
    match value {
        SocketValue::Float(v) => json!(v),
        SocketValue::Int(v) => json!(v),
        SocketValue::Bool(v) => json!(v),
        SocketValue::Text(v) => json!(v),
        SocketValue::Object(address) | SocketValue::Material(address) => name_of(address),
        SocketValue::Geometry => Value::Null,
        other => panic!("the group has no {other:?}"),
    }
}

fn used<'a>(sockets: impl Iterator<Item = &'a SocketSpec>) -> Vec<(usize, &'a SocketSpec)> {
    sockets.enumerate().filter(|(_, socket)| socket.flag & SOCK_UNAVAILABLE == 0).collect()
}

#[test]
fn the_group_is_the_one_of_the_add_on() {
    let golden: Value = serde_json::from_str(include_str!("fixtures/skin_medium.json")).unwrap();
    let group = group();
    let tree = &group.tree;
    assert_eq!(json!(group.name()), golden["name"]);

    let rows = golden["nodes"].as_array().unwrap();
    assert_eq!(tree.nodes().len(), rows.len());
    for (index, (node, row)) in tree.nodes().iter().zip(rows).enumerate() {
        assert_eq!(json!([node.name(), node.idname(), node.location]), json!([row["name"], row["type"], row["location"]]));
        let inputs: Vec<_> = used(node.inputs())
            .into_iter()
            .map(|(input, socket)| {
                let shown = socket.flag & SOCK_HIDE_VALUE == 0 && !tree.links().any(|(_, to)| to == (index, input));
                json!([socket.name, value_of(shown, socket)])
            })
            .collect();
        // The type names of the sockets are in the file; a menu has the text of its item there.
        let want: Vec<_> = row["inputs"].as_array().unwrap().iter().map(|socket| json!([socket[0], if socket[1] == "NodeSocketMenu" { Value::Null } else { socket[2].clone() }])).collect();
        assert_eq!(json!(inputs), json!(want), "{}", node.name());
        let outputs: Vec<_> = used(node.outputs()).into_iter().map(|(_, socket)| json!(socket.name)).collect();
        let want: Vec<_> = row["outputs"].as_array().unwrap().iter().map(|socket| socket[0].clone()).collect();
        assert_eq!(json!(outputs), json!(want), "{}", node.name());
    }

    let links: Vec<_> = tree
        .links()
        .map(|((from, output), (to, input))| {
            let (from, to) = (tree.node_ref(from), tree.node_ref(to));
            json!([from.name(), from.outputs().nth(output).unwrap().name, to.name(), to.inputs().nth(input).unwrap().name])
        })
        .collect();
    assert_eq!(json!(links), golden["links"]);

    let drivers: Vec<_> = tree
        .drivers()
        .map(|(driven, expression, variables)| {
            let Driven::Input((node, input)) = driven else { panic!("{driven:?}") };
            let node = tree.node_ref(node);
            let path = format!("nodes[\"{}\"].inputs[\"{}\"].default_value", node.name(), node.inputs().nth(input).unwrap().name);
            let variables: Vec<_> =
                variables.iter().map(|v| json!([v.name, "SINGLE_PROP", name_of(v.object.unwrap()), v.data_path])).collect();
            json!([path, expression, variables])
        })
        .collect();
    assert_eq!(json!(drivers), golden["drivers"]);
    group.write(&mut Vec::new()).expect("a complete tree");
}

fn value_of(shown: bool, socket: &SocketSpec) -> Value {
    match socket.value {
        SocketValue::Menu(_) | SocketValue::Extension => Value::Null,
        known if shown => value(known),
        _ => Value::Null,
    }
}

/// Blender cuts a node name, and gives the second of two equal ones a number.
#[test]
fn a_long_object_name_is_cut() {
    let names = ["a", "b"].map(|end| format!("{}{end}", "x".repeat(70)));
    let sources = names.each_ref().map(|name| SkinSource { name, object: 1, hidden: true, materials: &[] });
    let group = skin_medium_group(&mut PtrAlloc::new(0x1000), "body", &sources);
    let switches: Vec<_> = group.tree.nodes().iter().filter(|node| node.idname() == "GeometryNodeSwitch").map(|node| node.name().to_string()).collect();
    assert_eq!(switches, [format!("Show {}", "x".repeat(58)), format!("Show {}.001", "x".repeat(54))]);
    group.write(&mut Vec::new()).expect("names that fit");
}

#[test]
fn only_the_light_of_skin_and_eyes_scatters() {
    let types = [Standard, Skin, Eye, Hair, Cloth, ClearCoat, Glass, Unlit, HairLobes];
    assert_eq!(types.into_iter().filter(|lighting| type_scatters(*lighting)).collect::<Vec<_>>(), [Skin, Eye]);
}
