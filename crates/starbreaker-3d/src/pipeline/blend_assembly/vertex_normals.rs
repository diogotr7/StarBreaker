//! The vertex normals Blender gives a mesh. The decal offset (a Displace
//! modifier along the normal) moves each vertex along its own, so a card whose
//! corners sit on bevels rises less than a flat one (WOR-3874).
//!
//! - [`vertex_normals`]: one for each vertex, from the faces and not from the
//!   custom normals, which the modifier does not read.

use super::decal_host_polygon::{add, dot, length, newell_normal, scale, sub, Vec3};
use super::decal_sheets::corners;
use crate::types::Mesh;

/// The unit normal of each vertex: the normals of its faces, each weighted by the
/// angle the face has there. Zero for a vertex of no face with an area.
pub(super) fn vertex_normals(mesh: &Mesh) -> Vec<Vec3> {
    let mut normals = vec![[0.0; 3]; mesh.positions.len()];
    for face in 0..mesh.indices.len() / 3 {
        let points = corners(mesh, face);
        let normal = newell_normal(&points);
        for k in 0..3 {
            let (a, b) = (sub(points[(k + 1) % 3], points[k]), sub(points[(k + 2) % 3], points[k]));
            let lengths = length(a) * length(b);
            if lengths > 0.0 {
                let angle = (dot(a, b) / lengths).clamp(-1.0, 1.0).acos();
                let sum = &mut normals[mesh.indices[face * 3 + k] as usize];
                *sum = add(*sum, scale(normal, angle));
            }
        }
    }
    for normal in &mut normals {
        let size = length(*normal);
        if size > 0.0 {
            *normal = scale(*normal, 1.0 / size);
        }
    }
    normals
}
