//! A node group of this crate against the one of the add-on, as `blender_addon/tests/node_group_report.py`
//! writes it with Blender 5.1: [`assert_same`].

use serde_json::{json, Value};
use starbreaker_blend::node_tree::{Driven, NodeGroup, SocketSpec, SocketValue, SOCK_HIDE_VALUE, SOCK_UNAVAILABLE};
use starbreaker_nodes::has_setting;

fn name_of(names: &[(u64, &str)], address: u64) -> Value {
    names.iter().find(|(known, _)| *known == address).map_or(Value::Null, |(_, name)| json!(name))
}

fn value(names: &[(u64, &str)], value: SocketValue) -> Value {
    match value {
        SocketValue::Float(v) => json!(v),
        SocketValue::Int(v) => json!(v),
        SocketValue::Bool(v) => json!(v),
        SocketValue::Text(v) => json!(v),
        SocketValue::Object(address) | SocketValue::Material(address) => name_of(names, address),
        SocketValue::Geometry => Value::Null,
        other => panic!("the group has no {other:?}"),
    }
}

fn used<'a>(sockets: impl Iterator<Item = &'a SocketSpec>) -> Vec<(usize, &'a SocketSpec)> {
    sockets.enumerate().filter(|(_, socket)| socket.flag & SOCK_UNAVAILABLE == 0).collect()
}

/// The group has the name, the nodes with their settings, the links and the drivers of `golden`.
/// `names`: the objects and materials by their address.
pub fn assert_same(group: &NodeGroup, golden: &Value, names: &[(u64, &str)]) {
    let tree = &group.tree;
    assert_eq!(json!(group.name()), golden["name"]);

    let rows = golden["nodes"].as_array().unwrap();
    assert_eq!(tree.nodes().len(), rows.len());
    for (index, (node, row)) in tree.nodes().iter().zip(rows).enumerate() {
        assert_eq!(json!([node.name(), node.idname(), node.location]), json!([row["name"], row["type"], row["location"]]));
        for (setting, wanted) in row["settings"].as_object().unwrap() {
            assert!(has_setting(node, setting, wanted.as_str().unwrap()), "{}: {setting} is not {wanted}", node.name());
        }
        let inputs: Vec<_> = used(node.inputs())
            .into_iter()
            .map(|(input, socket)| {
                let shown = socket.flag & SOCK_HIDE_VALUE == 0 && !tree.links().any(|(_, to)| to == (index, input));
                json!([socket.name, value_of(names, shown, socket)])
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
                variables.iter().map(|v| json!([v.name, "SINGLE_PROP", name_of(names, v.object.unwrap()), v.data_path])).collect();
            json!([path, expression, variables])
        })
        .collect();
    assert_eq!(json!(drivers), golden["drivers"]);
    group.write(&mut Vec::new()).expect("a complete tree");
}

fn value_of(names: &[(u64, &str)], shown: bool, socket: &SocketSpec) -> Value {
    match socket.value {
        SocketValue::Menu(_) | SocketValue::Extension => Value::Null,
        known if shown => value(names, known),
        _ => Value::Null,
    }
}
