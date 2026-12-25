//! New mesh objects with one of the add-on's fixed shapes and one material: [`MeshObject`].
//!
//! `data/mesh_objects.json` has the shapes, and the fields of an object and a mesh that Blender
//! has just made (`blender_addon/scripts/mesh_object_data.py`). The edges are made here: Blender
//! gives them no fixed order.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::{
    allocate_idprop_blocks, build_attribute, build_attribute_array, write_block, write_idprop_blocks, IdPropValue, PtrAlloc,
    ATTR_DOMAIN_CORNER, ATTR_DOMAIN_EDGE, ATTR_DOMAIN_FACE, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT,
    ATTR_TYPE_INT32_2D,
};

use crate::data::record;

const MESH_OBJECTS_JSON: &str = include_str!("../data/mesh_objects.json");
/// `CD_PROP_BOOL` as an `Attribute.data_type`.
const ATTR_TYPE_BOOL: i16 = 0;
/// `OB_WIRE` in `Object.dt`.
const DRAW_WIRE: f64 = 2.0;

/// `OB_HIDE_*` in `Object.visibility_flag`: the rays that do not see the object.
pub const HIDE_DIFFUSE: i16 = 1 << 4;
pub const HIDE_GLOSSY: i16 = 1 << 5;
pub const HIDE_SHADOW: i16 = 1 << 8;

/// A mesh that the add-on makes the same each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The box from -1 to 1.
    FogBox,
    /// The sphere of radius 1.
    FogEllipsoid,
    /// The square from -1 to 1 with a UV layer.
    HoloCard,
}

#[derive(Debug, Deserialize)]
struct MeshObjects {
    object: Map<String, Value>,
    mesh: Map<String, Value>,
    shapes: FxHashMap<String, ShapeData>,
}

#[derive(Debug, Deserialize)]
struct ShapeData {
    vertices: Vec<[f32; 3]>,
    faces: Vec<Vec<i32>>,
    attributes: BTreeMap<String, AttributeData>,
}

#[derive(Debug, Deserialize)]
struct AttributeData {
    #[serde(rename = "type")]
    data_type: String,
    domain: String,
    values: Vec<Value>,
}

fn mesh_objects() -> &'static MeshObjects {
    static DATA: LazyLock<MeshObjects> =
        LazyLock::new(|| serde_json::from_str(MESH_OBJECTS_JSON).expect("mesh_objects.json is as the dump script writes it"));
    &DATA
}

impl Shape {
    /// The UV of the corners of each triangle. Empty for a shape with no UV layer.
    pub fn uv_triangles(self) -> Vec<[[f32; 2]; 3]> {
        let shape = self.data();
        let Some(layer) = shape.attributes.get("UVMap") else { return Vec::new() };
        let corner = |corner: usize| [0, 1].map(|axis| layer.values[corner][axis].as_f64().expect("a UV is two numbers") as f32);
        let mut first = 0;
        let mut triangles = Vec::new();
        for face in &shape.faces {
            triangles.extend((first + 1..first + face.len() - 1).map(|second| [first, second, second + 1].map(corner)));
            first += face.len();
        }
        triangles
    }

    fn data(self) -> &'static ShapeData {
        let name = match self {
            Self::FogBox => "fog_box",
            Self::FogEllipsoid => "fog_ellipsoid",
            Self::HoloCard => "holo_card",
        };
        mesh_objects().shapes.get(name).unwrap_or_else(|| panic!("mesh_objects.json has no {name}"))
    }
}

/// One object and its mesh. Both get the name.
#[derive(Debug, Clone)]
pub struct MeshObject<'a> {
    pub name: &'a str,
    pub shape: Shape,
    /// A factor on the vertices of the shape.
    pub vertex_scale: [f32; 3],
    /// The addresses of the material and the parent.
    pub material: u64,
    pub parent: u64,
    pub location: [f32; 3],
    /// XYZ Euler angles, in radians.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    /// `HIDE_*` bits.
    pub hidden_from: i16,
    /// Blender draws only the edges in the viewport.
    pub wire: bool,
    pub properties: Vec<(String, IdPropValue)>,
}

impl MeshObject<'_> {
    /// Write the object and the mesh as datablocks. Gives the address of the object.
    pub fn write(self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>) -> u64 {
        let [object_ptr, mesh_ptr, slots, slot_bits] = std::array::from_fn(|_| ptrs.alloc());
        let properties = allocate_idprop_blocks(ptrs, self.properties);
        let mut object = record("Object", &mesh_objects().object);
        object
            .text("id.name", &format!("OB{}", self.name))
            .ptr("id.properties", properties.as_ref().map_or(0, |p| p.root_ptr))
            .ptr("data", mesh_ptr)
            .ptr("parent", self.parent)
            .ptr("mat", slots)
            .ptr("matbits", slot_bits)
            .i32("totcol", 1)
            .i32("actcol", 1)
            .floats("loc", &self.location)
            .floats("rot", &self.rotation)
            .floats("size", &self.scale)
            .i16("restrictflag", self.hidden_from);
        if self.wire {
            object.number("dt", DRAW_WIRE);
        }
        object.write(out, b"OB\0\0", object_ptr);
        if let Some(properties) = &properties {
            write_idprop_blocks(out, properties);
        }
        // An empty slot of the object: the mesh has the material.
        write_block(out, b"DATA", 0, slots, 1, &0u64.to_le_bytes());
        write_block(out, b"DATA", 0, slot_bits, 1, &[0; 8]);
        write_mesh(ptrs, out, mesh_ptr, self.name, self.shape.data(), self.vertex_scale, self.material);
        object_ptr
    }
}

