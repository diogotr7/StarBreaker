//! The modifier stack the `.blend` writers give a mesh object, in order:
//! Geometry Nodes for the covered zones of a character's clothes (see `worn_outfit`), two more for the NoDraw
//! faces and the glass panes (see `face_modifiers`),
//! Armature (skinned meshes), Weld + Weighted Normal (meshes without authored
//! normals), Displace (decal-offset meshes), Geometry Nodes (the host of a skin medium,
//! see `skin_media`). [`MeshModifiers`] holds one
//! pointer per modifier (0 = absent), links the present ones as
//! `Object.modifiers` ([`MeshModifiers::first`] / [`MeshModifiers::last`]) and
//! writes their blocks ([`MeshModifiers::write`]); the flat, NMC-hierarchy and
//! scene-wrapper writers share it.
//!
//! Weld + Weighted Normal exist to synthesize smooth shading across the split
//! vertices of a mesh that has no normals of its own. A mesh with authored
//! normals carries them as `custom_normal` instead (see `custom_normals`), and
//! there both modifiers are wrong: Weighted Normal overwrites custom normals
//! with face-area-weighted ones, and Weld merges split vertices into larger
//! corner fans than the custom normals were encoded against, so Blender would
//! average and misdecode them. [`writes_normal_modifiers`] is the rule.

use starbreaker_blend::armature::{build_armature_modifier, SDNA_IDX_ARMATURE_MODIFIER};
use starbreaker_blend::{
    build_displace_modifier, turn_modifier_off, build_weighted_normal_modifier, build_weld_modifier, write_block, NodesModifier, PtrAlloc,
    SDNA_IDX_DISPLACE_MODIFIER, SDNA_IDX_WEIGHTED_NORMAL_MODIFIER, SDNA_IDX_WELD_MODIFIER,
};

use starbreaker_nodes::{GLASS_PANES_MODIFIER, NODRAW_FACES_MODIFIER, SKIN_MEDIUM_MODIFIER, ZONES_MODIFIER};

use super::{rig, DECAL_OFFSET_GROUP_NAME, DECAL_OFFSET_MIDLEVEL, DECAL_OFFSET_MODIFIER_NAME};
use crate::types::Mesh;

const WELD_MODIFIER_NAME: &str = "StarBreaker Weld";
const WELD_MERGE_DISTANCE: f32 = 0.0005;
const WEIGHTED_NORMAL_MODIFIER_NAME: &str = "StarBreaker Weighted Normal";
const WEIGHTED_NORMAL_WEIGHT: i16 = 50;
const WEIGHTED_NORMAL_THRESHOLD: f32 = 0.01;

/// Whether a mesh gets the Weld + Weighted Normal modifiers: only when it has
/// no authored normals (see the module docs).
pub(super) fn writes_normal_modifiers(mesh: &Mesh) -> bool {
    mesh.normals.is_none()
}

/// One mesh object's modifier pointers, in stack order; 0 = absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct MeshModifiers {
    /// First, as the add-on puts it: nothing works on the faces that it takes out.
    pub covered_zones: Option<NodesModifier>,
    /// Before each modifier that adds faces with slot numbers of its own.
    pub nodraw_faces: Option<NodesModifier>,
    pub glass_panes: Option<NodesModifier>,
    pub armature: u64,
    pub weld: u64,
    pub weighted_normal: u64,
    pub decal_offset: u64,
    /// The decal offset is there for another paint (`paint_lifts`): neither the viewport nor the render has it on.
    pub is_decal_offset_off: bool,
    /// After the armature: the sources come in already posed.
    pub skin_medium: Option<NodesModifier>,
}

impl MeshModifiers {
    /// Allocate the modifiers that depend on the mesh alone: Weld + Weighted Normal when
    /// `normal_modifiers`, Displace when `decal_offset`. Set `armature` and `skin_medium`
    /// separately for a skinned mesh, and the first two when the slots of the object are known.
    pub fn allocate(ptrs: &mut PtrAlloc, normal_modifiers: bool, decal_offset: bool) -> Self {
        let (weld, weighted_normal) = if normal_modifiers { (ptrs.alloc(), ptrs.alloc()) } else { (0, 0) };
        let decal_offset = if decal_offset { ptrs.alloc() } else { 0 };
        Self { weld, weighted_normal, decal_offset, ..Self::default() }
    }

