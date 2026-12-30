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
//! A face turns only when it lies on a good face: one of the same submesh, in
//! its plane (within one step of the file's positions), that shares some area
//! with it and looks the way of its normals ([`crate::mesh_cover::lies_on`]).
//! The good face shows which side is out. A reversed face alone does not: on a
//! wing mount of the F8C the corner order is right and the normals of the whole
//! part look in ([`crate::inward_normals`]).
//!
//! Only the corner order changes: vertices and normals stay. Only two-sided
//! materials ([`SubMaterial::authored_two_sided`]) that fill each pixel
//! ([`SubMaterial::covers_every_pixel`]) are changed. On a one-sided material
//! the engine culls the face from the side its normals look to, and to turn it
//! would show it. For decals see [`crate::decal_normals`].

use crate::decal_normals::against_normals;
use crate::dequant::position_step;
use crate::mesh_cover::lies_on;
use crate::mesh_dedup::{motion_ids, triangle};
use crate::mtl::{MtlFile, SubMaterial};
use crate::types::Mesh;

/// Turn the corner order of the reversed solid faces (see the module docs).
/// Without materials or normals nothing changes. Returns the number of faces
/// turned.
pub fn turn_reversed_solid_faces(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    let (Some(mtl), Some(normals)) = (materials, mesh.normals.as_ref()) else { return 0 };
    let vertices = mesh.positions.len().min(normals.len());
    let against = |tri: [u32; 3]| against_normals(&mesh.positions, normals, &tri);
    let step = position_step(&mesh.scaling_min, &mesh.scaling_max);
    let mut motions = None;
    // Where the corners of the faces to turn start in the index buffer.
    let mut turned: Vec<usize> = Vec::new();
    for submesh in &mesh.submeshes {
        let solid = |m: &SubMaterial| m.authored_two_sided() && m.covers_every_pixel();
        if !mtl.materials.get(submesh.material_id as usize).is_some_and(solid) {
            continue;
        }
        let start = (submesh.first_index as usize).min(mesh.indices.len());
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        let faces = || {
            let corners = mesh.indices[start..end].chunks_exact(3).map(|t| [t[0], t[1], t[2]]).enumerate();
            corners.filter(|(_, tri)| tri.iter().all(|&i| (i as usize) < vertices))
        };
        // The reversed faces, already with the other corner order.
        let reversed: Vec<(usize, [u32; 3])> =
            faces().filter(|&(_, t)| against(t)).map(|(at, [a, b, c])| (start + 3 * at, [a, c, b])).collect();
        if reversed.is_empty() {
            continue;
        }
        let motions = motions.get_or_insert_with(|| motion_ids(mesh));
        let (at, reversed): (Vec<_>, Vec<_>) =
            reversed.iter().filter_map(|(at, tri)| Some((*at, triangle(mesh, motions, tri)?))).unzip();
        let good: Vec<_> = faces()
            .filter(|&(_, [a, b, c])| against([a, c, b]))
            .filter_map(|(_, tri)| triangle(mesh, motions, &tri))
            .collect();
        turned.extend(at.iter().zip(lies_on(&reversed, &good, step)).filter(|(_, on)| *on).map(|(at, _)| *at));
    }
    for &at in &turned {
        mesh.indices.swap(at + 1, at + 2);
    }
    turned.len()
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

    /// Without a good face under it nothing shows which of the two is wrong:
    /// alone, beside a good face, or above one, a reversed face stays.
    #[test]
    fn keeps_a_reversed_face_that_lies_on_no_good_face() {
        let mut alone = mesh();
        alone.indices.truncate(3);
        alone.submeshes.truncate(1);
        alone.submeshes[0].num_indices = 3;
        assert_eq!(turn_reversed_solid_faces(&mut alone, Some(&materials())), 0);
        for good in [[[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]], [[0.0, 0.0, 0.1], [1.0, 0.0, 0.1], [0.0, 1.0, 0.1]]] {
            let mut two = mesh();
            two.positions.extend(good);
            two.normals = Some(vec![[0.0, 0.0, 1.0]; 6]);
            two.submeshes.truncate(1);
            two.indices = vec![0, 2, 1, 3, 4, 5];
            assert_eq!(turn_reversed_solid_faces(&mut two, Some(&materials())), 0);
            assert_eq!(two.indices, [0, 2, 1, 3, 4, 5]);
        }
    }

    /// The file stores positions in steps, so the good face can lie one step off
    /// the plane; two steps off, it is another surface.
    #[test]
    fn a_good_face_within_one_position_step_counts() {
        let step = crate::dequant::position_step(&[0.0; 3], &[1.0; 3]);
        for (off, turned) in [(0.9 * step, 1), (2.0 * step, 0)] {
            let mut two = mesh();
            two.positions.extend([[0.0, 0.0, off], [1.0, 0.0, off], [0.0, 1.0, off]]);
            two.normals = Some(vec![[0.0, 0.0, 1.0]; 6]);
            two.submeshes.truncate(1);
            two.indices = vec![0, 2, 1, 3, 4, 5];
            assert_eq!(turn_reversed_solid_faces(&mut two, Some(&materials())), turned);
        }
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
