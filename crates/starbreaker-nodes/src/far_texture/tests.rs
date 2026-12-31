//! The graph is `fixtures/two_stages.json`: `Mask` lies on the UV set as it is, `Colour` and `Bumps` repeat `Tiling` times and are
//! moved by `Mask`, and a region reads `Table` at one place. In Blender the rule is checked on a real package (WOR-4925).

use std::io::Cursor;

use image::{DynamicImage, ImageFormat};
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_shadergraph::parse_graph;

use super::*;
use crate::planet::tests::Reader;

const PERSPECTIVE: &str = "Pixel Size (persp, X)";
const ORTHOGRAPHIC: &str = "Pixel Size (ortho, X)";

const FIXTURE: &str = include_str!("../../tests/fixtures/two_stages.json");

fn graph() -> ShaderGraph {
    parse_graph(FIXTURE).unwrap()
}

/// The graph, where `Colour` and `Bumps` repeat `size` times more, as the layers of a rock do on a large one: `change` makes the number that
/// the place on the UV set is multiplied by from `size`.
fn graph_of_an_object(change: Value) -> ShaderGraph {
    let mut graph: Value = serde_json::from_str(FIXTURE).unwrap();
    graph["inputs"].as_array_mut().unwrap().push(json!({"name": "size", "class": "object_value", "type": "float", "default": 1.0}));
    let ops = graph["ops"].as_array_mut().unwrap();
    let tiled = ops.iter().position(|op| op["id"] == "tiled").unwrap();
    ops[tiled]["args"][0] = json!({"op": "sized"});
    ops.insert(tiled, json!({"id": "sized", "op": "scale", "args": [{"input": "uv"}, {"op": "factor"}]}));
    ops.insert(tiled, change);
    parse_graph(&graph.to_string()).unwrap()
}

fn png() -> Vec<u8> {
    let mut file = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(8, 8).write_to(&mut file, ImageFormat::Png).unwrap();
    file.into_inner()
}

/// The tree of a material whose textures `has_file` can be read, and the reasons for the others.
fn tree(shrinks_textures: bool, has_file: impl Fn(&str) -> bool) -> (Library, NodeTree, Vec<String>) {
    tree_of(&graph(), shrinks_textures, has_file)
}

fn tree_of(graph: &ShaderGraph, shrinks_textures: bool, has_file: impl Fn(&str) -> bool) -> (Library, NodeTree, Vec<String>) {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let textures: FxHashMap<&str, Option<String>> = ["Mask", "Colour", "Bumps", "Table"].map(|name| (name, Some(format!("//{name}.png")))).into_iter().collect();
    let Value::Object(values) = json!({"Tint": [0.25, 0.5, 1.0], "Tiling": 4.0}) else { unreachable!() };
    let material = MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, shrinks_textures, casts_no_shadow: false, cull_back: false, decal: None, palette: None,
        slots: &FxHashMap::default(), face: None,
    };
    let refused = if shrinks_textures { library.add_smaller_textures(&mut ptrs, graph, &material, |name| has_file(name).then(png)) } else { Vec::new() };
    let tree = library.material_tree(&mut ptrs, graph, material);
    (library, tree, refused)
}

fn node(tree: &NodeTree, label: &str) -> usize {
    tree.nodes().iter().position(|node| node.label == label).unwrap_or_else(|| panic!("no node {label}"))
}

/// Texture read and its repeats, in the order of the names, for a material with this `Tiling`.
fn scales(graph: &ShaderGraph, tiling: f64) -> Vec<(&str, f64)> {
    let (textures, slots) = (FxHashMap::default(), FxHashMap::default());
    let values = Map::from_iter([("Tiling".to_string(), json!(tiling))]);
    let mut scales: Vec<_> = uv_repeats(graph, &MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, shrinks_textures: true, casts_no_shadow: false, cull_back: false, decal: None, palette: None, slots: &slots, face: None,
    }).into_iter().map(|(name, repeats)| (name, repeats.scale)).collect();
    scales.sort_by_key(|(name, _)| *name);
    scales
}

#[test]
fn a_texture_has_the_scale_of_its_place_on_the_uv_set() {
    let graph = graph();
    assert_eq!(scales(&graph, 4.0), [("bumps", 4.0), ("colour", 4.0), ("mask", 1.0)]);
    // With no repeats a texture has one colour on the whole surface, so its size does not matter.
    assert_eq!(scales(&graph, 0.0), [("mask", 1.0)]);
}

/// The cut-out of a card reads its texture at a level of its own (`sample_level`). It has no repeats here, and the others keep theirs.
#[test]
fn a_read_with_a_level_does_not_move_the_repeats_of_the_others() {
    let mut graph: Value = serde_json::from_str(FIXTURE).unwrap();
    let ops = graph["ops"].as_array_mut().unwrap();
    ops.insert(0, json!({"id": "cut", "op": "sample_level", "args": [{"input": "uv"}, 0.0], "texture": "Mask"}));
    assert_eq!(scales(&parse_graph(&graph.to_string()).unwrap(), 4.0), [("bumps", 4.0), ("colour", 4.0), ("mask", 1.0)]);
}

