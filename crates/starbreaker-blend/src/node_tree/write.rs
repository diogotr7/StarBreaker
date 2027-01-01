//! Node trees as `.blend` blocks: the `bNodeTree`, then its drivers, nodes with
//! their sockets, storage and default values, and links, as Blender writes them.
//! Fields are set by DNA name ([`crate::dna::Record`]).

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Node, NodeTree, NodeTreeError, Socket, SocketRef, SocketSpec, SocketValue, TreeKind, NAME_BYTES, NODE_WIDTH, SOCK_MULTI_INPUT,
};
use crate::dna::Record;
use crate::idprop::write_idprop_blocks;
use crate::write_block;

/// `ID_FLAG_EMBEDDED_DATA`.
const ID_EMBEDDED: i16 = 0x0400;
const NODE_HEIGHT: f32 = 100.0;
/// `SOCK_COLLAPSED`, which Blender sets on every socket; `SOCK_IS_LINKED`.
const SOCK_COLLAPSED: i16 = 0x40;
const SOCK_IS_LINKED: i16 = 0x04;
/// `NODE_LINK_VALID`.
const LINK_VALID: i32 = 2;
/// `NODE_LINK_MUTED`.
const LINK_MUTED: i32 = 1 << 4;

impl SocketValue {
    /// (`eNodeSocketDatatype`, socket type name).
    pub(super) fn socket_type(self) -> (i16, &'static str) {
        match self {
            Self::Float(_) => (0, "NodeSocketFloat"),
            Self::Vector(_) => (1, "NodeSocketVector"),
            Self::Color(_) => (2, "NodeSocketColor"),
            Self::Shader => (3, "NodeSocketShader"),
            Self::Bool(_) => (4, "NodeSocketBool"),
            Self::Int(_) => (6, "NodeSocketInt"),
            Self::Text(_) => (7, "NodeSocketString"),
            Self::Object(_) => (8, "NodeSocketObject"),
            Self::Geometry => (10, "NodeSocketGeometry"),
            Self::Collection(_) => (11, "NodeSocketCollection"),
            Self::Material(_) => (13, "NodeSocketMaterial"),
            Self::Rotation(_) => (14, "NodeSocketRotation"),
            Self::Menu(_) => (15, "NodeSocketMenu"),
            Self::Matrix => (16, "NodeSocketMatrix"),
            Self::Extension => (-1, "NodeSocketVirtual"),
        }
    }

    /// The `bNodeSocketValue*` struct, with open limits. On a built-in node
    /// Blender puts the node's own limits back.
    pub(crate) fn default_record(self) -> Option<Record> {
        Some(match self {
            Self::Float(v) => {
                let mut r = Record::new("bNodeSocketValueFloat");
                r.f32("value", v).f32("min", f32::MIN).f32("max", f32::MAX);
                r
            }
            Self::Int(v) => {
                let mut r = Record::new("bNodeSocketValueInt");
                r.i32("value", v).i32("min", i32::MIN).i32("max", i32::MAX);
                r
            }
            Self::Bool(v) => {
                let mut r = Record::new("bNodeSocketValueBoolean");
                r.i8("value", v.into());
                r
            }
            Self::Vector(v) => {
                let mut r = Record::new("bNodeSocketValueVector");
                r.floats("value", &v).f32("min", f32::MIN).f32("max", f32::MAX).i32("dimensions", 3);
                r
            }
            Self::Color(v) => {
                let mut r = Record::new("bNodeSocketValueRGBA");
                r.floats("value", &v);
                r
            }
            Self::Rotation(v) => {
                let mut r = Record::new("bNodeSocketValueRotation");
                r.floats("value_euler", &v);
                r
            }
            Self::Text(v) => {
                let mut r = Record::new("bNodeSocketValueString");
                r.text("value", v);
                r
            }
            Self::Menu(v) => {
                let mut r = Record::new("bNodeSocketValueMenu");
                r.i32("value", v);
                r
            }
            Self::Object(ptr) => {
                let mut r = Record::new("bNodeSocketValueObject");
                r.ptr("value", ptr);
                r
            }
            Self::Collection(ptr) => {
                let mut r = Record::new("bNodeSocketValueCollection");
                r.ptr("value", ptr);
                r
            }
            Self::Material(ptr) => {
                let mut r = Record::new("bNodeSocketValueMaterial");
                r.ptr("value", ptr);
                r
            }
            Self::Matrix | Self::Geometry | Self::Shader | Self::Extension => return None,
        })
    }
}

