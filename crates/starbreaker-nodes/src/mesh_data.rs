//! A mesh as arrays, and its datablock: [`MeshData::write`]. The edges are made here, in the order of their
//! vertices: Blender gives them no fixed order. It is quick enough for a mesh of 16 million points.

use rayon::prelude::*;
use starbreaker_blend::dna::layout;
use starbreaker_blend::{
    build_attribute, build_attribute_array, write_block, PtrAlloc, ATTR_DOMAIN_CORNER, ATTR_DOMAIN_EDGE, ATTR_DOMAIN_POINT, ATTR_TYPE_BYTE_COLOR,
    ATTR_TYPE_FLOAT, ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT, ATTR_TYPE_INT32_2D,
};

use crate::mesh_object::new_mesh;

/// A mesh with one material. A face is smooth: it does not say that it is flat.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MeshData {
    pub vertices: Vec<[f32; 3]>,
    /// The vertices of the faces, one face after the other.
    pub corners: Vec<i32>,
    /// The first corner of each face, and the number of corners at the end.
    pub offsets: Vec<i32>,
    /// Values of the vertices, by name.
    pub layers: Vec<(&'static str, VertexLayer)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VertexLayer {
    /// sRGB, and an alpha that is linear. A material gets linear colours.
    Color(Vec<[u8; 4]>),
    Number(Vec<f32>),
    Vector(Vec<[f32; 3]>),
}

/// One attribute of a mesh, as the file has it.
pub(crate) struct Attribute<'a> {
    pub(crate) name: &'a str,
    pub(crate) data_type: i16,
    pub(crate) domain: u8,
    pub(crate) count: usize,
    pub(crate) data: Vec<u8>,
}

impl MeshData {
    /// Write the datablock at `ptr`.
    pub fn write(&self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, material: u64) {
        let layers = self.layers.iter().map(|(name, layer)| {
            let (data_type, count, data) = match layer {
                VertexLayer::Color(colors) => (ATTR_TYPE_BYTE_COLOR, colors.len(), colors.as_flattened().to_vec()),
                VertexLayer::Number(numbers) => (ATTR_TYPE_FLOAT, numbers.len(), float_bytes(numbers)),
                VertexLayer::Vector(vectors) => (ATTR_TYPE_FLOAT3, vectors.len(), float_bytes(vectors.as_flattened())),
            };
            Attribute { name, data_type, domain: ATTR_DOMAIN_POINT, count, data }
        });
        self.write_with(ptrs, out, ptr, name, material, layers.collect());
    }

    /// The same with `more` attributes in place of the `layers`.
    pub(crate) fn write_with(&self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, material: u64, more: Vec<Attribute>) {
        let (edges, corner_edges) = edges(&self.corners, &self.offsets);
        let numbers = |name, data_type, domain, count, data| Attribute { name, data_type, domain, count, data };
        let mut attributes = vec![
            numbers("position", ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, self.vertices.len(), float_bytes(self.vertices.as_flattened())),
            numbers(".edge_verts", ATTR_TYPE_INT32_2D, ATTR_DOMAIN_EDGE, edges.len(), int_bytes(edges.as_flattened())),
            numbers(".corner_vert", ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, self.corners.len(), int_bytes(&self.corners)),
            numbers(".corner_edge", ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, self.corners.len(), int_bytes(&corner_edges)),
        ];
        attributes.extend(more);

        let [slots, offsets_ptr, attributes_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let mut mesh = new_mesh();
        mesh.text("id.name", &format!("ME{name}"))
            .ptr("mat", slots)
            .i16("totcol", 1)
            .i32("totvert", self.vertices.len() as i32)
            .i32("totedge", edges.len() as i32)
            .i32("totpoly", self.offsets.len() as i32 - 1)
            .i32("totloop", self.corners.len() as i32)
            .ptr("poly_offset_indices", offsets_ptr)
            .ptr("attribute_storage.dna_attributes", attributes_ptr)
            .i32("attribute_storage.dna_attributes_num", attributes.len() as i32);
        let mut texts = Vec::new();
        let uv_layer = attributes.iter().find(|a| a.data_type == ATTR_TYPE_FLOAT2 && a.domain == ATTR_DOMAIN_CORNER);
        if let Some(layer) = uv_layer {
            for field in ["active_uv_map_attribute", "default_uv_map_attribute"] {
                let text = ptrs.alloc();
                mesh.ptr(field, text);
                texts.push((text, layer.name));
            }
        }
        mesh.write(out, b"ME\0\0", ptr);
        write_block(out, b"DATA", 0, slots, 1, &material.to_le_bytes());
        write_attributes(ptrs, out, attributes_ptr, &attributes, texts);
        write_block(out, b"DATA", 0, offsets_ptr, 1, &int_bytes(&self.offsets));
    }
}

/// Write the list of `attributes` at `ptr`, and the `texts` (address, content) with the names.
pub(crate) fn write_attributes<'a>(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, attributes: &[Attribute<'a>], mut texts: Vec<(u64, &'a str)>) {
    let blocks: Vec<[u64; 3]> = attributes.iter().map(|_| std::array::from_fn(|_| ptrs.alloc())).collect();
    let heads: Vec<u8> = attributes.iter().zip(&blocks).flat_map(|(a, [name, array, _])| build_attribute(*name, a.data_type, a.domain, *array)).collect();
    write_block(out, b"DATA", layout("Attribute").sdna_index, ptr, attributes.len() as u32, &heads);
    for (attribute, [name, array, data]) in attributes.iter().zip(&blocks) {
        texts.push((*name, attribute.name));
        write_block(out, b"DATA", layout("AttributeArray").sdna_index, *array, 1, &build_attribute_array(*data, attribute.count as i64));
        write_block(out, b"DATA", 0, *data, 1, &attribute.data);
    }
    for (ptr, text) in texts {
        write_block(out, b"DATA", 0, ptr, 1, &[text.as_bytes(), &[0]].concat());
    }
}

