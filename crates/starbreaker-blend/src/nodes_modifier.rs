//! The Geometry Nodes modifier ([`NodesModifier`]) as Blender's `modifiers.new` makes it, with a
//! node group whose only input is the geometry: it has no values of its own.

use crate::dna::Record;
use crate::PtrAlloc;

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
}

impl NodesModifier {
    /// `group`: the address of the node group.
    pub fn new(ptrs: &mut PtrAlloc, group: u64) -> Self {
        Self { ptr: ptrs.alloc(), group }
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
            .i8("bake_target", BAKE_PACKED);
        modifier.write(out, b"DATA", self.ptr);
    }
}
