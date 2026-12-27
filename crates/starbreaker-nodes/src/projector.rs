//! The materials of projected decals: the port of `_chain_group`, `_insert`, `_decal_material` and
//! `_receiver_slots` in the add-on's `importer/projected_decals.py`, which has the reasons.
//!
//! - [`Library::projector_chain`]: the node group of one projector. It holds the projector and,
//!   under it, the earlier ones that its box overlaps.
//! - [`Library::projected_decal_tree`]: the material of an object with that group in front of its
//!   lighting. [`Library::takes_projectors`] says which materials take one.

use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue};
use starbreaker_blend::{IdPropValue, PtrAlloc};

use crate::builder::{group_node_name, Builder, Setting};
use crate::emit::label;
use crate::group_copy::{named_input, Fed};
use crate::library::{ImageKind, Library};
use crate::relief::SURFACE_GROUP_PREFIX;

/// On a decal object, its material and its chain group: the key of the projector (`PROP_DECAL_PROJECTOR`).
pub const PROP_DECAL_PROJECTOR: &str = "starbreaker_decal_projector";
/// On a node: the projector that it belongs to, and what it does there.
const PROP_NODE_PROJECTOR: &str = "starbreaker_projector";
const PROP_NODE_ROLE: &str = "starbreaker_projector_role";
const COMPOSE_GROUP: &str = "SB Projected Decal";
const LAYER_GROUP: &str = "SB Projected Decal Layer";
const CHAIN_GROUP: &str = "SB Projected Decal Chain";
const CHAIN_LABEL: &str = "Projected decals";
/// The lighting that the game draws in a forward pass: no G-buffer, no decal.
const FORWARD_LIGHTING: [&str; 2] = ["Glass", "Unlit"];
/// The values of the object that a decal changes (`RECEIVER_SOCKETS`).
const RECEIVER_SOCKETS: [&str; 4] = ["Albedo", "Normal", "Smoothness", "Reflectance"];
const NORMAL: &str = "Normal";
/// Image UV of the clip coordinates: `(u, 1 - v)`.
const CLIP_TO_UV: [f32; 3] = [0.5, 0.5, 0.0];

/// A texture of a decal: its path as Blender has it, and the name of its colour space.
pub type DecalTexture = (String, &'static str);

/// What the nodes read from the material of a decal (`DecalMaterial` in `projected_decal_utils.py`).
#[derive(Debug, Clone, PartialEq)]
pub struct DecalMaterial {
    pub alpha_falloff: f64,
    pub angle_fade_threshold: f64,
    pub color_blend_factor: f64,
    pub normal_blend_factor: f64,
    pub glossy_specular_blend_factor: f64,
    pub albedo_blend_mode: f64,
    pub normal_blend_mode: f64,
    pub spec_gloss_blend_mode: f64,
    pub diffuse: [f64; 3],
    pub specular: [f64; 3],
    pub opacity: f64,
    pub gloss: f64,
    pub base_color: DecalTexture,
    pub normal_gloss: Option<DecalTexture>,
    pub specular_map: Option<DecalTexture>,
    pub opacity_map: Option<DecalTexture>,
}

/// A projector as the nodes see it.
#[derive(Debug, Clone, Copy)]
pub struct Projector<'a> {
    pub key: &'a str,
    /// The name and the address of its empty.
    pub empty: (&'a str, u64),
    /// The unit axes of its box in the world.
    pub axes: [[f64; 3]; 3],
    pub material: &'a DecalMaterial,
}

/// Whether a projected decal draws on a material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakesProjectors {
    Yes,
    /// The game lights it in a forward pass.
    Forward,
    /// It has no lighting group: the nodes are not from a graph.
    HandPort,
}

/// Adds the nodes of one projector, one below the other.
struct Column<'a, 'p> {
    builder: Builder<'a>,
    projector: Projector<'p>,
    place: [f32; 2],
}

fn role_properties(key: &str, role: &str) -> Vec<(String, IdPropValue)> {
    [(PROP_NODE_PROJECTOR, key), (PROP_NODE_ROLE, role)].map(|(name, value)| (name.to_string(), IdPropValue::String(value.to_string()))).into()
}

