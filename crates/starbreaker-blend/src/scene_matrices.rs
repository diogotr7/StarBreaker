//! The world matrix of each object of an exported `scene.blend`, with the same bits as
//! `Object.matrix_world` after Blender 5.1 or 5.3 opens the file.
//!
//! [`world_matrices`] does what the dependency graph does for the objects that the exporter writes:
//!
//! - `world = (parent world · parent inverse) · own transform`;
//! - a bone link ([`crate::constraint::CopyTransforms`]) goes through the local space of the object
//!   and of the bone. The bones are at rest, but the way there and back moves the last bits;
//! - Blender does not evaluate an object that is hidden in the viewport, unless an evaluated object
//!   has it as parent or as armature. Such an object keeps the identity matrix.
//!
//! An object that this module does not know (animation or drivers, a bone parent, another
//! constraint) is an error, not a near value. The exporter writes these only for characters.
//! It hides objects with `Object.visibility_flag`, never with a collection or a view layer, so only
//! the flag counts here.

use std::collections::{HashMap, HashSet};

use crate::action::ID_ADT_OFFSET;
use crate::blender_matrix::{self as matrix, IDENTITY, Mat4, Rotation, Transform};
use crate::constraint::{CONSTRAINT_SPACE_LOCAL, CONSTRAINT_TYPE_TRANSLIKE, OBJECT_CONSTRAINTS_OFFSET, TRANSLIKE_MIX_AFTER_FULL};
use crate::reader::{Block, BlendFile, cstr, f32_at, i16_at, i32_at, ptr_at};

const OB_HIDE_VIEWPORT: i16 = 1;
const ROT_MODE_QUAT: i16 = 0;
const ROT_MODE_XYZ: i16 = 1;
const ARM_RESTPOS: i32 = 1;

fn floats<const N: usize>(data: &[u8], offset: usize) -> [f32; N] {
    std::array::from_fn(|i| f32_at(data, offset + 4 * i))
}

fn matrix_at(data: &[u8], offset: usize) -> Mat4 {
    std::array::from_fn(|i| floats(data, offset + 16 * i))
}

/// The world matrix of each object, by the pointer of its block ([`Block::old_ptr`]).
pub fn world_matrices(file: &BlendFile) -> Result<HashMap<u64, Mat4>, String> {
    let mut scene = Scene { file, worlds: HashMap::new(), bones: HashMap::new() };
    let mut out = HashMap::new();
    let evaluated = evaluated_objects(file)?;
    for object in file.ids(b"OB") {
        let world = if evaluated.contains(&object.old_ptr) { scene.world(object.old_ptr)? } else { IDENTITY };
        out.insert(object.old_ptr, world);
    }
    Ok(out)
}

/// The objects that Blender evaluates: the visible ones, and what their matrices need.
fn evaluated_objects(file: &BlendFile) -> Result<HashSet<u64>, String> {
    let mut open: Vec<u64> =
        file.ids(b"OB").filter(|o| i16_at(o.data, 1082) & OB_HIDE_VIEWPORT == 0).map(|o| o.old_ptr).collect();
    let mut evaluated = HashSet::new();
    while let Some(ptr) = open.pop() {
        if !evaluated.insert(ptr) {
            continue;
        }
        let object = object_block(file, ptr)?;
        open.extend(parent(&object));
        open.extend(bone_link(file, &object)?.map(|link| link.armature));
    }
    Ok(evaluated)
}

fn object_block(file: &BlendFile, ptr: u64) -> Result<Block<'_>, String> {
    file.block(ptr).filter(|b| &b.code == b"OB\0\0").ok_or_else(|| format!("no object at {ptr:#x}"))
}

fn parent(object: &Block) -> Option<u64> {
    Some(ptr_at(object.data, 496)).filter(|&p| p != 0)
}

fn refuse<T>(object: &Block, what: &str) -> Result<T, String> {
    Err(format!("object '{}': no world matrix for {what}", object.id_name()))
}

struct BoneLink<'a> {
    armature: u64,
    bone: &'a str,
}

/// The Copy Transforms constraint of `object`, as [`crate::constraint::CopyTransforms`] writes it.
fn bone_link<'a>(file: &'a BlendFile, object: &Block) -> Result<Option<BoneLink<'a>>, String> {
    let constraints = file.list(object.data, OBJECT_CONSTRAINTS_OFFSET);
    let constraint = match constraints[..] {
        [] => return Ok(None),
        [constraint] => constraint.data,
        _ => return refuse(object, "more than one constraint"),
    };
    let known = i16_at(constraint, 24) == CONSTRAINT_TYPE_TRANSLIKE
        && i16_at(constraint, 26) == 0 // flag: on, whole influence of the head of the bone
        && constraint[28..30] == [CONSTRAINT_SPACE_LOCAL; 2]
        && f32_at(constraint, 168) == 1.0 // influence
        && f32_at(constraint, 172) == 0.0; // headtail
    let Some(link) = file.block(ptr_at(constraint, 16)).filter(|_| known).map(|b| b.data) else {
        return refuse(object, "this constraint");
    };
    if i32_at(link, 8) != 0 || link[12] != TRANSLIKE_MIX_AFTER_FULL || parent(object).is_none() {
        return refuse(object, "this Copy Transforms constraint");
    }
    Ok(Some(BoneLink { armature: ptr_at(link, 0), bone: cstr(link, 16, 64) }))
}

/// A bone at rest, as Blender's pose evaluation leaves it.
struct RestBone {
    /// `bPoseChannel.pose_mat`.
    pose: Mat4,
    /// The transform of the bone's parent (`BoneParentTransform`), for rotation, scale and location.
    from_parent: Mat4,
}

