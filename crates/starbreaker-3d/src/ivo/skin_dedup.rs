//! Coincident duplicate triangles in a decoded IVO [`SkinMesh`].
//!
//! Some game meshes store a surface twice: a second copy of a submesh's
//! triangles on its own vertices, with every vertex attribute bit-identical
//! (WOR-2273: the left hand of the male body `.skinm`). The game's rasteriser
//! draws both copies to the same pixels, so the twin is invisible in game; a
//! path tracer hits the twin surface with its shadow and SSS rays and shades
//! the part darker. [`SkinMesh::drop_coincident_triangles`] removes the copies
//! at decode time so every consumer sees one surface and the same index
//! ranges (the clothing-zone lookup matches submeshes to descriptors by range).
//!
//! A triangle is a copy when an earlier triangle of the same submesh has the
//! same three vertices, compared by every vertex stream the file has (raw
//! position, UVs, normal, tangent, colour, bone map bits), in the same cyclic
//! order. A reversed-winding twin (a back face) is a different triangle and
//! stays. Vertices are kept: vertex indices still line up with the file's
//! streams (the character rig reshapes by vertex index).

use std::collections::{HashMap, HashSet};

use super::skin::{NormalData, PositionData, SkinMesh, TangentData};

impl SkinMesh {
    /// Drop each triangle that repeats an earlier triangle of its submesh
    /// (see the module docs), shift the submesh index ranges to the compacted
    /// index buffer, and return the number of triangles dropped.
    pub fn drop_coincident_triangles(&mut self) -> usize {
        let ids = vertex_ids(self);
        let indices = &self.streams.indices;
        let mut dropped = vec![false; indices.len()];
        let mut count = 0;
        for submesh in &self.submeshes {
            let start = (submesh.first_index as usize).min(indices.len());
            let end = (start + submesh.num_indices as usize).min(indices.len());
            let mut seen = HashSet::new();
            for (t, tri) in indices[start..end].chunks_exact(3).enumerate() {
                let id = |i: u32| ids.get((i + submesh.page_base) as usize).copied();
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
        let mut removed_before = Vec::with_capacity(indices.len() + 1);
        let mut removed = 0u32;
        for &d in &dropped {
            removed_before.push(removed);
            removed += d as u32;
        }
        removed_before.push(removed);
        for submesh in &mut self.submeshes {
            let start = (submesh.first_index as usize).min(dropped.len());
            let end = (start + submesh.num_indices as usize).min(dropped.len());
            submesh.num_indices -= removed_before[end] - removed_before[start];
            submesh.first_index -= removed_before[start];
        }
        let mut slot = 0;
        self.streams.indices.retain(|_| {
            slot += 1;
            !dropped[slot - 1]
        });
        self.info.num_indices = self.streams.indices.len() as u32;
        count
    }
}

/// One id per vertex; vertices share an id exactly when every vertex stream
/// of the file holds the same bits for both.
fn vertex_ids(skin: &SkinMesh) -> Vec<u32> {
    let s = &skin.streams;
    let count = match &s.positions {
        PositionData::Quantized(p) => p.len(),
        PositionData::Float(p) => p.len(),
    };
    let mut table: HashMap<Vec<u32>, u32> = HashMap::new();
    let mut key = Vec::new();
    (0..count)
        .map(|v| {
            key.clear();
            match &s.positions {
                PositionData::Quantized(p) => key.extend(p[v].map(u32::from)),
                PositionData::Float(p) => key.extend(p[v].map(f32::to_bits)),
            }
            let half2 = |uv: Option<&[u16; 2]>| uv.map_or(u32::MAX, |uv| (uv[0] as u32) << 16 | uv[1] as u32);
            key.push(half2(s.uvs.get(v)));
            key.push(half2(s.secondary_uvs.as_ref().and_then(|u| u.get(v))));
            match &s.normals {
                Some(NormalData::Packed(n)) => key.extend(n.get(v).copied()),
                Some(NormalData::Float(n)) => key.extend(n.get(v).into_iter().flat_map(|n| n.map(f32::to_bits))),
                None => {}
            }
            match &s.tangents {
                Some(TangentData::QTangents(t) | TangentData::Tangents(t)) => {
                    key.extend(t.get(v).into_iter().flat_map(|t| t.map(u32::from)))
                }
                None => {}
            }
            key.extend(s.colors.as_ref().and_then(|c| c.get(v)).map(|c| u32::from_le_bytes(*c)));
            if let Some(m) = s.bone_maps.as_ref().and_then(|m| m.get(v)) {
                key.extend(m.joint_indices.map(u32::from));
                key.push(u32::from_le_bytes(m.weights));
            }
            if let Some(m) = s.bone_maps32.as_ref().and_then(|m| m.get(v)) {
                key.extend(m.joint_indices.map(u32::from));
                key.extend(m.weights.map(u32::from));
            }
            let next = table.len() as u32;
            *table.entry(key.clone()).or_insert(next)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::ivo::skin::{BoneMap32, DataStreams, MeshInfo, PositionData, SkinMesh, SubMeshDescriptor};

    fn descriptor(first_index: u32, num_indices: u32) -> SubMeshDescriptor {
        SubMeshDescriptor {
            mat_id: 0,
            node_parent_index: 0,
            first_index,
            num_indices,
            first_vertex: 0,
            page_base: 0,
            num_vertices: 0,
            radius: 1.0,
            center: [0.0; 3],
            unknown0: 0,
            unknown1: 0,
        }
    }

    /// Submesh 0: triangle (0,1,2), its copy on vertices (3,4,5), its
    /// reversed-winding twin (0,2,1) and a twin on vertices (6,7,8) whose UVs
    /// differ. Submesh 1: triangle (0,1,2) again (other submesh: kept).
    fn skin() -> SkinMesh {
        let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let positions: Vec<[f32; 3]> = tri.iter().chain(&tri).chain(&tri).copied().collect();
        let mut uvs = vec![[0u16, 0u16]; 9];
        uvs[6] = [1, 1];
        let indices = vec![0, 1, 2, 3, 4, 5, 0, 2, 1, 6, 7, 8, 0, 1, 2];
        SkinMesh {
            flags: 0,
            info: MeshInfo {
                flags2: 0,
                num_vertices: 9,
                num_indices: indices.len() as u32,
                num_submeshes: 2,
                model_min: [0.0; 3],
                model_max: [1.0; 3],
                min_bound: [0.0; 3],
                max_bound: [1.0; 3],
                extra_count: 0,
            },
            submeshes: vec![descriptor(0, 12), descriptor(12, 3)],
            extra_words: Vec::new(),
            streams: DataStreams {
                positions: PositionData::Float(positions),
                uvs,
                secondary_uvs: None,
                indices,
                bone_maps: None,
                bone_maps32: Some(vec![BoneMap32 { joint_indices: [0; 8], weights: [255, 0, 0, 0, 0, 0, 0, 0] }; 9]),
                colors: None,
                tangents: None,
                normals: None,
            },
        }
    }

    #[test]
    fn drops_only_the_coincident_copy_and_shifts_later_submeshes() {
        let mut skin = skin();
        assert_eq!(skin.drop_coincident_triangles(), 1);
        assert_eq!(skin.streams.indices, vec![0, 1, 2, 0, 2, 1, 6, 7, 8, 0, 1, 2]);
        assert_eq!((skin.submeshes[0].first_index, skin.submeshes[0].num_indices), (0, 9));
        assert_eq!((skin.submeshes[1].first_index, skin.submeshes[1].num_indices), (9, 3));
        assert_eq!(skin.info.num_indices, 12);
    }

    /// A copy whose skin weights differ is a different surface.
    #[test]
    fn keeps_a_copy_with_other_skin_weights() {
        let mut skin = skin();
        skin.streams.bone_maps32.as_mut().unwrap()[4].weights = [128, 127, 0, 0, 0, 0, 0, 0];
        assert_eq!(skin.drop_coincident_triangles(), 0);
        assert_eq!(skin.streams.indices.len(), 15);
    }

    /// Indices are page-relative: raw (0,1,2) and (3,4,5) under page base 3
    /// are vertices (3,4,5) and (6,7,8), which differ (vertex 6's UV).
    #[test]
    fn compares_absolute_vertices_under_a_page_base() {
        let mut skin = skin();
        skin.streams.indices = vec![0, 1, 2, 3, 4, 5];
        skin.submeshes = vec![descriptor(0, 6)];
        skin.submeshes[0].page_base = 3;
        assert_eq!(skin.drop_coincident_triangles(), 0);
    }
}
