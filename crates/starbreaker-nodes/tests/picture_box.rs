//! The nodes of a graph that draws pictures of an object on its box: the box from the mesh, the viewer and the axes of the
//! object from the scene, and a surface that only the front of a face draws.

use rustc_hash::FxHashMap;
use serde_json::{json, Map};
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{lit_by_normal_alone, Library, MaterialInputs, BOX_AXIS_ATTRIBUTES, BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE};
use starbreaker_shadergraph::{parse_graph, ShaderGraph};

fn graph(on_box: bool) -> ShaderGraph {
    let vector = |name: &str| json!({"name": name, "class": "view", "type": "vector"});
    let attribute = |name: &str| json!({"name": name, "class": "mesh_attribute", "type": "vector", "attribute": name});
    let place = if on_box { ["box_point", "box_size"] } else { ["position", "color"] };
    let graph = json!({
        "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Test", "variant_key": "0123456789",
        "inputs": [attribute(place[0]), attribute(place[1]), vector("view_object"), vector("object_x"), vector("object_z")],
        "regions": [],
        "ops": [
            {"id": "a", "op": "vadd", "args": [{"input": place[0]}, {"input": place[1]}]},
            {"id": "b", "op": "vadd", "args": [{"op": "a"}, {"input": "view_object"}]},
            {"id": "n", "op": "vadd", "args": [{"input": "object_x"}, {"input": "object_z"}]},
        ],
        "outputs": {"lighting_type": "standard", "albedo": {"op": "b"}, "smoothness": 0.5, "normal": {"op": "n"}, "reflectance": 0.125},
    });
    parse_graph(&graph.to_string()).unwrap()
}

/// The labels of the nodes of the material, and the bytes of its groups.
fn made(graph: &ShaderGraph) -> (NodeTree, Library) {
    assert_eq!(starbreaker_nodes::refusal(graph), None);
    let mut library = Library::default();
    let tree = library.material_tree(&mut PtrAlloc::new(0x1000), graph, MaterialInputs {
        values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
        decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    (tree, library)
}

#[test]
fn the_pictures_read_the_box_the_viewer_and_the_axes_of_the_object() {
    let (_, library) = made(&graph(true));
    let group = library.groups().find(|group| group.name().starts_with("SB Test")).unwrap();
    let labels: Vec<_> = group.tree.nodes().iter().map(|node| node.label.to_string()).collect();
    let count = |label: &str| labels.iter().filter(|l| *l == label).count();
    assert_eq!(["Point In The Box", "Size Of The Box", "Viewer, axes of the object", "Axis of the object"].map(count), [1, 1, 1, 2], "{labels:?}");
    assert!(group.tree.nodes().iter().any(|node| node.idname() == "ShaderNodeLightPath"));
    let mut bytes = Vec::new();
    group.tree.write_embedded(&mut bytes, 1, 2).expect("the tree has no error");
    for attribute in [BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE].into_iter().chain(BOX_AXIS_ATTRIBUTES) {
        let name = format!("{attribute}\0");
        assert!(bytes.windows(name.len()).any(|part| part == name.as_bytes()), "no node reads {attribute}");
    }
}

#[test]
fn only_a_box_of_pictures_draws_its_front_alone_and_takes_light_by_the_normal_alone() {
    for on_box in [true, false] {
        let graph = graph(on_box);
        let (tree, _) = made(&graph);
        assert_eq!(lit_by_normal_alone(&graph), on_box);
        let has = |idname: &str| tree.nodes().iter().any(|node| node.idname() == idname);
        assert_eq!(has("ShaderNodeBsdfTranslucent"), on_box);
        assert_eq!(tree.nodes().iter().any(|node| node.label.contains("Back")), on_box, "{:?}", tree.nodes().iter().map(|n| n.label.to_string()).collect::<Vec<_>>());
    }
}
