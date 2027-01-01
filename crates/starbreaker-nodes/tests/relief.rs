//! The trees of a decal, from the hand-made graph of `two_stages.rs`: its own surface, a
//! multiply of what is below it, and a copy of its host.

use rustc_hash::FxHashMap;
use serde_json::{json, Value};
use starbreaker_blend::node_tree::{NodeTree, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{DecalSurface, Library, MaterialInputs};
use starbreaker_shadergraph::parse_graph;

const RELIEF: Option<DecalSurface> = Some(DecalSurface::Relief { is_illum: false });

fn tree(library: &mut Library, ptrs: &mut PtrAlloc, decal: Option<DecalSurface>) -> NodeTree {
    let graph = parse_graph(include_str!("fixtures/two_stages.json")).expect("the fixture is a valid graph");
    let Value::Object(values) = json!({"Tint": [0.25, 0.5, 1], "Tiling": 4.0}) else { unreachable!() };
    let textures = ["Mask", "Colour", "Bumps", "Table"].into_iter().map(|name| (name, Some(format!("//../../Data/{name}.png")))).collect();
    library.material_tree(ptrs, &graph, MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: decal.is_some(), shrinks_textures: false, cull_back: false, decal, palette: None,
        slots: &FxHashMap::default(), face: None,
    })
}

/// (name, label) of each node after the first `skip`.
fn nodes(tree: &NodeTree, skip: usize) -> Vec<(&str, &str)> {
    tree.nodes()[skip..].iter().map(|node| (node.name(), &*node.label)).collect()
}

/// Each link as `node.socket index -> node.socket index`.
fn links(tree: &NodeTree) -> Vec<String> {
    let name = |node: usize| tree.nodes()[node].name();
    tree.links().map(|((from, output), (to, input))| format!("{}.{output} -> {}.{input}", name(from), name(to))).collect()
}

fn assert_links(tree: &NodeTree, wanted: &[&str]) {
    let made = links(tree);
    for link in wanted {
        assert!(made.iter().any(|made| made == link), "{link} is not in {made:#?}");
    }
}

fn active_outputs(tree: &NodeTree) -> Vec<&str> {
    tree.nodes().iter().filter(|node| node.flag & NODE_DO_OUTPUT != 0).map(|node| node.name()).collect()
}

fn group_names(library: &Library) -> Vec<&str> {
    library.groups().map(|group| group.name()).collect()
}

fn write(library: &Library, tree: &NodeTree) {
    tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");
    library.write(&mut Vec::new()).expect("the groups have no error");
}

/// The names of the node types in the used groups whose name ends with `suffix`.
fn types_in<'l>(library: &'l Library, suffix: &str) -> Vec<&'l str> {
    library.groups().filter(|group| group.name().ends_with(suffix)).flat_map(|group| group.tree.nodes()).map(|node| node.idname()).collect()
}

#[test]
fn a_painted_decal_has_a_second_output_for_cycles() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let tree = tree(&mut library, &mut ptrs, Some(DecalSurface::Painted));
    let wanted = [
        ("Material Output", ""), ("Group.003", "StarBreaker Shadowless"), ("Group.004", "StarBreaker Decal Card Edge"), ("Material Output.001", ""),
    ];
    assert_eq!(nodes(&tree, 7), wanted);
    assert_links(&tree, &["Group.003.0 -> Material Output.0", "Group.003.0 -> Group.004.0", "Group.004.0 -> Material Output.001.0"]);
    assert_eq!(active_outputs(&tree), ["Material Output"]);
    assert_eq!((tree.nodes()[7].custom1, tree.nodes()[10].custom1), (0, 2), "the target: all, Cycles");
    write(&library, &tree);
}

#[test]
fn a_relief_decal_multiplies_what_is_below_it() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let tree = tree(&mut library, &mut ptrs, RELIEF);
    let wanted = [
        ("Material Output", "Decal surface (for host clones)"),
        ("Group.003", "StarBreaker Shadowless"),
        ("Math", "1 - discard"),
        ("Math.001", "Decal coverage"),
        ("Mix", "Decal diffuse over the host"),
        ("Transparent BSDF", "Multiply the surface below"),
        ("Transparent BSDF.001", "Clear for other rays"),
        ("Light Path", ""),
        ("Mix Shader", "Relief POM multiply (WOR-1378)"),
        ("Material Output.001", ""),
        ("Group.004", "StarBreaker Decal Card Edge"),
        ("Mix Shader.001", "Relief POM multiply (WOR-1378)"),
        ("Material Output.002", ""),
    ];
    assert_eq!(nodes(&tree, 7), wanted);
    assert_links(&tree, &[
        "Group.003.0 -> Material Output.0", "Math.0 -> Math.001.1", "Math.001.0 -> Mix.0", "Mix.1 -> Transparent BSDF.0",
        "Transparent BSDF.001.0 -> Mix Shader.1", "Transparent BSDF.0 -> Mix Shader.2", "Mix Shader.0 -> Material Output.001.0",
        "Transparent BSDF.0 -> Group.004.0", "Transparent BSDF.001.0 -> Mix Shader.001.1", "Group.004.0 -> Mix Shader.001.2",
        "Mix Shader.001.0 -> Material Output.002.0",
    ]);
    assert_eq!(active_outputs(&tree), ["Material Output.001"]);
    write(&library, &tree);
}