impl Column<'_, '_> {
    fn tag(&mut self, node: usize, role: &str) -> usize {
        let Projector { key, empty: (empty, _), .. } = self.projector;
        let place = self.place;
        let node_ref = self.builder.tree.node_mut(node);
        node_ref.set_properties(self.builder.ptrs, role_properties(key, role));
        node_ref.label = label(&format!("Projector {empty} {role}"));
        node_ref.location = place;
        self.place[1] -= 220.0;
        node
    }

    fn group(&mut self, library: &mut Library, name: &str, role: &str) -> usize {
        let group = library.fixed(self.builder.ptrs, name);
        let node = self.builder.tree.group_node(self.builder.ptrs, group_node_name(), &library.groups[group], [0.0; 2]);
        self.tag(node, role)
    }

    fn input(&self, node: usize, name: &str) -> SocketRef {
        named_input(self.builder.tree, node, name).unwrap_or_else(|| panic!("fixed_groups.json: no input {name}"))
    }

    /// What feeds the value `name` of `target` now.
    fn receiver_value(&self, target: usize, name: &str) -> SocketRef {
        self.builder.tree.source(self.input(target, name)).expect("the chain group passes its inputs through")
    }

    fn output(&self, node: usize, name: &str) -> SocketRef {
        let outputs = &mut self.builder.tree.node_ref(node).outputs();
        (node, outputs.position(|socket| socket.name == name).unwrap_or_else(|| panic!("fixed_groups.json: no output {name}")))
    }

    fn number(&mut self, node: usize, name: &str, value: f64) {
        let input = self.input(node, name);
        self.value(input, SocketValue::Float(value as f32));
    }

    fn vector(&mut self, node: usize, name: &str, value: [f64; 3]) {
        let input = self.input(node, name);
        self.value(input, SocketValue::Vector(value.map(|c| c as f32)));
    }

    fn value(&mut self, input: SocketRef, value: SocketValue) {
        self.builder.tree.set_input(input, value).expect("the type of the input");
    }
}

impl Library {
    /// The lighting groups in `tree`: (node, the game lights it in a forward pass).
    fn lighting_nodes<'t>(&'t self, tree: &'t NodeTree) -> impl Iterator<Item = (usize, bool)> + 't {
        tree.nodes().iter().enumerate().filter_map(|(node, group)| {
            let group = self.with_ptr(Some(group.id_ptr).filter(|&ptr| ptr != 0)?)?;
            let lighting = self.groups[group].name().strip_prefix(SURFACE_GROUP_PREFIX)?;
            Some((node, FORWARD_LIGHTING.contains(&lighting)))
        })
    }

    /// Whether a projected decal can draw on the material with this tree.
    pub fn takes_projectors(&self, tree: &NodeTree) -> TakesProjectors {
        let mut lighting = self.lighting_nodes(tree).peekable();
        if lighting.peek().is_none() {
            TakesProjectors::HandPort
        } else if lighting.all(|(_, is_forward)| is_forward) {
            TakesProjectors::Forward
        } else {
            TakesProjectors::Yes
        }
    }

    /// The group of the last projector of `chain`, above the others, in the order of the scene.
    /// Gives its address.
    pub fn projector_chain(&mut self, ptrs: &mut PtrAlloc, chain: &[Projector]) -> u64 {
        let own = chain.last().expect("a chain ends with its own projector");
        let name = self.free_group_name(&format!("SB Decal {}", own.empty.0));
        let source = self.fixed(ptrs, CHAIN_GROUP);
        let mut group = self.groups[source].copied(ptrs, &name);
        let mut properties = group.properties().to_vec();
        properties.push((PROP_DECAL_PROJECTOR.to_string(), IdPropValue::String(own.key.to_string())));
        group.set_properties(ptrs, properties);
        let output = group.tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").expect("a group has an output");
        for projector in chain {
            self.insert_projector(ptrs, &mut group.tree, output, *projector);
        }
        let ptr = group.ptr();
        self.insert(group, None);
        ptr
    }

