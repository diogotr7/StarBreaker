//! Shared node groups: a node tree of its own with an interface.
//!
//! [`NodeGroup::new`] numbers the interface sockets `Socket_0`, `Socket_1`, ...,
//! inputs first, then outputs, in the order given. The group's Group Input and
//! Group Output nodes and each node that uses the group ([`NodeTree::group_node`])
//! copy their sockets from it, so the identifiers cannot differ.
//! [`NodeGroup::with_sockets`] takes the identifiers of an existing interface.

use super::write::write_text;
use super::{check_text, Node, NodeSpec, NodeTree, NodeTreeError, SocketSpec, SocketValue, NODE_DO_OUTPUT, NODE_WIDTH};
use crate::dna::Record;
use crate::idprop::{write_idprop_blocks, Properties};
use crate::{write_block, IdPropValue, PtrAlloc};

const NODE_GROUP: i16 = 2;
const NODE_GROUP_INPUT: i16 = 7;
const NODE_GROUP_OUTPUT: i16 = 8;
/// `NODE_INTERFACE_SOCKET`; `NODE_INTERFACE_SOCKET_INPUT` / `_OUTPUT`.
const ITEM_SOCKET: i8 = 1;
const SOCKET_IS_INPUT: i32 = 1;
const SOCKET_IS_OUTPUT: i32 = 2;
/// `sizeof(ID.name)` without the two-letter code and the NUL.
const ID_NAME_BYTES: usize = 255;

/// The type of a node tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKind {
    Shader,
    Geometry,
    Compositor,
}

impl TreeKind {
    /// Set the type name and the `NTREE_*` number of a `bNodeTree`.
    pub(super) fn set(self, tree: &mut Record) {
        let (idname, number) = match self {
            Self::Shader => ("ShaderNodeTree", 0),
            Self::Geometry => ("GeometryNodeTree", 3),
            Self::Compositor => ("CompositorNodeTree", 1),
        };
        tree.text("idname", idname).i32("type", number);
    }

    /// The type of a node that uses a group of this kind.
    fn user(self) -> &'static str {
        match self {
            Self::Shader => "ShaderNodeGroup",
            Self::Geometry => "GeometryNodeGroup",
            Self::Compositor => "CompositorNodeGroup",
        }
    }
}

#[derive(Debug, Clone)]
struct InterfaceSocket {
    spec: SocketSpec,
    /// The item, its three texts and its default value.
    ptrs: [u64; 5],
}

/// A shared node group: one datablock, used by any number of trees.
#[derive(Debug, Clone)]
pub struct NodeGroup {
    ptr: u64,
    items_ptr: u64,
    name: String,
    inputs: Vec<InterfaceSocket>,
    outputs: Vec<InterfaceSocket>,
    properties: Properties,
    /// A shader tree, if the caller does not change it.
    pub kind: TreeKind,
    /// The nodes inside the group.
    pub tree: NodeTree,
}

impl NodeGroup {
    /// An empty group with interface sockets `(name, default value)`. The caller
    /// keeps `name` unique among the node groups of the file.
    pub fn new(ptrs: &mut PtrAlloc, name: &str, inputs: &[(&str, SocketValue)], outputs: &[(&str, SocketValue)]) -> Self {
        let mut uid = 0;
        let mut sockets = |specs: &[(&str, SocketValue)]| -> Vec<SocketSpec> {
            specs
                .iter()
                .map(|&(name, value)| {
                    uid += 1;
                    (format!("Socket_{}", uid - 1), name.to_string(), value).into()
                })
                .collect()
        };
        let (inputs, outputs) = (sockets(inputs), sockets(outputs));
        Self::with_sockets(ptrs, name, inputs, outputs)
    }