#[test]
fn each_texture_reads_the_level_of_its_scale() {
    let (library, tree, refused) = tree(true, |_| true);
    assert!(refused.is_empty());
    // One metre on a pixel at distance 1, and 1/16 of the UV set on a square metre: a pixel is 1/4 of the UV set.
    let values = [(PERSPECTIVE, [1.0; 3]), (ORTHOGRAPHIC, [0.0; 3]), (UV_DENSITY_ATTRIBUTE, [1.0 / 16.0; 3])];
    let reader = Reader { library: Some(&library), instance: &values, view_distance: 1.0, ..Reader::of_body(&tree, [0.0; 3], &[]) };
    let level = |label: &str| reader.input(node(&tree, label), 1)[0];
    let wanted = (1.0f64 / 4.0).log2();
    for (label, wanted) in [("Mask", wanted), ("Base colour", wanted + 2.0), ("Bumps", wanted + 2.0)] {
        assert!((level(label) - wanted).abs() < 1e-6, "{label}: {} and not {wanted}", level(label));
    }
    let groups: Vec<_> = library.groups().map(|group| group.name()).filter(|name| name.starts_with("SB Mip ")).collect();
    assert_eq!(groups, ["SB Mip Mask.png (stored)", "SB Mip Colour.png (stored)", "SB Mip Bumps.png (stored)"], "not the table of the engine");
}

/// The layers of a rock keep their size in the world, so they repeat more often on a larger rock.
#[test]
fn a_texture_that_repeats_with_the_size_of_the_object_has_the_level_of_that_size() {
    let (library, tree, refused) = tree_of(&graph_of_an_object(json!({"id": "factor", "op": "mul", "args": [{"input": "size"}, 1.0]})), true, |_| true);
    assert!(refused.is_empty(), "{refused:?}");
    let level = |label: &str, size: Option<f64>| {
        let mut values = vec![(PERSPECTIVE, [1.0; 3]), (ORTHOGRAPHIC, [0.0; 3]), (UV_DENSITY_ATTRIBUTE, [1.0 / 16.0; 3])];
        values.extend(size.map(|size| ("starbreaker_size", [size; 3])));
        Reader { library: Some(&library), instance: &values, view_distance: 1.0, ..Reader::of_body(&tree, [0.0; 3], &[]) }.input(node(&tree, label), 1)[0]
    };
    for (size, levels) in [(Some(1.0), 0.0), (Some(4.0), 2.0), (Some(0.5), -1.0), (None, 0.0)] {
        assert_eq!(level("Mask", size), level("Mask", None), "it lies on the UV set as it is");
        for label in ["Base colour", "Bumps"] {
            let more = level(label, size) - level("Mask", size);
            assert!((more - 2.0 - levels).abs() < 1e-6, "{label} of size {size:?}: {more}");
        }
    }
}

/// `size + 1` is no multiplication: the export says so, and does not guess.
#[test]
fn a_texture_that_the_object_changes_in_another_way_keeps_its_node_and_has_a_reason() {
    let (_, tree, refused) = tree_of(&graph_of_an_object(json!({"id": "factor", "op": "add", "args": [{"input": "size"}, 1.0]})), true, |_| true);
    assert_eq!(refused, ["Colour", "Bumps"].map(|name| format!("texture `{name}`: how often it repeats on the UV set is not known")));
    let types = ["Mask", "Base colour", "Bumps"].map(|label| tree.node_ref(node(&tree, label)).idname().to_string());
    assert_eq!(types, ["ShaderNodeGroup", "ShaderNodeTexImage", "ShaderNodeTexImage"]);
}

/// A distance two times as far, or a lens or picture with pixels two times as large, is one level more.
#[test]
fn the_level_follows_the_camera() {
    let mut library = Library::default();
    let group = library.texture_level_group(&mut PtrAlloc::new(0x1000));
    let tree = &library.groups[group].tree;
    let end = tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    let level = |distance: f64, [perspective, orthographic]: [f64; 2], density: f64| {
        let values = [(PERSPECTIVE, [perspective; 3]), (ORTHOGRAPHIC, [orthographic; 3]), (UV_DENSITY_ATTRIBUTE, [density; 3])];
        Reader { instance: &values, view_distance: distance, ..Reader::of_body(tree, [0.0; 3], &[]) }.input(end, 0)[0]
    };
    let start = level(3.0, [0.001, 0.0], 0.01);
    assert!((level(6.0, [0.001, 0.0], 0.01) - start - 1.0).abs() < 1e-6);
    assert!((level(3.0, [0.002, 0.0], 0.01) - start - 1.0).abs() < 1e-6);
    // Four times the area of the UV set on a square metre.
    assert!((level(3.0, [0.001, 0.0], 0.04) - start - 1.0).abs() < 1e-6);
    assert!((level(700.0, [0.0, 0.003], 0.01) - start).abs() < 1e-6, "a camera with no perspective: the distance does not count");
    // No camera, or a mesh of an older export with no density: the full image.
    assert!(level(3.0, [0.0; 2], 0.01) < -50.0 && level(3.0, [0.001, 0.0], 0.0) < -50.0);
}

#[test]
fn a_texture_with_no_smaller_images_keeps_its_node() {
    let (_, tree_, refused) = tree(true, |name| name != "Colour");
    assert_eq!(refused, ["texture `Colour`: it cannot be read"]);
    let types = ["Mask", "Base colour", "Bumps"].map(|label| tree_.node_ref(node(&tree_, label)).idname().to_string());
    assert_eq!(types, ["ShaderNodeGroup", "ShaderNodeTexImage", "ShaderNodeGroup"]);

    let (library, tree_, _) = tree(false, |_| true);
    assert_eq!(tree_.node_ref(node(&tree_, "Mask")).idname(), "ShaderNodeTexImage");
    assert!(library.groups().all(|group| !group.name().starts_with("SB Mip ") && group.name() != "SB Texture Level"));
}
