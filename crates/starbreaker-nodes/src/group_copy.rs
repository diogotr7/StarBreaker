//! Copies of node groups with some of their reads changed: the port of
//! `importer/layer_group_copy.py`, `importer/relief_pom_game_tangent.py`, `_whiten_vertex_rgb`
//! (`importer/relief_pom_overlay.py`) and `_point_at_host_layers`
//! (`importer/relief_pom_host_material.py`) at the tag `last-material-builder`, which have the
//! reasons.
//!
//! [`Library::change_reads`] changes the nodes of a tree for one [`GroupCopy`]. A group with
//! such a read is a shared copy then, `<name><suffix>`, one for each source group.

use std::ops::Range;

use starbreaker_blend::node_tree::{Node, NodeTree, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::MeshAttribute;

use crate::builder::{group_node_name, is_set_to, text_setting, Builder, Setting};
use crate::emit::{uv_layer, COLOR_ATTRIBUTE, VERTEX_COLOR};
use crate::library::Library;

/// The group that makes the tangent frame of a decal from the game's tangents.
const FRAME_GROUP: &str = "SB Decal Game Tangent Frame";
const FRAME_LABEL: &str = "Game tangent frame";
const WHITE_LABEL: &str = "Vertex colour not used (WOR-3260)";
/// The layers of the host's values at the corners of a decal face
/// (`decal_host.rs` in `starbreaker-3d`).
const HOST_UV: &str = "starbreaker_decal_host_uv";
const HOST_UV2: &str = "starbreaker_decal_host_uv2";
const HOST_COLOR: &str = "starbreaker_decal_host_color";
/// The settings that name a mesh layer.
pub(crate) const LAYER_SETTINGS: [&str; 3] = ["uv_map", "layer_name", "attribute_name"];
const TANGENT: &str = "ShaderNodeTangent";
const NORMAL_MAP: &str = "ShaderNodeNormalMap";
const UV_MAP: &str = "ShaderNodeUVMap";
const IMAGE_TEXTURE: &str = "ShaderNodeTexImage";
/// The UV Map node of an image stands left of it.
const UV_MAP_OFFSET: f32 = -200.0;

/// Which reads a copy has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GroupCopy {
    /// The RGB of the vertex colour is white; its alpha stays.
    WhiteVertexColour,
    /// The mesh layers are those of the decal's host.
    HostLayers,
    /// The tangent frame comes from the game's tangents.
    GameTangent,
}

impl GroupCopy {
    fn suffix(self) -> &'static str {
        match self {
            Self::WhiteVertexColour => " (white vertex colour)",
            Self::HostLayers => " (host layers)",
            Self::GameTangent => " (game tangent)",
        }
    }

    /// `node` itself has such a read, not a group in it.
    fn is_read(self, tree: &NodeTree, node: usize) -> bool {
        let read = tree.node_ref(node);
        match self {
            Self::WhiteVertexColour => {
                read.idname() == VERTEX_COLOR
                    && text_setting(read, "layer_name") == Some(COLOR_ATTRIBUTE)
                    && tree.output(node, "Color").is_ok_and(|color| tree.links().any(|(from, _)| from == color))
            }
            Self::HostLayers => host_layers(read).next().is_some() || has_no_uv(tree, node),
            Self::GameTangent => {
                let is_frame = is_set_to(read, "direction_type", "UV_MAP") && read.idname() == TANGENT
                    || is_set_to(read, "space", "TANGENT") && read.idname() == NORMAL_MAP;
                is_frame && text_setting(read, "uv_map").is_some_and(|layer| layer.is_empty() || layer == uv_layer(MeshAttribute::Uv))
            }
        }
    }
}

/// Each layer setting of `node` with the host's layer. A node with no UV map name reads the
/// active one, which is the first.
fn host_layers(node: &Node) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    LAYER_SETTINGS.into_iter().filter_map(|setting| {
        let is_active_uv = |layer: &str| layer.is_empty() && setting == "uv_map" && [UV_MAP, NORMAL_MAP, TANGENT].contains(&node.idname());
        let host = match text_setting(node, setting)? {
            layer if layer == uv_layer(MeshAttribute::Uv) || is_active_uv(layer) => HOST_UV,
            layer if layer == uv_layer(MeshAttribute::Uv2) => HOST_UV2,
            COLOR_ATTRIBUTE => HOST_COLOR,
            _ => return None,
        };
        Some((setting, host))
    })
}

/// An Image Texture node with no coordinate reads the active UV map.
fn has_no_uv(tree: &NodeTree, node: usize) -> bool {
    tree.node_ref(node).idname() == IMAGE_TEXTURE && tree.source((node, 0)).is_none()
}

impl Library {
    /// Change the reads of these nodes, and use the copy of each group that has one. A node
    /// that another one replaces is removed: the nodes after it get lower indices.
    pub(crate) fn change_reads(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, nodes: Range<usize>, copy: GroupCopy) {
        let mut replaced = Vec::new();
        for node in nodes {
            let group = tree.node_ref(node).id_ptr;
            tree.node_mut(node).id_ptr = self.changed_group(ptrs, group, copy);
            if !copy.is_read(tree, node) {
                continue;
            }
            match copy {
                GroupCopy::WhiteVertexColour => feed_white(ptrs, tree, node),
                GroupCopy::HostLayers => read_host_layers(ptrs, tree, node),
                GroupCopy::GameTangent => {
                    self.use_game_tangent(ptrs, tree, node);
                    replaced.push(node);
                }
            }
        }
        replaced.into_iter().rev().for_each(|node| tree.remove(node));
    }

