//! Blender's `Mesh.normals_split_custom_set` (one normal per corner) and
//! `Mesh.corner_normals`, bit for bit.
//!
//! One smooth fan of corners can store only one custom normal. So when the
//! corners of a fan get normals that differ (by more than about 0.8 degrees),
//! Blender first tags edges of the fan as sharp, which splits it, and then
//! encodes the average normal of each smaller fan ([`encode_corner_normals`]).
//! [`decode_mesh_normals`] is what Blender reads back. Both take the mesh as a
//! [`CornerMesh`], with its sharp edges and faces. [`vector_normalized`] is
//! `Vector.normalized()` of `mathutils`, which rounds in another way than the
//! mesh code does.
//!
//! The face normals here are Newell's sum for every face (`normals_calc_faces`),
//! scaled by the reciprocal of the length. The polygon functions of the parent
//! module use other formulas for a triangle and a quad: the same normal, but
//! not always the same last bit.

use super::{
    HALF_PI, Space, TRIGO_THRESHOLD, V3, add, data_to_normal, dot, for_each_fan, normal_to_data, normalize, scale, validate,
};

/// The part of a Blender mesh that its corner normals depend on.
#[derive(Debug, Clone, Copy)]
pub struct CornerMesh<'a> {
    /// `position`, one per vertex.
    pub positions: &'a [[f32; 3]],
    /// `.corner_vert`.
    pub corner_verts: &'a [u32],
    /// `.corner_edge`: the edge from each corner to the next one of its face.
    pub corner_edges: &'a [u32],
    /// Face offsets with a final entry.
    pub offsets: &'a [i32],
    /// `sharp_edge`, one per edge; all `false` for a mesh without the attribute.
    pub sharp_edges: &'a [bool],
    /// `sharp_face`, one per face; empty for a mesh without the attribute.
    pub sharp_faces: &'a [bool],
}

/// The two attributes that `normals_split_custom_set` writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CornerNormals {
    /// `custom_normal` (corner domain, `INT16_2D`).
    pub data: Vec<[i16; 2]>,
    /// `sharp_edge` (edge domain, boolean): the input tags and the new ones.
    /// Blender makes the attribute even when no edge is sharp.
    pub sharp_edges: Vec<bool>,
}

/// The sharp tags of a mesh, as the fan walk of the parent module asks for them.
pub(super) struct SharpTags<'a> {
    corner_edges: &'a [u32],
    edges: &'a [bool],
    faces: &'a [bool],
}

impl SharpTags<'_> {
    /// Whether the edge that starts at `corner` of `face` splits the fans.
    pub(super) fn is_sharp(&self, face: usize, corner: usize) -> bool {
        self.edges[self.corner_edges[corner] as usize] || self.faces.get(face).is_some_and(|&sharp| sharp)
    }
}

impl CornerMesh<'_> {
    fn validate(&self, corner_values: usize) -> Result<(), String> {
        validate(self.positions, self.corner_verts, self.offsets, corner_values)?;
        let (corners, edges, faces) = (self.corner_verts.len(), self.sharp_edges.len(), self.offsets.len() - 1);
        if self.corner_edges.len() != corners {
            return Err(format!("custom normals: {} corner edges for {corners} corners", self.corner_edges.len()));
        }
        if let Some(bad) = self.corner_edges.iter().find(|&&edge| edge as usize >= edges) {
            return Err(format!("custom normals: edge {bad} out of range for {edges} edges"));
        }
        if !self.sharp_faces.is_empty() && self.sharp_faces.len() != faces {
            return Err(format!("custom normals: {} sharp face tags for {faces} faces", self.sharp_faces.len()));
        }
        Ok(())
    }

    /// `normals_calc_faces`.
    fn face_normals(&self) -> Vec<V3> {
        self.offsets
            .windows(2)
            .map(|w| newell_normal(self.positions, &self.corner_verts[w[0] as usize..w[1] as usize]))
            .collect()
    }

    /// Walk the fans with `sharp_edges` in place of the mesh's own tags.
    fn for_each_fan(&self, face_normals: &[V3], sharp_edges: &[bool], visit: impl FnMut(&[usize], &Space)) {
        let tags = SharpTags { corner_edges: self.corner_edges, edges: sharp_edges, faces: self.sharp_faces };
        for_each_fan(self.positions, self.corner_verts, self.offsets, face_normals, Some(&tags), HALF_PI, visit);
    }

    /// The corner before `corner` in its face.
    fn corner_prev(&self, corner: usize) -> usize {
        let next_face = self.offsets.partition_point(|&start| start as usize <= corner);
        let start = self.offsets[next_face - 1] as usize;
        if corner == start { self.offsets[next_face] as usize - 1 } else { corner - 1 }
    }

    /// The edge that Blender tags to separate `corner` from `previous`, its
    /// neighbour in the fan: the edge they share, or the edge that starts at
    /// `corner` when `previous` does not start the edge that ends there.
    fn edge_between(&self, previous: usize, corner: usize) -> usize {
        let shared = self.corner_edges[previous];
        let edge = if shared == self.corner_edges[self.corner_prev(corner)] { shared } else { self.corner_edges[corner] };
        edge as usize
    }

    /// Tag the edges that split `fan` where its normals differ too much.
    fn tag_sharp_edges(&self, fan: &[usize], normals: &[V3], sharp_edges: &mut [bool]) {
        let last = fan[fan.len() - 1];
        // Each corner is compared with the first one of its new fan, not with its
        // neighbour, so that small differences do not add up.
        let mut reference = normals[last];
        let mut previous = last;
        for &corner in fan.iter().rev().skip(1) {
            if dot(reference, normals[corner]) < TRIGO_THRESHOLD {
                sharp_edges[self.edge_between(previous, corner)] = true;
                reference = normals[corner];
            }
            previous = corner;
        }
        // The two ends of the fan. Blender does this for an open fan too, where the
        // ends share no edge: the last corner is then cut off although it matches.
        if fan.len() > 1 && dot(reference, normals[last]) < TRIGO_THRESHOLD {
            sharp_edges[self.edge_between(previous, last)] = true;
        }
    }
}

