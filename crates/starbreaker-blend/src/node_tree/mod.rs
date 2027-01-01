//! Node trees: the one writer for lamps, materials and shared groups, and for the geometry
//! nodes of a modifier ([`TreeKind`]).
//!
//! Build a [`NodeTree`] with [`NodeTree::node`], [`NodeTree::link`] and
//! [`NodeTree::drive_output`] or [`NodeTree::drive_input`], then write it with [`NodeTree::write_embedded`]
//! (inside a lamp or material) or as a [`NodeGroup`] (`group.rs`), which any tree
//! uses through [`NodeTree::group_node`]. `write.rs` turns a tree into blocks,
//! `driver.rs` holds the drivers, also those of an object.
//!
//! A node of a built-in type with all its parts (limits, hidden sockets, settings)
//! is a [`NodeSpec`] for [`NodeTree::add`]; `starbreaker-nodes` makes these.
//!
//! Blender matches sockets by identifier and drops a link it cannot match without
//! an error. So a socket is looked up by identifier ([`NodeTree::input`],
//! [`NodeTree::output`]), a group node takes its sockets from the group itself,
//! and every write first checks the whole tree ([`NodeTreeError`]).

mod driver;
mod group;
mod write;

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use crate::dna::Record;
use crate::idprop::Properties;
use crate::{IdPropValue, PtrAlloc};

pub use driver::{Driven, Driver, DriverVariable, ObjectDrivers};
pub use group::{NodeGroup, TreeKind};

/// `NODE_OPTIONS | NODE_INIT`: without `NODE_INIT` Blender resets the node on load.
const NODE_FLAG_DEFAULT: u32 = 0x0001_0002;
/// `GROUP_NODE_DEFAULT_WIDTH`, also Blender's width of a common node.
const NODE_WIDTH: f32 = 140.0;
/// `NODE_DO_OUTPUT`: the active output of its tree.
pub const NODE_DO_OUTPUT: u32 = 0x40;
/// `SOCK_HIDDEN`: the user hid it; `SOCK_UNAVAIL`: the node's settings do not use it;
/// `SOCK_HIDE_VALUE`: no value field.
pub const SOCK_HIDDEN: i16 = 2;
pub const SOCK_UNAVAILABLE: i16 = 8;
pub const SOCK_HIDE_VALUE: i16 = 128;
/// `SOCK_MULTI_INPUT`: the input takes more than one link, in the order in which they are made.
pub const SOCK_MULTI_INPUT: i16 = 2048;
/// `sizeof(bNode.name)`, also of the label and the socket names, without the NUL.
const NAME_BYTES: usize = 63;
/// A group's interface keeps the whole name of a socket. No limit in Blender: this one finds an error.
const INTERFACE_NAME_BYTES: usize = 1023;

/// A socket's type with its default value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SocketValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Vector([f32; 3]),
    Color([f32; 4]),
    Rotation([f32; 3]),
    Text(&'static str),
    /// The number of the menu item.
    Menu(i32),
    /// The address of the object, 0 for none.
    Object(u64),
    /// The address of the collection, 0 for none.
    Collection(u64),
    /// The address of the material, 0 for none.
    Material(u64),
    Matrix,
    Geometry,
    Shader,
    /// The empty last socket of Group Input and Group Output; [`NodeGroup`] adds it.
    Extension,
}

/// One end of a link: (node index, socket index in the node's inputs or outputs).
pub type SocketRef = (usize, usize);

/// The unit and the limits of a number socket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SocketRange {
    /// `PropertySubType`.
    pub subtype: i32,
    pub min: f32,
    pub max: f32,
}

/// One socket to make. `From` a `(identifier, name, default value)` gives a plain one.
#[derive(Debug, Clone)]
pub struct SocketSpec {
    pub identifier: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub value: SocketValue,
    /// The socket type when it says more than the value: `NodeSocketFloatFactor`.
    pub idname: Option<Cow<'static, str>>,
    /// `None`: no unit and no limits.
    pub range: Option<SocketRange>,
    /// `SOCK_*` bits.
    pub flag: i16,
}

impl<S: Into<Cow<'static, str>>> From<(S, S, SocketValue)> for SocketSpec {
    fn from((identifier, name, value): (S, S, SocketValue)) -> Self {
        Self { identifier: identifier.into(), name: name.into(), value, idname: None, range: None, flag: 0 }
    }
}