impl SocketSpec {
    pub(super) fn type_name(&self) -> &str {
        self.idname.as_deref().unwrap_or(self.value.socket_type().1)
    }

    /// The default value with the socket's own unit and limits.
    pub(super) fn default_record(&self) -> Option<Record> {
        let mut record = self.value.default_record()?;
        if let (Some(range), SocketValue::Float(_) | SocketValue::Vector(_)) = (self.range, self.value) {
            record.i32("subtype", range.subtype).f32("min", range.min).f32("max", range.max);
        }
        Some(record)
    }
}

/// A NUL-terminated text in a block of its own.
pub(super) fn write_text(out: &mut dyn crate::BlendSink, ptr: u64, text: &str) {
    write_block(out, b"DATA", 0, ptr, 1, &[text.as_bytes(), &[0]].concat());
}

/// The neighbours (previous, next) of item `i` in a linked list.
pub(super) fn neighbours(ptrs: &[u64], i: usize) -> (u64, u64) {
    (if i == 0 { 0 } else { ptrs[i - 1] }, ptrs.get(i + 1).copied().unwrap_or(0))
}

impl NodeTree {
    /// Write the tree at `tree_ptr` as part of the lamp or material `owner_ptr`.
    /// Call it right after that ID's block.
    pub fn write_embedded(&self, out: &mut dyn crate::BlendSink, owner_ptr: u64, tree_ptr: u64) -> Result<(), NodeTreeError> {
        self.write_part(out, "NTShader Nodetree", owner_ptr, tree_ptr)
    }

    /// [`NodeTree::write_embedded`] for a world: Blender gives its tree another name.
    pub fn write_world(&self, out: &mut dyn crate::BlendSink, world_ptr: u64, tree_ptr: u64) -> Result<(), NodeTreeError> {
        self.write_part(out, "NTWorld Nodetree", world_ptr, tree_ptr)
    }

    fn write_part(&self, out: &mut dyn crate::BlendSink, name: &str, owner_ptr: u64, tree_ptr: u64) -> Result<(), NodeTreeError> {
        self.check()?;
        let mut tree = Record::new("bNodeTree");
        tree.text("id.name", name).i16("id.flag", ID_EMBEDDED).ptr("owner_id", owner_ptr);
        TreeKind::Shader.set(&mut tree);
        self.write_blocks(out, tree, b"DATA", tree_ptr);
        Ok(())
    }

