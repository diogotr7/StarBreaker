//! The nodes of a material that all its projected decals share.
//!
//! A decal material differs from its receiver only between the values of the surface and the lighting
//! (`projector.rs`). [`Library::shared_receiver`] puts what makes those values in one group for each receiver:
//! each decal material then has that group, the lighting and the output, not a copy of all nodes (WOR-4025).
//! `_shared_receiver` in the add-on's `importer/projected_decals.py` at the tag `last-material-builder` is the same.

use starbreaker_blend::node_tree::{NodeGroup, NodeTree, SocketRef, SocketValue};
use starbreaker_blend::{IdPropValue, PtrAlloc};

use crate::builder::group_node_name;
use crate::library::Library;

/// On the group: the name of the material whose nodes it holds.
pub const PROP_DECAL_RECEIVER: &str = "starbreaker_decal_receiver";
const RECEIVER_LABEL: &str = "Receiver";

/// For each node, whether it draws: it gives a shader, it is an output, or it is after one that draws.
fn drawing_nodes(tree: &NodeTree) -> Vec<bool> {
    let mut draws: Vec<bool> =
        tree.nodes().iter().map(|node| node.idname().starts_with("ShaderNodeOutput") || node.outputs().any(|socket| socket.value == SocketValue::Shader)).collect();
    let mut todo: Vec<usize> = (0..draws.len()).filter(|&node| draws[node]).collect();
    while let Some(node) = todo.pop() {
        for (_, (to, _)) in tree.links().filter(|((from, _), _)| *from == node) {
            if !std::mem::replace(&mut draws[to], true) {
                todo.push(to);
            }
        }
    }
    draws
}

/// The outputs that nodes that draw read from the others, each once, with the name of its first reader.
/// In the order of the nodes and of their inputs.
fn read_values(tree: &NodeTree, draws: &[bool]) -> Vec<(SocketRef, String)> {
    let mut read: Vec<(SocketRef, SocketRef)> = tree.links().filter(|&((from, _), (to, _))| draws[to] && !draws[from]).collect();
    read.sort_by_key(|&(_, to)| to);
    let mut values: Vec<(SocketRef, String)> = Vec::new();
    for (from, (node, input)) in read {
        if values.iter().all(|(known, _)| *known != from) {
            let name = tree.node_ref(node).inputs().nth(input).expect("a link ends at an input").name.to_string();
            values.push((from, name));
        }
    }
    values
}

fn remove_where(tree: &mut NodeTree, is_removed: impl Fn(usize) -> bool, count: usize) {
    (0..count).rev().filter(|&node| is_removed(node)).for_each(|node| tree.remove(node));
}

impl Library {
    /// The tree of the material `name` with one new group in place of the nodes that only make values.
    /// Each decal on the material starts from it.
    pub fn shared_receiver(&mut self, ptrs: &mut PtrAlloc, receiver: &NodeTree, name: &str) -> NodeTree {
        let draws = drawing_nodes(receiver);
        let values = read_values(receiver, &draws);
        let mut tree = receiver.copied(ptrs);
        if values.is_empty() {
            return tree;
        }
        let outputs: Vec<(&str, SocketValue)> = values
            .iter()
            .map(|((node, output), name)| (&**name, receiver.node_ref(*node).outputs().nth(*output).expect("a link starts at an output").value))
            .collect();
        let mut group = NodeGroup::new(ptrs, &self.free_group_name(&format!("SB Receiver {name}")), &[], &outputs);
        group.set_properties(ptrs, vec![(PROP_DECAL_RECEIVER.to_string(), IdPropValue::String(name.to_string()))]);
        group.tree = receiver.copied(ptrs);
        let output = group.output_node(ptrs, right_of(receiver, &draws));
        for (index, (from, _)) in values.iter().enumerate() {
            group.tree.link(ptrs, *from, (output, index));
        }
        remove_where(&mut group.tree, |node| draws[node], draws.len());

        let node = tree.group_node(ptrs, group_node_name(), &group, left_of(receiver, &draws));
        tree.node_mut(node).label = RECEIVER_LABEL.into();
        // `redirect` keeps a muted link muted.
        for (index, (from, _)) in values.iter().enumerate() {
            tree.redirect(*from, (node, index));
        }
        remove_where(&mut tree, |node| !draws[node], draws.len());
        self.insert(group, None);
        tree
    }
}

