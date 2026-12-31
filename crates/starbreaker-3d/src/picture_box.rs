//! The box of a model that is a grid of pictures of the object, one for each
//! direction (`Table::pictures`, WOR-4939).
//!
//! The mesh of such a model is one face, and the game's vertex shader puts it
//! where the viewer sees the object: it reads the box of the mesh alone. A mesh in
//! Blender does not turn to each ray, so the model gets the faces of that box, and
//! its graph finds the picture for each ray (`starbreaker_shadergraph::picture`).
//!
//! - [`draw_pictures_on_box`]: puts the box in place of the face.
//! - [`box_attributes`]: the two values of the box that the graph reads.

use crate::mtl::MtlFile;
use crate::shader_graph::pass_opacity::binding_table;
use crate::types::{Mesh, SubMesh};

/// The corners of each side of a box, counter-clockwise from outside. Bit 0 of a
/// corner is the most x, bit 1 the most y and bit 2 the most z.
const SIDES: [[usize; 4]; 6] = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];

fn has_pictures(part: &SubMesh, materials: &MtlFile) -> bool {
    let sub = materials.materials.get(part.material_id as usize);
    sub.and_then(binding_table).is_some_and(|table| table.pictures.is_some())
}

/// The box of a mesh in the game: the one of the packed positions of its
/// vertices (`MeshInvBounds`, `MeshPosDecompressionBias`).
fn bounds(mesh: &Mesh) -> [[f32; 3]; 2] {
    [mesh.scaling_min, mesh.scaling_max]
}

/// The box of `mesh` in place of the faces of each part that draws pictures. The
/// parts share the eight corners, which come after the vertices of the mesh.
pub(crate) fn draw_pictures_on_box(mesh: &mut Mesh, materials: &MtlFile) {
    if !mesh.submeshes.iter().any(|part| has_pictures(part, materials)) {
        return;
    }
    let ([least, most], first) = (bounds(mesh), mesh.positions.len());
    let corner = |k: usize| std::array::from_fn(|axis| if k >> axis & 1 == 1 { most[axis] } else { least[axis] });
    mesh.positions.extend((0..8).map(corner));
    let count = mesh.positions.len();
    // The graph reads none of these: each vertex has a value, as in every mesh.
    if let Some(uvs) = &mut mesh.uvs {
        uvs.resize(count, [0.0; 2]);
    }
    if let Some(uvs) = &mut mesh.secondary_uvs {
        uvs.resize(count, [0.0; 2]);
    }
    if let Some(colors) = &mut mesh.colors {
        colors.resize(count, [255; 4]);
    }
    if let Some(tangents) = &mut mesh.tangents {
        tangents.resize(count, [1.0, 0.0, 0.0, 1.0]);
    }
    if let Some(normals) = &mut mesh.normals {
        let out = 1.0 / 3.0_f32.sqrt();
        normals.extend((0..8).map(|k: usize| std::array::from_fn(|axis| if k >> axis & 1 == 1 { out } else { -out })));
    }
    let sides: Vec<u32> = SIDES.iter().flat_map(|[a, b, c, d]| [a, b, c, a, c, d]).map(|k| (first + k) as u32).collect();
    let mut indices = Vec::with_capacity(mesh.indices.len());
    for part in &mut mesh.submeshes {
        let start = indices.len() as u32;
        if has_pictures(part, materials) {
            indices.extend(&sides);
            (part.first_vertex, part.num_vertices) = (first as u32, 8);
        } else {
            indices.extend(&mesh.indices[part.first_index as usize..][..part.num_indices as usize]);
        }
        (part.first_index, part.num_indices) = (start, indices.len() as u32 - start);
    }
    mesh.indices = indices;
}