    /// The address of the copy of the group at `source`. It stays the same for a group with no
    /// such read, an image, and a node that uses neither.
    fn changed_group(&mut self, ptrs: &mut PtrAlloc, source: u64, copy: GroupCopy) -> u64 {
        if source == 0 {
            return source;
        }
        if let Some(made) = self.copies.get(&(source, copy)) {
            return *made;
        }
        let group = self.with_ptr(source).filter(|group| self.has_read(*group, copy));
        let made = group.map_or(source, |group| {
            let name = format!("{}{}", self.groups[group].name(), copy.suffix());
            let key = self.key(group).map(str::to_string);
            let mut changed = self.groups[group].copied(ptrs, &name);
            let nodes = 0..changed.tree.nodes().len();
            self.change_reads(ptrs, &mut changed.tree, nodes, copy);
            let ptr = changed.ptr();
            self.insert(changed, key.as_deref());
            ptr
        });
        self.copies.insert((source, copy), made);
        made
    }

    fn has_read(&self, group: usize, copy: GroupCopy) -> bool {
        let group = &self.groups[group];
        // The frame group has the frame of Blender for a mesh with no game tangents.
        if group.name().ends_with(copy.suffix()) || (copy == GroupCopy::GameTangent && group.name() == FRAME_GROUP) {
            return false;
        }
        (0..group.tree.nodes().len()).any(|node| {
            let inner = group.tree.node_ref(node).id_ptr;
            copy.is_read(&group.tree, node) || (inner != 0 && self.with_ptr(inner).is_some_and(|inner| self.has_read(inner, copy)))
        })
    }

    /// Give the links of a frame read to a node of [`FRAME_GROUP`]. The caller removes the read.
    fn use_game_tangent(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, read: usize) {
        let group = self.fixed(ptrs, FRAME_GROUP);
        let location = tree.node_ref(read).location;
        let frame = tree.group_node(ptrs, group_node_name(), &self.groups[group], location);
        let label = tree.node_ref(read).label.clone();
        tree.node_mut(frame).label = if label.is_empty() { FRAME_LABEL.into() } else { label };
        let is_normal = tree.node_ref(read).idname() == NORMAL_MAP;
        if is_normal {
            for name in ["Color", "Strength"] {
                let (from, to) = (named_input(tree, read, name), named_input(tree, frame, name));
                let (from, to) = from.zip(to).expect("both nodes have the inputs of a normal map");
                Fed::of(tree, from).into_input(ptrs, tree, to);
            }
        }
        let name = if is_normal { "Normal" } else { "Tangent" };
        let output = tree.node_ref(frame).outputs().position(|socket| socket.name == name).expect("the frame group has both outputs");
        tree.redirect((read, 0), (frame, output));
    }
}

fn feed_white(ptrs: &mut PtrAlloc, tree: &mut NodeTree, read: usize) {
    let location = tree.node_ref(read).location;
    let mut builder = Builder { ptrs, tree };
    let white = builder.labelled("ShaderNodeRGB", WHITE_LABEL);
    let color = builder.output(read, "Color");
    tree.node_mut(white).location = location;
    tree.set_output((white, 0), SocketValue::Color([1.0; 4]));
    tree.redirect(color, (white, 0));
}

fn read_host_layers(ptrs: &mut PtrAlloc, tree: &mut NodeTree, node: usize) {
    let [x, y] = tree.node_ref(node).location;
    let layers: Vec<_> = host_layers(tree.node_ref(node)).collect();
    let mut builder = Builder { ptrs, tree };
    for (setting, layer) in layers {
        builder.set(node, setting, Setting::Text(layer));
    }
    if has_no_uv(builder.tree, node) {
        let uv = builder.add(UV_MAP);
        builder.set(uv, "uv_map", Setting::Text(HOST_UV));
        builder.link((uv, 0), (node, 0));
        builder.tree.node_mut(uv).location = [x + UV_MAP_OFFSET, y];
    }
}

/// What an input gets: the output that it is linked to, or its value.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Fed {
    Link(SocketRef),
    Value(SocketValue),
}

impl Fed {
    pub(crate) fn of(tree: &NodeTree, (node, index): SocketRef) -> Self {
        let value = || tree.node_ref(node).inputs().nth(index).expect("the node has the input").value;
        tree.source((node, index)).map_or_else(|| Self::Value(value()), Self::Link)
    }

    pub(crate) fn into_input(self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, to: SocketRef) {
        match self {
            Self::Link(from) => tree.link(ptrs, from, to),
            Self::Value(value) => tree.set_input(to, value).expect("the two inputs have one type"),
        }
    }
}

/// The input of a group node by its name.
pub(crate) fn named_input(tree: &NodeTree, node: usize, name: &str) -> Option<SocketRef> {
    tree.node_ref(node).inputs().position(|socket| socket.name == name).map(|index| (node, index))
}
