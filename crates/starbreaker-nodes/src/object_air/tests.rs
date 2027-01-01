//! A material behind the air, with the made-up air of `planet_air_inside/tests.rs`.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_shadergraph::parse_graph;

use super::*;
use crate::planet::tests::{assert_near, Picture, Reader};
use crate::planet_air_inside::tests::{picture, sum, AIR_INSIDE, RADIUS};
use crate::relief::active_output;
use crate::MaterialInputs;

const ALBEDO: [f64; 3] = [0.4, 0.3, 0.2];
const REFLECTANCE: [f64; 3] = [0.03, 0.04, 0.05];
/// The centre of the body in the scene, in units: the ground is near the origin.
const CENTER: [f64; 3] = [-RADIUS, 5.0, -7.0];

fn material(lighting: &str) -> (Library, NodeTree) {
    material_with(json!({"lighting_type": lighting}))
}

fn material_with(outputs: Value) -> (Library, NodeTree) {
    let mut graph = json!({
        "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Test", "variant_key": "0123456789",
        "inputs": [{"name": "normal", "class": "mesh_attribute", "type": "vector", "attribute": "normal"}],
        "regions": [],
        "ops": [{"id": "up", "op": "vmul", "args": [{"input": "normal"}, [1.0, 1.0, 1.0]]}],
        "outputs": {"albedo": ALBEDO, "normal": {"op": "up"}, "reflectance": REFLECTANCE},
    });
    graph["outputs"].as_object_mut().unwrap().extend(outputs.as_object().unwrap().clone());
    let graph = parse_graph(&graph.to_string()).unwrap();
    let mut library = Library::default();
    let tree = library.material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
        values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
        decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    (library, tree)
}

fn behind_air(lighting: &str) -> (Library, NodeTree) {
    put_behind_air(material(lighting))
}

fn put_behind_air((mut library, mut tree): (Library, NodeTree)) -> (Library, NodeTree) {
    assert!(library.put_behind_air(&mut PtrAlloc::new(0x10_0000), &mut tree, &AIR_INSIDE));
    (library, tree)
}

fn input(tree: &NodeTree, node: usize, name: &str) -> SocketRef {
    crate::group_copy::named_input(tree, node, name).unwrap()
}

/// What the surface behind the air gets at 10 km straight below the camera, with the sun at the horizon.
fn seen(library: &Library, tree: &NodeTree, instance: &[(&str, [f64; 3])], names: &[&str]) -> Vec<[f64; 3]> {
    seen_at("Behind Air", library, tree, instance, names)
}

