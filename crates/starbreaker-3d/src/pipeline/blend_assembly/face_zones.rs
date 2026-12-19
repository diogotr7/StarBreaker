//! The clothing zone of each face (`docs/decomposed-export-contract.md`,
//! "Character pieces"): one face-domain `INT` attribute,
//! [`FACE_ZONE_ATTRIBUTE`], for the flat and NMC-hierarchy mesh writers.
//!
//! A character piece (body, armour) is written with all its zones; the
//! add-on hides the zones the outfit covers. Each face holds the zone hash of
//! its submesh (`SubMesh::zone`, the `u32` hash stored as the same bits in an
//! `i32`), or 0 when the submesh names no zone.
//!
//! - [`face_zones`]: the value of each face (the maths).
//! - [`FaceZoneLayer`]: the writers' block pattern (allocate, attribute
//!   entry, blocks), as for `mesh_steps`. A mesh with no zoned submesh gets
//!   no attribute.

use starbreaker_blend::{
    build_attribute, build_attribute_array, ints_data, write_block, PtrAlloc, ATTR_DOMAIN_FACE, ATTR_TYPE_INT,
    SDNA_IDX_ATTRIBUTE_ARRAY,
};

use super::polygons::Polygons;
use crate::types::Mesh;

/// The attribute name.
pub(crate) const FACE_ZONE_ATTRIBUTE: &str = "starbreaker_zone";

/// The zone of each triangle of `mesh` (see the module docs), or `None` when
/// no submesh names a zone.
pub(crate) fn face_zones(mesh: &Mesh) -> Option<Vec<i32>> {
    if mesh.submeshes.iter().all(|s| s.zone.is_none()) {
        return None;
    }
    let faces = mesh.indices.len() / 3;
    let mut out = vec![0i32; faces];
    for submesh in &mesh.submeshes {
        let Some(zone) = submesh.zone else { continue };
        let start = (submesh.first_index / 3) as usize;
        let end = (start + (submesh.num_indices / 3) as usize).min(faces);
        out[start.min(end)..end].fill(zone as i32);
    }
    Some(out)
}

/// The zone attribute of one mesh and its block pointers.
#[derive(Debug, Clone)]
pub(super) struct FaceZoneLayer {
    faces: usize,
    name_ptr: u64,
    array_ptr: u64,
    raw_ptr: u64,
    data: Vec<u8>,
}

impl FaceZoneLayer {
    /// The zones of `mesh` on the faces the writer writes (`polys`), or `None`
    /// when it has none ([`face_zones`]).
    pub fn allocate(ptrs: &mut PtrAlloc, mesh: &Mesh, polys: &Polygons) -> Option<Self> {
        let zones = polys.faces_of(&face_zones(mesh)?);
        Some(Self {
            faces: zones.len(),
            name_ptr: ptrs.alloc(),
            array_ptr: ptrs.alloc(),
            raw_ptr: ptrs.alloc(),
            data: ints_data(&zones),
        })
    }

    /// The `Attribute` struct for the mesh's attribute array.
    pub fn attribute(&self) -> Vec<u8> {
        build_attribute(self.name_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_FACE, self.array_ptr)
    }

    /// Write the attribute's name, `AttributeArray` and raw data blocks.
    pub fn write(&self, out: &mut Vec<u8>) {
        let name = format!("{FACE_ZONE_ATTRIBUTE}\0");
        write_block(out, b"DATA", 0, self.name_ptr, 1, name.as_bytes());
        write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, self.array_ptr, 1,
            &build_attribute_array(self.raw_ptr, self.faces as i64));
        write_block(out, b"DATA", 0, self.raw_ptr, 1, &self.data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SubMesh;

    fn submesh(first_index: u32, num_indices: u32, zone: Option<u32>) -> SubMesh {
        SubMesh {
            zone,
            material_name: None,
            material_id: 0,
            source_material_id: None,
            first_index,
            num_indices,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }
    }

    /// Each face takes its submesh's zone (the hash bits as `i32`); a
    /// submesh with no zone leaves 0.
    #[test]
    fn each_face_takes_its_submesh_zone() {
        let mut mesh = Mesh::empty();
        mesh.indices = vec![0; 12];
        mesh.submeshes = vec![submesh(0, 6, Some(0xF000_0001)), submesh(6, 3, None), submesh(9, 3, Some(7))];
        assert_eq!(face_zones(&mesh), Some(vec![0xF000_0001u32 as i32, 0xF000_0001u32 as i32, 0, 7]));
    }

    /// The flat writer stores the attribute for a zoned mesh only.
    #[test]
    fn the_written_blend_has_the_zone_attribute_only_when_zoned() {
        let has = |bytes: &[u8]| {
            let needle = format!("{FACE_ZONE_ATTRIBUTE}\0");
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        };
        let mut mesh = Mesh::empty();
        mesh.positions = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.indices = vec![0, 1, 2];
        mesh.submeshes = vec![submesh(0, 3, Some(7))];
        let write = |mesh: &Mesh| super::super::mesh_to_blend("piece", mesh, &None, None, None, &[], &[]).unwrap();
        assert!(has(&write(&mesh)));
        mesh.submeshes[0].zone = None;
        assert!(!has(&write(&mesh)));
    }

    #[test]
    fn a_mesh_with_no_zone_has_no_attribute() {
        let mut mesh = Mesh::empty();
        mesh.indices = vec![0; 3];
        mesh.submeshes = vec![submesh(0, 3, None)];
        assert_eq!(face_zones(&mesh), None);
    }
}
