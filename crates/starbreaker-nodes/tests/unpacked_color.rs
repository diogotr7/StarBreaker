//! The nodes of the unpacked vertex colour of a plant: Attribute nodes of the mesh.

use rustc_hash::FxHashMap;
use serde_json::{json, Map};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{Library, MaterialInputs, UNPACKED_COLOR_ALPHA_ATTRIBUTE, UNPACKED_COLOR_ATTRIBUTE};
use starbreaker_shadergraph::parse_graph;

#[test]
fn the_unpacked_colour_is_read_from_the_two_attributes_of_the_mesh() {
    let graph = json!({
        "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Test", "variant_key": "0123456789",
        "inputs": [
            {"name": "unpacked_color", "class": "mesh_attribute", "type": "vector", "attribute": "unpacked_color"},
            {"name": "unpacked_color_alpha", "class": "mesh_attribute", "type": "float", "attribute": "unpacked_color_alpha"},
        ],
        "regions": [],
        "ops": [{"id": "sum", "op": "scale", "args": [{"input": "unpacked_color"}, {"input": "unpacked_color_alpha"}]}],
        "outputs": {"lighting_type": "standard", "albedo": {"op": "sum"}},
    });
    let graph = parse_graph(&graph.to_string()).unwrap();
    assert_eq!(starbreaker_nodes::refusal(&graph), None);
    let mut library = Library::default();
    library.material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
        values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, cull_back: false,
        decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    let group = library.groups().find(|group| group.name().starts_with("SB Test")).unwrap();
    let tree = &group.tree;
    let label = |node: usize| tree.nodes()[node].label.to_string();
    let links: Vec<_> = tree.links().map(|((from, output), _)| {
        format!("{} {}", label(from), tree.nodes()[from].outputs().nth(output).unwrap().name)
    }).collect();
    assert!(links.iter().any(|l| l == "Unpacked Colour Vector") && links.iter().any(|l| l == "Unpacked Colour Alpha Fac"), "{links:?}");
    let text = format!("{:?}", tree.nodes());
    assert!(text.contains(UNPACKED_COLOR_ATTRIBUTE) && text.contains(UNPACKED_COLOR_ALPHA_ATTRIBUTE));
}