/// One node to make, with every part of a built-in node type.
#[derive(Debug, Clone)]
pub struct NodeSpec {
    /// The wanted name; [`Node::name`] is the one it gets.
    pub name: Cow<'static, str>,
    pub idname: Cow<'static, str>,
    pub node_type: i16,
    pub storage: Option<Record>,
    pub width: f32,
    pub inputs: Vec<SocketSpec>,
    pub outputs: Vec<SocketSpec>,
}

#[derive(Debug, Clone)]
struct Socket {
    ptr: u64,
    default_ptr: u64,
    spec: SocketSpec,
}

impl std::ops::Deref for Socket {
    type Target = SocketSpec;

    fn deref(&self) -> &SocketSpec {
        &self.spec
    }
}

impl Socket {
    fn retype(&mut self, value: SocketValue) {
        assert!(self.default_ptr != 0 || value.default_record().is_none(), "{}: no address for a value", self.spec.name);
        (self.spec.value, self.spec.idname, self.spec.range) = (value, None, None);
    }
}

/// One node. Set the public fields through [`NodeTree::node_mut`].
#[derive(Debug, Clone)]
pub struct Node {
    ptr: u64,
    name: String,
    idname: Cow<'static, str>,
    node_type: i16,
    storage: Option<(u64, Record)>,
    inputs: Vec<Socket>,
    outputs: Vec<Socket>,
    pub label: String,
    /// The node's own settings; what they mean depends on the node type.
    pub custom1: i16,
    pub custom2: i16,
    pub custom3: f32,
    pub custom4: f32,
    pub flag: u32,
    /// The Image or node group the node uses.
    pub id_ptr: u64,
    pub location: [f32; 2],
    pub width: f32,
    properties: Properties,
}

impl Node {
    /// The custom properties of the node.
    pub fn set_properties(&mut self, ptrs: &mut PtrAlloc, properties: Vec<(String, IdPropValue)>) {
        self.properties = Properties::new(ptrs, properties);
    }

    /// Give each block of the node an address of its own: it is a copy.
    fn renew(&mut self, ptrs: &mut PtrAlloc) {
        self.ptr = ptrs.alloc();
        self.properties = self.properties.renewed(ptrs);
        for socket in self.inputs.iter_mut().chain(&mut self.outputs) {
            socket.ptr = ptrs.alloc();
            socket.default_ptr = if socket.default_ptr == 0 { 0 } else { ptrs.alloc() };
        }
        if let Some((ptr, _)) = &mut self.storage {
            *ptr = ptrs.alloc();
        }
    }

    /// The name in the tree; differs from the requested one when that was taken.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn idname(&self) -> &str {
        &self.idname
    }

    pub fn storage(&self) -> Option<&Record> {
        self.storage.as_ref().map(|(_, record)| record)
    }

    pub fn storage_mut(&mut self) -> Option<&mut Record> {
        self.storage.as_mut().map(|(_, record)| record)
    }

    pub fn inputs(&self) -> impl ExactSizeIterator<Item = &SocketSpec> {
        self.inputs.iter().map(|s| &s.spec)
    }

    pub fn outputs(&self) -> impl ExactSizeIterator<Item = &SocketSpec> {
        self.outputs.iter().map(|s| &s.spec)
    }

    /// Give input `index` the type that the settings of the node need, with no unit or limits.
    pub fn retype_input(&mut self, index: usize, value: SocketValue) {
        self.inputs[index].retype(value);
    }

    /// [`Node::retype_input`] for an output.
    pub fn retype_output(&mut self, index: usize, value: SocketValue) {
        self.outputs[index].retype(value);
    }

    /// Change the `SOCK_*` bits of each socket by its index.
    pub fn flag_sockets(&mut self, inputs: impl Fn(usize) -> i16, outputs: impl Fn(usize) -> i16) {
        self.inputs.iter_mut().enumerate().for_each(|(i, s)| s.spec.flag = inputs(i));
        self.outputs.iter_mut().enumerate().for_each(|(i, s)| s.spec.flag = outputs(i));
    }
}

#[derive(Debug, Clone)]
struct Link {
    ptr: u64,
    from: SocketRef,
    to: SocketRef,
    is_muted: bool,
}

