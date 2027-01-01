//! Nodes from the catalogue: [`Builder`] adds a node as Blender's `nodes.new` does and
//! sets its settings by their Python names.
//!
//! In Blender a setting also decides which sockets a node has. Here the caller says it
//! ([`Builder::use_sockets`]): it knows the operands of the operation.

use std::sync::{LazyLock, OnceLock};

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{Node, NodeSpec, NodeTree, SocketRef, SocketValue, SOCK_HIDE_VALUE, SOCK_UNAVAILABLE};
use starbreaker_blend::PtrAlloc;

use crate::data::{catalogue, compositor_nodes, spec, CatalogueNode};
use crate::emit::label;

/// The input of a Vector Math node that has the factor of `SCALE`.
const SCALE: usize = 3;

/// A tree under construction.
pub struct Builder<'a> {
    pub ptrs: &'a mut PtrAlloc,
    pub tree: &'a mut NodeTree,
}

/// What a node setting can be.
#[derive(Debug, Clone, Copy)]
pub enum Setting<'a> {
    Text(&'a str),
    Bool(bool),
}

fn entry(idname: &str) -> (&'static str, &'static CatalogueNode) {
    let found = catalogue().nodes.get_key_value(idname).or_else(|| compositor_nodes().nodes.get_key_value(idname));
    let (idname, node) = found.unwrap_or_else(|| panic!("{idname} is not in node_catalogue.json or compositor_nodes.json"));
    (idname, node)
}

/// A new node of this type. The storage has hundreds of fields, so it is read one time.
fn new_spec(idname: &str) -> NodeSpec {
    static SPECS: LazyLock<FxHashMap<&'static str, OnceLock<NodeSpec>>> =
        LazyLock::new(|| catalogue().nodes.keys().chain(compositor_nodes().nodes.keys()).map(|idname| (&**idname, OnceLock::new())).collect());
    let (idname, node) = entry(idname);
    SPECS[idname].get_or_init(|| spec(&node.name, idname, node.width, &node.node)).clone()
}

/// The name that Blender gives a new group node.
pub fn group_node_name() -> &'static str {
    &entry("ShaderNodeGroup").1.name
}

/// The name that Blender gives a new node of this type.
pub fn default_name(idname: &str) -> &'static str {
    &entry(idname).1.name
}

/// The text setting `name` of `node`. `None`: its type has no such setting.
pub fn text_setting<'n>(node: &'n Node, name: &str) -> Option<&'n str> {
    let (idname, entry) = catalogue().nodes.get_key_value(node.idname())?;
    entry.settings.get(name).filter(|setting| setting.values.is_empty())?;
    Some(node.storage()?.text_value(storage_field(idname, name)))
}

/// True when the enum setting `name` of `node` has this value. [`Builder::set`] says where it is.
pub fn is_set_to(node: &Node, name: &str, value: &str) -> bool {
    let Some((idname, entry)) = catalogue().nodes.get_key_value(node.idname()) else { return false };
    let Some(number) = entry.settings.get(name).and_then(|setting| setting.values.get(value)) else { return false };
    let field = storage_field(idname, name);
    let is_stored = entry.node.storage.as_ref().is_some_and(|fields| fields.contains_key(field));
    let stored = node.storage().filter(|_| is_stored).map(|storage| storage.whole_number(field));
    let custom = if is_second_setting(idname, name) { node.custom2 } else { node.custom1 };
    stored.unwrap_or(custom.into()) == i64::from(*number)
}

/// A node with two enum settings and no storage has the second one in `custom2`.
fn is_second_setting(idname: &str, setting: &str) -> bool {
    (idname, setting) == ("GeometryNodeFieldOnDomain", "data_type")
}

/// The storage field of a setting, where Blender names the two differently.
fn storage_field<'n>(idname: &str, setting: &'n str) -> &'n str {
    match (idname, setting) {
        ("ShaderNodeAttribute", "attribute_type") | ("ShaderNodeVectorTransform", "vector_type") => "type",
        ("ShaderNodeAttribute", "attribute_name") => "name",
        _ => setting,
    }
}

