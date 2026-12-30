//! The components of a vector that a group reads, with no Separate XYZ that has a free output:
//! [`read_used_axes`], ported from the add-on's `importer/separate_axes.py` at the tag
//! `last-material-builder`, which has the reason
//! (Cycles never frees the stack place of a component that no node reads).

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Operand};

/// The output of a Vector Math node that has the number of `DOT_PRODUCT`.
const NUMBER: usize = 1;

/// Put a dot product for each component in use in place of a Separate XYZ that has a free output.
pub fn read_used_axes(ptrs: &mut PtrAlloc, tree: &mut NodeTree) {
    let is_used = |tree: &NodeTree, output| tree.links().any(|(from, _)| from == output);
    let mut replaced = Vec::new();
    let is_separate = |&node: &usize| tree.node_ref(node).idname() == "ShaderNodeSeparateXYZ";
    let separates: Vec<usize> = (0..tree.nodes().len()).filter(is_separate).collect();
    for node in separates {
        let used: Vec<usize> = (0..3).filter(|&axis| is_used(tree, (node, axis))).collect();
        if used.len() == 3 {
            continue;
        }
        let (label, source) = (tree.node_ref(node).label.clone(), tree.source((node, 0)));
        let value = tree.node_ref(node).inputs().next().expect("the vector").value;
        for axis in used {
            let mut builder = Builder { ptrs, tree };
            let dot = builder.vector_math("DOT_PRODUCT", 2, &label);
            builder.use_sockets(dot, &[0, 1], &[NUMBER]);
            let unit: [f64; 3] = std::array::from_fn(|other| f64::from(u8::from(other == axis)));
            builder.connect(unit.into(), (dot, 1));
            match source {
                Some(source) => builder.connect(Operand::Socket(source), (dot, 0)),
                None => tree.set_input((dot, 0), value).expect("both are vectors"),
            }
            tree.redirect((node, axis), (dot, NUMBER));
        }
        replaced.push(node);
    }
    // From the last one: `remove` moves the nodes after it.
    replaced.into_iter().rev().for_each(|node| tree.remove(node));
}
