//! Decal faces whose vertex normals point into the surface under them
//! (WOR-3557).
//!
//! Some game meshes store a mirrored decal with the handedness bit of its
//! tangent frame unmirrored: tangent and bitangent follow the UVs, but the
//! normal (`tangent x bitangent * bit`) points against the winding. The decal
//! is drawn from its winding side, so a renderer that shades with the vertex
//! normal lights it from behind and it goes dark.
//!
//! - [`turn_backward_decal_normals`]: the step for a loaded mesh and its
//!   resolved materials (`pipeline::entity_export::load_single_mesh_with`).
//!
//! Only decal submeshes ([`SubMaterial::is_decal`]) are changed, and only a
//! face with all three normals against it. A face that shares a vertex with a
//! face that stays as it is also stays: to turn the shared normal would break
//! the other face, and to turn only some corners would leave a normal that
//! swings through the surface. A face without area has no side and does not
//! hold a vertex back.

use crate::mtl::{MtlFile, SubMaterial};
use crate::types::Mesh;

/// Twice the area vector of a face, on the side of its corner order; `None` for
/// a face without area.
pub(crate) fn area_vector(positions: &[[f32; 3]], tri: &[u32]) -> Option<[f32; 3]> {
    let [a, b, c] = [0, 1, 2].map(|k| positions[tri[k] as usize]);
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    (n != [0.0; 3]).then_some(n)
}

/// Whether all three vertex normals of a face point against its corner order.
/// The indices must be in range.
pub(crate) fn against_normals(positions: &[[f32; 3]], normals: &[[f32; 3]], tri: &[u32]) -> bool {
    area_vector(positions, tri).is_some_and(|f| {
        tri.iter().all(|&i| {
            let n = normals[i as usize];
            n[0] * f[0] + n[1] * f[1] + n[2] * f[2] < 0.0
        })
    })
}