/// One attribute of a mesh, as the file has it.
struct Attribute<'a> {
    name: &'a str,
    data_type: i16,
    domain: u8,
    count: usize,
    data: Vec<u8>,
}

fn write_mesh(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, shape: &ShapeData, vertex_scale: [f32; 3], material: u64) {
    let corners: Vec<i32> = shape.faces.iter().flatten().copied().collect();
    let mut offsets = vec![0];
    offsets.extend(shape.faces.iter().scan(0, |end, face| {
        *end += face.len() as i32;
        Some(*end)
    }));
    let (edges, corner_edges) = edges(&shape.faces);
    let positions = shape.vertices.iter().flat_map(|vertex| (0..3).map(|axis| vertex[axis] * vertex_scale[axis]));
    let numbers = |name, data_type, domain, count, data| Attribute { name, data_type, domain, count, data };
    let mut attributes = vec![
        numbers("position", ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, shape.vertices.len(), positions.flat_map(f32::to_le_bytes).collect()),
        numbers(".edge_verts", ATTR_TYPE_INT32_2D, ATTR_DOMAIN_EDGE, edges.len(), int_bytes(edges.as_flattened())),
        numbers(".corner_vert", ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, corners.len(), int_bytes(&corners)),
        numbers(".corner_edge", ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, corners.len(), int_bytes(&corner_edges)),
    ];
    attributes.extend(shape.attributes.iter().map(|(name, stored)| stored.attribute(name)));

    let [slots, offsets_ptr, attributes_ptr] = std::array::from_fn(|_| ptrs.alloc());
    let mut mesh = record("Mesh", &mesh_objects().mesh);
    mesh.text("id.name", &format!("ME{name}"))
        .ptr("mat", slots)
        .i16("totcol", 1)
        .i32("totvert", shape.vertices.len() as i32)
        .i32("totedge", edges.len() as i32)
        .i32("totpoly", shape.faces.len() as i32)
        .i32("totloop", corners.len() as i32)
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
    let blocks: Vec<[u64; 3]> = attributes.iter().map(|_| std::array::from_fn(|_| ptrs.alloc())).collect();
    let heads: Vec<u8> = attributes.iter().zip(&blocks).flat_map(|(a, [name, array, _])| build_attribute(*name, a.data_type, a.domain, *array)).collect();
    write_block(out, b"DATA", layout("Attribute").sdna_index, attributes_ptr, attributes.len() as u32, &heads);
    for (attribute, [name, array, data]) in attributes.iter().zip(&blocks) {
        texts.push((*name, attribute.name));
        write_block(out, b"DATA", layout("AttributeArray").sdna_index, *array, 1, &build_attribute_array(*data, attribute.count as i64));
        write_block(out, b"DATA", 0, *data, 1, &attribute.data);
    }
    for (ptr, text) in texts {
        write_block(out, b"DATA", 0, ptr, 1, &[text.as_bytes(), &[0]].concat());
    }
    write_block(out, b"DATA", 0, offsets_ptr, 1, &int_bytes(&offsets));
}

fn int_bytes(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// The two vertices of each edge, and the edge of each corner (from its vertex to the next one).
fn edges(faces: &[Vec<i32>]) -> (Vec<[i32; 2]>, Vec<i32>) {
    let sides = |face: &'_ Vec<i32>| -> Vec<[i32; 2]> {
        let next = face.iter().cycle().skip(1);
        face.iter().zip(next).map(|(a, b)| [*a.min(b), *a.max(b)]).collect()
    };
    let sides: Vec<[i32; 2]> = faces.iter().flat_map(sides).collect();
    let mut edges = sides.clone();
    edges.sort_unstable();
    edges.dedup();
    let place = |side| edges.binary_search(side).expect("each side is an edge") as i32;
    let corner_edges = sides.iter().map(place).collect();
    (edges, corner_edges)
}

