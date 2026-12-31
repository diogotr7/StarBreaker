//! The materials that are made by hand, from no graph: `Library::surface_tree` and
//! `Library::glow_surface_tree`. They were compared with those of the add-on at the tag
//! `last-material-builder`.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::{NodeTree, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{Alpha, GlowKind, Glows, GlowSurface, HandMadeSurface, Library, Palette, Roughness, TextureFile};

fn color(name: &str) -> TextureFile {
    TextureFile { path: format!("//{name}.png"), color_space: "sRGB" }
}

fn data(name: &str) -> TextureFile {
    TextureFile::data(format!("//{name}.png"))
}

fn surface(surface: &HandMadeSurface) -> (Library, NodeTree) {
    let mut library = Library::default();
    let tree = library.surface_tree(&mut PtrAlloc::new(0x1000), surface);
    assert_all_nodes_are_used(&tree);
    (library, tree)
}

fn glow(kind: GlowKind, slots: &[&'static str], parameters: &[(&'static str, f64)]) -> (Library, NodeTree) {
    let mut library = Library::default();
    let mut values: FxHashMap<_, _> = kind.parameters().iter().copied().collect();
    values.extend(parameters.iter().copied());
    let surface = GlowSurface {
        kind, parameters: values, diffuse: Some([1.0, 0.5, 0.25]), specular: None, emissive: Some([0.0, 0.5, 1.0]), opacity: Some(0.5), glow: Some(0.1),
        textures: slots.iter().map(|slot| (*slot, color(slot))).collect(), casts_no_shadow: false, cull_back: false,
    };
    let tree = library.glow_surface_tree(&mut PtrAlloc::new(0x1000), &surface);
    assert_all_nodes_are_used(&tree);
    (library, tree)
}

/// A tree has no node that does not reach an output.
fn assert_all_nodes_are_used(tree: &NodeTree) {
    let mut used: Vec<usize> = (0..tree.nodes().len()).filter(|node| tree.node_ref(*node).idname() == "ShaderNodeOutputMaterial").collect();
    assert_eq!(used.len(), 1);
    let mut next = 0;
    while let Some(&node) = used.get(next) {
        next += 1;
        let sources = (0..tree.node_ref(node).inputs().len()).filter_map(|input| tree.source((node, input))).map(|(from, _)| from);
        for from in sources {
            if !used.contains(&from) {
                used.push(from);
            }
        }
    }
    let unused: Vec<_> = (0..tree.nodes().len()).filter(|node| !used.contains(node)).map(|node| tree.node_ref(node).idname().to_string()).collect();
    assert_eq!(unused, Vec::<String>::new());
}

fn count(tree: &NodeTree, idname: &str) -> usize {
    tree.nodes().iter().filter(|node| node.idname() == idname).count()
}

fn node(tree: &NodeTree, idname: &str) -> usize {
    tree.nodes().iter().position(|node| node.idname() == idname).unwrap_or_else(|| panic!("no {idname}"))
}

/// The node type and the output name that feed this input of the Principled BSDF.
fn source(tree: &NodeTree, input: &str) -> Option<(String, String)> {
    let principled = node(tree, "ShaderNodeBsdfPrincipled");
    let index = tree.node_ref(principled).inputs().position(|socket| socket.name == input).expect("an input of the shader");
    let (from, output) = tree.source((principled, index))?;
    Some((tree.node_ref(from).idname().to_string(), tree.node_ref(from).outputs().nth(output).unwrap().name.to_string()))
}

fn from(idname: &str, output: &str) -> Option<(String, String)> {
    Some((idname.to_string(), output.to_string()))
}

#[test]
fn a_record_that_says_nothing_gives_a_plain_surface() {
    let (_, tree) = surface(&HandMadeSurface::default());
    assert_eq!(tree.nodes().len(), 2);
    let principled = tree.node_ref(node(&tree, "ShaderNodeBsdfPrincipled"));
    let roughness = principled.inputs().find(|socket| socket.name == "Roughness").unwrap();
    assert_eq!(roughness.value, SocketValue::Float(0.45));
}

#[test]
fn the_palette_tints_the_texture() {
    let Value::Object(record) = json!({"id": "blue", "primary": [0.0, 0.25, 1.0], "glass": [0.5, 0.5, 0.5]}) else { unreachable!() };
    let palette = Palette { package: "Test", scope: "0a1b", record: &record as &Map<String, Value>, decal: None };
    let made = |base_color, channel| surface(&HandMadeSurface { base_color, tint: Some((palette, channel)), ..Default::default() }).1;
    assert_eq!(source(&made(Some(color("a")), "primary"), "Base Color"), from("ShaderNodeMixRGB", "Color"));
    assert_eq!(source(&made(None, "primary"), "Base Color"), from("ShaderNodeGroup", "Primary"));
    assert_eq!(source(&made(None, "glass"), "Base Color"), from("ShaderNodeGroup", "Glass Color"));
    assert_eq!(source(&made(None, "another"), "Base Color"), from("ShaderNodeGroup", "Primary"));
}

#[test]
fn one_file_in_one_colour_space_is_one_node() {
    let same = HandMadeSurface { base_color: Some(color("a")), alpha: Some(Alpha::Alpha(color("a"))), ..Default::default() };
    let (_, tree) = surface(&same);
    assert_eq!(count(&tree, "ShaderNodeTexImage"), 1);
    assert_eq!(source(&tree, "Alpha"), from("ShaderNodeTexImage", "Alpha"));
    let other = HandMadeSurface { alpha: Some(Alpha::Color(data("a"))), ..same };
    let (_, tree) = surface(&other);
    assert_eq!(count(&tree, "ShaderNodeTexImage"), 2);
    assert_eq!(source(&tree, "Alpha"), from("ShaderNodeTexImage", "Color"));
}