fn int_bytes(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

fn float_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// The two vertices of each edge, and the edge of each corner (from its vertex to the next one).
fn edges(corners: &[i32], offsets: &[i32]) -> (Vec<[i32; 2]>, Vec<i32>) {
    // An edge as one number is quick to sort: the lower vertex, then the higher one.
    let sides: Vec<u64> = offsets.par_windows(2)
        .flat_map_iter(|ends| {
            let face = &corners[ends[0] as usize..ends[1] as usize];
            face.iter().zip(face.iter().cycle().skip(1)).map(|(a, b)| ((*a.min(b) as u64) << 32) | *a.max(b) as u64)
        })
        .collect();
    let mut edges = sides.clone();
    edges.par_sort_unstable();
    edges.dedup();
    let corner_edges = sides.par_iter().map(|side| edges.binary_search(side).expect("each side is an edge") as i32).collect();
    (edges.into_iter().map(|edge| [(edge >> 32) as i32, edge as i32]).collect(), corner_edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::blender_bmesh::Layer;
    use starbreaker_blend::mesh_file::StoredMesh;
    use starbreaker_blend::reader::BlendFile;
    use starbreaker_blend::BLEND_MAGIC;

    #[test]
    fn an_edge_has_the_two_vertices_of_its_corner() {
        let (edges, corner_edges) = edges(&[0, 1, 2, 0, 2, 3], &[0, 3, 6]);
        assert_eq!(edges, [[0, 1], [0, 2], [0, 3], [1, 2], [2, 3]]);
        assert_eq!(corner_edges, [0, 3, 1, 1, 4, 2]);
    }

    #[test]
    fn a_vertex_keeps_its_colour_its_number_and_its_vector() {
        let mesh = MeshData {
            vertices: vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            corners: vec![0, 1, 2, 0, 2, 3],
            offsets: vec![0, 3, 6],
            layers: vec![("Tint", VertexLayer::Color(vec![[1, 2, 3, 4]; 4])), ("Depth", VertexLayer::Number(vec![0.0, 1.0, 2.0, 3.0])), ("Place", VertexLayer::Vector(vec![[1.0, 2.0, 3.0]; 4]))],
        };
        let mut out = BLEND_MAGIC.to_vec();
        mesh.write(&mut PtrAlloc::new(0x1000), &mut out, 0x500, "ground", 0x10);
        let stored = StoredMesh::read(&BlendFile::parse(&out).unwrap(), "ground").unwrap();
        let arrays = &stored.mesh.arrays;
        let corners: Vec<i32> = arrays.corner_verts.iter().map(|vertex| *vertex as i32).collect();
        assert_eq!((&arrays.positions, corners, arrays.edges.len()), (&mesh.vertices, mesh.corners, 5));
        assert_eq!(stored.mesh.vert_names, ["Tint", "Depth", "Place"]);
        assert_eq!(arrays.vert_layers, [Layer::ByteColor(vec![[1, 2, 3, 4]; 4]), Layer::Float(vec![0.0, 1.0, 2.0, 3.0]), Layer::Float3(vec![[1.0, 2.0, 3.0]; 4])]);
    }
}