    /// Write `tree` (its ID fields and its kind are set) and everything it points to. The caller
    /// has run [`NodeTree::check`].
    pub(super) fn write_blocks(&self, out: &mut dyn crate::BlendSink, mut tree: Record, code: &[u8; 4], tree_ptr: u64) {
        let node_ptrs: Vec<u64> = self.nodes.iter().map(|n| n.ptr).collect();
        let link_ptrs: Vec<u64> = self.links.iter().map(|l| l.ptr).collect();
        tree.list("nodes", &node_ptrs)
            .list("links", &link_ptrs)
            .i32("default_group_node_width", NODE_WIDTH as i32);
        if let Some(driver) = self.drivers.first() {
            tree.ptr("adt", driver.anim_data_ptr());
        }
        tree.write(out, code, tree_ptr);
        self.write_drivers(out);

        // An input points at its link; an output only knows that it has one.
        let into: FxHashMap<SocketRef, u64> = self.links.iter().map(|l| (l.to, l.ptr)).collect();
        let out_of: FxHashSet<SocketRef> = self.links.iter().map(|l| l.from).collect();
        for (i, node) in self.nodes.iter().enumerate() {
            write_node(out, node, i, neighbours(&node_ptrs, i));
            write_sockets(out, &node.inputs, true, |j| into.get(&(i, j)).copied());
            write_sockets(out, &node.outputs, false, |j| out_of.contains(&(i, j)).then_some(0));
            if let Some((ptr, storage)) = &node.storage {
                storage.write(out, b"DATA", *ptr);
            }
            if let Some(properties) = node.properties.blocks() {
                write_idprop_blocks(out, properties);
            }
        }

        let mut links_into: FxHashMap<SocketRef, i32> = FxHashMap::default();
        for (i, link) in self.links.iter().enumerate() {
            let (prev, next) = neighbours(&link_ptrs, i);
            let (from, to) = (&self.nodes[link.from.0], &self.nodes[link.to.0]);
            let mut r = Record::new("bNodeLink");
            r.ptr("next", next)
                .ptr("prev", prev)
                .ptr("fromnode", from.ptr)
                .ptr("tonode", to.ptr)
                .ptr("fromsock", from.outputs[link.from.1].ptr)
                .ptr("tosock", to.inputs[link.to.1].ptr)
                .i32("flag", if link.is_muted { LINK_VALID | LINK_MUTED } else { LINK_VALID });
            if to.inputs[link.to.1].flag & SOCK_MULTI_INPUT != 0 {
                let place = links_into.entry(link.to).or_default();
                r.i32("multi_input_socket_index", *place);
                *place += 1;
            }
            r.write(out, b"DATA", link.ptr);
        }
    }
}

fn write_node(out: &mut dyn crate::BlendSink, node: &Node, index: usize, (prev, next): (u64, u64)) {
    let ptrs = |sockets: &[Socket]| sockets.iter().map(|s| s.ptr).collect::<Vec<_>>();
    let mut r = Record::new("bNode");
    r.ptr("next", next)
        .ptr("prev", prev)
        .list("inputs", &ptrs(&node.inputs))
        .list("outputs", &ptrs(&node.outputs))
        .text("name", &node.name)
        .text("label", &node.label)
        .i32("identifier", index as i32 + 1) // unique in the tree
        .i32("flag", node.flag as i32)
        .text("idname", &node.idname)
        .i16("type", node.node_type) // Blender goes by idname, but its load steps still read this
        .i16("custom1", node.custom1)
        .i16("custom2", node.custom2)
        .f32("custom3", node.custom3)
        .f32("custom4", node.custom4)
        .ptr("id", node.id_ptr)
        .ptr("prop", node.properties.root_ptr())
        .ptr("storage", node.storage.as_ref().map_or(0, |(ptr, _)| *ptr))
        .floats("location", &node.location)
        .f32("width", node.width)
        .f32("height", NODE_HEIGHT);
    r.write(out, b"DATA", node.ptr);
}

/// `link` gives the link pointer of a linked socket, `None` for an unlinked one.
fn write_sockets(out: &mut dyn crate::BlendSink, sockets: &[Socket], input: bool, link: impl Fn(usize) -> Option<u64>) {
    let ptrs: Vec<u64> = sockets.iter().map(|s| s.ptr).collect();
    for (i, socket) in sockets.iter().enumerate() {
        let (prev, next) = neighbours(&ptrs, i);
        let link = link(i);
        let (kind, _) = socket.value.socket_type();
        let value = socket.default_record();
        let mut r = Record::new("bNodeSocket");
        r.ptr("next", next)
            .ptr("prev", prev)
            .text("identifier", &socket.identifier)
            .text("name", &socket.name[..socket.name.floor_char_boundary(NAME_BYTES)]) // as Blender cuts it
            .i16("type", kind)
            .i16("flag", SOCK_COLLAPSED | socket.flag | if link.is_some() { SOCK_IS_LINKED } else { 0 })
            .i16("limit", if input { 1 } else { 4095 })
            .i16("in_out", if input { 1 } else { 2 })
            .text("idname", socket.type_name())
            .ptr("default_value", value.as_ref().map_or(0, |_| socket.default_ptr))
            .ptr("link", link.unwrap_or(0));
        r.write(out, b"DATA", socket.ptr);
        if let Some(value) = value {
            value.write(out, b"DATA", socket.default_ptr);
        }
    }
}