    /// It has a modifier that only Blender can apply: each one but the decal offset and the two that
    /// the exporter applies itself (`decal_receiver.rs`).
    pub fn needs_blender(&self) -> bool {
        self.armature != 0 || self.weld != 0 || self.weighted_normal != 0 || self.skin_medium.is_some()
    }

    /// The armature is the only modifier of [`Self::needs_blender`].
    pub fn needs_only_armature(&self) -> bool {
        self.armature != 0 && !Self { armature: 0, ..*self }.needs_blender()
    }

    fn present(&self) -> Vec<u64> {
        let nodes = |modifier: Option<NodesModifier>| modifier.map_or(0, |modifier| modifier.ptr);
        let [covered_zones, nodraw_faces, glass_panes, skin_medium] =
            [self.covered_zones, self.nodraw_faces, self.glass_panes, self.skin_medium].map(nodes);
        [covered_zones, nodraw_faces, glass_panes, self.armature, self.weld, self.weighted_normal, self.decal_offset, skin_medium]
            .into_iter()
            .filter(|&ptr| ptr != 0)
            .collect()
    }

    fn neighbours(&self, ptr: u64) -> (u64, u64) {
        let present = self.present();
        let at = present.iter().position(|&p| p == ptr);
        let prev = at.and_then(|i| i.checked_sub(1)).map_or(0, |i| present[i]);
        let next = at.and_then(|i| present.get(i + 1).copied()).unwrap_or(0);
        (next, prev)
    }

    /// `Object.modifiers.first` (0 for an empty stack).
    pub fn first(&self) -> u64 {
        self.present().first().copied().unwrap_or(0)
    }

    /// `Object.modifiers.last` (0 for an empty stack).
    pub fn last(&self) -> u64 {
        self.present().last().copied().unwrap_or(0)
    }