fn seen_at(label: &str, library: &Library, tree: &NodeTree, instance: &[(&str, [f64; 3])], names: &[&str]) -> Vec<[f64; 3]> {
    let inside = picture();
    let pictures: Vec<(&str, &Picture)> = ["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &inside)).into();
    let point = std::array::from_fn(|axis| CENTER[axis] + [RADIUS, 0.0, 0.0][axis]);
    let reader = Reader {
        incoming: [1.0, 0.0, 0.0], view_distance: 0.01 * RADIUS, library: Some(library), instance, ..Reader::of_body(tree, point, &pictures)
    };
    let behind = reader.node(label);
    names.iter().map(|name| reader.input(behind, input(tree, behind, name).1)).collect()
}

const ON_PLANET: [(&str, [f64; 3]); 2] = [(AIR_CENTER, CENTER), (TO_SUN, [0.0, 0.0, 1.0])];

#[test]
fn an_object_has_the_haze_of_the_ground_at_its_place() {
    let (library, tree) = behind_air("standard");
    let [haze, through] = sum([1.01, 0.0, 0.0], [-1.0, 0.0, 0.0], 0.01);
    let wanted = [std::array::from_fn(|channel| ALBEDO[channel] * through[channel]), std::array::from_fn(|channel| REFLECTANCE[channel] * through[channel]), haze];
    let got = seen(&library, &tree, &ON_PLANET, &["Albedo", "Reflectance", "Emission"]);
    for (got, wanted) in got.iter().zip(wanted) {
        assert!((0..3).all(|channel| (got[channel] - wanted[channel]).abs() < 0.02 * wanted[channel]), "{got:?}, not {wanted:?}");
    }
}

/// Without the attributes, as when the file of the models is open, the material looks as it did.
#[test]
fn a_model_with_no_planet_has_no_haze() {
    let (library, tree) = behind_air("standard");
    let got = seen(&library, &tree, &[], &["Albedo", "Reflectance", "Emission"]);
    got.into_iter().zip([ALBEDO, REFLECTANCE, [0.0; 3]]).for_each(|(got, wanted)| assert_near(got, wanted));
}

/// The light from behind a pane has the haze already, so the pane only gets darker.
#[test]
fn a_pane_gets_no_second_haze() {
    let (library, tree) = behind_air("glass");
    let [_, through] = sum([1.01, 0.0, 0.0], [-1.0, 0.0, 0.0], 0.01);
    let got = seen(&library, &tree, &ON_PLANET, &["Albedo", "Emission", "Refraction"]);
    assert!((0..3).all(|channel| (got[0][channel] - ALBEDO[channel] * through[channel]).abs() < 0.02 * ALBEDO[channel]), "{got:?}");
    assert_eq!(got[1], [0.0; 3]);
    let surface = tree.nodes().iter().position(|node| library.groups().any(|group| group.ptr() == node.id_ptr && group.name().starts_with(SURFACE_GROUP_PREFIX))).unwrap();
    assert_eq!(got[2], Reader::of_body(&tree, [0.0; 3], &[]).input(surface, input(&tree, surface, "Refraction").1));
}

/// The light through a leaf is a shader beside the lighting group. It comes through the same air as the light of the front.
#[test]
fn the_light_through_a_leaf_comes_through_the_air() {
    const THROUGH_LEAF: &str = "ShaderNodeBsdfTranslucent";
    let leaf = material_with(json!({"lighting_type": "standard", "translucency": [0.5, 0.8, 0.25]}));
    let colour = |tree: &NodeTree, node: usize| Reader::of_body(tree, [0.0; 3], &[]).input(node, input(tree, node, "Color").1);
    let plain = leaf.1.nodes().iter().position(|node| node.idname() == THROUGH_LEAF).unwrap();
    let plain = colour(&leaf.1, plain);
    let (library, tree) = put_behind_air(leaf);

    let [_, through] = sum([1.01, 0.0, 0.0], [-1.0, 0.0, 0.0], 0.01);
    let got = seen_at("Light Behind Air", &library, &tree, &ON_PLANET, &["Color"])[0];
    assert!((0..3).all(|channel| (got[channel] - plain[channel] * through[channel]).abs() < 0.02 * plain[channel]), "{got:?}, not {plain:?} * {through:?}");

    // Both shaders of the surface are behind the air for the camera only.
    let source = |to: SocketRef| tree.source(to).unwrap().0;
    let both = source((active_output(&tree).unwrap(), 0));
    assert_eq!(tree.node_ref(both).idname(), "ShaderNodeAddShader");
    let mixes = [0, 1].map(|index| source((both, index)));
    assert!(mixes.iter().all(|mix| tree.node_ref(*mix).idname() == "ShaderNodeMixShader"));
    let [old, behind] = [1, 2].map(|index| source((mixes[1], index)));
    assert_eq!([old, behind].map(|node| tree.node_ref(node).idname()), [THROUGH_LEAF; 2]);
    assert_near(colour(&tree, old), plain);
    let normal = |node: usize| tree.source(input(&tree, node, "Normal"));
    assert!(normal(old).is_some() && normal(old) == normal(behind));
}

/// Only a ray of the camera sees the surface behind the air. All other rays see the surface as it was.
#[test]
fn only_the_camera_sees_the_haze() {
    let (_, plain) = material("standard");
    let (library, tree) = behind_air("standard");
    let source = |to: SocketRef| tree.source(to).unwrap();
    let (mix, _) = source((active_output(&tree).unwrap(), 0));
    assert_eq!(tree.node_ref(mix).idname(), "ShaderNodeMixShader");
    let [(path, flag), (surface, _), (behind, _)] = [0, 1, 2].map(|index| source((mix, index)));
    assert_eq!(&*tree.node_ref(path).outputs().nth(flag).unwrap().name, "Is Camera Ray");
    assert_eq!(&*tree.node_ref(behind).label, "Behind Air");
    assert_eq!(tree.node_ref(surface).id_ptr, tree.node_ref(behind).id_ptr, "both have the same light");
    let (old, _) = plain.source((active_output(&plain).unwrap(), 0)).unwrap();
    let values = |tree: &NodeTree, node: usize| tree.node_ref(node).inputs().map(|socket| socket.value).collect::<Vec<_>>();
    assert_eq!(values(&tree, surface), values(&plain, old));
    assert_eq!(tree.links().filter(|((from, _), _)| *from == surface).count(), 1);
    assert!(library.groups().any(|group| group.name() == "SB Air In Front"), "the file gets the groups");

    let mut nothing = NodeTree::default();
    assert!(!Library::default().put_behind_air(&mut PtrAlloc::new(0x1000), &mut nothing, &AIR_INSIDE));
    assert!(nothing.nodes().is_empty());
}
