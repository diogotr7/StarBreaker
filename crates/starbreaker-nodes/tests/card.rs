//! The tree of a hologram card, from a hand-made unlit graph that reads the vertex colour in a region.

use rustc_hash::FxHashMap;
use serde_json::{json, Value};
use starbreaker_blend::node_tree::{NodeGroup, NodeTree};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{card_refusal, Canvas, Library, MaterialInputs};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

const LONG: &str = "PER_MATERIAL.MatDifColor.w * cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity";

fn graph() -> Value {
    serde_json::from_str(include_str!("fixtures/card.json")).unwrap()
}

fn parsed(graph: Value) -> ShaderGraph {
    parse_graph_value(graph).expect("the graph is valid")
}

fn inputs(run: impl FnOnce(MaterialInputs)) {
    let Value::Object(values) = json!({LONG: 0.75}) else { unreachable!() };
    let textures = FxHashMap::default();
    run(MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
}

fn card(library: &mut Library, ptrs: &mut PtrAlloc, card_id: &str) -> NodeTree {
    let mut tree = None;
    let canvas = Canvas { path: "//../../Data/UI/radar.png", color_space: "sRGB", card_id };
    inputs(|inputs| tree = Some(library.card_tree(ptrs, &parsed(graph()), inputs, canvas)));
    tree.unwrap()
}

fn names(library: &Library) -> Vec<String> {
    let mut names: Vec<_> = library.groups().map(|group| group.name().to_string()).collect();
    names.sort();
    names
}

fn group<'l>(library: &'l Library, start: &str, end: &str) -> &'l NodeGroup {
    let found = library.groups().find(|group| group.name().starts_with(start) && group.name().ends_with(end));
    found.unwrap_or_else(|| panic!("no {start}*{end} in {:?}", names(library)))
}

#[test]
fn a_card_reads_its_canvas_in_copies_of_the_groups() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let tree = card(&mut library, &mut ptrs, "Radar");
    let made = names(&library);
    assert_eq!(made.len(), 4, "the stage, two regions and the light: {made:?}");
    assert!(made.contains(&"SB Test 01234567 Radar".to_string()) && made.contains(&"SB To Principled Unlit".to_string()));
    group(&library, "SB Test ", " Plain"); // it reads no colour: no copy

    let images: Vec<_> = library.images().map(|image| (&*image.name, image.color_space, image.stored_values())).collect();
    assert_eq!(images, [("radar.png", "sRGB", false)]);
    for (start, end, link) in [
        ("SB Test ", " Emission Radar", "Separate Color.0"),
        ("SB Test 01234567", " Radar", "Math.0"),
    ] {
        let tree = &group(&library, start, end).tree;
        let nodes: Vec<_> = tree.nodes().iter().map(|node| node.name()).collect();
        assert!(nodes.contains(&"Image Texture") && nodes.contains(&"UV Map") && !nodes.contains(&"Color Attribute"), "{nodes:?}");
        let links: Vec<_> = tree.links().map(|(from, to)| (nodes[from.0], format!("{}.{}", nodes[to.0], to.1))).collect();
        assert!(links.contains(&("Image Texture", link.to_string())), "{link} is not in {links:?}");
        assert!(links.contains(&("UV Map", "Image Texture.0".to_string())), "{links:?}");
    }
    assert_eq!(tree.nodes()[0].id_ptr, group(&library, "SB Test 01234567", " Radar").ptr());
    tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");
    library.write(&mut Vec::new()).expect("the groups have no error");
}

#[test]
fn each_card_and_a_plain_material_have_groups_of_their_own() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    card(&mut library, &mut ptrs, "Radar");
    card(&mut library, &mut ptrs, "Radar");
    assert!(names(&library).contains(&"SB Test 01234567 Radar.001".to_string()), "{:?}", names(&library));
    assert!(!names(&library).contains(&"SB Test 01234567".to_string()), "no material uses the shared group");
    assert_eq!(library.images().count(), 1);
    inputs(|inputs| _ = library.material_tree(&mut ptrs, &parsed(graph()), inputs));
    let shared = group(&library, "SB Test 01234567", "01234567");
    assert!(shared.tree.nodes().iter().any(|node| node.name() == "Color Attribute"), "the shared group is not changed");
}

#[test]
fn only_an_unlit_graph_that_reads_the_colour_is_a_card() {
    assert_eq!(card_refusal(&parsed(graph())), None);
    let mut no_colour = graph();
    no_colour["inputs"].as_array_mut().unwrap().drain(..2);
    no_colour["regions"][0]["ops"][0]["args"][0] = json!([1.0, 1.0, 1.0]);
    no_colour["ops"][1]["args"][0] = json!(1.0);
    assert_eq!(card_refusal(&parsed(no_colour)).as_deref(), Some("the graph reads no vertex colour"));
}
