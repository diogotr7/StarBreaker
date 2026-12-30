//! The material of a radar hologram: [`Library::card_tree`], the port of
//! `importer/holo_card_material.py` at the tag `last-material-builder`, which has the reasons.
//!
//! The engine draws each part of the radar as geometry with a vertex colour. The export has the
//! radar as one image, the [`Canvas`], on one card. So the tree of the card reads the canvas
//! where the graph reads the vertex colour. A group that reads it is copied for the card: other
//! materials keep the shared one.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{MeshAttribute, ShaderGraph};

use crate::builder::{Builder, Setting};
use crate::emit::{uv_layer, VERTEX_COLOR};
use crate::library::{ImageKind, Library};
use crate::material::MaterialInputs;
use crate::names::group_marks;

/// On each copied group, and on the object of the card: the helper of the hologram.
pub const PROP_HOLO_VOLUME_ID: &str = "starbreaker_holo_volume_id";
const CANVAS_LABEL: &str = "Canvas (vertex colour)";
/// The node of a read stands where the vertex colour was, its UV Map node left of it.
const UV_MAP_OFFSET: f32 = -200.0;

/// The image that a card shows.
#[derive(Debug, Clone, Copy)]
pub struct Canvas<'a> {
    /// Relative to the `.blend` file (`//...`).
    pub path: &'a str,
    pub color_space: &'static str,
    /// The name of the helper: the copied groups have it in their names.
    pub card_id: &'a str,
}

impl Library {
    /// The node tree of a card. The caller has asked [`card_refusal`](crate::card_refusal) and
    /// [`MaterialInputs::missing`].
    pub fn card_tree(&mut self, ptrs: &mut PtrAlloc, graph: &ShaderGraph, material: MaterialInputs, canvas: Canvas) -> NodeTree {
        let mut tree = self.graph_tree(ptrs, graph, material);
        let image = self.image_file(ptrs, canvas.path, canvas.color_space, ImageKind::Canvas);
        self.read_canvas(ptrs, &mut tree, image, canvas.card_id, &mut FxHashMap::default());
        self.mark_used(&tree);
        tree
    }

    fn read_canvas(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, image: u64, card_id: &str, copies: &mut FxHashMap<u64, u64>) {
        for node in 0..tree.nodes().len() {
            let source = tree.node_ref(node).id_ptr;
            let Some(group) = self.with_ptr(source).filter(|group| self.reads_colour(*group)) else { continue };
            let copy = match copies.get(&source) {
                Some(copy) => *copy,
                None => {
                    let name = self.free_group_name(&format!("{} {card_id}", self.groups[group].name()));
                    let key = self.key(group).map(str::to_string);
                    let mut copy = self.groups[group].copied(ptrs, &name);
                    copies.insert(source, copy.ptr());
                    let mut properties = key.as_deref().map(group_marks).unwrap_or_default();
                    properties.push((PROP_HOLO_VOLUME_ID.into(), IdPropValue::String(card_id.into())));
                    copy.set_properties(ptrs, properties);
                    self.read_canvas(ptrs, &mut copy.tree, image, card_id, copies);
                    let ptr = copy.ptr();
                    self.insert(copy, key.as_deref());
                    ptr
                }
            };
            tree.node_mut(node).id_ptr = copy;
        }
        while let Some(read) = tree.nodes().iter().position(|node| node.idname() == VERTEX_COLOR) {
            let [x, y] = tree.node_ref(read).location;
            let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut *tree };
            let texture = builder.add("ShaderNodeTexImage");
            builder.set(texture, "extension", Setting::Text("CLIP"));
            let uv = builder.add("ShaderNodeUVMap");
            builder.set(uv, "uv_map", Setting::Text(uv_layer(MeshAttribute::Uv)));
            builder.link((uv, 0), (texture, 0));
            for output in ["Color", "Alpha"] {
                let (from, to) = (builder.output(read, output), builder.output(texture, output));
                builder.tree.redirect(from, to);
            }
            tree.node_mut(uv).location = [x + UV_MAP_OFFSET, y];
            let node = tree.node_mut(texture);
            node.id_ptr = image;
            node.label = CANVAS_LABEL.into();
            node.location = [x, y];
            tree.remove(read);
        }
    }

    fn reads_colour(&self, group: usize) -> bool {
        let nodes = self.groups[group].tree.nodes();
        nodes.iter().any(|node| node.idname() == VERTEX_COLOR || self.with_ptr(node.id_ptr).is_some_and(|inner| self.reads_colour(inner)))
    }
}
