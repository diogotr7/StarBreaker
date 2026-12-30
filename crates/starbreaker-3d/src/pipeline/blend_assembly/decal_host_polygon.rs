//! Polygon helpers for the decal host split (`decal_host_split`).
//!
//! - [`newell_normal`], [`face_size`], [`plane_basis`]: a polygon's plane, as Blender's
//!   `face.normal`, the largest distance from the first corner, and `Vector.orthogonal`.
//! - [`face_diameter`]: the largest corner-to-corner distance (the split's
//!   plane band; it does not depend on the corner order, WOR-2548).
//! - [`blend_vertex`]: appends a vertex to a [`Mesh`] as a weighted blend of
//!   existing vertices (every per-vertex attribute: UV sets, normal, tangent,
//!   colour, skin, morph deltas), as `bmesh` interpolates a cut corner.
//! - [`triangulate`]: ear clipping of a planar polygon (a cut part may be concave).

use std::collections::HashMap;

use crate::mesh_rig::MAX_INFLUENCES;
use crate::types::Mesh;

pub(crate) type Vec3 = [f64; 3];

pub(crate) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

pub(crate) fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub(super) fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// The unit normal of a polygon (Newell), or zero for a degenerate one.
pub(super) fn newell_normal(points: &[Vec3]) -> Vec3 {
    let mut n = [0.0; 3];
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let len = length(n);
    if len == 0.0 { n } else { scale(n, 1.0 / len) }
}

/// The largest distance of a corner from the first corner.
pub(super) fn face_size(points: &[Vec3]) -> f64 {
    points.iter().map(|&p| length(sub(p, points[0]))).fold(0.0, f64::max)
}

/// The largest distance between two corners: unlike [`face_size`] it does not
/// depend on which corner comes first, and a part cut from a face is never
/// larger than the face (WOR-2548).
pub(super) fn face_diameter(points: &[Vec3]) -> f64 {
    points.iter().map(|&a| points.iter().map(|&b| length(sub(a, b))).fold(0.0, f64::max)).fold(0.0, f64::max)
}

/// Two unit axes of the plane with unit normal `n`, (u, v) with v = n x u
/// (Blender's `Vector.orthogonal` for u).
pub(super) fn plane_basis(n: Vec3) -> (Vec3, Vec3) {
    let axis = (0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap_or(2);
    let u = match axis {
        0 => [-n[1] - n[2], n[0], n[0]],
        1 => [n[1], -n[0] - n[2], n[1]],
        _ => [n[2], n[2], -n[0] - n[1]],
    };
    let u = scale(u, 1.0 / length(u));
    (u, cross(n, u))
}

/// Append a vertex that blends `weights` (vertex, weight) of existing vertices
/// at `position`. UV sets, colours and morph deltas are blended linearly;
/// normals and tangent axes are blended and normalised (the tangent's sign is
/// the heaviest vertex's); skin weights are merged per joint, the strongest
/// [`MAX_INFLUENCES`] kept and normalised.
pub(crate) fn blend_vertex(mesh: &mut Mesh, weights: &[(u32, f64)], position: Vec3) -> u32 {
    let index = mesh.positions.len() as u32;
    mesh.positions.push(position.map(|c| c as f32));
    let blend2 = |values: &[[f32; 2]]| {
        [0, 1].map(|axis| weights.iter().map(|&(v, w)| w * values[v as usize][axis] as f64).sum::<f64>() as f32)
    };
    let blend3 = |values: &[[f32; 3]]| {
        [0, 1, 2].map(|axis| weights.iter().map(|&(v, w)| w * values[v as usize][axis] as f64).sum::<f64>())
    };
    let unit = |v: Vec3| {
        let len = length(v);
        (if len == 0.0 { v } else { scale(v, 1.0 / len) }).map(|c| c as f32)
    };
    if let Some(uvs) = mesh.uvs.as_mut() {
        let uv = blend2(uvs);
        uvs.push(uv);
    }
    if let Some(uvs) = mesh.secondary_uvs.as_mut() {
        let uv = blend2(uvs);
        uvs.push(uv);
    }
    if let Some(normals) = mesh.normals.as_mut() {
        let normal = unit(blend3(normals));
        normals.push(normal);
    }
    let heaviest = weights.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |&(v, _)| v as usize);
    if let Some(tangents) = mesh.tangents.as_mut() {
        let axis = [0, 1, 2].map(|k| weights.iter().map(|&(v, w)| w * tangents[v as usize][k] as f64).sum::<f64>());
        let [x, y, z] = unit(axis);
        let sign = tangents[heaviest][3];
        tangents.push([x, y, z, sign]);
    }
    if let Some(colors) = mesh.colors.as_mut() {
        let color = [0, 1, 2, 3]
            .map(|k| weights.iter().map(|&(v, w)| w * colors[v as usize][k] as f64).sum::<f64>().round() as u8);
        colors.push(color);
    }
    if let Some(skin) = mesh.skin.as_mut() {
        let mut per_joint: HashMap<u16, f64> = HashMap::new();
        for &(v, w) in weights {
            for k in 0..MAX_INFLUENCES {
                let influence = skin.weights[v as usize][k] as f64 * w;
                if influence > 0.0 {
                    *per_joint.entry(skin.joints[v as usize][k]).or_default() += influence;
                }
            }
        }
        let mut ranked = per_joint.into_iter().collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked.truncate(MAX_INFLUENCES);
        let total = ranked.iter().map(|&(_, w)| w).sum::<f64>();
        let (mut joints, mut joint_weights) = ([0u16; MAX_INFLUENCES], [0f32; MAX_INFLUENCES]);
        for (k, &(joint, w)) in ranked.iter().enumerate() {
            joints[k] = joint;
            joint_weights[k] = (w / total) as f32;
        }
        skin.joints.push(joints);
        skin.weights.push(joint_weights);
    }
    for target in &mut mesh.morph_targets {
        let delta = blend3(&target.position_deltas).map(|c| c as f32);
        target.position_deltas.push(delta);
        if let Some(normal_deltas) = target.normal_deltas.as_mut() {
            let delta = blend3(normal_deltas).map(|c| c as f32);
            normal_deltas.push(delta);
        }
    }
    index
}