impl Builder<'_> {
    pub fn add(&mut self, idname: &str) -> usize {
        self.add_as(idname, &entry(idname).1.name)
    }

    /// Add a node with a name of its own.
    pub fn add_as(&mut self, idname: &str, name: &'static str) -> usize {
        let index = self.tree.add(self.ptrs, NodeSpec { name: name.into(), ..new_spec(idname) }, [0.0; 2]);
        let (custom1, custom2, custom3, custom4) = entry(idname).1.node.custom;
        let node = self.tree.node_mut(index);
        (node.custom1, node.custom2, node.custom3, node.custom4) = (custom1, custom2, custom3, custom4);
        index
    }

    /// Set `name`, a setting of the node's Python type. It is a field of the storage
    /// ([`storage_field`]). A node with no such field keeps an enum in `custom1`
    /// ([`is_second_setting`] is the exception) and a switch in `custom2`.
    pub fn set(&mut self, node: usize, name: &str, value: Setting) {
        let (idname, entry) = entry(self.tree.node_ref(node).idname());
        let setting = entry.settings.get(name).unwrap_or_else(|| panic!("{idname} has no setting {name}"));
        let field = storage_field(idname, name);
        let stored = entry.node.storage.as_ref().is_some_and(|fields| fields.contains_key(field));
        let node = self.tree.node_mut(node);
        let number = match value {
            Setting::Bool(value) => i32::from(value),
            Setting::Text(text) if setting.values.is_empty() => {
                node.storage_mut().filter(|_| stored).unwrap_or_else(|| panic!("{idname}.{name} is no text")).text(field, text);
                return;
            }
            Setting::Text(text) => *setting.values.get(text).unwrap_or_else(|| panic!("{idname}.{name} has no value {text}")),
        };
        match (node.storage_mut().filter(|_| stored), value) {
            (Some(storage), _) => _ = storage.number(field, f64::from(number)),
            (None, Setting::Bool(_)) => node.custom2 = number as i16,
            (None, Setting::Text(_)) if is_second_setting(idname, name) => node.custom2 = number as i16,
            (None, Setting::Text(_)) => node.custom1 = number as i16,
        }
    }

    /// A Math node that uses its first `operands` inputs.
    pub fn math(&mut self, operation: &str, operands: usize, text: &str) -> usize {
        let node = self.labelled("ShaderNodeMath", text);
        self.set(node, "operation", Setting::Text(operation));
        self.use_sockets(node, &[0, 1, 2][..operands], &[0]);
        node
    }

    /// A node with a label.
    pub fn labelled(&mut self, idname: &str, text: &str) -> usize {
        let node = self.add(idname);
        self.tree.node_mut(node).label = label(text);
        node
    }

    /// The sockets that the settings of `node` use, by index. Blender marks the others as unavailable.
    pub fn use_sockets(&mut self, node: usize, inputs: &[usize], outputs: &[usize]) {
        let node = self.tree.node_mut(node);
        let flags: Vec<i16> = node.inputs().map(|s| s.flag & SOCK_HIDE_VALUE).collect();
        let flag = |used: &[usize], index: usize| if used.contains(&index) { 0 } else { SOCK_UNAVAILABLE };
        node.flag_sockets(|i| flags[i] | flag(inputs, i), |i| flag(outputs, i));
    }

    pub fn link(&mut self, from: SocketRef, to: SocketRef) {
        self.tree.link(self.ptrs, from, to);
    }

    /// A constant on an input. One number on a vector input is all three components.
    pub fn set_input(&mut self, socket: SocketRef, value: Constant) {
        let have = self.tree.node_ref(socket.0).inputs().nth(socket.1).map(|s| s.value);
        let value = match (have, value) {
            (Some(SocketValue::Vector(_)), Constant::Float(v)) => SocketValue::Vector([v as f32; 3]),
            (_, Constant::Float(v)) => SocketValue::Float(v as f32),
            (_, Constant::Vector(v)) => SocketValue::Vector(v.map(|v| v as f32)),
        };
        self.tree.set_input(socket, value).expect("the contract checks the types of a graph");
    }

    pub fn connect(&mut self, value: Operand, socket: SocketRef) {
        match value {
            Operand::Socket(from) => self.link(from, socket),
            Operand::Constant(value) => self.set_input(socket, value),
        }
    }

    /// A Math node with these operands. Gives its result.
    pub fn number(&mut self, operation: &str, operands: &[Operand], text: &str) -> SocketRef {
        let node = self.math(operation, operands.len(), text);
        operands.iter().enumerate().for_each(|(index, operand)| self.connect(*operand, (node, index)));
        (node, 0)
    }

    /// The number `from` where `part` is 0, and `to` where it is 1.
    pub fn between(&mut self, from: impl Into<Operand>, to: impl Into<Operand>, part: SocketRef, text: &str) -> SocketRef {
        let (from, to) = (from.into(), to.into());
        let over = self.number("SUBTRACT", &[to, from], "");
        self.number("MULTIPLY_ADD", &[over.into(), part.into(), from], text)
    }

    /// A Vector Math node with these operands, all vectors. Gives its result.
    pub fn vector(&mut self, operation: &str, operands: &[Operand], text: &str) -> SocketRef {
        let node = self.vector_math(operation, operands.len(), text);
        operands.iter().enumerate().for_each(|(index, operand)| self.connect(*operand, (node, index)));
        (node, 0)
    }

    /// `vector` times the number `factor`.
    pub fn scaled(&mut self, vector: Operand, factor: Operand, text: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeVectorMath", text);
        self.set(node, "operation", Setting::Text("SCALE"));
        self.use_sockets(node, &[0, SCALE], &[0]);
        self.connect(vector, (node, 0));
        self.connect(factor, (node, SCALE));
        (node, 0)
    }

    /// A Vector Math node that uses its first `operands` inputs and gives a vector.
    pub fn vector_math(&mut self, operation: &str, operands: usize, text: &str) -> usize {
        let node = self.labelled("ShaderNodeVectorMath", text);
        self.set(node, "operation", Setting::Text(operation));
        self.use_sockets(node, &[0, 1, 2][..operands], &[0]);
        node
    }

    pub fn output(&self, node: usize, identifier: &str) -> SocketRef {
        self.tree.output(node, identifier).unwrap_or_else(|error| panic!("node_catalogue.json: {error}"))
    }

    pub fn input(&self, node: usize, identifier: &str) -> SocketRef {
        self.tree.input(node, identifier).unwrap_or_else(|error| panic!("node_catalogue.json: {error}"))
    }
}