    /// An empty group whose interface sockets have these identifiers.
    pub fn with_sockets(ptrs: &mut PtrAlloc, name: &str, inputs: Vec<SocketSpec>, outputs: Vec<SocketSpec>) -> Self {
        let (ptr, items_ptr) = (ptrs.alloc(), ptrs.alloc());
        let mut sockets = |specs: Vec<SocketSpec>| -> Vec<InterfaceSocket> {
            specs.into_iter().map(|spec| InterfaceSocket { spec, ptrs: std::array::from_fn(|_| ptrs.alloc()) }).collect()
        };
        let (inputs, outputs) = (sockets(inputs), sockets(outputs));
        Self { ptr, items_ptr, name: name.to_string(), inputs, outputs, properties: Properties::default(), kind: TreeKind::Shader, tree: NodeTree::default() }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The address of the datablock: [`Node::id_ptr`](super::Node::id_ptr) of the nodes that use it.
    pub fn ptr(&self) -> u64 {
        self.ptr
    }

    /// The same group as another datablock.
    pub fn copied(&self, ptrs: &mut PtrAlloc, name: &str) -> Self {
        let sockets = |sockets: &[InterfaceSocket], ptrs: &mut PtrAlloc| -> Vec<InterfaceSocket> {
            sockets.iter().map(|s| InterfaceSocket { spec: s.spec.clone(), ptrs: std::array::from_fn(|_| ptrs.alloc()) }).collect()
        };
        Self {
            ptr: ptrs.alloc(),
            items_ptr: ptrs.alloc(),
            name: name.to_string(),
            inputs: sockets(&self.inputs, ptrs),
            outputs: sockets(&self.outputs, ptrs),
            properties: self.properties.renewed(ptrs),
            kind: self.kind,
            tree: self.tree.copied(ptrs),
        }
    }

    pub fn inputs(&self) -> impl ExactSizeIterator<Item = &SocketSpec> {
        self.inputs.iter().map(|s| &s.spec)
    }

    pub fn outputs(&self) -> impl ExactSizeIterator<Item = &SocketSpec> {
        self.outputs.iter().map(|s| &s.spec)
    }

    /// The custom properties of the group's datablock.
    pub fn properties(&self) -> &[(String, IdPropValue)] {
        self.properties.values()
    }

    /// Replace the custom properties.
    pub fn set_properties(&mut self, ptrs: &mut PtrAlloc, properties: Vec<(String, IdPropValue)>) {
        self.properties = Properties::new(ptrs, properties);
    }

    /// Add a Group Input node to the group; its outputs are the group's inputs.
    pub fn input_node(&mut self, ptrs: &mut PtrAlloc, location: [f32; 2]) -> usize {
        let sockets = with_extension(specs(&self.inputs));
        self.tree.add(ptrs, spec("Group Input", "NodeGroupInput", NODE_GROUP_INPUT, vec![], sockets), location)
    }

    /// Add the Group Output node to the group; its inputs are the group's outputs.
    pub fn output_node(&mut self, ptrs: &mut PtrAlloc, location: [f32; 2]) -> usize {
        let sockets = with_extension(specs(&self.outputs));
        let node = self.tree.add(ptrs, spec("Group Output", "NodeGroupOutput", NODE_GROUP_OUTPUT, sockets, vec![]), location);
        self.tree.node_mut(node).flag |= NODE_DO_OUTPUT;
        node
    }

    /// Write the group as an ID block of its own, not between another ID and its data.
    pub fn write(&self, out: &mut dyn crate::BlendSink) -> Result<(), NodeTreeError> {
        check_text("group name", &self.name, ID_NAME_BYTES)?;
        let mut item_ptrs = Vec::new();
        let mut next_uid = 0;
        for socket in self.outputs.iter().chain(&self.inputs) {
            check_text("group socket name", &socket.spec.name, super::INTERFACE_NAME_BYTES)?;
            item_ptrs.push(socket.ptrs[0]);
            let number = socket.spec.identifier.strip_prefix("Socket_").and_then(|n| n.parse::<i32>().ok());
            next_uid = next_uid.max(number.map_or(0, |n| n + 1));
        }
        self.tree.check()?;

        let mut tree = Record::new("bNodeTree");
        tree.text("id.name", &format!("NT{}", self.name))
            .ptr("tree_interface.root_panel.items_array", if item_ptrs.is_empty() { 0 } else { self.items_ptr })
            .i32("tree_interface.root_panel.items_num", item_ptrs.len() as i32)
            .i32("tree_interface.next_uid", next_uid)
            .ptr("id.properties", self.properties.root_ptr());
        self.kind.set(&mut tree);
        self.tree.write_blocks(out, tree, b"NT\0\0", self.ptr);
        if let Some(properties) = self.properties.blocks() {
            write_idprop_blocks(out, properties);
        }

        if !item_ptrs.is_empty() {
            let items: Vec<u8> = item_ptrs.iter().flat_map(|p| p.to_le_bytes()).collect();
            write_block(out, b"DATA", 0, self.items_ptr, 1, &items);
        }
        // Outputs first, as Blender orders and shows them.
        self.outputs.iter().for_each(|s| s.write(out, SOCKET_IS_OUTPUT));
        self.inputs.iter().for_each(|s| s.write(out, SOCKET_IS_INPUT));
        Ok(())
    }
}

impl InterfaceSocket {
    fn write(&self, out: &mut dyn crate::BlendSink, side: i32) {
        let [item_ptr, name_ptr, identifier_ptr, type_ptr, value_ptr] = self.ptrs;
        let value = self.spec.default_record();
        let mut item = Record::new("bNodeTreeInterfaceSocket");
        item.i8("item.item_type", ITEM_SOCKET)
            .ptr("name", name_ptr)
            .ptr("identifier", identifier_ptr)
            .ptr("socket_type", type_ptr)
            .i32("flag", side)
            .ptr("socket_data", if value.is_some() { value_ptr } else { 0 });
        item.write(out, b"DATA", item_ptr);
        let texts = [(name_ptr, &*self.spec.name), (identifier_ptr, &*self.spec.identifier), (type_ptr, self.spec.type_name())];
        for (ptr, text) in texts {
            write_text(out, ptr, text);
        }
        if let Some(value) = value {
            value.write(out, b"DATA", value_ptr);
        }
    }
}

fn specs(sockets: &[InterfaceSocket]) -> Vec<SocketSpec> {
    sockets.iter().map(|s| s.spec.clone()).collect()
}

fn with_extension(mut sockets: Vec<SocketSpec>) -> Vec<SocketSpec> {
    sockets.push(("__extend__", "", SocketValue::Extension).into());
    sockets
}

fn spec(name: &str, idname: &'static str, node_type: i16, inputs: Vec<SocketSpec>, outputs: Vec<SocketSpec>) -> NodeSpec {
    NodeSpec { name: name.to_string().into(), idname: idname.into(), node_type, storage: None, width: NODE_WIDTH, inputs, outputs }
}

impl NodeTree {
    /// Add a node that uses `group`, with the group's sockets and default values.
    pub fn group_node(&mut self, ptrs: &mut PtrAlloc, name: &str, group: &NodeGroup, location: [f32; 2]) -> usize {
        let index = self.add(
            ptrs, spec(name, group.kind.user(), NODE_GROUP, specs(&group.inputs), specs(&group.outputs)), location);
        let node: &mut Node = self.node_mut(index);
        node.id_ptr = group.ptr;
        index
    }
}