/// `normal_calc_ngon`: Newell's sum; +Z for a degenerate face.
fn newell_normal(positions: &[V3], face: &[u32]) -> V3 {
    let mut sum = [0.0f32; 3];
    let mut prev = positions[face[face.len() - 1] as usize];
    for &vert in face {
        let cur = positions[vert as usize];
        sum[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
        sum[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
        sum[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
        prev = cur;
    }
    // `normalize_v3` multiplies by the reciprocal, `math::normalize` divides.
    let len_sq = dot(sum, sum);
    if len_sq > 1.0e-35 { scale(sum, 1.0 / len_sq.sqrt()) } else { [0.0, 0.0, 1.0] }
}

/// The normal of a fan: its corners' average data (integer division), decoded.
fn fan_normal(fan: &[usize], space: &Space, custom: &[[i16; 2]]) -> V3 {
    let average = |axis: usize| {
        let sum: i32 = fan.iter().map(|&corner| i32::from(custom[corner][axis])).sum();
        (sum / fan.len() as i32) as i16
    };
    data_to_normal(space, [average(0), average(1)])
}

/// `Mesh.normals_split_custom_set(corner_normals)`. As in Blender, each component
/// is first clamped to -1..1 (the range of the Python argument), then the normals
/// are normalized: a longer normal can change its direction. A zero (or NaN) normal means the normal that the
/// corner has now: the default one, or the one of `existing`, the mesh's
/// `custom_normal` data before the call. Existing sharp edges stay sharp.
/// Errors on counts or indices that do not fit the mesh.
pub fn encode_corner_normals(
    mesh: &CornerMesh,
    existing: Option<&[[i16; 2]]>,
    corner_normals: &[[f32; 3]],
) -> Result<CornerNormals, String> {
    mesh.validate(corner_normals.len())?;
    let corners = corner_normals.len();
    if let Some(existing) = existing.filter(|data| data.len() != corners) {
        return Err(format!("custom normals: {} existing values for {corners} corners", existing.len()));
    }
    let mut data = existing.map_or_else(|| vec![[0i16; 2]; corners], <[_]>::to_vec);
    let mut normals: Vec<V3> = corner_normals.iter().map(|n| normalize(n.map(|c| c.clamp(-1.0, 1.0)))).collect();
    let mut sharp_edges = mesh.sharp_edges.to_vec();
    let face_normals = mesh.face_normals();
    mesh.for_each_fan(&face_normals, mesh.sharp_edges, |fan, space| {
        let current = fan_normal(fan, space, &data);
        for &corner in fan {
            if normals[corner] == [0.0; 3] {
                normals[corner] = current;
            }
        }
        mesh.tag_sharp_edges(fan, &normals, &mut sharp_edges);
    });
    mesh.for_each_fan(&face_normals, &sharp_edges, |fan, space| {
        let custom = if let &[corner] = fan {
            normals[corner]
        } else {
            let sum = fan.iter().fold([0.0f32; 3], |sum, &corner| add(sum, normals[corner]));
            scale(sum, 1.0 / fan.len() as f32)
        };
        let value = normal_to_data(space, custom, HALF_PI);
        for &corner in fan {
            data[corner] = value;
        }
    });
    Ok(CornerNormals { data, sharp_edges })
}

/// `Mesh.corner_normals` of a mesh that has `INT16_2D` `custom_normal` data.
/// (Without the attribute Blender takes another path when all edges and faces
/// are smooth: the vertex normals. This function does not cover that.)
/// Errors like [`encode_corner_normals`].
pub fn decode_mesh_normals(mesh: &CornerMesh, custom: &[[i16; 2]]) -> Result<Vec<[f32; 3]>, String> {
    mesh.validate(custom.len())?;
    let mut out = vec![[0.0f32; 3]; custom.len()];
    mesh.for_each_fan(&mesh.face_normals(), mesh.sharp_edges, |fan, space| {
        let normal = fan_normal(fan, space, custom);
        for &corner in fan {
            out[corner] = normal;
        }
    });
    Ok(out)
}

/// `Vector.normalized()` of `mathutils` for three components: the squared
/// length is a double sum from the last component to the first, its root is
/// rounded to a float, and the components are multiplied by the float
/// reciprocal. A tiny or NaN vector becomes zero.
pub fn vector_normalized(v: [f32; 3]) -> [f32; 3] {
    let len_sq = v.iter().rev().fold(0.0f64, |sum, &c| sum + f64::from(c) * f64::from(c));
    if len_sq > 1.0e-35 { scale(v, 1.0 / len_sq.sqrt() as f32) } else { [0.0; 3] }
}

#[cfg(test)]
mod tests;