/// For each vertex of a mesh with pictures the point from the centre of the box,
/// and the size of the box. `None`: no part of the mesh draws pictures.
pub(crate) fn box_attributes(mesh: &Mesh, materials: &MtlFile) -> Option<[Vec<[f32; 3]>; 2]> {
    if !mesh.submeshes.iter().any(|part| has_pictures(part, materials)) {
        return None;
    }
    let [least, most] = bounds(mesh);
    let point = |p: &[f32; 3]| std::array::from_fn(|axis| p[axis] - (least[axis] + most[axis]) / 2.0);
    let size: [f32; 3] = std::array::from_fn(|axis| most[axis] - least[axis]);
    Some([mesh.positions.iter().map(point).collect(), vec![size; mesh.positions.len()]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn materials() -> MtlFile {
        let xml = r#"<Material><SubMaterials>
            <Material Name="bark" Shader="Vegetation" StringGenMask="%WIND_BENDING_VEGETATION"/>
            <Material Name="far" Shader="Vegetation" StringGenMask="%WIND_BENDING_VEGETATION%OCTAHEDRAL_HEMI"/>
        </SubMaterials></Material>"#;
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    /// One triangle for each of `parts` (their materials), on vertices of its own.
    fn mesh(parts: &[u32]) -> Mesh {
        let part = |(k, material_id): (usize, &u32)| SubMesh {
            material_name: None, material_id: *material_id, source_material_id: None, first_index: 3 * k as u32, num_indices: 3,
            first_vertex: 3 * k as u32, num_vertices: 3, node_parent_index: 0, zone: None,
        };
        let count = 3 * parts.len();
        Mesh {
            positions: vec![[0.5; 3]; count], indices: (0..count as u32).collect(), uvs: Some(vec![[0.0; 2]; count]), secondary_uvs: None,
            normals: Some(vec![[0.0, 0.0, 1.0]; count]), tangents: None, colors: None, submeshes: parts.iter().enumerate().map(part).collect(),
            model_min: [0.0; 3], model_max: [1.0; 3], scaling_min: [-1.0, -2.0, 0.0], scaling_max: [3.0, 2.0, 10.0], skin: None, morph_targets: Vec::new(),
        }
    }

    #[test]
    fn the_face_with_pictures_becomes_the_box_and_the_other_parts_stay() {
        let mut mesh = mesh(&[0, 1, 0]);
        draw_pictures_on_box(&mut mesh, &materials());
        let ranges: Vec<_> = mesh.submeshes.iter().map(|part| (part.first_index, part.num_indices, part.first_vertex, part.num_vertices)).collect();
        assert_eq!(ranges, [(0, 3, 0, 3), (3, 36, 9, 8), (39, 3, 6, 3)]);
        assert_eq!((&mesh.indices[..3], &mesh.indices[39..]), (&[0, 1, 2][..], &[6, 7, 8][..]));
        assert_eq!([mesh.positions.len(), mesh.uvs.unwrap().len(), mesh.normals.unwrap().len()], [17; 3]);

        // Each side looks out, and all of them together have the area of the box.
        let (centre, mut area) = (glam::Vec3::new(1.0, 0.0, 5.0), 0.0);
        for face in mesh.indices[3..39].chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|k| glam::Vec3::from(mesh.positions[face[k] as usize]));
            let normal = (b - a).cross(c - a);
            assert!(normal.dot((a + b + c) / 3.0 - centre) > 0.0, "a side looks in");
            area += normal.length() / 2.0;
        }
        assert_eq!(area, 2.0 * (4.0 * 4.0 + 4.0 * 10.0 + 4.0 * 10.0));
    }

    #[test]
    fn a_vertex_of_the_box_has_its_place_from_the_centre_and_the_size() {
        let (materials, mut mesh) = (materials(), mesh(&[1]));
        draw_pictures_on_box(&mut mesh, &materials);
        let [point, size] = box_attributes(&mesh, &materials).unwrap();
        assert_eq!((point.len(), size.len()), (mesh.positions.len(), mesh.positions.len()));
        assert_eq!([point[3], point[10], size[3]], [[-2.0, -2.0, -5.0], [2.0, 2.0, 5.0], [4.0, 4.0, 10.0]]);
    }

    #[test]
    fn a_mesh_without_pictures_stays_as_it_is() {
        let mut mesh = mesh(&[0]);
        draw_pictures_on_box(&mut mesh, &materials());
        assert_eq!((mesh.positions.len(), mesh.indices.len()), (3, 3));
        assert!(box_attributes(&mesh, &materials()).is_none());
    }
}
