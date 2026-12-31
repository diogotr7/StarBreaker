//! The box of a model that is a grid of pictures of the object, one for each
//! direction (`Table::pictures`, WOR-4939).
//!
//! The mesh of such a model is one face, and the game's vertex shader puts it
//! where the viewer sees the object: it reads the box of the mesh alone. A mesh in
//! Blender does not turn to each ray, so the model gets the faces of that box, and
//! its graph finds the picture for each ray (`starbreaker_shadergraph::picture`).
//!
//! - [`draw_pictures_on_box`]: puts the box in place of the face.
//! - [`box_attributes`]: the values of the box that the graph reads.

use crate::mtl::MtlFile;
use crate::shader_graph::pass_opacity::binding_table;
use crate::types::{Mesh, SubMesh};

/// The corners of each side of a box, counter-clockwise from outside. Bit 0 of a
/// corner is the most x, bit 1 the most y and bit 2 the most z.
const SIDES: [[usize; 4]; 6] = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];

/// The corners in the first faces of the box, up to the last one of [0, 1, 2, 4]:
/// the corner with the least of all and the next one along each axis.
const AXIS_CORNERS: [usize; 7] = [0, 4, 6, 0, 6, 2, 1];

fn has_pictures(part: &SubMesh, materials: &MtlFile) -> bool {
    let sub = materials.materials.get(part.material_id as usize);
    sub.and_then(binding_table).is_some_and(|table| table.pictures.is_some())
}

/// What the graph reads of the box ([`box_attributes`]).
pub(crate) struct PictureBox {
    /// Each vertex of the mesh from the centre of the box, in the axes of the
    /// game's model.
    pub points: Vec<[f32; 3]>,
    /// The size of the box along those axes.
    pub size: [f32; 3],
    /// Those axes in the axes of the mesh.
    pub axes: [[f32; 3]; 3],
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

/// The box of a mesh whose faces [`draw_pictures_on_box`] made. The exporter turns
/// some meshes after that (`convert_mesh_geometry_to_scene_axes`), and the pictures
/// are in the axes of the game's model: its corners say where those axes are now.
/// `None`: no part of the mesh draws pictures.
pub(crate) fn box_attributes(mesh: &Mesh, materials: &MtlFile) -> Option<PictureBox> {
    let part = mesh.submeshes.iter().find(|part| has_pictures(part, materials))?;
    let corners = mesh.indices.get(part.first_index as usize..)?.get(..AXIS_CORNERS.len())?;
    let corner = |index: usize| glam::Vec3::from(mesh.positions[corners[index] as usize]);
    let at = |k: usize| corner(AXIS_CORNERS.iter().position(|&c| c == k).expect("a side has the corner"));
    let edges = [1, 2, 4].map(|k| at(k) - at(0));
    let (size, centre) = (edges.map(glam::Vec3::length), at(0) + (edges[0] + edges[1] + edges[2]) / 2.0);
    let axes = edges.map(glam::Vec3::normalize);
    let points = mesh.positions.iter().map(|p| axes.map(|axis| axis.dot(glam::Vec3::from(*p) - centre))).collect();
    Some(PictureBox { points, size, axes: axes.map(Into::into) })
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
        let picture = box_attributes(&mesh, &materials).unwrap();
        assert_eq!(picture.points.len(), mesh.positions.len());
        assert_eq!([picture.points[3], picture.points[10], picture.size], [[-2.0, -2.0, -5.0], [2.0, 2.0, 5.0], [4.0, 4.0, 10.0]]);
        assert_eq!(picture.axes, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let listed: Vec<usize> = SIDES[..2].iter().flat_map(|[a, b, c, d]| [*a, *b, *c, *a, *c, *d]).take(AXIS_CORNERS.len()).collect();
        assert_eq!(listed, AXIS_CORNERS);
    }

    /// The pictures of a plant stand up also when the exporter turned the mesh:
    /// (x, y, z) to (x, -z, y), as it places a model.
    #[test]
    fn a_turned_mesh_keeps_the_box_of_the_model_and_says_where_its_axes_are() {
        let (materials, mut mesh) = (materials(), mesh(&[1]));
        draw_pictures_on_box(&mut mesh, &materials);
        let before = box_attributes(&mesh, &materials).unwrap();
        mesh.transform(glam::Affine3A::from_mat3(glam::Mat3::from_cols(glam::Vec3::X, glam::Vec3::Z, -glam::Vec3::Y)));
        let turned = box_attributes(&mesh, &materials).unwrap();
        assert_eq!((turned.points, turned.size), (before.points, before.size));
        assert_eq!(turned.axes, [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]]);
    }

    #[test]
    fn a_mesh_without_pictures_stays_as_it_is() {
        let mut mesh = mesh(&[0]);
        draw_pictures_on_box(&mut mesh, &materials());
        assert_eq!((mesh.positions.len(), mesh.indices.len()), (3, 3));
        assert!(box_attributes(&mesh, &materials()).is_none());
    }
}
