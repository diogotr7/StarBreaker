//! Object constraints as Blender 5.1 `.blend` blocks: a Copy Transforms
//! constraint (`bConstraint` + `bTransLikeConstraint`) that makes an object
//! follow one bone of an armature ([`CopyTransforms`]), with
//! [`set_object_constraints`] to hang it on `Object.constraints`, and a Copy
//! Rotation constraint that makes it turn with another object ([`CopyRotation`]).
//!
//! Layouts from the bundled DNA1 (`dna1_blender501.bin`): `bConstraint` #118
//! (184 bytes), `bTransLikeConstraint` #128 (80 bytes), `Object.constraints`
//! at 1088. Enum values from Blender's `DNA_constraint_types.h`.

use crate::dna::Record;
use crate::{PtrAlloc, write_block, write_cstr_fixed, write_f32, write_i16, write_ptr};

pub const SDNA_IDX_CONSTRAINT: u32 = 118;
pub const SDNA_IDX_TRANS_LIKE_CONSTRAINT: u32 = 128;
pub const CONSTRAINT_SIZE: usize = 184;
pub const TRANS_LIKE_CONSTRAINT_SIZE: usize = 80;
/// `Object.constraints` (ListBase).
pub const OBJECT_CONSTRAINTS_OFFSET: usize = 1088;
/// `CONSTRAINT_TYPE_TRANSLIKE` (Copy Transforms).
pub const CONSTRAINT_TYPE_TRANSLIKE: i16 = 23;
/// `CONSTRAINT_SPACE_LOCAL`.
pub const CONSTRAINT_SPACE_LOCAL: u8 = 1;
/// `TRANSLIKE_MIX_AFTER_FULL`: owner · target, scale included.
pub const TRANSLIKE_MIX_AFTER_FULL: u8 = 6;

/// A Copy Transforms constraint whose target is `armature_ptr`'s bone
/// `bone`, local space to local space, mixed after the owner's own transform:
/// the bone's local pose (relative to its rest) is applied on top of the
/// object's local transform, so a bone at rest leaves the object unchanged.
pub struct CopyTransforms {
    pub ptr: u64,
    data_ptr: u64,
    constraint: Vec<u8>,
    data: Vec<u8>,
}

impl CopyTransforms {
    pub fn new(armature_ptr: u64, bone: &str, ptrs: &mut PtrAlloc) -> Self {
        let ptr = ptrs.alloc();
        let data_ptr = ptrs.alloc();
        let mut constraint = vec![0u8; CONSTRAINT_SIZE];
        write_ptr(&mut constraint, 16, data_ptr); // data
        write_i16(&mut constraint, 24, CONSTRAINT_TYPE_TRANSLIKE); // type
        constraint[28] = CONSTRAINT_SPACE_LOCAL; // ownspace
        constraint[29] = CONSTRAINT_SPACE_LOCAL; // tarspace
        write_i16(&mut constraint, 30, 1); // ui_expand_flag: panel open
        write_cstr_fixed(&mut constraint, 104, 64, "Copy Transforms"); // name
        write_f32(&mut constraint, 168, 1.0); // enforce (influence)
        let mut data = vec![0u8; TRANS_LIKE_CONSTRAINT_SIZE];
        write_ptr(&mut data, 0, armature_ptr); // tar
        data[12] = TRANSLIKE_MIX_AFTER_FULL; // mix_mode
        write_cstr_fixed(&mut data, 16, 64, bone); // subtarget
        Self { ptr, data_ptr, constraint, data }
    }

    /// Write the constraint and its data (in the owner object's DATA chain).
    pub fn write(&self, out: &mut dyn crate::BlendSink) {
        write_block(out, b"DATA", SDNA_IDX_CONSTRAINT, self.ptr, 1, &self.constraint);
        write_block(out, b"DATA", SDNA_IDX_TRANS_LIKE_CONSTRAINT, self.data_ptr, 1, &self.data);
    }
}

/// `CONSTRAINT_TYPE_ROTLIKE` (Copy Rotation).
const CONSTRAINT_TYPE_ROTLIKE: f64 = 8.0;
/// `ROTLIKE_X | ROTLIKE_Y | ROTLIKE_Z`.
const ROTLIKE_ALL_AXES: f64 = 7.0;

/// A Copy Rotation constraint from world space to world space: the object has the
/// rotation of the target in place of its own, and keeps its place and scale.
pub struct CopyRotation {
    pub ptr: u64,
    data_ptr: u64,
    constraint: Record,
    data: Record,
}

impl CopyRotation {
    pub fn new(target_ptr: u64, ptrs: &mut PtrAlloc) -> Self {
        let (ptr, data_ptr) = (ptrs.alloc(), ptrs.alloc());
        // The spaces (world), the mix mode (replace) and the euler order (that of the object) are 0.
        let mut constraint = Record::new("bConstraint");
        constraint
            .ptr("data", data_ptr)
            .number("type", CONSTRAINT_TYPE_ROTLIKE)
            .number("ui_expand_flag", 1.0)
            .text("name", "Copy Rotation")
            .f32("enforce", 1.0);
        let mut data = Record::new("bRotateLikeConstraint");
        data.ptr("tar", target_ptr).number("flag", ROTLIKE_ALL_AXES);
        Self { ptr, data_ptr, constraint, data }
    }

    /// Write the constraint and its data (in the owner object's DATA chain).
    pub fn write(&self, out: &mut dyn crate::BlendSink) {
        self.constraint.write(out, b"DATA", self.ptr);
        self.data.write(out, b"DATA", self.data_ptr);
    }
}

/// Point `Object.constraints` at a single constraint.
pub fn set_object_constraints(object: &mut [u8], constraint_ptr: u64) {
    write_ptr(object, OBJECT_CONSTRAINTS_OFFSET, constraint_ptr);
    write_ptr(object, OBJECT_CONSTRAINTS_OFFSET + 8, constraint_ptr);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_transforms_targets_the_bone_in_local_space() {
        let mut ptrs = PtrAlloc::new(0x100);
        let c = CopyTransforms::new(0xABC, "canopy", &mut ptrs);
        assert_eq!(u64::from_le_bytes(c.constraint[16..24].try_into().unwrap()), c.data_ptr);
        assert_eq!(i16::from_le_bytes(c.constraint[24..26].try_into().unwrap()), CONSTRAINT_TYPE_TRANSLIKE);
        assert_eq!((c.constraint[28], c.constraint[29]), (1, 1));
        assert_eq!(u64::from_le_bytes(c.data[0..8].try_into().unwrap()), 0xABC);
        assert_eq!(c.data[12], TRANSLIKE_MIX_AFTER_FULL);
        assert_eq!(&c.data[16..23], b"canopy\0");
        let mut object = vec![0u8; crate::OBJECT_SIZE];
        set_object_constraints(&mut object, c.ptr);
        assert_eq!(u64::from_le_bytes(object[1096..1104].try_into().unwrap()), c.ptr);
    }
}
