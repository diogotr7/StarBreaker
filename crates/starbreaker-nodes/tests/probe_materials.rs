//! The materials of a probe box and of lit fog are the ones that the old add-on made.
//!
//! `blender_addon/tests/test_probe_materials_blender.py` at the tag `last-material-builder` wrote
//! `fixtures/probe_materials.json` with Blender 5.1. Its probe has the same values as this file.

use serde_json::{json, Value};
use starbreaker_blend::node_tree::{NodeTree, SocketValue, SOCK_UNAVAILABLE};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{fog_tree, has_setting, probe_tree, AmbientLight, BoxProbe, FogMedium, FogProbe, FogShape, ProbeFrame};

const IMAGES: [&str; 4] = ["near small", "near large", "far small", "far large"];

fn near(made: &Value, wanted: &Value) -> bool {
    match (made, wanted) {
        (Value::Array(made), Value::Array(wanted)) => made.len() == wanted.len() && made.iter().zip(wanted).all(|(made, wanted)| near(made, wanted)),
        (Value::Number(made), Value::Number(wanted)) => (made.as_f64().unwrap() - wanted.as_f64().unwrap()).abs() < 1e-7,
        _ => made == wanted,
    }
}

fn value(value: SocketValue) -> Value {
    match value {
        SocketValue::Float(v) => json!(v),
        SocketValue::Vector(v) => json!(v),
        SocketValue::Color(v) => json!(v),
        SocketValue::Text(v) => json!(v),
        _ => Value::Null,
    }
}

fn check(tree: &NodeTree, name: &str) {
    let golden: Value = serde_json::from_str(include_str!("fixtures/probe_materials.json")).unwrap();
    let golden = &golden[name];
    let rows = golden["nodes"].as_array().unwrap();
    let names: Vec<_> = tree.nodes().iter().map(|node| json!(node.name())).collect();
    assert_eq!(names, rows.iter().map(|row| row["name"].clone()).collect::<Vec<_>>());
    for (node, row) in tree.nodes().iter().zip(rows) {
        let at = format!("{name}: {}", node.name());
        assert_eq!(node.idname(), row["type"], "{at}");
        let image = if node.id_ptr == 0 { Value::Null } else { json!(IMAGES[node.id_ptr as usize - 1]) };
        assert_eq!(image, row["image"], "{at}");
        for (setting, wanted) in row["settings"].as_object().unwrap() {
            assert!(match wanted {
                Value::Bool(wanted) => (node.custom2 != 0) == *wanted,
                wanted => has_setting(node, setting, wanted.as_str().unwrap()),
            }, "{at}: {setting} is not {wanted}");
        }
        let inputs: Vec<_> = node.inputs().map(|socket| json!([socket.identifier, socket.flag & SOCK_UNAVAILABLE == 0, value(socket.value)])).collect();
        assert!(near(&json!(inputs), &row["inputs"]), "{at}: {} is not {}", json!(inputs), row["inputs"]);
    }
    let mut links: Vec<_> = tree
        .links()
        .map(|((from, output), (to, input))| {
            let (from, to) = (tree.node_ref(from), tree.node_ref(to));
            [from.name().to_string(), from.outputs().nth(output).unwrap().identifier.to_string(), to.name().to_string(), to.inputs().nth(input).unwrap().identifier.to_string()]
        })
        .collect();
    links.sort();
    assert_eq!(json!(links), golden["links"], "{name}");
    assert_eq!(tree.write_embedded(&mut Vec::new(), 0x10, 0x20), Ok(()));
}

fn light() -> AmbientLight {
    AmbientLight { position: [1.0, 2.0, 3.0], radius: 5.0, color: [1.5, 0.5, 1.0] }
}

#[test]
fn a_probe_box_has_the_nodes_of_the_add_on() {
    let own = BoxProbe {
        frame: None, half: [1.0, 2.0, 4.0], falloff_max: 0.25, color: [1.0, 0.5, 0.25], intensity: 2.0, specular_multiplier: 0.5,
        diffuse_image: 1, specular_image: 2,
    };
    let frame = Some(ProbeFrame { location: [1.0, -2.0, 0.5], rotation: [0.1, 0.2, 0.3] });
    let other = BoxProbe { frame, falloff_max: 0.0, intensity: 3.0, diffuse_image: 3, specular_image: 4, ..own.clone() };
    check(&probe_tree(&mut PtrAlloc::new(0x1000), &[other, own], &[light()]), "box");
}

#[test]
fn lit_fog_has_the_nodes_of_the_add_on() {
    let probe = |image| FogProbe {
        to_box: [[1.0, 0.0, 0.0, 0.5], [0.0, 0.0, 2.0, -1.0], [0.0, -4.0, 0.0, 0.25]],
        to_cube: [[1.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0.0, -4.0, 0.0]],
        image, color: [1.0, 0.5, 0.25], intensity: 2.0,
    };
    let soft = FogMedium { density: 0.1, offset: 0.25, inv_soft_edge: Some(1.6), noise_offset: 0.5 };
    let hard = FogMedium { inv_soft_edge: None, ..soft };
    let color = [0.25, 0.5, 1.0];
    let ptrs = &mut PtrAlloc::new(0x1000);
    check(&fog_tree(ptrs, FogShape::Ellipsoid, color, &soft, &[probe(1), probe(3)], &[light()]), "fog");
    check(&fog_tree(ptrs, FogShape::Box, color, &hard, &[probe(1)], &[]), "hard fog");
}