/// Turn the normals of the backward decal faces (see the module docs), with
/// the bitangent sign of their tangents, so the bitangent keeps its direction.
/// Without materials nothing changes. Returns the number of faces turned.
pub fn turn_backward_decal_normals(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    let (Some(mtl), Some(normals)) = (materials, mesh.normals.as_mut()) else { return 0 };
    let positions = &mesh.positions;
    let backward = |tri: &[u32]| against_normals(positions, normals, tri);
    // Every drawn face with a side, and whether its normals turn.
    let mut faces: Vec<(&[u32], bool)> = Vec::new();
    for submesh in &mesh.submeshes {
        let decal = mtl.materials.get(submesh.material_id as usize).is_some_and(SubMaterial::is_decal);
        let start = (submesh.first_index as usize).min(mesh.indices.len());
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        let sided = mesh.indices[start..end]
            .chunks_exact(3)
            .filter(|tri| tri.iter().all(|&i| (i as usize) < positions.len().min(normals.len())))
            .filter(|tri| area_vector(positions, tri).is_some());
        faces.extend(sided.map(|tri| (tri, decal && backward(tri))));
    }
    if !faces.iter().any(|&(_, turn)| turn) {
        return 0;
    }
    let mut held = vec![false; positions.len()];
    for (tri, _) in faces.iter().filter(|(_, turn)| !turn) {
        tri.iter().for_each(|&i| held[i as usize] = true);
    }
    // A face that stays holds its own vertices too, until nothing changes.
    let mut changed = true;
    while changed {
        changed = false;
        for (tri, turn) in &mut faces {
            if *turn && tri.iter().any(|&i| held[i as usize]) {
                *turn = false;
                tri.iter().for_each(|&i| held[i as usize] = true);
                changed = true;
            }
        }
    }
    let mut turned = vec![false; positions.len()];
    let mut count = 0;
    for (tri, _) in faces.iter().filter(|(_, turn)| *turn) {
        tri.iter().for_each(|&i| turned[i as usize] = true);
        count += 1;
    }
    for vertex in (0..turned.len()).filter(|&v| turned[v]) {
        normals[vertex] = normals[vertex].map(|x| -x);
        if let Some(tangent) = mesh.tangents.as_mut().and_then(|t| t.get_mut(vertex)) {
            tangent[3] = -tangent[3];
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SubMesh;

    const UP: [f32; 3] = [0.0, 0.0, 1.0];
    const DOWN: [f32; 3] = [0.0, 0.0, -1.0];

    /// A flat strip of vertices with these normals: vertex `i` is at
    /// `(i / 2, i % 2)`, so `(i, i + 2, i + 1)` of an even `i` faces up.
    fn mesh(normals: Vec<[f32; 3]>, submeshes: &[&[u32]]) -> Mesh {
        let count = normals.len();
        let mut indices = Vec::new();
        let submeshes = submeshes.iter().enumerate().map(|(material, faces)| {
            let first_index = indices.len() as u32;
            indices.extend_from_slice(faces);
            SubMesh {
                zone: None,
                material_name: None,
                material_id: material as u32,
                source_material_id: None,
                first_index,
                num_indices: faces.len() as u32,
                first_vertex: 0,
                num_vertices: count as u32,
                node_parent_index: 0,
            }
        }).collect();
        Mesh {
            positions: (0..count).map(|i| [(i / 2) as f32, (i % 2) as f32, 0.0]).collect(),
            indices,
            uvs: None,
            secondary_uvs: None,
            normals: Some(normals),
            tangents: Some(vec![[1.0, 0.0, 0.0, 1.0]; count]),
            colors: None,
            submeshes,
            model_min: [0.0; 3],
            model_max: [1.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [1.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    /// Material 0 is a decal, material 1 a hull.
    fn materials() -> MtlFile {
        let xml = r#"<Material><SubMaterials><Material Name="a" Shader="MeshDecal"/><Material Name="b" Shader="HardSurface"/></SubMaterials></Material>"#;
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    fn run(mesh: &mut Mesh) -> usize {
        turn_backward_decal_normals(mesh, Some(&materials()))
    }

    /// Two backward faces that share an edge both turn, with the sign of
    /// their tangents; the forward face on its own vertices does not.
    #[test]
    fn turns_a_decal_that_points_into_the_hull() {
        let mut mesh = mesh(vec![DOWN, DOWN, DOWN, DOWN, UP, UP, UP], &[&[0, 2, 1, 1, 2, 3, 4, 6, 5]]);
        assert_eq!(run(&mut mesh), 2);
        assert_eq!(mesh.normals.unwrap(), vec![UP; 7]);
        let signs: Vec<f32> = mesh.tangents.unwrap().iter().map(|t| t[3]).collect();
        assert_eq!(signs, [-1.0, -1.0, -1.0, -1.0, 1.0, 1.0, 1.0]);
    }

    /// A hull face, a face with one normal on its side, and a mesh without
    /// materials stay.
    #[test]
    fn changes_only_decals_with_all_normals_backward() {
        let hull = mesh(vec![DOWN; 3], &[&[], &[0, 2, 1]]);
        let mixed = mesh(vec![DOWN, DOWN, UP], &[&[0, 2, 1]]);
        for before in [hull, mixed] {
            let mut after = before.clone();
            assert_eq!(run(&mut after), 0);
            assert_eq!(after.normals, before.normals);
        }
        assert_eq!(turn_backward_decal_normals(&mut mesh(vec![DOWN; 3], &[&[0, 2, 1]]), None), 0);
    }

    /// Vertex 2 also belongs to a hull face that is right (it faces down), so
    /// the backward face there stays, and so does its neighbour.
    #[test]
    fn a_vertex_of_a_right_face_holds_its_neighbours() {
        let mut held = mesh(vec![DOWN; 6], &[&[1, 2, 3, 0, 2, 1], &[2, 3, 4]]);
        assert_eq!(run(&mut held), 0);
        assert_eq!(held.normals.unwrap(), vec![DOWN; 6]);
        // The same without area: it has no side, so it holds nothing.
        let mut free = mesh(vec![DOWN; 6], &[&[0, 2, 1], &[2, 2, 4]]);
        assert_eq!(run(&mut free), 1);
    }
}
