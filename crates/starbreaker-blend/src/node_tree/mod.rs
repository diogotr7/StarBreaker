//! Shader node trees: the one writer for lamps, materials and shared groups.
//!
//! Build a [`NodeTree`] with [`NodeTree::node`], [`NodeTree::link`] and
//! [`NodeTree::drive_output`], then write it with [`NodeTree::write_embedded`]
//! (inside a lamp or material) or as a [`NodeGroup`] (`group.rs`), which any tree
//! uses through [`NodeTree::group_node`]. `write.rs` turns a tree into blocks,
//! `driver.rs` holds the drivers.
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
use crate::PtrAlloc;

pub use driver::{Driver, DriverVariable};
pub use group::NodeGroup;

/// `NODE_OPTIONS | NODE_INIT`: without `NODE_INIT` Blender resets the node on load.
const NODE_FLAG_DEFAULT: u32 = 0x0001_0002;
/// `NODE_DO_OUTPUT`: the active output of its tree.
pub const NODE_DO_OUTPUT: u32 = 0x40;
/// `sizeof(bNode.name)`, also of the label and the socket names, without the NUL.
const NAME_BYTES: usize = 63;

/// A socket's type with its default value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SocketValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Vector([f32; 3]),
    Color([f32; 4]),
    Shader,
    /// The empty last socket of Group Input and Group Output; [`NodeGroup`] adds it.
    Extension,
}

/// One end of a link: (node index, socket index in the node's inputs or outputs).
pub type SocketRef = (usize, usize);

#[derive(Debug, Clone)]
struct Socket {
    ptr: u64,
    default_ptr: u64,
    identifier: Cow<'static, str>,
    name: Cow<'static, str>,
    value: SocketValue,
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
}

impl Node {
    /// The name in the tree; differs from the requested one when that was taken.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Debug, Clone)]
struct Link {
    ptr: u64,
    from: SocketRef,
    to: SocketRef,
}

/// Nodes, links and drivers of one shader node tree.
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
        let ptr = ptrs.alloc();
        let mut sockets = |specs: Vec<(S, S, SocketValue)>| -> Vec<Socket> {
            specs
                .into_iter()
                .map(|(identifier, name, value)| Socket {
                    ptr: ptrs.alloc(),
                    default_ptr: if value.has_default() { ptrs.alloc() } else { 0 },
                    identifier: identifier.into(),
                    name: name.into(),
                    value,
                })
                .collect()
        };
        let (inputs, outputs) = (sockets(inputs), sockets(outputs));
        let name = self.unique_name(name);
        self.nodes.push(Node {
            ptr,
            name,
            idname: idname.into(),
            node_type,
            storage: None,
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
        });
        self.nodes.len() - 1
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
        self.nodes[node].inputs[index].value = value;
        Ok(())
    }

    /// Link output `from` to input `to`.
    pub fn link(&mut self, ptrs: &mut PtrAlloc, from: SocketRef, to: SocketRef) {
        self.links.push(Link { ptr: ptrs.alloc(), from, to });
    }

    /// Drive the value of output `socket` (of a Value node) by an expression.
    pub fn drive_output(&mut self, ptrs: &mut PtrAlloc, socket: SocketRef, expression: &str, variables: Vec<DriverVariable>) {
        self.drivers.push(Driver::new(ptrs, socket, expression, variables));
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
                    check_text("socket name", &socket.name, NAME_BYTES)?;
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
            if !linked.insert(link.to) {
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
