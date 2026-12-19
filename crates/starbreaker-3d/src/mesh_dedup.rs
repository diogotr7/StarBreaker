//! Coincident duplicate triangles on opaque materials (WOR-2278, WOR-2305).
//!
//! Some game meshes store a surface twice: a second copy of a submesh's
//! triangles on its own vertices (the left hand of the male body `.skinm`).
//! On an opaque material the game draws both copies to the same pixels, so
//! the twin is invisible in game; a path tracer hits the twin with its
//! shadow and SSS rays and shades the part darker. On a blended material
//! (the engine's pass blend state, [`SubMaterial::draws_blended`]) both
//! copies draw and the surface is denser, so the copy stays.
//!
//! - [`drop_opaque_coincident_triangles`]: the drop for a loaded mesh and its
//!   resolved materials (`pipeline::entity_export::load_single_mesh`).
//! - [`drop_coincident_triangles`]: the drop on the submeshes a predicate
//!   allows.
//!
//! A triangle is a copy when an earlier triangle of the same submesh has the
//! same three vertices in the same cyclic order. Two vertices are the same
//! when their position, UVs, normal, vertex colour (wear / dirt / tint blend
//! on ships) and skin influences (joint and weight of each nonzero weight)
//! hold the same bits; the tangent frame is not
//! compared (the copies of the male body's hand differ in tangent bits). A
//! reversed-winding twin (a back face) is a different triangle and stays.
//! Vertices are kept, so vertex indices still line up with the file's
//! streams (the character rig reshapes by vertex index); submesh index
//! ranges shift to the compacted index buffer.

use std::collections::{HashMap, HashSet};

use crate::mtl::{MtlFile, SubMaterial};
use crate::types::{Mesh, SubMesh};

/// Drop the coincident copies (see the module docs) in the submeshes whose
/// resolved material ([`crate::material_slots`]) draws opaque. Without
/// materials nothing is dropped. Returns the number of triangles dropped.
pub fn drop_opaque_coincident_triangles(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    let Some(mtl) = materials else { return 0 };
    let opaque = |s: &SubMesh| mtl.materials.get(s.material_id as usize).is_some_and(|m: &SubMaterial| !m.draws_blended());
    drop_coincident_triangles(mesh, opaque)
}

/// Drop each triangle that repeats an earlier triangle of its submesh, in the
/// submeshes `droppable` allows, shift the submesh index ranges, and return
/// the number of triangles dropped.
pub fn drop_coincident_triangles(mesh: &mut Mesh, droppable: impl Fn(&SubMesh) -> bool) -> usize {
    if !mesh.submeshes.iter().any(&droppable) {
        return 0;
    }
    let ids = vertex_ids(mesh);
    let indices = &mesh.indices;
    let mut dropped = vec![false; indices.len()];
    let mut count = 0;
    for submesh in mesh.submeshes.iter().filter(|s| droppable(s)) {
        let start = (submesh.first_index as usize).min(indices.len());
        let end = (start + submesh.num_indices as usize).min(indices.len());
        let mut seen = HashSet::new();
        for (t, tri) in indices[start..end].chunks_exact(3).enumerate() {
            let id = |i: u32| ids.get(i as usize).copied();
            let (Some(a), Some(b), Some(c)) = (id(tri[0]), id(tri[1]), id(tri[2])) else { continue };
            // Rotate the smallest id first: same cyclic order, same key.
            let key = if a <= b && a <= c { [a, b, c] } else if b <= c { [b, c, a] } else { [c, a, b] };
            if !seen.insert(key) {
                let at = start + 3 * t;
                dropped[at..at + 3].fill(true);
                count += 1;
            }
        }
    }
    if count == 0 {
        return 0;
    }
    // removed_before[i]: dropped index slots before slot i.
    let mut removed_before = Vec::with_capacity(dropped.len() + 1);
    let mut removed = 0u32;
    for &d in &dropped {
        removed_before.push(removed);
        removed += d as u32;
    }
    removed_before.push(removed);
    for submesh in &mut mesh.submeshes {
        let start = (submesh.first_index as usize).min(dropped.len());
        let end = (start + submesh.num_indices as usize).min(dropped.len());
        submesh.num_indices -= removed_before[end] - removed_before[start];
        submesh.first_index -= removed_before[start];
    }
    let mut slot = 0;
    mesh.indices.retain(|_| {
        slot += 1;
        !dropped[slot - 1]
    });
    count
}

