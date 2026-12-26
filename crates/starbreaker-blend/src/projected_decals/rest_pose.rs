//! The Armature modifier of a mesh whose bones are all at rest: [`RestPose`], bit for bit.
//!
//! The mesh stays where it is, but the way through the armature moves each vertex by the rounding of
//! Blender's 32-bit matrices (`armature_deform_coords`, with vertex groups only and linear blending).

use std::collections::HashMap;

use crate::blender_bmesh::VertexGroups;
use crate::blender_matrix::{self as matrix, Mat4};
use crate::relief_hosts::arithmetic::V3;

/// A vertex whose weights add up to no more than this stays in place (`contrib_threshold`).
const LEAST_WEIGHT: f32 = 0.0001;

/// The Armature modifier of one object.
#[derive(Debug, Clone, PartialEq)]
pub struct RestPose {
    to_armature: Mat4,
    to_object: Mat4,
    /// For each vertex group: the matrix of the bone with its name.
    bones: Vec<Option<Mat4>>,
}

impl RestPose {
    /// `object`, `armature`: the world matrices. `bones`: [`crate::scene_matrices::rest_bones`].
    /// `group_names`: the vertex groups of the mesh.
    pub fn new(object: &Mat4, armature: &Mat4, bones: &HashMap<String, Mat4>, group_names: &[String]) -> Self {
        let to_object = matrix::mul(&matrix::inverse_or_zero(object), armature);
        Self { to_armature: matrix::inverse_or_zero(&to_object), to_object, bones: group_names.iter().map(|name| bones.get(name).copied()).collect() }
    }

    /// `groups`: those of each vertex; `None`: no vertex is in one.
    pub(super) fn apply(&self, groups: Option<&[VertexGroups]>, positions: &mut [V3]) {
        for (vert, position) in positions.iter_mut().enumerate() {
            let at = matrix::transform_point(&self.to_armature, *position);
            let (mut moved, mut total) = ([0.0f32; 3], 0.0f32);
            for &(group, weight) in groups.iter().flat_map(|groups| groups[vert].iter()) {
                let Some(Some(bone)) = self.bones.get(group as usize) else { continue };
                if weight == 0.0 {
                    continue;
                }
                let to = matrix::transform_point(bone, at);
                moved = std::array::from_fn(|i| moved[i] + (to[i] - at[i]) * weight);
                total += weight;
            }
            let at = if total > LEAST_WEIGHT {
                let scale = 1.0 / total;
                std::array::from_fn(|i| at[i] + moved[i] * scale)
            } else {
                at
            };
            *position = matrix::transform_point(&self.to_object, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/data/rest_pose_fixture.py` writes it and says how to read it.
    const FIXTURE: &str = include_str!("../../tests/data/rest_pose.txt");

    fn floats<const N: usize>(text: &str) -> [f32; N] {
        assert_eq!(text.len(), 8 * N);
        std::array::from_fn(|i| f32::from_bits(u32::from_str_radix(&text[8 * i..8 * i + 8], 16).unwrap().swap_bytes()))
    }

    fn matrix_of(text: &str) -> Mat4 {
        let rows: [f32; 16] = floats(text);
        std::array::from_fn(|column| std::array::from_fn(|row| rows[4 * row + column]))
    }

    #[test]
    fn vertices_go_where_blender_moves_them() {
        let (mut objects, mut moved) = (0, 0);
        for object in FIXTURE.split("object ").skip(1) {
            objects += 1;
            let mut lines = object.lines().map(|line| line.split(' ').collect::<Vec<_>>());
            let head = lines.next().unwrap();
            let (mut bones, mut pose) = (HashMap::new(), None);
            let (mut before, mut want, mut groups): (Vec<V3>, Vec<V3>, Vec<VertexGroups>) = Default::default();
            for words in lines {
                match words[0] {
                    "bone" => {
                        let deform = matrix::mul(&matrix_of(words[3]), &matrix::inverse_or_zero(&matrix_of(words[2])));
                        assert_eq!(deform, matrix_of(words[4]), "object {objects}: {}", words[1]);
                        bones.insert(words[1].to_string(), deform);
                    }
                    "groups" => {
                        let names: Vec<String> = words[1..].iter().map(|name| name.to_string()).collect();
                        pose = Some(RestPose::new(&matrix_of(head[0]), &matrix_of(head[1]), &bones, &names));
                    }
                    _ => {
                        before.push(floats(words[1]));
                        want.push(floats(words[2]));
                        let group = |text: &&str| text.split_once(':').map(|(group, weight)| (group.parse().unwrap(), floats::<1>(weight)[0])).unwrap();
                        groups.push(words[3..].iter().map(group).collect());
                    }
                }
            }
            let mut got = before.clone();
            pose.unwrap().apply(Some(&groups), &mut got);
            let bits = |positions: &[V3]| positions.iter().map(|position| position.map(f32::to_bits)).collect::<Vec<_>>();
            assert_eq!(bits(&got), bits(&want), "object {objects}");
            moved += before.iter().zip(&want).filter(|(before, want)| before != want).count();
        }
        assert!(objects == 6 && moved > 100, "{objects} objects, {moved} moved vertices");
    }
}
