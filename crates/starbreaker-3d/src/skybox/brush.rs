//! Loads a sky brush's CGF once and places it as world triangles.
//!
//! [`BrushMesh::load`] reads the geometry and its NMC node matrices;
//! [`BrushMesh::place`] applies the system and brush placement and keeps each
//! visible triangle's UVs and material slot (a CGF with no NMC nodes is one
//! object in object space). [`distance_to_bounds`] is the
//! engine's transparent sort key: the camera's distance to the world AABB.

use glam::{DMat4, DVec2, DVec3};
use starbreaker_p4k::MappedP4k;

use super::sampling::Triangle;
use super::{affine, read_archive_file, world_error};
use crate::mtl::{MtlFile, SubMaterial};
use crate::pipeline::{datacore_path_to_p4k, entity_export::resolve_companion_path};
use crate::{Error, Mesh};

pub(super) struct BrushMesh {
    pub(super) geometry: String,
    mesh: Mesh,
    nodes: Vec<Option<[[f32; 4]; 3]>>,
}

impl BrushMesh {
    pub(super) fn load(p4k: &MappedP4k, geometry: &str) -> Result<Self, Error> {
        let mesh_path = datacore_path_to_p4k(geometry);
        let mesh_data = read_archive_file(p4k, &resolve_companion_path(p4k, &mesh_path, 0))?;
        let metadata = read_archive_file(p4k, &mesh_path)?;
        let mesh = crate::parse_skin_pair_with_options(&mesh_data, Some(&metadata), true)?;
        let nmc = crate::nmc::parse_nmc_full(&metadata)
            .ok_or_else(|| world_error(format!("missing NMC geometry placement in {geometry}")))?;
        if mesh.uvs.is_none() {
            return Err(world_error(format!("missing UVs in {geometry}")));
        }
        Ok(Self { geometry: geometry.to_owned(), mesh, nodes: crate::nmc_world_matrices(&nmc.0) })
    }

    /// World triangles of every drawn subset; `visit` sees each drawn slot first.
    pub(super) fn place(
        &self,
        transform: DMat4,
        materials: &MtlFile,
        mut visit: impl FnMut(usize, &SubMaterial) -> Result<(), Error>,
    ) -> Result<Vec<Triangle>, Error> {
        let (mesh, geometry) = (&self.mesh, &self.geometry);
        let uv = mesh.uvs.as_ref().ok_or_else(|| world_error(format!("missing UVs in {geometry}")))?;
        let mut triangles = Vec::new();
        for subset in &mesh.submeshes {
            let slot = subset.source_material_id.unwrap_or(subset.material_id) as usize;
            let face = materials.materials.get(slot).ok_or(Error::SubmeshOutOfBounds)?;
            if face.is_nodraw {
                continue;
            }
            visit(slot, face)?;
            let node = node_matrix(&self.nodes, subset.node_parent_index)
                .ok_or_else(|| world_error(format!("missing NMC node {} in {geometry}", subset.node_parent_index)))?;
            let node_columns = std::array::from_fn(|col| std::array::from_fn(|row| f64::from(node[row][col])));
            let transform = transform * affine(node_columns);
            let start = subset.first_index as usize;
            let end = start + subset.num_indices as usize;
            let indices = mesh.indices.get(start..end).ok_or(Error::SubmeshOutOfBounds)?;
            let mut triples = indices.chunks_exact(3);
            for triple in &mut triples {
                let mut positions = [DVec3::ZERO; 3];
                let mut coords = [DVec2::ZERO; 3];
                for (i, index) in triple.iter().enumerate() {
                    let index = *index as usize;
                    let point = mesh.positions.get(index).ok_or(Error::SubmeshOutOfBounds)?;
                    positions[i] = transform.transform_point3(DVec3::from_array(point.map(f64::from)));
                    coords[i] = DVec2::from_array(uv.get(index).ok_or(Error::SubmeshOutOfBounds)?.map(f64::from));
                    if !positions[i].is_finite() || !coords[i].is_finite() {
                        return Err(world_error(format!("non-finite vertex in {geometry}")));
                    }
                }
                triangles.push(Triangle { positions, uv: coords, material: slot, layer: 0 });
            }
            if !triples.remainder().is_empty() {
                return Err(Error::SubmeshOutOfBounds);
            }
        }
        Ok(triangles)
    }
}

/// The world matrix of a subset's node. A CGF whose NMC has no nodes is one
/// static object: its vertices are already in object space (identity).
/// Otherwise the node must exist and its parent chain resolve.
fn node_matrix(nodes: &[Option<[[f32; 4]; 3]>], index: u16) -> Option<[[f32; 4]; 3]> {
    if nodes.is_empty() {
        return Some(crate::NMC_IDENTITY);
    }
    nodes.get(usize::from(index)).copied().flatten()
}

/// Distance from the camera (the origin) to the triangles' world AABB.
pub(super) fn distance_to_bounds(triangles: &[Triangle]) -> f64 {
    let (min, max) = triangles.iter().flat_map(|triangle| triangle.positions).fold(
        (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
        |(min, max), point| (min.min(point), max.max(point)),
    );
    DVec3::ZERO.clamp(min, max).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cgf_without_nmc_nodes_is_placed_in_object_space() {
        assert_eq!(node_matrix(&[], 0), Some(crate::NMC_IDENTITY));
        let moved = [[1.0, 0.0, 0.0, 5.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        assert_eq!(node_matrix(&[Some(moved)], 0), Some(moved));
        assert_eq!(node_matrix(&[Some(moved)], 1), None);
        assert_eq!(node_matrix(&[None], 0), None);
    }

    #[test]
    fn sort_distance_is_to_the_nearest_point_of_the_bounds() {
        let triangle = |positions| Triangle { positions, uv: [DVec2::ZERO; 3], material: 0, layer: 0 };
        let far = [triangle([DVec3::new(3.0, -1.0, 4.0), DVec3::new(5.0, 1.0, 4.0), DVec3::new(4.0, 0.0, 9.0)])];
        assert!((distance_to_bounds(&far) - 5.0).abs() < 1e-12);
        let around = [triangle([DVec3::splat(-1.0), DVec3::splat(1.0), DVec3::X])];
        assert_eq!(distance_to_bounds(&around), 0.0);
    }
}