impl AttributeData {
    fn attribute<'n>(&self, name: &'n str) -> Attribute<'n> {
        let domain = match &*self.domain {
            "POINT" => ATTR_DOMAIN_POINT,
            "FACE" => ATTR_DOMAIN_FACE,
            "CORNER" => ATTR_DOMAIN_CORNER,
            _ => panic!("mesh_objects.json: the writer has no {} on {}", self.data_type, self.domain),
        };
        let float = |value: &Value| (value.as_f64().expect("a number") as f32).to_le_bytes();
        let (data_type, data) = match &*self.data_type {
            "BOOLEAN" => (ATTR_TYPE_BOOL, self.values.iter().map(|value| u8::from(value == true)).collect()),
            "FLOAT2" => (ATTR_TYPE_FLOAT2, self.values.iter().flat_map(|uv| uv.as_array().expect("two numbers")).flat_map(float).collect()),
            _ => panic!("mesh_objects.json: the writer has no {} on {}", self.data_type, self.domain),
        };
        Attribute { name, data_type, domain, count: self.values.len(), data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, BlendFile};
    use starbreaker_blend::BLEND_MAGIC;

    fn file(shape: Shape, vertex_scale: [f32; 3]) -> BlendFile {
        let object = MeshObject {
            name: "thing", shape, vertex_scale, material: 0x10, parent: 0x20,
            location: [1.0, 2.0, 3.0], rotation: [0.5, 0.0, 0.0], scale: [4.0, 5.0, 6.0], hidden_from: HIDE_SHADOW, wire: true,
            properties: vec![("mark".into(), IdPropValue::Bool(true))],
        };
        let mut out = BLEND_MAGIC.to_vec();
        object.write(&mut PtrAlloc::new(0x1000), &mut out);
        BlendFile::parse(&out).unwrap()
    }

    /// Attribute name -> its count and data.
    fn attributes(file: &BlendFile) -> BTreeMap<String, (u64, Vec<u8>)> {
        let mesh = file.ids(b"ME").next().unwrap();
        let heads = file.block(ptr_at(mesh.data, layout("Mesh").offset("attribute_storage.dna_attributes"))).unwrap();
        let data = |ptr: u64| file.block(ptr).unwrap().data;
        heads
            .data
            .chunks(layout("Attribute").size)
            .map(|head| {
                let name = data(ptr_at(head, 0));
                let array = data(ptr_at(head, 16));
                (cstr(name, 0, name.len()).to_string(), (ptr_at(array, 16), data(ptr_at(array, 0)).to_vec()))
            })
            .collect()
    }

    #[test]
    fn each_shape_is_closed_or_one_face() {
        for (shape, vertices, edge_count, faces, corners) in
            [(Shape::FogBox, 8, 12, 6, 24), (Shape::FogEllipsoid, 482, 992, 512, 1984), (Shape::HoloCard, 4, 4, 1, 4)]
        {
            let file = file(shape, [1.0; 3]);
            let mesh = file.ids(b"ME").next().unwrap();
            let count = |field: &str| i32_at(mesh.data, layout("Mesh").offset(field));
            assert_eq!([count("totvert"), count("totedge"), count("totpoly"), count("totloop")], [vertices, edge_count, faces, corners], "{shape:?}");
            let attributes = attributes(&file);
            for (name, wanted) in [("position", vertices), (".edge_verts", edge_count), (".corner_vert", corners), (".corner_edge", corners)] {
                assert_eq!(attributes[name].0, wanted as u64, "{shape:?} {name}");
            }
        }
    }

    #[test]
    fn an_edge_has_the_two_vertices_of_its_corner() {
        let (edges, corner_edges) = edges(&[vec![0, 1, 2], vec![0, 2, 3]]);
        assert_eq!(edges, [[0, 1], [0, 2], [0, 3], [1, 2], [2, 3]]);
        assert_eq!(corner_edges, [0, 3, 1, 1, 4, 2]);
    }

    #[test]
    fn the_object_has_its_settings_and_the_mesh_its_size_and_uv_layer() {
        let file = file(Shape::HoloCard, [0.5, 0.25, 1.0]);
        let object = file.ids(b"OB").next().unwrap();
        let at = |field: &str| layout("Object").offset(field);
        assert_eq!((object.id_name(), ptr_at(object.data, at("parent")), object.data[at("dt")]), ("thing", 0x20, 2));
        assert_eq!([0, 1, 2].map(|i| f32_at(object.data, at("size") + 4 * i)), [4.0, 5.0, 6.0]);
        assert_eq!(object.data[at("restrictflag") + 1], 1, "hidden from shadow rays");
        assert_eq!(f32_at(object.data, at("parentinv")), 1.0, "a field of the new object");

        let mesh = file.ids(b"ME").next().unwrap();
        assert_eq!((mesh.id_name(), ptr_at(object.data, at("data"))), ("thing", mesh.old_ptr));
        let slot = file.block(ptr_at(mesh.data, layout("Mesh").offset("mat"))).unwrap();
        assert_eq!(ptr_at(slot.data, 0), 0x10);
        let layer = file.block(ptr_at(mesh.data, layout("Mesh").offset("active_uv_map_attribute"))).unwrap();
        assert_eq!(cstr(layer.data, 0, layer.data.len()), "UVMap");

        let attributes = attributes(&file);
        let floats = |name: &str| (0..attributes[name].1.len() / 4).map(|i| f32_at(&attributes[name].1, 4 * i)).collect::<Vec<_>>();
        assert_eq!(floats("position"), [-0.5, -0.25, 0.0, 0.5, -0.25, 0.0, 0.5, 0.25, 0.0, -0.5, 0.25, 0.0]);
        // The canvas is seen from the back of the card: its right edge is at -X.
        assert_eq!(floats("UVMap"), [1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
    }
}
