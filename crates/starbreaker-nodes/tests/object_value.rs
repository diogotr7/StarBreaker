//! The nodes of a value of the object: an Attribute node of the instance, with the default of the graph.

use rustc_hash::FxHashMap;
use serde_json::{json, Map};
use starbreaker_blend::node_tree::{NodeTree, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{object_value_attribute, Library, MaterialInputs};
use starbreaker_shadergraph::parse_graph;

/// The group of a graph whose albedo and smoothness are the two values.
fn library() -> Library {
    let graph = json!({
        "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Test", "variant_key": "0123456789",
        "inputs": [
            {"name": "ground_color", "class": "object_value", "type": "vector", "default": [0.5, 0.25, 0.125]},
            {"name": "ground_gloss", "class": "object_value", "type": "float", "default": 0.75},
            {"name": "normal", "class": "mesh_attribute", "type": "vector", "attribute": "normal"},
        ],
        "regions": [],
        "ops": [
            {"id": "dark", "op": "vmul", "args": [{"input": "ground_color"}, [0.5, 0.5, 0.5]]},
            {"id": "light", "op": "vadd", "args": [{"input": "ground_color"}, {"op": "dark"}]},
            {"id": "gloss", "op": "mul", "args": [{"input": "ground_gloss"}, 0.5]},
        ],
        "outputs": {"lighting_type": "standard", "albedo": {"op": "light"}, "smoothness": {"op": "gloss"}, "normal": {"input": "normal"}, "reflectance": 0.125},
    });
    let graph = parse_graph(&graph.to_string()).unwrap();
    assert_eq!(starbreaker_nodes::refusal(&graph), None);
    let mut library = Library::default();
    library.material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
        values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
        decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    library
}

/// `to` <- `from` for each link, with the label of the node and the identifier of the socket.
fn links(tree: &NodeTree) -> Vec<String> {
    let label = |node: usize| tree.nodes()[node].label.to_string();
    tree.links().map(|((from, output), (to, input))| {
        let output = tree.nodes()[from].outputs().nth(output).unwrap().identifier.to_string();
        format!("{} {input} <- {} {output}", label(to), label(from))
    }).collect()
}

#[test]
fn a_value_of_the_object_is_one_attribute_node_with_the_default_where_it_is_not_there() {
    let library = library();
    let group = library.groups().find(|group| group.name().starts_with("SB Test")).unwrap();
    let nodes: Vec<_> = group.tree.nodes().iter().filter(|node| node.idname() == "ShaderNodeAttribute").collect();
    let labels: Vec<_> = nodes.iter().map(|node| &*node.label).collect();
    assert_eq!(labels.len(), 2, "one node for each value: {labels:?}");
    let links = links(&group.tree);
    for link in [
        "Not there 1 <- ground_color Alpha",
        "Value or default 2 <- ground_color Vector",
        "Not there 1 <- ground_gloss Alpha",
        "Value or default 2 <- ground_gloss Fac",
        "Value or default 0 <- Not there Value",
    ] {
        assert!(links.iter().any(|made| made == link), "{link} is not in {links:#?}");
    }
    let defaults: Vec<SocketValue> = group
        .tree
        .nodes()
        .iter()
        .filter(|node| &*node.label == "Value or default")
        .map(|node| node.inputs().nth(1).unwrap().value)
        .collect();
    assert!(defaults.contains(&SocketValue::Vector([0.5, 0.25, 0.125])) && defaults.contains(&SocketValue::Float(0.75)), "{defaults:?}");
}

#[test]
fn the_name_of_the_attribute_is_fixed() {
    assert_eq!(object_value_attribute("ground_color"), "starbreaker_ground_color");
}