#[test]
fn the_roughness_is_a_channel_or_the_smoothness() {
    let made = |roughness| surface(&HandMadeSurface { roughness: Some(roughness), ..Default::default() }).1;
    assert_eq!(source(&made(Roughness::Green(data("r"))), "Roughness"), from("ShaderNodeSeparateColor", "Green"));
    assert_eq!(source(&made(Roughness::Smoothness(data("r"))), "Roughness"), from("ShaderNodeGroup", "Roughness"));
}

#[test]
fn a_relief_is_on_top_of_the_normal_map() {
    let made = |relief| surface(&HandMadeSurface { normal: Some(data("n")), relief, ..Default::default() }).1;
    assert_eq!(source(&made(None), "Normal"), from("ShaderNodeNormalMap", "Normal"));
    let tree = made(Some(Some(data("h"))));
    assert_eq!(source(&tree, "Normal"), from("ShaderNodeBump", "Normal"));
    assert_eq!(count(&tree, "ShaderNodeNormalMap"), 1);
    assert_eq!(source(&made(Some(None)), "Normal"), from("ShaderNodeBump", "Normal"));
}

/// The fades are in metres, and Blender gives the distance in its own unit.
#[test]
fn a_glow_fades_over_metres_in_a_scene_of_another_unit() {
    let mut parameters: FxHashMap<_, _> = GlowKind::VfxTransparent { is_additive: true }.parameters().iter().copied().collect();
    parameters.insert("DistFadeCloseEnd", 5.0);
    let surface = GlowSurface {
        kind: GlowKind::VfxTransparent { is_additive: true }, parameters, diffuse: None, specular: None, emissive: None, opacity: None, glow: None,
        textures: FxHashMap::default(), casts_no_shadow: false, cull_back: false,
    };
    let factors = |mut library: Library| -> Vec<SocketValue> {
        let tree = library.glow_surface_tree(&mut PtrAlloc::new(0x1000), &surface);
        let camera = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeCameraData").expect("a fade");
        let readers = tree.links().filter(|((from, _), _)| *from == camera).map(|(_, (to, _))| tree.node_ref(to));
        readers.filter(|node| node.label == "Metres").map(|node| node.inputs().nth(1).unwrap().value).collect()
    };
    assert_eq!(factors(Library::default()), []);
    assert_eq!(factors(Library::with_meters_per_unit(1000.0)), [SocketValue::Float(1000.0)]);
}

/// The Realistic lighting mode samples a glow by its textures.
#[test]
fn a_glow_has_the_gate_and_its_textures_are_found() {
    let (library, tree) = surface(&HandMadeSurface { base_color: Some(color("a")), glows: true, ..Default::default() });
    assert_eq!(Glows::new(&library).of(&tree).expect("a gate").len(), 1);
    let (library, tree) = glow(GlowKind::Ping, &["TexSlot3", "TexSlot4", "TexSlot11"], &[]);
    assert_eq!(Glows::new(&library).of(&tree).expect("a gate").len(), 3);
    let (library, tree) = surface(&HandMadeSurface { base_color: Some(color("a")), ..Default::default() });
    assert!(Glows::new(&library).of(&tree).is_none());
}

/// Each set of slots with a file: a slot with none is white, and its nodes are not made.
#[test]
fn a_glow_has_only_the_nodes_that_it_uses() {
    let far = [("DistFadeFarStart", 10.0), ("DistFadeFarEnd", 20.0), ("DistFadeCloseEnd", 5.0), ("Contrast", 1.5)];
    for kind in [GlowKind::Ping, GlowKind::VfxTransparent { is_additive: true }, GlowKind::VfxTransparent { is_additive: false }] {
        for mask in 0..1usize << kind.slots().len() {
            let slots: Vec<_> = kind.slots().iter().enumerate().filter(|(bit, _)| mask >> bit & 1 != 0).map(|(_, slot)| *slot).collect();
            for parameters in [&[][..], &far] {
                let parameters: Vec<_> = parameters.iter().filter(|(name, _)| kind.parameters().iter().any(|(known, _)| known == name)).copied().collect();
                let (_, tree) = glow(kind, &slots, &parameters);
                // Each noise of a Ping is read three times.
                let reads = |slot: &&str| if kind == GlowKind::Ping && ["TexSlot1", "TexSlot4"].contains(slot) { 3 } else { 1 };
                assert_eq!(count(&tree, "ShaderNodeTexImage"), slots.iter().map(reads).sum::<usize>(), "{kind:?} {slots:?}");
                assert_eq!(count(&tree, "ShaderNodeCameraData"), usize::from(!parameters.is_empty()), "{kind:?}");
            }
        }
    }
}

/// Blender numbers the nodes of one type as they are made. A node with no use is counted but not
/// kept, so a name can be left out. The names here are those of the old add-on (tag
/// `last-material-builder`).
#[test]
fn the_nodes_of_a_glow_have_the_names_of_the_add_on() {
    let name = |tree: &NodeTree, label: &str| tree.nodes().iter().find(|node| node.label == label).unwrap_or_else(|| panic!("no {label}")).name().to_string();
    // "Vector Math" is the position on the mask, which has no file.
    let (_, tree) = glow(GlowKind::VfxTransparent { is_additive: false }, &["TexSlot1"], &[]);
    assert_eq!(name(&tree, "Diffuse and Glow"), "Vector Math.002");
    assert_eq!([name(&tree, "View Through Glass"), name(&tree, "First Reflection")], ["Math.010", "Math.012"]);
    // The rim is made before the ring.
    let (_, tree) = glow(GlowKind::Ping, GlowKind::Ping.slots(), &[]);
    assert_eq!([name(&tree, "Facing"), name(&tree, "Rim")], ["Math", "Math.005"]);
}