    /// Put a projector between the inputs of `target` and what feeds them.
    fn insert_projector(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, target: usize, projector: Projector) {
        let material = projector.material;
        let [x, y] = tree.node_ref(target).location;
        let mut column = Column { builder: Builder { ptrs, tree }, projector, place: [x - 400.0, y + 600.0] };

        let coordinates = column.builder.add("ShaderNodeTexCoord");
        column.tag(coordinates, "coordinates");
        column.builder.tree.node_mut(coordinates).id_ptr = projector.empty.1;
        let mut local = column.builder.output(coordinates, "Object");
        // The projector starts after the values below it, or the values of all projectors wait on the
        // stack of Cycles for those of the object (`_insert` in the add-on has the reason).
        for name in RECEIVER_SOCKETS {
            let from = column.receiver_value(target, name);
            let wait = column.builder.vector("MULTIPLY_ADD", &[from.into(), [0.0; 3].into(), local.into()], "");
            column.tag(wait.0, "wait");
            local = wait;
        }
        let uv = column.builder.add("ShaderNodeVectorMath");
        column.tag(uv, "uv");
        column.builder.set(uv, "operation", Setting::Text("MULTIPLY_ADD"));
        column.builder.use_sockets(uv, &[0, 1, 2], &[0]);
        column.builder.link(local, (uv, 0));
        for input in [1, 2] {
            column.value((uv, input), SocketValue::Vector(CLIP_TO_UV));
        }

        let layer = column.group(self, LAYER_GROUP, "layer");
        column.vector(layer, "Diffuse", material.diffuse);
        column.vector(layer, "Specular", material.specular);
        column.number(layer, "Gloss", material.gloss);
        for (name, axis) in ["Projector X", "Projector Y", "Projector Z"].into_iter().zip(projector.axes) {
            column.vector(layer, name, axis);
        }
        let textures: [(Option<&DecalTexture>, &[(&str, &str)]); 4] = [
            (Some(&material.base_color), &[("Color", "Base Color"), ("Alpha", "Base Alpha")]),
            (material.normal_gloss.as_ref(), &[("Color", "Normal Texel"), ("Alpha", "Smoothness Texel")]),
            (material.specular_map.as_ref(), &[("Color", "Specular Texel")]),
            (material.opacity_map.as_ref(), &[("Color", "Opacity Texel")]),
        ];
        for (texture, reads) in textures {
            let Some((path, color_space)) = texture else { continue };
            let image = column.builder.add("ShaderNodeTexImage");
            column.tag(image, "texture");
            let file = self.image_file(column.builder.ptrs, path, color_space, ImageKind::PackedAlpha);
            column.builder.tree.node_mut(image).id_ptr = file;
            column.builder.link((uv, 0), (image, 0));
            for (output, input) in reads {
                let (from, to) = (column.builder.output(image, output), column.input(layer, input));
                column.builder.link(from, to);
            }
        }

        let compose = column.group(self, COMPOSE_GROUP, "compose");
        let to = column.input(compose, "Projector Local");
        column.builder.link(local, to);
        column.vector(compose, "Projector Z", projector.axes[2]);
        for name in ["Albedo", "Alpha", "Normal", "Smoothness", "Reflectance"] {
            let (from, to) = (column.output(layer, name), column.input(compose, &format!("Decal {name}")));
            column.builder.link(from, to);
        }
        // Instance Opacity keeps the default of the group, 1: the compatibility rule assumes it.
        for (name, value) in [
            ("Alpha Falloff", material.alpha_falloff),
            ("Angle Fade Threshold", material.angle_fade_threshold),
            ("Material Opacity", material.opacity),
            ("Color Blend Factor", material.color_blend_factor),
            ("Normal Blend Factor", material.normal_blend_factor),
            ("Glossy Specular Blend Factor", material.glossy_specular_blend_factor),
            ("Albedo Blend Mode", material.albedo_blend_mode),
            ("Normal Blend Mode", material.normal_blend_mode),
            ("Spec Gloss Blend Mode", material.spec_gloss_blend_mode),
        ] {
            column.number(compose, name, value);
        }
        for name in RECEIVER_SOCKETS {
            let (input, output, to) = (column.input(compose, name), column.output(compose, name), column.input(target, name));
            let from = column.receiver_value(target, name);
            column.builder.link(from, input);
            column.builder.tree.relink(column.builder.ptrs, output, to);
        }
    }