    /// Write the present modifiers' blocks (part of the object's DATA chain).
    /// `armature_object_ptr` is the deforming armature object (used when
    /// `armature` is set); `decal_strength` the Displace strength.
    pub fn write(&self, out: &mut dyn starbreaker_blend::BlendSink, armature_object_ptr: u64, decal_strength: f32) {
        if self.armature != 0 {
            let (next, prev) = self.neighbours(self.armature);
            write_block(out, b"DATA", SDNA_IDX_ARMATURE_MODIFIER, self.armature, 1,
                &build_armature_modifier(rig::ARMATURE_MODIFIER_NAME, next, prev, armature_object_ptr));
        }
        if self.weld != 0 {
            let (next, prev) = self.neighbours(self.weld);
            write_block(out, b"DATA", SDNA_IDX_WELD_MODIFIER, self.weld, 1,
                &build_weld_modifier(WELD_MODIFIER_NAME, next, prev, WELD_MERGE_DISTANCE));
        }
        if self.weighted_normal != 0 {
            let (next, prev) = self.neighbours(self.weighted_normal);
            write_block(out, b"DATA", SDNA_IDX_WEIGHTED_NORMAL_MODIFIER, self.weighted_normal, 1,
                &build_weighted_normal_modifier(
                    WEIGHTED_NORMAL_MODIFIER_NAME,
                    next,
                    prev,
                    WEIGHTED_NORMAL_WEIGHT,
                    WEIGHTED_NORMAL_THRESHOLD,
                ));
        }
        if self.decal_offset != 0 {
            let (next, prev) = self.neighbours(self.decal_offset);
            let mut data = build_displace_modifier(
                DECAL_OFFSET_MODIFIER_NAME,
                next,
                prev,
                decal_strength,
                DECAL_OFFSET_GROUP_NAME,
                DECAL_OFFSET_MIDLEVEL,
            );
            if self.is_decal_offset_off {
                turn_modifier_off(&mut data);
            }
            write_block(out, b"DATA", SDNA_IDX_DISPLACE_MODIFIER, self.decal_offset, 1, &data);
        }
        // In the order in which the add-on adds them to a file with none of them.
        let nodes = [
            (self.skin_medium, SKIN_MEDIUM_MODIFIER),
            (self.nodraw_faces, NODRAW_FACES_MODIFIER),
            (self.glass_panes, GLASS_PANES_MODIFIER),
            (self.covered_zones, ZONES_MODIFIER),
        ];
        let nodes: Vec<_> = (1..).zip(nodes).filter_map(|(uid, (modifier, name))| Some((uid, modifier?, name))).collect();
        for (place, (uid, modifier, name)) in nodes.iter().enumerate() {
            modifier.write(out, name, self.neighbours(modifier.ptr), *uid, place + 1 == nodes.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(block ptr, next, prev)` of each written modifier block.
    fn links(modifiers: &MeshModifiers) -> Vec<(u64, u64, u64)> {
        let mut out = Vec::new();
        let mut bytes = Vec::new();
        modifiers.write(&mut bytes, 0x900, 0.005);
        let mut offset = 0;
        while offset + 32 <= bytes.len() {
            let ptr = u64::from_le_bytes(bytes[offset + 8..offset + 16].try_into().unwrap());
            let len = u64::from_le_bytes(bytes[offset + 16..offset + 24].try_into().unwrap()) as usize;
            let data = &bytes[offset + 32..offset + 32 + len];
            let next = u64::from_le_bytes(data[0..8].try_into().unwrap());
            let prev = u64::from_le_bytes(data[8..16].try_into().unwrap());
            out.push((ptr, next, prev));
            offset += 32 + len;
        }
        out
    }

    #[test]
    fn full_stack_links_in_order() {
        let skin_medium = Some(NodesModifier::new(&mut PtrAlloc::new(0x50), 0x900));
        let m = MeshModifiers { armature: 0x10, weld: 0x20, weighted_normal: 0x30, decal_offset: 0x40, skin_medium, ..MeshModifiers::default() };
        let last = m.last();
        assert_eq!(m.first(), 0x10);
        assert_eq!(links(&m), vec![(0x10, 0x20, 0), (0x20, 0x30, 0x10), (0x30, 0x40, 0x20), (0x40, last, 0x30), (last, 0, 0x40)]);
    }

    #[test]
    fn nodraw_faces_and_glass_panes_come_first() {
        let mut ptrs = PtrAlloc::new(0x50);
        let (nodraw, glass) = (NodesModifier::new(&mut ptrs, 0x900), NodesModifier::new(&mut ptrs, 0x900));
        let m = MeshModifiers { nodraw_faces: Some(nodraw), glass_panes: Some(glass), armature: 0x10, ..MeshModifiers::default() };
        assert_eq!((m.first(), m.last()), (nodraw.ptr, 0x10));
        assert_eq!(links(&m), vec![(0x10, 0, glass.ptr), (nodraw.ptr, glass.ptr, 0), (glass.ptr, 0x10, nodraw.ptr)]);
        assert!(!MeshModifiers { armature: 0, ..m }.needs_blender());
    }

    #[test]
    fn absent_modifiers_are_skipped_in_the_links() {
        let m = MeshModifiers { armature: 0x10, decal_offset: 0x40, ..MeshModifiers::default() };
        assert_eq!((m.first(), m.last()), (0x10, 0x40));
        assert_eq!(links(&m), vec![(0x10, 0x40, 0), (0x40, 0, 0x10)]);
    }

    #[test]
    fn empty_stack_writes_nothing() {
        let m = MeshModifiers::default();
        assert_eq!((m.first(), m.last()), (0, 0));
        assert!(links(&m).is_empty());
    }

    #[test]
    fn allocate_omits_normal_modifiers_on_request() {
        let mut ptrs = PtrAlloc::new(0x1000);
        let with = MeshModifiers::allocate(&mut ptrs, true, false);
        assert!(with.weld != 0 && with.weighted_normal != 0 && with.decal_offset == 0);
        let without = MeshModifiers::allocate(&mut ptrs, false, true);
        assert_eq!((without.weld, without.weighted_normal), (0, 0));
        assert_ne!(without.decal_offset, 0);
    }

    #[test]
    fn authored_normals_drop_the_normal_modifiers() {
        let mut mesh = Mesh::empty();
        assert!(writes_normal_modifiers(&mesh));
        mesh.normals = Some(Vec::new());
        assert!(!writes_normal_modifiers(&mesh));
    }
}