/// Triangles (vertex triples, in the polygon's winding) of a planar polygon,
/// by ear clipping in its own plane. A corner on a straight line (a cut
/// corner of a neighbour) is never an ear tip, so no triangle has zero area
/// while another ear is left.
pub(super) fn triangulate(polygon: &[u32], positions: &[[f32; 3]]) -> Vec<[u32; 3]> {
    if polygon.len() == 3 {
        return vec![[polygon[0], polygon[1], polygon[2]]];
    }
    let points = polygon.iter().map(|&v| positions[v as usize].map(f64::from)).collect::<Vec<_>>();
    let (u, v) = plane_basis(newell_normal(&points));
    let flat = points.iter().map(|&p| [dot(p, u), dot(p, v)]).collect::<Vec<_>>();
    let area2 = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut left = (0..polygon.len()).collect::<Vec<_>>();
    let mut triangles = Vec::with_capacity(polygon.len() - 2);
    while left.len() > 3 {
        let n = left.len();
        // An ear's shape: twice its area over the sum of its squared sides (0 for a
        // sliver), or `None` when it is reflex or holds another corner.
        let ear_shape = |i: usize| {
            let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
            let area = area2(flat[a], flat[b], flat[c]);
            if area <= 0.0 {
                return None;
            }
            let holds_corner = left.iter().any(|&k| {
                k != a && k != b && k != c && {
                    let p = flat[k];
                    area2(flat[a], flat[b], p) >= 0.0 && area2(flat[b], flat[c], p) >= 0.0 && area2(flat[c], flat[a], p) >= 0.0
                }
            });
            let side2 = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
            (!holds_corner).then(|| area / (side2(flat[a], flat[b]) + side2(flat[b], flat[c]) + side2(flat[c], flat[a])))
        };
        // The best-shaped ear first, so a corner on a straight side (a split point
        // of a neighbour's cut) becomes a corner of a full triangle, not a sliver
        // tip whose rounding noise can flip it. A degenerate remainder (no ear:
        // all corners in line) is fanned.
        let tip = (0..n)
            .filter_map(|i| ear_shape(i).map(|shape| (i, shape)))
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .map_or(1, |(i, _)| i);
        let (a, b, c) = (left[(tip + n - 1) % n], left[tip], left[(tip + 1) % n]);
        triangles.push([polygon[a], polygon[b], polygon[c]]);
        left.remove(tip);
    }
    triangles.push([polygon[left[0]], polygon[left[1]], polygon[left[2]]]);
    triangles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_concave_polygon_triangulates_inside_itself() {
        // An L shape with a corner on a straight edge (index 1).
        let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
        let polygon = (0..7).collect::<Vec<u32>>();
        let triangles = triangulate(&polygon, &positions);
        assert_eq!(triangles.len(), 5);
        let area = |t: &[u32; 3]| {
            let p = t.map(|v| positions[v as usize].map(f64::from));
            cross(sub(p[1], p[0]), sub(p[2], p[0]))[2] / 2.0
        };
        assert!(triangles.iter().all(|t| area(t) > 0.0), "{triangles:?}");
        assert!((triangles.iter().map(area).sum::<f64>() - 3.0).abs() < 1e-12);
    }

    #[test]
    fn a_blended_vertex_merges_skin_per_joint() {
        let mut mesh = crate::types::Mesh {
            positions: vec![[0.0; 3], [1.0, 0.0, 0.0]],
            indices: Vec::new(),
            uvs: Some(vec![[0.0, 0.0], [1.0, 1.0]]),
            secondary_uvs: None,
            normals: Some(vec![[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]),
            tangents: None,
            colors: Some(vec![[0, 0, 0, 0], [255, 255, 255, 255]]),
            submeshes: Vec::new(),
            model_min: [0.0; 3],
            model_max: [0.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [0.0; 3],
            skin: Some(crate::mesh_rig::Skin {
                joint_names: vec!["a".into(), "b".into(), "c".into()],
                joints: vec![[0, 1, 0, 0, 0, 0, 0, 0], [1, 2, 0, 0, 0, 0, 0, 0]],
                weights: vec![[0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], [0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]],
            }),
            morph_targets: Vec::new(),
        };
        let v = blend_vertex(&mut mesh, &[(0, 0.5), (1, 0.5)], [0.5, 0.0, 0.0]) as usize;
        assert_eq!(mesh.positions[v], [0.5, 0.0, 0.0]);
        assert_eq!(mesh.uvs.as_ref().unwrap()[v], [0.5, 0.5]);
        let n = mesh.normals.as_ref().unwrap()[v];
        assert!((n[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6 && (n[2] - n[0]).abs() < 1e-6);
        assert_eq!(mesh.colors.as_ref().unwrap()[v], [128; 4]);
        let skin = mesh.skin.as_ref().unwrap();
        assert_eq!(skin.joints[v][..3], [1, 0, 2]);
        assert_eq!(skin.weights[v][..3], [0.5, 0.25, 0.25]);
    }
}