/// A constant operand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Constant {
    Float(f64),
    Vector([f64; 3]),
}

/// An operand: a socket or a constant.
#[derive(Debug, Clone, Copy)]
pub enum Operand {
    Socket(SocketRef),
    Constant(Constant),
}

impl From<SocketRef> for Operand {
    fn from(socket: SocketRef) -> Self {
        Self::Socket(socket)
    }
}

impl From<f64> for Operand {
    fn from(value: f64) -> Self {
        Self::Constant(Constant::Float(value))
    }
}

impl From<[f64; 3]> for Operand {
    fn from(value: [f64; 3]) -> Self {
        Self::Constant(Constant::Vector(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::fixed_groups;
    use crate::emit::tests::operations;

    /// The dump has the nodes of the fixed groups as Blender saves them: the same settings
    /// give the same bytes and the same sockets.
    #[test]
    fn settings_are_stored_where_blender_stores_them() {
        let mut seen = 0;
        for stored in fixed_groups().groups.values().flat_map(|group| group.nodes.values()) {
            if !["ShaderNodeMath", "ShaderNodeVectorMath"].contains(&&*stored.idname) {
                continue;
            }
            let (mut ptrs, mut tree) = (PtrAlloc::new(0x1000), NodeTree::default());
            let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
            let node = builder.add(&stored.idname);
            let operation = stored.settings["operation"].as_str().unwrap();
            builder.set(node, "operation", Setting::Text(operation));
            if let Some(clamp) = stored.settings.get("use_clamp") {
                builder.set(node, "use_clamp", Setting::Bool(clamp == true));
            }
            assert_eq!((tree.node_ref(node).custom1, tree.node_ref(node).custom2), (stored.node.custom.0, stored.node.custom.1), "{operation}");

            let Some((inputs, outputs)) = operations(&stored.idname, operation) else { continue };
            seen += 1;
            Builder { ptrs: &mut ptrs, tree: &mut tree }.use_sockets(node, &inputs, &outputs);
            let made = tree.node_ref(node);
            let wanted = |sockets: &[crate::data::StoredSocket]| sockets.iter().map(|s| s.flag & SOCK_UNAVAILABLE).collect::<Vec<_>>();
            assert_eq!(made.inputs().map(|s| s.flag & SOCK_UNAVAILABLE).collect::<Vec<_>>(), wanted(&stored.node.inputs), "{operation}");
            assert_eq!(made.outputs().map(|s| s.flag & SOCK_UNAVAILABLE).collect::<Vec<_>>(), wanted(&stored.node.outputs), "{operation}");
        }
        assert!(seen > 100, "the dump has nodes to compare");
    }
}