struct Scene<'a> {
    file: &'a BlendFile,
    /// `None` while the matrix is in work: finding that again is a loop.
    worlds: HashMap<u64, Option<Mat4>>,
    /// The bones of each armature object, by name.
    bones: HashMap<u64, HashMap<&'a str, RestBone>>,
}

impl<'a> Scene<'a> {
    fn world(&mut self, ptr: u64) -> Result<Mat4, String> {
        let object = object_block(self.file, ptr)?;
        match self.worlds.insert(ptr, None) {
            Some(Some(world)) => {
                self.worlds.insert(ptr, Some(world));
                return Ok(world);
            }
            Some(None) => return refuse(&object, "a loop of parents or bone links"),
            None => {}
        }
        if ptr_at(object.data, ID_ADT_OFFSET) != 0 {
            return refuse(&object, "an object with animation data");
        }
        let own = own_transform(&object)?;
        let world = match parent(&object) {
            None => own,
            Some(parent) => {
                if i16_at(object.data, 418) != 0 {
                    return refuse(&object, "a parent that is not the whole object");
                }
                let space = matrix::mul(&self.world(parent)?, &matrix_at(object.data, 884));
                let world = matrix::mul(&space, &own);
                match bone_link(self.file, &object)? {
                    None => world,
                    Some(link) => {
                        let local = matrix::mul(&matrix::inverse_safe(&space), &world);
                        let local = matrix::mul(&local, &self.bone_local(&object, &link)?);
                        matrix::mul(&space, &local)
                    }
                }
            }
        };
        self.worlds.insert(ptr, Some(world));
        Ok(world)
    }

    /// The target matrix of a bone link: the pose of the bone, to world space and back to the local
    /// space of the bone (`BKE_constraint_mat_convertspace`, `BKE_armature_mat_pose_to_bone`).
    fn bone_local(&mut self, object: &Block, link: &BoneLink) -> Result<Mat4, String> {
        // Blender's plain inverse gives zeros for a singular matrix.
        let inverse = |m: &Mat4| matrix::inverse(m).unwrap_or([[0.0; 4]; 4]);
        let armature = self.world(link.armature)?;
        if !self.bones.contains_key(&link.armature) {
            self.bones.insert(link.armature, rest_bones(self.file, link.armature)?);
        }
        let Some(bone) = self.bones[&link.armature].get(link.bone) else {
            return refuse(object, "a link to a bone that the armature does not have");
        };
        let world = matrix::mul(&armature, &bone.pose);
        let pose = matrix::mul(&inverse(&armature), &world);
        Ok(place(&inverse(&bone.from_parent), &pose))
    }
}

/// `BKE_bone_parent_transform_apply`: the location goes through the point transform.
fn place(space: &Mat4, m: &Mat4) -> Mat4 {
    let mut out = matrix::mul(space, m);
    let location = matrix::transform_point(space, [m[3][0], m[3][1], m[3][2]]);
    out[3][..3].copy_from_slice(&location);
    out
}

fn own_transform(object: &Block) -> Result<Mat4, String> {
    let data = object.data;
    let rotation = match i16_at(data, 1040) {
        ROT_MODE_QUAT => Rotation::Quaternion { rotation: floats(data, 820), delta: floats(data, 836) },
        ROT_MODE_XYZ => Rotation::Euler { rotation: floats(data, 796), delta: floats(data, 808) },
        _ => return refuse(object, "this rotation mode"),
    };
    Ok(matrix::from_transform(&Transform {
        location: floats(data, 736),
        delta_location: floats(data, 748),
        rotation,
        scale: floats(data, 760),
        delta_scale: floats(data, 784),
    }))
}

/// `BKE_pose_where_is` for an armature with no pose of its own.
fn rest_bones(file: &BlendFile, armature_object: u64) -> Result<HashMap<&str, RestBone>, String> {
    let object = object_block(file, armature_object)?;
    let Some(armature) = file.block(ptr_at(object.data, 552)).filter(|b| &b.code == b"AR\0\0") else {
        return refuse(&object, "a bone link to an object that is no armature");
    };
    if i32_at(armature.data, 476) & ARM_RESTPOS != 0 {
        return refuse(&object, "an armature that shows its rest position");
    }
    let mut bones = HashMap::new();
    // Each bone, with the pose and the length of its parent.
    let mut open: Vec<(Block, Option<(Mat4, f32)>)> = file.list(armature.data, 416).into_iter().map(|b| (b, None)).collect();
    while let Some((bone, parent)) = open.pop() {
        let data = bone.data;
        // flag and inherit_scale_mode: the location, rotation and scale of the parent, all of it.
        if i32_at(data, 192) != 0 || data[224] != 0 {
            return refuse(&object, "a bone that does not follow its parent in full");
        }
        let from_parent = match parent {
            None => matrix_at(data, 252),
            Some((pose, length)) => {
                let mut head: [f32; 3] = floats(data, 132);
                head[1] += length;
                matrix::mul(&pose, &matrix::affine(&std::array::from_fn(|i| floats(data, 156 + 12 * i)), head))
            }
        };
        let mut pose = place(&from_parent, &IDENTITY);
        if parent.is_none() {
            // The cyclic offset of the pose: + 0.0 makes −0.0 positive.
            for value in &mut pose[3][..3] {
                *value += 0.0;
            }
        }
        open.extend(file.list(data, 48).into_iter().map(|child| (child, Some((pose, f32_at(data, 332))))));
        bones.insert(cstr(data, 64, 64), RestBone { pose, from_parent });
    }
    Ok(bones)
}