/// A place left of the nodes that draw.
fn left_of(tree: &NodeTree, draws: &[bool]) -> [f32; 2] {
    let places = tree.nodes().iter().zip(draws).filter(|(_, draws)| **draws).map(|(node, _)| node.location);
    let [x, y] = places.min_by(|a, b| a[0].total_cmp(&b[0])).expect("a node that draws reads a value");
    [x - 600.0, y]
}

/// A place right of the other nodes.
fn right_of(tree: &NodeTree, draws: &[bool]) -> [f32; 2] {
    let places = tree.nodes().iter().zip(draws).filter(|(_, draws)| !**draws).map(|(node, _)| node.location);
    let [x, y] = places.max_by(|a, b| a[0].total_cmp(&b[0])).expect("a value has a node");
    [x + 300.0, y]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::Builder;
    use crate::group_copy::named_input;
    use crate::relief::SURFACE_GROUP_PREFIX;

    /// Two values in the lighting of a surface, one of them read twice, and a node that draws nothing.
    fn receiver(library: &mut Library, ptrs: &mut PtrAlloc) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let value = builder.add("ShaderNodeValue");
        let math = builder.add("ShaderNodeMath");
        builder.link((value, 0), (math, 0));
        let group = library.fixed(ptrs, &format!("{SURFACE_GROUP_PREFIX}Standard"));
        let lighting = tree.group_node(ptrs, group_node_name(), &library.groups[group], [100.0, 0.0]);
        for (from, name) in [(math, "Smoothness"), (math, "Alpha"), (value, "Discard")] {
            let to = named_input(&tree, lighting, name).unwrap();
            tree.link(ptrs, (from, 0), to);
        }
        let mut builder = Builder { ptrs, tree: &mut tree };
        let output = builder.add("ShaderNodeOutputMaterial");
        builder.link((lighting, 0), (output, 0));
        tree
    }

    #[test]
    fn a_material_keeps_its_drawing_and_reads_its_values_from_one_group() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let source = receiver(&mut library, &mut ptrs);
        let tree = library.shared_receiver(&mut ptrs, &source, "seat:hull");
        let [lighting, output, shared] = [0, 1, 2];
        assert_eq!(tree.nodes().iter().map(|node| node.idname()).collect::<Vec<_>>(), ["ShaderNodeGroup", "ShaderNodeOutputMaterial", "ShaderNodeGroup"]);
        assert_eq!(tree.source((output, 0)), Some((lighting, 0)));

        let group = &library.groups[library.with_ptr(tree.node_ref(shared).id_ptr).unwrap()];
        assert_eq!(group.name(), "SB Receiver seat:hull");
        assert!(group.properties().contains(&(PROP_DECAL_RECEIVER.into(), IdPropValue::String("seat:hull".into()))));
        let inner: Vec<&str> = group.tree.nodes().iter().map(|node| node.idname()).collect();
        assert_eq!(inner, ["ShaderNodeValue", "ShaderNodeMath", "NodeGroupOutput"]);
        assert_eq!(group.tree.source((1, 0)), Some((0, 0)), "the nodes keep their links");
        // One output for each value, not for each reader. Each reader has its value.
        assert_eq!(group.outputs().len(), 2);
        for (name, node) in [("Smoothness", 1), ("Alpha", 1), ("Discard", 0)] {
            let (from, index) = tree.source(named_input(&tree, lighting, name).unwrap()).unwrap();
            assert_eq!((from, group.tree.source((2, index))), (shared, Some((node, 0))), "{name}");
        }
        group.write(&mut Vec::new()).unwrap();
        tree.write_embedded(&mut Vec::new(), 1, 2).unwrap();
        assert_eq!(source.nodes().len(), 4, "the receiver stays");
    }

    #[test]
    fn a_material_with_no_values_gets_no_group() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let mut source = NodeTree::default();
        let group = library.fixed(&mut ptrs, &format!("{SURFACE_GROUP_PREFIX}Standard"));
        source.group_node(&mut ptrs, group_node_name(), &library.groups[group], [0.0; 2]);
        let count = library.groups.len();
        assert_eq!(library.shared_receiver(&mut ptrs, &source, "plain").nodes().len(), 1);
        assert_eq!(library.groups.len(), count);
    }
}
