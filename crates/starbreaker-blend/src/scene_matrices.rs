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
//! An object that this module does not know (an action, a driver of its place, another
//! constraint) is an error, not a near value. The exporter writes these only for characters.
//! A driver that only keeps the object out of some rays is no such thing: the skin of a character has it.
//! It hides objects with `Object.visibility_flag`, never with a collection or a view layer, so only
//! the flag counts here.

use std::collections::{HashMap, HashSet};

use crate::action::ID_ADT_OFFSET;
use crate::blender_matrix::{self as matrix, IDENTITY, Mat4, Rotation, Transform};
use crate::constraint::{CONSTRAINT_SPACE_LOCAL, CONSTRAINT_TYPE_TRANSLIKE, OBJECT_CONSTRAINTS_OFFSET, TRANSLIKE_MIX_AFTER_FULL};
use crate::dna::layout;
use crate::reader::{Block, BlendFile, cstr, f32_at, i16_at, i32_at, ptr_at};

const OB_HIDE_VIEWPORT: i16 = 1;
const ROT_MODE_QUAT: i16 = 0;
const ROT_MODE_XYZ: i16 = 1;
const ARM_RESTPOS: i32 = 1;
const PAROBJECT: i16 = 0;
const PARBONE: i16 = 7;
/// The start of the RNA path of each property that says which rays see an object (`visible_camera`, ...).
const RAY_VISIBILITY: &str = "visible_";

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

/// What each bone of an armature object does to the vertices of its group, in the space of the armature,
/// when no bone is moved (`bPoseChannel.chan_mat`). By the name of the bone.
pub fn rest_bones(file: &BlendFile, armature_object: u64) -> Result<HashMap<String, Mat4>, String> {
    Ok(bones_at_rest(file, armature_object)?.into_iter().map(|(name, bone)| (name.to_string(), bone.deform)).collect())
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

/// No animation of `object` can change its place or hide it: it has none, or only drivers of
/// [`RAY_VISIBILITY`].
fn is_still(file: &BlendFile, object: &Block) -> bool {
    let animation = ptr_at(object.data, ID_ADT_OFFSET);
    if animation == 0 {
        return true;
    }
    let Some(animation) = file.block(animation) else { return false };
    let is_empty = |field: &str| ptr_at(animation.data, layout("AnimData").offset(field)) == 0;
    let path_offset = layout("FCurve").offset("rna_path");
    let sees_rays = |driver: &Block| {
        file.block(ptr_at(driver.data, path_offset)).is_some_and(|path| cstr(path.data, 0, path.data.len()).starts_with(RAY_VISIBILITY))
    };
    ["action", "tmpact", "nla_tracks", "overrides"].into_iter().all(is_empty)
        && file.list(animation.data, layout("AnimData").offset("drivers")).iter().all(sees_rays)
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
    length: f32,
    /// `bPoseChannel.chan_mat`: what the bone does to a vertex, in the space of the armature.
    deform: Mat4,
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
        if !is_still(self.file, &object) {
            return refuse(&object, "an object with animation data that can move it");
        }
        let own = own_transform(&object)?;
        let world = match parent(&object) {
            None => own,
            Some(parent) => {
                let link = bone_link(self.file, &object)?;
                let parent = match i16_at(object.data, 418) {
                    PAROBJECT => self.world(parent)?,
                    PARBONE if link.is_some() => return refuse(&object, "a bone link of an object that is on a bone"),
                    PARBONE => matrix::mul(&self.world(parent)?, &self.bone_tail(&object, parent)?),
                    _ => return refuse(&object, "a parent that is not the whole object or a bone"),
                };
                let space = matrix::mul(&parent, &matrix_at(object.data, 884));
                let world = matrix::mul(&space, &own);
                match link {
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

    fn bone(&mut self, object: &Block, armature: u64, name: &str) -> Result<&RestBone, String> {
        if !self.bones.contains_key(&armature) {
            self.bones.insert(armature, bones_at_rest(self.file, armature)?);
        }
        match self.bones[&armature].get(name) {
            Some(bone) => Ok(bone),
            None => refuse(object, "a bone that the armature does not have"),
        }
    }

    /// The matrix of the bone that `object` is on, moved to the tail of the bone (`ob_parbone`).
    fn bone_tail(&mut self, object: &Block, armature: u64) -> Result<Mat4, String> {
        let bone = self.bone(object, armature, cstr(object.data, 432, 64))?;
        let mut tail = bone.pose;
        for axis in 0..3 {
            tail[3][axis] += tail[1][axis] * bone.length;
        }
        Ok(tail)
    }

    /// The target matrix of a bone link: the pose of the bone, to world space and back to the local
    /// space of the bone (`BKE_constraint_mat_convertspace`, `BKE_armature_mat_pose_to_bone`).
    fn bone_local(&mut self, object: &Block, link: &BoneLink) -> Result<Mat4, String> {
        let armature = self.world(link.armature)?;
        let bone = self.bone(object, link.armature, link.bone)?;
        let world = matrix::mul(&armature, &bone.pose);
        let pose = matrix::mul(&matrix::inverse_or_zero(&armature), &world);
        Ok(place(&matrix::inverse_or_zero(&bone.from_parent), &pose))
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
fn bones_at_rest(file: &BlendFile, armature_object: u64) -> Result<HashMap<&str, RestBone>, String> {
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
        let deform = matrix::mul(&pose, &matrix::inverse_or_zero(&matrix_at(data, 252)));
        open.extend(file.list(data, 48).into_iter().map(|child| (child, Some((pose, f32_at(data, 332))))));
        bones.insert(cstr(data, 64, 64), RestBone { pose, from_parent, length: f32_at(data, 332), deform });
    }
    Ok(bones)
}
