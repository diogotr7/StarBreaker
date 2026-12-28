//! New vertices for a triangle that is cut into smaller ones (WOR-4315).
//!
//! - [`PartVertices`]: makes the vertices of the parts of one triangle of a
//!   [`Mesh`]. A corner of the triangle keeps its own vertex; any other place
//!   gets one new vertex at the end of every vertex stream, with the values
//!   that the triangle has there. So the parts look as the triangle did.
//! - [`can_add_vertices`]: whether a mesh can take new vertices.

use std::collections::HashMap;

use crate::types::Mesh;

/// Whether every vertex stream of `mesh` has one value per position, so that a
/// value at the end of each belongs to the same new vertex. A mesh with morph
/// targets does not take new vertices.
pub(crate) fn can_add_vertices(mesh: &Mesh) -> bool {
    let vertices = mesh.positions.len();
    let lines_up = |stream: Option<usize>| stream.is_none_or(|len| len == vertices);
    mesh.morph_targets.is_empty()
        && lines_up(mesh.uvs.as_ref().map(Vec::len))
        && lines_up(mesh.secondary_uvs.as_ref().map(Vec::len))
        && lines_up(mesh.normals.as_ref().map(Vec::len))
        && lines_up(mesh.tangents.as_ref().map(Vec::len))
        && lines_up(mesh.colors.as_ref().map(Vec::len))
        && lines_up(mesh.skin.as_ref().map(|s| s.joints.len()))
        && lines_up(mesh.skin.as_ref().map(|s| s.weights.len()))
}

/// The vertices of the parts of one triangle.
pub(crate) struct PartVertices {
    corners: [u32; 3],
    /// The new vertex at each place, by the bits of its weights.
    made: HashMap<[u32; 3], u32>,
}

impl PartVertices {
    /// For the triangle on the vertices `corners`, which move together (the
    /// same skin influences).
    pub(crate) fn new(corners: [u32; 3]) -> Self {
        Self { corners, made: HashMap::new() }
    }

    /// The vertex at the place with these weights on the three corners. The
    /// mesh must take new vertices ([`can_add_vertices`]).
    pub(crate) fn at(&mut self, mesh: &mut Mesh, weights: [f64; 3]) -> u32 {
        if let Some(corner) = weights.iter().position(|&w| w == 1.0) {
            return self.corners[corner];
        }
        let corners = self.corners;
        *self.made.entry(weights.map(|w| (w as f32).to_bits())).or_insert_with(|| add_vertex(mesh, corners, weights))
    }
}

fn add_vertex(mesh: &mut Mesh, corners: [u32; 3], weights: [f64; 3]) -> u32 {
    let corners = corners.map(|c| c as usize);
    // No `..`: a new vertex stream must be handled here.
    let Mesh {
        positions,
        indices: _,
        uvs,
        secondary_uvs,
        normals,
        tangents,
        colors,
        submeshes: _,
        model_min: _,
        model_max: _,
        scaling_min: _,
        scaling_max: _,
        skin,
        morph_targets: _,
    } = mesh;
    let vertex = positions.len() as u32;
    positions.push(blend(corners.map(|c| positions[c]), weights));
    for stream in [uvs, secondary_uvs].into_iter().flatten() {
        stream.push(blend(corners.map(|c| stream[c]), weights));
    }
    if let Some(normals) = normals {
        normals.push(direction(blend(corners.map(|c| normals[c]), weights)));
    }
    if let Some(tangents) = tangents {
        let [x, y, z, _] = blend(corners.map(|c| tangents[c]), weights);
        let [x, y, z] = direction([x, y, z]);
        // The fourth value is a sign: that of the nearest corner.
        let nearest = (0..3).max_by(|&a, &b| weights[a].total_cmp(&weights[b])).unwrap_or(0);
        tangents.push([x, y, z, tangents[corners[nearest]][3]]);
    }
    if let Some(colors) = colors {
        let color = blend(corners.map(|c| colors[c].map(f32::from)), weights);
        colors.push(color.map(|x| x.round() as u8));
    }
    if let Some(skin) = skin {
        skin.joints.push(skin.joints[corners[0]]);
        skin.weights.push(skin.weights[corners[0]]);
    }
    vertex
}

fn blend<const N: usize>(values: [[f32; N]; 3], weights: [f64; 3]) -> [f32; N] {
    std::array::from_fn(|k| (0..3).map(|c| weights[c] * f64::from(values[c][k])).sum::<f64>() as f32)
}

/// `v` with length 1; a vector without length stays.
fn direction(v: [f32; 3]) -> [f32; 3] {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length > 0.0 { v.map(|x| x / length) } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_rig::{MorphTarget, Skin};

    fn mesh() -> Mesh {
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]],
            indices: vec![0, 1, 2],
            uvs: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            secondary_uvs: Some(vec![[2.0, 2.0], [4.0, 2.0], [2.0, 6.0]]),
            normals: Some(vec![[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]),
            tangents: Some(vec![[0.0, 1.0, 0.0, 1.0], [0.0, 1.0, 0.0, -1.0], [0.0, 1.0, 0.0, 1.0]]),
            colors: Some(vec![[0, 0, 0, 255], [200, 0, 0, 255], [0, 100, 0, 255]]),
            submeshes: Vec::new(),
            model_min: [0.0; 3],
            model_max: [4.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [4.0; 3],
            skin: Some(Skin::rigid("bone", 3)),
            morph_targets: Vec::new(),
        }
    }

    #[test]
    fn a_new_vertex_has_the_values_of_the_triangle_there() {
        let mut mesh = mesh();
        let mut parts = PartVertices::new([0, 1, 2]);
        assert_eq!(parts.at(&mut mesh, [0.0, 1.0, 0.0]), 1, "a corner keeps its vertex");
        assert_eq!(parts.at(&mut mesh, [0.5, 0.5, 0.0]), 3);
        assert_eq!(parts.at(&mut mesh, [0.25, 0.25, 0.5]), 4);
        assert_eq!(parts.at(&mut mesh, [0.5, 0.5, 0.0]), 3, "one vertex for one place");
        assert!(can_add_vertices(&mesh), "every stream grows");
        assert_eq!(mesh.positions[3..], [[2.0, 0.0, 0.0], [1.0, 2.0, 0.0]]);
        assert_eq!(mesh.uvs.unwrap()[3..], [[0.5, 0.0], [0.25, 0.5]]);
        assert_eq!(mesh.secondary_uvs.unwrap()[3..], [[3.0, 2.0], [2.5, 4.0]]);
        assert_eq!(mesh.colors.unwrap()[3..], [[100, 0, 0, 255], [50, 50, 0, 255]]);
        let half = 0.5f32.sqrt();
        assert!(mesh.normals.unwrap()[3].iter().zip([half, 0.0, half]).all(|(a, b)| (a - b).abs() < 1e-6));
        assert_eq!(mesh.tangents.unwrap()[4], [0.0, 1.0, 0.0, 1.0]);
        let skin = mesh.skin.unwrap();
        assert_eq!((skin.joints[4], skin.weights[4]), (skin.joints[0], skin.weights[0]));
    }

    #[test]
    fn streams_that_do_not_line_up_take_no_vertex() {
        let mut short = mesh();
        short.colors.as_mut().unwrap().pop();
        assert!(!can_add_vertices(&short));
        let mut morphs = mesh();
        morphs.morph_targets = vec![MorphTarget { name: "smile".into(), position_deltas: vec![[0.0; 3]; 3], normal_deltas: None }];
        assert!(!can_add_vertices(&morphs));
    }
}