/// One id per vertex; vertices share an id exactly when their position,
/// UVs, normal, vertex colour and nonzero skin influences hold the same bits.
fn vertex_ids(mesh: &Mesh) -> Vec<u32> {
    let mut table: HashMap<Vec<u32>, u32> = HashMap::with_capacity(mesh.positions.len());
    let mut key = Vec::new();
    fn bits(v: &[f32]) -> impl Iterator<Item = u32> + '_ {
        v.iter().map(|f| f.to_bits())
    }
    (0..mesh.positions.len())
        .map(|v| {
            key.clear();
            key.extend(bits(&mesh.positions[v]));
            for stream in [&mesh.uvs, &mesh.secondary_uvs] {
                match stream.as_ref().and_then(|s| s.get(v)) {
                    Some(uv) => key.extend(bits(uv)),
                    None => key.push(u32::MAX),
                }
            }
            if let Some(n) = mesh.normals.as_ref().and_then(|n| n.get(v)) {
                key.extend(bits(n));
            }
            if let Some(c) = mesh.colors.as_ref().and_then(|c| c.get(v)) {
                key.push(u32::from_le_bytes(*c));
            }
            if let Some(skin) = &mesh.skin {
                if let (Some(joints), Some(weights)) = (skin.joints.get(v), skin.weights.get(v)) {
                    for (j, w) in joints.iter().zip(weights).filter(|(_, w)| **w != 0.0) {
                        key.extend([u32::from(*j), w.to_bits()]);
                    }
                }
            }
            if let Some(&id) = table.get(&key) {
                return id;
            }
            let id = table.len() as u32;
            table.insert(key.clone(), id);
            id
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_rig::{MAX_INFLUENCES, Skin};

    fn submesh(material_id: u32, first_index: u32, num_indices: u32) -> SubMesh {
        SubMesh {
            zone: None,
            material_name: None,
            material_id,
            source_material_id: Some(material_id),
            first_index,
            num_indices,
            first_vertex: 0,
            num_vertices: 0,
            node_parent_index: 0,
        }
    }

    /// Submesh 0: triangle (0,1,2), its copy on vertices (3,4,5), its
    /// reversed-winding twin (0,2,1) and a twin on vertices (6,7,8) whose UVs
    /// differ. Submesh 1: triangle (0,1,2) again (other submesh: kept).
    fn mesh() -> Mesh {
        let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let positions: Vec<[f32; 3]> = tri.iter().chain(&tri).chain(&tri).copied().collect();
        let mut uvs = vec![[0.0f32, 0.0]; 9];
        uvs[6] = [1.0, 1.0];
        let mut weights = [0.0; MAX_INFLUENCES];
        weights[0] = 1.0;
        Mesh {
            positions,
            indices: vec![0, 1, 2, 3, 4, 5, 0, 2, 1, 6, 7, 8, 0, 1, 2],
            uvs: Some(uvs),
            secondary_uvs: None,
            normals: Some(vec![[0.0, 0.0, 1.0]; 9]),
            // Tangents differ between the copies: not compared.
            tangents: Some((0..9).map(|i| [i as f32, 0.0, 0.0, 1.0]).collect()),
            colors: None,
            submeshes: vec![submesh(0, 0, 12), submesh(1, 12, 3)],
            model_min: [0.0; 3],
            model_max: [1.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [1.0; 3],
            skin: Some(Skin { joint_names: vec!["a".into(), "b".into()], joints: vec![[0; MAX_INFLUENCES]; 9], weights: vec![weights; 9] }),
            morph_targets: Vec::new(),
        }
    }

    #[test]
    fn drops_only_the_coincident_copy_and_shifts_later_submeshes() {
        let mut mesh = mesh();
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| true), 1);
        assert_eq!(mesh.indices, vec![0, 1, 2, 0, 2, 1, 6, 7, 8, 0, 1, 2]);
        assert_eq!((mesh.submeshes[0].first_index, mesh.submeshes[0].num_indices), (0, 9));
        assert_eq!((mesh.submeshes[1].first_index, mesh.submeshes[1].num_indices), (9, 3));
        assert_eq!(mesh.positions.len(), 9, "vertices stay");
    }

    /// A copy whose skin weights differ is a different surface; a joint
    /// index under a zero weight is not an influence.
    #[test]
    fn compares_nonzero_skin_influences() {
        let mut mesh = mesh();
        mesh.skin.as_mut().unwrap().joints[4][3] = 1;
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| true), 1);
        let mut mesh = self::mesh();
        let skin = mesh.skin.as_mut().unwrap();
        skin.joints[4][1] = 1;
        skin.weights[4][..2].copy_from_slice(&[0.5, 0.5]);
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| true), 0);
    }

    /// A copy whose vertex colour differs (ship wear / tint blend) is a
    /// different surface and stays.
    #[test]
    fn compares_vertex_colours() {
        let mut mesh = mesh();
        mesh.colors = Some(vec![[255; 4]; 9]);
        assert_eq!(drop_coincident_triangles(&mut mesh.clone(), |_| true), 1);
        mesh.colors.as_mut().unwrap()[5] = [0, 255, 255, 255];
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| true), 0);
    }

    /// The gate: a copy on a blended material (hair cap, alpha blend) stays;
    /// on an opaque one (hair cards, G-buffer) it goes; no materials, no drop.
    #[test]
    fn drops_only_on_opaque_materials() {
        let xml = |mask: &str| {
            format!(r#"<Material><SubMaterials><Material Name="m" Shader="HairPBR" Opacity="1" StringGenMask="{mask}"/></SubMaterials></Material>"#)
        };
        let mtl = |mask: &str| crate::mtl::parse_mtl(&crate::test_xml::encode(&xml(mask))).unwrap();
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), Some(&mtl("%HAIR_CAP"))), 0);
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), Some(&mtl("%HAIR_CARDS"))), 1);
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), None), 0);
    }
}
