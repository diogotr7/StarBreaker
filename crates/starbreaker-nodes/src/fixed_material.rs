//! The materials that need no graph: one fixed group on the output.
//!
//! [`Library::nodraw_tree`] is `_build_nodraw_material` in `importer/material_build.py`: a surface
//! that the game does not draw. [`Library::missing_data_tree`] is `_build_missing_data_material` in
//! `importer/missing_data.py`: a shader whose data the game does not have.

use starbreaker_blend::node_tree::{NodeTree, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{group_node_name, Builder};
use crate::layout::arrange;
use crate::library::Library;

const NODRAW_GROUP: &str = "StarBreaker Runtime NoDraw";
const NODRAW_LABEL: &str = "StarBreaker NoDraw";
const MISSING_DATA_GROUP: &str = "SB_MissingData";

impl Library {
    pub fn nodraw_tree(&mut self, ptrs: &mut PtrAlloc) -> NodeTree {
        self.fixed_tree(ptrs, NODRAW_GROUP, NODRAW_LABEL)
    }

    /// `cause`: the one of the record's `missing_data`.
    pub fn missing_data_tree(&mut self, ptrs: &mut PtrAlloc, cause: &str) -> NodeTree {
        self.fixed_tree(ptrs, MISSING_DATA_GROUP, &format!("{MISSING_DATA_GROUP} ({cause})"))
    }

    fn fixed_tree(&mut self, ptrs: &mut PtrAlloc, group: &str, label: &str) -> NodeTree {
        let group = self.fixed(ptrs, group);
        let mut tree = NodeTree::default();
        let surface = tree.group_node(ptrs, group_node_name(), &self.groups[group], [0.0; 2]);
        tree.node_mut(surface).label = crate::emit::label(label);
        let mut builder = Builder { ptrs, tree: &mut tree };
        let output = builder.add("ShaderNodeOutputMaterial");
        builder.tree.node_mut(output).flag |= NODE_DO_OUTPUT;
        builder.link((surface, 0), (output, 0));
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nodes, labels and link of the add-on's two builders.
    #[test]
    fn a_material_with_no_graph_is_its_fixed_group_on_the_output() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let trees = [library.nodraw_tree(&mut ptrs), library.missing_data_tree(&mut ptrs, "shader_variant"), library.nodraw_tree(&mut ptrs)];
        let labels = ["StarBreaker NoDraw", "SB_MissingData (shader_variant)", "StarBreaker NoDraw"];
        for (tree, label) in trees.iter().zip(labels) {
            let nodes: Vec<_> = tree.nodes().iter().map(|node| (node.name(), &*node.label)).collect();
            assert_eq!(nodes, [("Group", label), ("Material Output", "")]);
            assert_eq!(tree.links().collect::<Vec<_>>(), [((0, 0), (1, 0))]);
            assert_ne!(tree.nodes()[1].flag & NODE_DO_OUTPUT, 0);
            tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");
        }
        let groups: Vec<_> = library.groups().map(|group| group.name()).collect();
        assert_eq!(groups, [NODRAW_GROUP, MISSING_DATA_GROUP], "each group is made one time");
    }
}