/// An Illum relief takes the RGB of the vertex colour as white: its alpha still counts.
#[test]
fn an_illum_relief_has_no_vertex_tint() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let relief = tree(&mut library, &mut ptrs, Some(DecalSurface::Relief { is_illum: true }));
    let suffix = " (white vertex colour)";
    let types = types_in(&library, suffix);
    assert!(types.contains(&"ShaderNodeRGB") && types.contains(&"ShaderNodeVertexColor"), "{types:?}");
    let names = group_names(&library);
    let copied = names.iter().find_map(|name| name.strip_suffix(suffix)).unwrap();
    assert!(!names.contains(&copied), "no material uses the source of the copy: {names:?}");
    write(&library, &relief);

    tree(&mut library, &mut ptrs, None);
    let source = library.groups().find(|group| group.name() == "SB Test 01234567 [2/2]").unwrap();
    assert!(!source.tree.nodes().iter().any(|node| node.idname() == "ShaderNodeRGB"), "the shared group is not changed");
}

#[test]
fn a_relief_decal_draws_in_a_copy_of_its_host() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let host = tree(&mut library, &mut ptrs, None);
    let decal = tree(&mut library, &mut ptrs, RELIEF);
    let made = library.relief_host_tree(&mut ptrs, &host, &decal).expect("both have a lighting group");

    // The host has 8 nodes. The decal's surface comes from its two stages, three images and UV map.
    let copied = nodes(&made, 8);
    let first_new = copied.iter().position(|(_, label)| *label == "1 - decal discard").unwrap();
    assert!(copied[..first_new].iter().any(|node| *node == ("Image Texture.003", "Mask")), "{copied:?}");
    assert!(copied[..first_new].iter().any(|(name, _)| *name == "UV Map.001"), "{copied:?}");
    let labels: Vec<_> = copied[first_new..].iter().map(|(_, label)| *label).collect();
    let wanted = [
        "1 - decal discard", "Decal coverage", "Decal diffuse", "Host albedo x decal", "Host reflectance x decal", "Decal normal over host", "",
        "", "", "Camera ray, covered", "", "Relief POM on its host (WOR-1388)",
        "StarBreaker Decal Card Edge", "Relief POM on its host (WOR-1388)", "",
    ];
    assert_eq!(labels, wanted);
    assert_links(&made, &[
        "Vector Math.0 -> Group.002.0", // Albedo
        "Vector Math.002.0 -> Group.002.1", // Normal
        "Vector Math.001.0 -> Group.002.3", // Reflectance
        "Group.002.0 -> Mix Shader.2", "Mix Shader.0 -> Material Output.0", "Mix Shader.001.0 -> Material Output.001.0",
    ]);
    assert_eq!(active_outputs(&made), ["Material Output"]);

    // The host reads the layers of the host, the decal its own with the game's tangents.
    let names = group_names(&library);
    for suffix in ["(host layers)", "(game tangent)"] {
        assert!(names.iter().any(|name| name.starts_with("SB Test ") && name.ends_with(suffix)), "{suffix}: {names:?}");
    }
    let types = types_in(&library, " (game tangent)");
    assert!(!types.contains(&"ShaderNodeTangent") && !types.contains(&"ShaderNodeNormalMap"), "{types:?}");
    let types = types_in(&library, " (host layers)");
    assert!(types.contains(&"ShaderNodeTangent"), "the host keeps its frame, on its own layer: {types:?}");
    assert!(names.contains(&"SB Decal Game Tangent Frame"));
    write(&library, &made);

    // One copy of each group for all the pairs.
    let count = library.groups().count();
    library.relief_host_tree(&mut ptrs, &host, &decal).unwrap();
    assert_eq!(library.groups().count(), count);
}

#[test]
fn a_host_with_no_lighting_group_gets_no_copy() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let decal = tree(&mut library, &mut ptrs, RELIEF);
    let host = library.missing_data_tree(&mut ptrs, "texture_file");
    assert!(library.relief_host_tree(&mut ptrs, &host, &decal).is_none());
}

/// The copy of a raised sheet has one node more: the wrapper between the surface and the output.
#[test]
fn a_raised_sheet_casts_no_shadow() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let source = tree(&mut library, &mut ptrs, None);
    let sheet = library.raised_sheet_tree(&mut ptrs, &source).expect("the source has a surface");
    let count = source.nodes().len();
    assert_eq!(nodes(&sheet, 0)[..count], nodes(&source, 0), "the source is copied as it is");
    let [(wrapper, "StarBreaker Raised Sheet")] = nodes(&sheet, count)[..] else { panic!("{:?}", nodes(&sheet, count)) };

    let to_output = |tree: &NodeTree| links(tree).into_iter().find(|link| link.ends_with("-> Material Output.0")).unwrap();
    let surface = to_output(&source).replace("Material Output.0", &format!("{wrapper}.0"));
    assert_links(&sheet, &[&surface, &format!("{wrapper}.0 -> Material Output.0")]);
    assert_eq!(links(&sheet).len(), links(&source).len() + 1);
    assert!(group_names(&library).contains(&"StarBreaker Runtime Shadowless Wrapper"));
    write(&library, &sheet);
}

/// The value of a decal with no link goes to the new nodes.
#[test]
fn a_value_of_the_decal_is_kept() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let tree = tree(&mut library, &mut ptrs, RELIEF);
    let alpha = tree.nodes()[6].inputs().find(|socket| socket.name == "Alpha").unwrap().value;
    let coverage = tree.nodes().iter().find(|node| node.label == "Decal coverage").unwrap();
    assert!(matches!(alpha, SocketValue::Float(_)));
    assert_eq!(coverage.inputs().next().unwrap().value, alpha);
}