/// Nodes, links and drivers of one node tree.
#[derive(Debug, Clone, Default)]
pub struct NodeTree {
    nodes: Vec<Node>,
    links: Vec<Link>,
    drivers: Vec<Driver>,
    names: FxHashSet<String>,
}

/// Why a tree cannot be written.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NodeTreeError {
    #[error("node {node:?} has no {side} socket {socket:?}")]
    NoSocket { node: String, side: &'static str, socket: String },
    #[error("node {node:?}, socket {socket:?}: {got:?} does not fit the socket type of {have:?}")]
    WrongType { node: String, socket: String, have: SocketValue, got: SocketValue },
    #[error("node {node:?} has two {side} sockets {socket:?}")]
    DuplicateSocket { node: String, side: &'static str, socket: String },
    #[error("node {node:?}, input {socket:?} has more than one link")]
    InputLinkedTwice { node: String, socket: String },
    #[error("{what} {text:?} is longer than {max} bytes or holds a NUL")]
    BadText { what: &'static str, text: String, max: usize },
}

fn check_text(what: &'static str, text: &str, max: usize) -> Result<(), NodeTreeError> {
    if text.len() > max || text.contains('\0') {
        return Err(NodeTreeError::BadText { what, text: text.to_string(), max });
    }
    Ok(())
}

impl NodeTree {
    /// Add a node with its sockets, each `(identifier, name, default value)`;
    /// returns its index. Write every socket the node uses: Blender versions
    /// differ in the default of a socket the file leaves out.
    ///
    /// A `name` that is taken gets Blender's `.001` suffix, because driver paths
    /// find a node by name.
    #[allow(clippy::too_many_arguments)]
    pub fn node<S: Into<Cow<'static, str>>>(
        &mut self,
        ptrs: &mut PtrAlloc,
        name: &str,
        idname: impl Into<Cow<'static, str>>,
        node_type: i16,
        location: [f32; 2],
        inputs: Vec<(S, S, SocketValue)>,
        outputs: Vec<(S, S, SocketValue)>,
    ) -> usize {
        let spec = NodeSpec {
            name: name.to_string().into(),
            idname: idname.into(),
            node_type,
            storage: None,
            width: NODE_WIDTH,
            inputs: inputs.into_iter().map(SocketSpec::from).collect(),
            outputs: outputs.into_iter().map(SocketSpec::from).collect(),
        };
        self.add(ptrs, spec, location)
    }

    /// Add a node with all its parts; returns its index. The name as in [`NodeTree::node`].
    pub fn add(&mut self, ptrs: &mut PtrAlloc, spec: NodeSpec, location: [f32; 2]) -> usize {
        let ptr = ptrs.alloc();
        let mut sockets = |specs: Vec<SocketSpec>| -> Vec<Socket> {
            specs
                .into_iter()
                .map(|spec| Socket {
                    ptr: ptrs.alloc(),
                    default_ptr: if spec.default_record().is_some() { ptrs.alloc() } else { 0 },
                    spec,
                })
                .collect()
        };
        let (inputs, outputs) = (sockets(spec.inputs), sockets(spec.outputs));
        let name = self.unique_name(&spec.name);
        self.nodes.push(Node {
            ptr,
            name,
            idname: spec.idname,
            node_type: spec.node_type,
            storage: spec.storage.map(|storage| (ptrs.alloc(), storage)),
            inputs,
            outputs,
            label: String::new(),
            custom1: 0,
            custom2: 0,
            custom3: 0.0,
            custom4: 0.0,
            flag: NODE_FLAG_DEFAULT,
            id_ptr: 0,
            location,
            width: spec.width,
            properties: Properties::default(),
        });
        self.nodes.len() - 1
    }

    /// Add a copy of `node`, which can be of another tree, with its settings, label and values,
    /// but no links and no custom properties. The name as in [`NodeTree::node`]; returns the index.
    pub fn add_copy(&mut self, ptrs: &mut PtrAlloc, node: &Node, name: &str) -> usize {
        let mut copy = Node { name: self.unique_name(name), properties: Properties::default(), ..node.clone() };
        copy.renew(ptrs);
        self.nodes.push(copy);
        self.nodes.len() - 1
    }

    /// Give `node` another name, unique as in [`NodeTree::node`]. Its old name is free again.
    pub fn rename(&mut self, node: usize, wanted: &str) {
        let old = std::mem::take(&mut self.nodes[node].name);
        self.names.remove(&old);
        self.nodes[node].name = self.unique_name(wanted);
    }

    fn unique_name(&mut self, wanted: &str) -> String {
        let mut name = wanted.to_string();
        let mut n = 0;
        while !self.names.insert(name.clone()) {
            n += 1;
            let suffix = format!(".{n:03}");
            let keep = wanted.floor_char_boundary(NAME_BYTES - suffix.len());
            name = format!("{}{suffix}", &wanted[..keep]);
        }
        name
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Each link as (output, input).
    pub fn links(&self) -> impl Iterator<Item = (SocketRef, SocketRef)> {
        self.links.iter().map(|link| (link.from, link.to))
    }

    pub fn node_ref(&self, node: usize) -> &Node {
        &self.nodes[node]
    }

    pub fn node_mut(&mut self, node: usize) -> &mut Node {
        &mut self.nodes[node]
    }

    /// Give `node` its storage struct (`NodeShaderMix`, `NodeTexImage`, ...).
    pub fn set_storage(&mut self, ptrs: &mut PtrAlloc, node: usize, storage: Record) {
        self.nodes[node].storage = Some((ptrs.alloc(), storage));
    }

    /// The input of `node` with this identifier.
    pub fn input(&self, node: usize, identifier: &str) -> Result<SocketRef, NodeTreeError> {
        self.find(node, "input", &self.nodes[node].inputs, identifier)
    }

    /// The output of `node` with this identifier.
    pub fn output(&self, node: usize, identifier: &str) -> Result<SocketRef, NodeTreeError> {
        self.find(node, "output", &self.nodes[node].outputs, identifier)
    }

    fn find(&self, node: usize, side: &'static str, sockets: &[Socket], identifier: &str) -> Result<SocketRef, NodeTreeError> {
        match sockets.iter().position(|s| s.identifier == identifier) {
            Some(index) => Ok((node, index)),
            None => Err(NodeTreeError::NoSocket {
                node: self.nodes[node].name.clone(),
                side,
                socket: identifier.to_string(),
            }),
        }
    }

    /// Change the default value of an input; its type stays.
    pub fn set_input(&mut self, (node, index): SocketRef, value: SocketValue) -> Result<(), NodeTreeError> {
        let name = &self.nodes[node].name;
        let Some(socket) = self.nodes[node].inputs.get(index) else {
            return Err(NodeTreeError::NoSocket { node: name.clone(), side: "input", socket: index.to_string() });
        };
        if std::mem::discriminant(&socket.value) != std::mem::discriminant(&value) {
            return Err(NodeTreeError::WrongType {
                node: name.clone(),
                socket: socket.identifier.to_string(),
                have: socket.value,
                got: value,
            });
        }
        self.nodes[node].inputs[index].spec.value = value;
        Ok(())
    }

    /// Change the value of an output (of a Value or RGB node); its type stays.
    pub fn set_output(&mut self, (node, index): SocketRef, value: SocketValue) {
        let socket = &mut self.nodes[node].outputs[index].spec;
        assert_eq!(std::mem::discriminant(&socket.value), std::mem::discriminant(&value), "the type of an output");
        socket.value = value;
    }

    /// Link output `from` to input `to`.
    pub fn link(&mut self, ptrs: &mut PtrAlloc, from: SocketRef, to: SocketRef) {
        self.links.push(Link { ptr: ptrs.alloc(), from, to, is_muted: false });
    }

    /// Mute each link out of the nodes with this name, and set the inputs that they fed to `value`.
    /// Gives the number of links.
    pub fn mute_links_from(&mut self, name: &str, value: f32) -> usize {
        let Self { nodes, links, .. } = self;
        let of_node: Vec<_> = links.iter_mut().filter(|link| nodes[link.from.0].name == name).collect();
        let count = of_node.len();
        for link in of_node {
            link.is_muted = true;
            nodes[link.to.0].inputs[link.to.1].spec.value = SocketValue::Float(value);
        }
        count
    }

    /// [`NodeTree::link`] in place of each link that input `to` has.
    pub fn relink(&mut self, ptrs: &mut PtrAlloc, from: SocketRef, to: SocketRef) {
        self.links.retain(|link| link.to != to);
        self.link(ptrs, from, to);
    }

    /// The output that input `to` is linked to.
    pub fn source(&self, to: SocketRef) -> Option<SocketRef> {
        self.links.iter().find(|link| link.to == to).map(|link| link.from)
    }

    /// Give each link that starts at output `from` the output `to`.
    pub fn redirect(&mut self, from: SocketRef, to: SocketRef) {
        self.links.iter_mut().filter(|link| link.from == from).for_each(|link| link.from = to);
    }

    /// Remove a node with its links and drivers. The nodes after it get the next lower index.
    pub fn remove(&mut self, node: usize) {
        let removed = self.nodes.remove(node);
        self.names.remove(&removed.name);
        self.links.retain(|link| link.from.0 != node && link.to.0 != node);
        self.drivers.retain(|driver| driver.node() != Some(node));
        let ends = self.links.iter_mut().flat_map(|link| [&mut link.from.0, &mut link.to.0]);
        for index in ends.chain(self.drivers.iter_mut().filter_map(|driver| driver.node_mut())) {
            *index -= usize::from(*index > node);
        }
    }

    /// The same tree for another datablock: each block has an address of its own. The images
    /// and groups that it uses stay the same.
    pub fn copied(&self, ptrs: &mut PtrAlloc) -> Self {
        let mut copy = self.clone();
        copy.nodes.iter_mut().for_each(|node| node.renew(ptrs));
        copy.links.iter_mut().for_each(|link| link.ptr = ptrs.alloc());
        copy.drivers.iter_mut().for_each(|driver| driver.renew(ptrs));
        copy
    }

    /// Drive the value of output `socket` (of a Value node) by an expression.
    pub fn drive_output(&mut self, ptrs: &mut PtrAlloc, socket: SocketRef, expression: &str, variables: Vec<DriverVariable>) {
        self.drivers.push(Driver::new(ptrs, Driven::Output(socket), expression, variables));
    }

    /// Drive the value of input `socket` by an expression.
    pub fn drive_input(&mut self, ptrs: &mut PtrAlloc, socket: SocketRef, expression: &str, variables: Vec<DriverVariable>) {
        self.drivers.push(Driver::new(ptrs, Driven::Input(socket), expression, variables));
    }

    /// Everything Blender would drop, cut or change without a word.
    fn check(&self) -> Result<(), NodeTreeError> {
        for node in &self.nodes {
            check_text("node name", &node.name, NAME_BYTES)?;
            check_text("node label", &node.label, NAME_BYTES)?;
            check_text("node type", &node.idname, NAME_BYTES)?;
            for (side, sockets) in [("input", &node.inputs), ("output", &node.outputs)] {
                let mut seen = FxHashSet::default();
                for socket in sockets {
                    check_text("socket identifier", &socket.identifier, NAME_BYTES)?;
                    check_text("socket name", &socket.name, INTERFACE_NAME_BYTES)?;
                    if !seen.insert(&socket.identifier) {
                        return Err(NodeTreeError::DuplicateSocket {
                            node: node.name.clone(),
                            side,
                            socket: socket.identifier.to_string(),
                        });
                    }
                }
            }
        }
        let mut linked = FxHashSet::default();
        for link in &self.links {
            self.socket(link.from, "output")?;
            let to = self.socket(link.to, "input")?;
            if !linked.insert(link.to) && to.flag & SOCK_MULTI_INPUT == 0 {
                return Err(NodeTreeError::InputLinkedTwice {
                    node: self.nodes[link.to.0].name.clone(),
                    socket: to.identifier.to_string(),
                });
            }
        }
        self.drivers.iter().try_for_each(|driver| driver.check(self))
    }

    fn socket(&self, (node, index): SocketRef, side: &'static str) -> Result<&Socket, NodeTreeError> {
        let found = self.nodes.get(node);
        found
            .and_then(|n| if side == "input" { &n.inputs } else { &n.outputs }.get(index))
            .ok_or_else(|| NodeTreeError::NoSocket {
                node: found.map_or_else(|| format!("#{node}"), |n| n.name.clone()),
                side,
                socket: format!("#{index}"),
            })
    }
}