    /// The tree of a material with the group at `chain` in front of each lighting that takes a decal.
    /// `key`: the projector of the group.
    pub fn projected_decal_tree(&mut self, ptrs: &mut PtrAlloc, receiver: &NodeTree, chain: u64, key: &str) -> NodeTree {
        let group = self.with_ptr(chain).expect("the chain group is in the library");
        let mut tree = receiver.copied(ptrs);
        let targets: Vec<usize> = self.lighting_nodes(receiver).filter(|(_, is_forward)| !is_forward).map(|(node, _)| node).collect();
        for target in targets {
            let [x, y] = tree.node_ref(target).location;
            let place = [x - 300.0, y + 300.0];
            let node = tree.group_node(ptrs, group_node_name(), &self.groups[group], place);
            tree.node_mut(node).set_properties(ptrs, role_properties(key, "chain"));
            tree.node_mut(node).label = CHAIN_LABEL.into();
            for name in RECEIVER_SOCKETS {
                let to = named_input(&tree, target, name).expect("each lighting group has the inputs of a surface");
                let input = named_input(&tree, node, name).expect("the chain group has the values of a surface");
                match Fed::of(&tree, to) {
                    // An unlinked normal is the shading normal.
                    Fed::Value(_) if name == NORMAL => {
                        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
                        let geometry = builder.add("ShaderNodeNewGeometry");
                        let normal = builder.output(geometry, NORMAL);
                        builder.link(normal, input);
                        tree.node_mut(geometry).location = [place[0] - 200.0, place[1]];
                    }
                    fed => fed.into_input(ptrs, &mut tree, input),
                }
                let output = tree.node_ref(node).outputs().position(|socket| socket.name == name).expect("as its inputs");
                tree.relink(ptrs, (node, output), to);
            }
        }
        self.mark_used(&tree);
        tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material() -> DecalMaterial {
        DecalMaterial {
            alpha_falloff: 4.0, angle_fade_threshold: 0.2, color_blend_factor: 1.0, normal_blend_factor: 0.0,
            glossy_specular_blend_factor: 0.5, albedo_blend_mode: 2.0, normal_blend_mode: 0.0, spec_gloss_blend_mode: 0.0,
            diffuse: [0.5, 0.25, 1.0], specular: [0.04; 3], opacity: 0.75, gloss: 0.5,
            base_color: ("//paint.png".into(), "sRGB"), normal_gloss: Some(("//paint_ddn.png".into(), "Non-Color")),
            specular_map: None, opacity_map: None,
        }
    }

    fn projector<'a>(key: &'a str, name: &'a str, material: &'a DecalMaterial) -> Projector<'a> {
        Projector { key, empty: (name, 0x99), axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], material }
    }

    fn receiver(library: &mut Library, ptrs: &mut PtrAlloc, lighting: &[&str]) -> NodeTree {
        let mut tree = NodeTree::default();
        for name in lighting {
            let group = library.fixed(ptrs, &format!("{SURFACE_GROUP_PREFIX}{name}"));
            tree.group_node(ptrs, group_node_name(), &library.groups[group], [100.0, 0.0]);
        }
        tree
    }

    /// The value of a socket of a group node.
    fn input(tree: &NodeTree, node: usize, name: &str) -> SocketValue {
        tree.node_ref(node).inputs().find(|socket| socket.name == name).unwrap().value
    }

    #[test]
    fn a_chain_composes_its_projectors_in_order() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let material = material();
        let chain = library.projector_chain(&mut ptrs, &[projector("0.a.1.2", "projector_low", &material), projector("0.a.1.3", "projector_top", &material)]);
        let group = &library.groups[library.with_ptr(chain).unwrap()];
        assert_eq!(group.name(), "SB Decal projector_top");
        assert!(group.properties().contains(&(PROP_DECAL_PROJECTOR.into(), IdPropValue::String("0.a.1.3".into()))));
        let tree = &group.tree;
        // The group's input and output, and for each projector: coordinates, 4 waits, uv, layer, 2 textures, compose.
        assert_eq!(tree.nodes().len(), 2 + 2 * 10);
        let composes: Vec<usize> = (0..tree.nodes().len()).filter(|&node| tree.node_ref(node).label.ends_with(" compose")).collect();
        let [low, top] = composes[..] else { panic!("{composes:?}") };
        let output = tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
        let start = tree.nodes().iter().position(|node| node.idname() == "NodeGroupInput").unwrap();
        for name in RECEIVER_SOCKETS {
            let source = |node| tree.source(named_input(tree, node, name).unwrap()).unwrap().0;
            assert_eq!([source(output), source(top), source(low)], [top, low, start], "{name}");
        }
        // Each projector starts after the values below it: only its waits read its coordinates.
        for (compose, below) in [(low, start), (top, low)] {
            let mut from = tree.source(named_input(tree, compose, "Projector Local").unwrap()).unwrap();
            for name in RECEIVER_SOCKETS.iter().rev() {
                assert_eq!(tree.source((from.0, 0)), tree.source(named_input(tree, compose, name).unwrap()), "{name}");
                assert_eq!(tree.source((from.0, 0)).unwrap().0, below, "{name}");
                assert_eq!(tree.node_ref(from.0).inputs().nth(1).unwrap().value, SocketValue::Vector([0.0; 3]));
                from = tree.source((from.0, 2)).unwrap();
            }
            assert_eq!(tree.node_ref(from.0).idname(), "ShaderNodeTexCoord");
            assert_eq!(tree.links().filter(|(output, _)| *output == from).count(), 1);
        }
        assert_eq!(input(tree, top, "Albedo Blend Mode"), SocketValue::Float(2.0));
        assert_eq!(input(tree, top, "Instance Opacity"), SocketValue::Float(1.0));
        // Both read the same two files.
        assert_eq!(library.images.iter().map(|image| &*image.name).collect::<Vec<_>>(), ["paint.png [packed alpha]", "paint_ddn.png [packed alpha]"]);
        group.write(&mut Vec::new()).unwrap();
    }

    #[test]
    fn a_decal_material_has_the_group_before_its_lighting() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let material = material();
        let chain = library.projector_chain(&mut ptrs, &[projector("k", "projector_a", &material)]);
        let source = receiver(&mut library, &mut ptrs, &["Standard", "Glass"]);
        assert_eq!(library.takes_projectors(&source), TakesProjectors::Yes);
        let tree = library.projected_decal_tree(&mut ptrs, &source, chain, "k");
        // The forward lighting takes no decal. The normal had no link, so the new material reads the shading normal.
        assert_eq!(tree.nodes()[2..].iter().map(|node| node.idname()).collect::<Vec<_>>(), ["ShaderNodeGroup", "ShaderNodeNewGeometry"]);
        for name in RECEIVER_SOCKETS {
            assert_eq!(tree.source(named_input(&tree, 0, name).unwrap()).map(|(node, _)| node), Some(2), "{name}");
            assert_eq!(tree.source(named_input(&tree, 1, name).unwrap()), None, "{name}");
        }
        assert_eq!(source.links().count(), 0);
        let used: Vec<&str> = library.groups().map(|group| group.name()).collect();
        assert!([CHAIN_GROUP].iter().all(|name| !used.contains(name)) && [COMPOSE_GROUP, LAYER_GROUP, "SB Decal projector_a"].iter().all(|name| used.contains(name)), "{used:?}");
    }

    #[test]
    fn only_lighting_of_the_g_buffer_takes_a_decal() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let glass = receiver(&mut library, &mut ptrs, &["Glass", "Unlit"]);
        assert_eq!(library.takes_projectors(&glass), TakesProjectors::Forward);
        assert_eq!(library.takes_projectors(&NodeTree::default()), TakesProjectors::HandPort);
    }
}
