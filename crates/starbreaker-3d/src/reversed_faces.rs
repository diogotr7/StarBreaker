//! Solid faces whose corner order goes against their vertex normals
//! (WOR-4377).
//!
//! Some game meshes hold a stray face in the plane of a good surface: its
//! three normals look out like those around it, but its corners run the other
//! way round. A renderer that turns the normal to the side of the corner order
//! lights such a face from behind, so it goes black. In game pictures the
//! surface is lit there (the lower strip of a Valkyrie engine).
//!
//! - [`turn_reversed_solid_faces`]: the step for a loaded mesh and its
//!   resolved materials (`pipeline::entity_export::load_single_mesh_with`). It
//!   runs before [`crate::mesh_dedup`], so a turned face counts as a cover of
//!   the faces under it.
//!
//! Only the corner order changes: vertices and normals stay. Only two-sided
//! materials ([`SubMaterial::authored_two_sided`]) that fill each pixel
//! ([`SubMaterial::covers_every_pixel`]) are changed. On a one-sided material
//! the engine culls the face from the side its normals look to, and to turn it
//! would show it. For decals see [`crate::decal_normals`].

use crate::decal_normals::against_normals;
use crate::mtl::{MtlFile, SubMaterial};
use crate::types::Mesh;

/// Turn the corner order of the reversed solid faces (see the module docs).
/// Without materials or normals nothing changes. Returns the number of faces
/// turned.
pub fn turn_reversed_solid_faces(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    let (Some(mtl), Some(normals)) = (materials, mesh.normals.as_ref()) else { return 0 };
    let vertices = mesh.positions.len().min(normals.len());
    let mut count = 0;
    for submesh in &mesh.submeshes {
        let solid = |m: &SubMaterial| m.authored_two_sided() && m.covers_every_pixel();
        if !mtl.materials.get(submesh.material_id as usize).is_some_and(solid) {
            continue;
        }
        let start = (submesh.first_index as usize).min(mesh.indices.len());
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        for tri in mesh.indices[start..end].chunks_exact_mut(3) {
            if tri.iter().all(|&i| (i as usize) < vertices) && against_normals(&mesh.positions, normals, tri) {
                tri.swap(1, 2);
                count += 1;
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SubMesh;

    /// One submesh for each of the materials 0 to 3, each with the reversed
    /// face (0, 2, 1) and the right face (0, 1, 2); all normals look up.
    fn mesh() -> Mesh {
        let submesh = |material_id: u32| SubMesh {
            zone: None,
            material_name: None,
            material_id,
            source_material_id: None,
            first_index: material_id * 6,
            num_indices: 6,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        };
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            indices: [0, 2, 1, 0, 1, 2].repeat(4),
            uvs: None,
            secondary_uvs: None,
            normals: Some(vec![[0.0, 0.0, 1.0]; 3]),
            tangents: None,
            colors: None,
            submeshes: (0..4).map(submesh).collect(),
            model_min: [0.0; 3],
            model_max: [1.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [1.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    /// 0: two-sided and solid. 1: one-sided. 2: alpha test. 3: decal.
    fn materials() -> MtlFile {
        let xml = r#"<Material><SubMaterials>
            <Material Name="solid" Shader="HardSurface" MtlFlags="2"/>
            <Material Name="one_sided" Shader="HardSurface" MtlFlags="0"/>
            <Material Name="holes" Shader="HardSurface" MtlFlags="2" AlphaTest="0.5"/>
            <Material Name="decal" Shader="MeshDecal" MtlFlags="2"/>
            </SubMaterials></Material>"#;
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    /// Only the reversed face of the two-sided solid material turns.
    #[test]
    fn turns_only_the_reversed_face_of_a_two_sided_solid_material() {
        let mut mesh = mesh();
        assert_eq!(turn_reversed_solid_faces(&mut mesh, Some(&materials())), 1);
        assert_eq!(mesh.indices[..6], [0, 1, 2, 0, 1, 2]);
        assert_eq!(mesh.indices[6..], [0, 2, 1, 0, 1, 2].repeat(3));
        assert_eq!(mesh.normals.unwrap(), vec![[0.0, 0.0, 1.0]; 3]);
    }

    /// A face with one normal on its side has no clear side and stays; so does
    /// a mesh without materials.
    #[test]
    fn keeps_a_face_with_mixed_normals_and_a_mesh_without_materials() {
        assert_eq!(turn_reversed_solid_faces(&mut mesh(), None), 0);
        let mut mixed = mesh();
        mixed.normals.as_mut().unwrap()[0] = [0.0, 0.0, -1.0];
        assert_eq!(turn_reversed_solid_faces(&mut mixed, Some(&materials())), 0);
    }

    /// Turned first, a stray face on a good one counts as its cover: one of
    /// the two is left, and it looks the way of its normals.
    #[test]
    fn a_turned_face_covers_the_good_one_under_it() {
        let mut mesh = mesh();
        mesh.indices.truncate(6);
        mesh.submeshes.truncate(1);
        turn_reversed_solid_faces(&mut mesh, Some(&materials()));
        assert_eq!(crate::mesh_dedup::drop_opaque_coincident_triangles(&mut mesh, Some(&materials())), 1);
        assert_eq!(mesh.indices, [0, 1, 2]);
    }
}
