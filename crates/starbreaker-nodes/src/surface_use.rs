//! What a finished material does with the mesh under it: [`SurfaceUses::of`].
//!
//! The decal meshes of projected decals use it to leave out what no picture shows (WOR-4056):
//! - a face under another decal whose material is solid ([`SurfaceUse::is_solid`]);
//! - a mesh layer that no node reads ([`SurfaceUse::layers`]).

use std::collections::HashSet;

use rustc_hash::{FxHashMap, FxHashSet};
use starbreaker_blend::node_tree::{NodeTree, SocketValue};

use crate::builder::text_setting;
use crate::group_copy::{named_input, LAYER_SETTINGS};
use crate::library::Library;

/// What a material does with a mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceUse {
    /// It hides all that is behind it. Where it has holes, each copy of the surface has the same holes.
    pub is_solid: bool,
    /// The mesh layers that its nodes name. A node with no name reads the active layer.
    pub layers: HashSet<String>,
}

/// Finds the [`SurfaceUse`] of the materials of a [`Library`].
pub struct SurfaceUses<'l> {
    library: &'l Library,
    groups: FxHashMap<u64, &'l NodeTree>,
}

impl<'l> SurfaceUses<'l> {
    pub fn new(library: &'l Library) -> Self {
        Self { library, groups: library.groups.iter().map(|group| (group.ptr(), &group.tree)).collect() }
    }

    /// The use of the material with this tree.
    pub fn of(&self, tree: &NodeTree) -> SurfaceUse {
        SurfaceUse { is_solid: self.is_solid(tree), layers: self.layers(tree) }
    }

    /// The lighting has no opacity, and only groups that draw for all copies alike stand after it.
    fn is_solid(&self, tree: &NodeTree) -> bool {
        let mut lighting = self.library.lighting_nodes(tree).peekable();
        let has_opacity = |node: usize| {
            let alpha = named_input(tree, node, "Alpha").expect("each lighting group has an alpha");
            tree.source(alpha).is_some() || tree.node_ref(node).inputs().nth(alpha.1).is_none_or(|socket| socket.value != SocketValue::Float(1.0))
        };
        let is_mix = |node: &starbreaker_blend::node_tree::Node| node.idname() != "ShaderNodeGroup" && node.outputs().any(|socket| socket.value == SocketValue::Shader);
        lighting.peek().is_some() && lighting.all(|(node, is_forward)| !is_forward && !has_opacity(node)) && !tree.nodes().iter().any(is_mix)
    }

    fn layers(&self, tree: &NodeTree) -> HashSet<String> {
        let (mut layers, mut seen, mut todo) = (HashSet::new(), FxHashSet::default(), vec![tree]);
        while let Some(tree) = todo.pop() {
            for node in tree.nodes() {
                layers.extend(LAYER_SETTINGS.iter().filter_map(|setting| text_setting(node, setting)).filter(|name| !name.is_empty()).map(str::to_string));
                if let Some(group) = self.groups.get(&node.id_ptr)
                    && seen.insert(node.id_ptr)
                {
                    todo.push(group);
                }
            }
        }
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::{group_node_name, Builder, Setting};
    use crate::relief::SURFACE_GROUP_PREFIX;
    use starbreaker_blend::PtrAlloc;

    fn lit(library: &mut Library, ptrs: &mut PtrAlloc, lighting: &str) -> NodeTree {
        let mut tree = NodeTree::default();
        let group = library.fixed(ptrs, &format!("{SURFACE_GROUP_PREFIX}{lighting}"));
        tree.group_node(ptrs, group_node_name(), &library.groups[group], [0.0; 2]);
        tree
    }

    #[test]
    fn a_surface_with_opacity_or_a_mix_is_not_solid() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let solid = lit(&mut library, &mut ptrs, "Standard");
        let glass = lit(&mut library, &mut ptrs, "Glass");
        let alpha = named_input(&solid, 0, "Alpha").unwrap();
        let mut half = solid.copied(&mut ptrs);
        half.set_input(alpha, SocketValue::Float(0.5)).unwrap();
        let mut fed = solid.copied(&mut ptrs);
        let mut builder = Builder { ptrs: &mut ptrs, tree: &mut fed };
        let value = builder.add("ShaderNodeValue");
        builder.link((value, 0), alpha);
        let mut mixed = solid.copied(&mut ptrs);
        Builder { ptrs: &mut ptrs, tree: &mut mixed }.add("ShaderNodeMixShader");
        let mut holes = solid.copied(&mut ptrs);
        let discard = named_input(&holes, 0, "Discard").unwrap();
        holes.set_input(discard, SocketValue::Float(1.0)).unwrap();

        let uses = SurfaceUses::new(&library);
        assert_eq!([&solid, &holes].map(|tree| uses.of(tree).is_solid), [true; 2]);
        assert_eq!([&glass, &half, &fed, &mixed, &NodeTree::default()].map(|tree| uses.of(tree).is_solid), [false; 5]);
    }

    #[test]
    fn a_layer_is_read_also_in_a_group() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let mut inner = NodeTree::default();
        let mut builder = Builder { ptrs: &mut ptrs, tree: &mut inner };
        let color = builder.add("ShaderNodeVertexColor");
        builder.set(color, "layer_name", Setting::Text("Color"));
        let mut group = starbreaker_blend::node_tree::NodeGroup::new(&mut ptrs, "inner", &[], &[]);
        group.tree = inner;
        let mut tree = NodeTree::default();
        tree.group_node(&mut ptrs, group_node_name(), &group, [0.0; 2]);
        library.insert(group, None);
        let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
        builder.add("ShaderNodeUVMap"); // the active map: no name
        let tangent = builder.add("ShaderNodeAttribute");
        builder.set(tangent, "attribute_name", Setting::Text("tangent"));
        assert_eq!(SurfaceUses::new(&library).of(&tree).layers, HashSet::from(["Color".to_string(), "tangent".to_string()]));
    }
}
