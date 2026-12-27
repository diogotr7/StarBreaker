//! The material of a raised sheet: [`Library::raised_sheet_tree`], a copy that casts no shadow.
//! `importer/raised_sheets.py` of the add-on at the tag `last-material-builder` has the reason.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use crate::builder::group_node_name;
use crate::library::Library;
use crate::surface::SHADOWLESS_GROUP;
use crate::relief::active_output;

const LABEL: &str = "StarBreaker Raised Sheet";

impl Library {
    /// The tree of `source` with the Shadowless Wrapper in front of its output. `None`: it draws nothing.
    pub fn raised_sheet_tree(&mut self, ptrs: &mut PtrAlloc, source: &NodeTree) -> Option<NodeTree> {
        let output = active_output(source)?;
        let surface = source.source((output, 0))?;
        let group = self.fixed(ptrs, SHADOWLESS_GROUP);
        let mut tree = source.copied(ptrs);
        let [x, y] = tree.node_ref(output).location;
        let wrapper = tree.group_node(ptrs, group_node_name(), &self.groups[group], [x - 180.0, y - 140.0]);
        tree.node_mut(wrapper).label = LABEL.into();
        tree.link(ptrs, surface, (wrapper, 0));
        tree.relink(ptrs, (wrapper, 0), (output, 0));
        self.mark_used(&tree);
        Some(tree)
    }
}
