//! The Geometry Nodes modifier ([`NodesModifier`]) as Blender's `modifiers.new` makes it, with a
//! node group whose only input is the geometry, or that and one on/off input, whose value the modifier has.

use crate::dna::Record;
use crate::{build_idprop_tree, write_block, IdPropValue, PtrAlloc, SDNA_IDX_IDPROPERTY};

/// `eModifierType_Nodes`; `eModifierMode_Realtime | Render | Editmode`.
const MODIFIER_TYPE_NODES: i32 = 57;
const MODE: i32 = 1 | 2 | 4;
/// `eModifierFlag_OverrideLibrary_Local`.
const LOCAL: i16 = 1;
/// `eModifierFlag_Active`: the last new modifier is active.
const ACTIVE: i16 = 4;
/// The panel is open, and in it the warnings (`NODES_MODIFIER_PANEL_WARNINGS`).
const PANEL_OPEN: i16 = 1;
const WARNINGS_OPEN: f64 = 32.0;
/// `NODES_MODIFIER_BAKE_TARGET_PACKED`.
const BAKE_PACKED: i8 = 1;
/// A Geometry Nodes modifier of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodesModifier {
    pub ptr: u64,
    group: u64,
    switch: Option<Switch>,
}

/// The value of an on/off input of the node group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Switch {
    /// The property group of the modifier and its one property.
    ptrs: [u64; 2],
    identifier: &'static str,
    is_on: bool,
}

impl NodesModifier {
    /// `group`: the address of the node group.
    pub fn new(ptrs: &mut PtrAlloc, group: u64) -> Self {
        Self { ptr: ptrs.alloc(), group, switch: None }
    }

    /// The same for a group with one on/off input. `identifier`: that of the input in the interface of the group.
    pub fn with_switch(ptrs: &mut PtrAlloc, group: u64, identifier: &'static str, is_on: bool) -> Self {
        let modifier = Self::new(ptrs, group);
        Self { switch: Some(Switch { ptrs: [ptrs.alloc(), ptrs.alloc()], identifier, is_on }), ..modifier }
    }

    /// Write the block among the data of the object, between the modifiers `next` and `prev`.
    /// `uid`: a number that no other modifier of the object has; Blender takes a random one, and the
    /// other types of modifier of the exporter have 0. `is_active`: it is the last one that was added.
    pub fn write(&self, out: &mut dyn crate::BlendSink, name: &str, (next, prev): (u64, u64), uid: i32, is_active: bool) {
        let mut modifier = Record::new("NodesModifierData");
        modifier
            .ptr("modifier.next", next)
            .ptr("modifier.prev", prev)
            .i32("modifier.type", MODIFIER_TYPE_NODES)
            .i32("modifier.mode", MODE)
            .i16("modifier.flag", if is_active { LOCAL | ACTIVE } else { LOCAL })
            .i16("modifier.ui_expand_flag", PANEL_OPEN)
            .number("modifier.layout_panel_open_flag", WARNINGS_OPEN)
            .i32("modifier.persistent_uid", uid)
            .text("modifier.name", name)
            .ptr("node_group", self.group)
            .ptr("settings.properties", self.switch.map_or(0, |switch| switch.ptrs[0]))
            .i8("bake_target", BAKE_PACKED);
        modifier.write(out, b"DATA", self.ptr);
        if let Some(Switch { ptrs: [root, child], identifier, is_on }) = self.switch {
            let (root_data, children, _) = build_idprop_tree(root, &[child], &[], &[(identifier.to_string(), IdPropValue::Bool(is_on))]);
            write_block(out, b"DATA", SDNA_IDX_IDPROPERTY, root, 1, &root_data);
            for (ptr, data) in children {
                write_block(out, b"DATA", SDNA_IDX_IDPROPERTY, ptr, 1, &data);
            }
        }
    }
}
