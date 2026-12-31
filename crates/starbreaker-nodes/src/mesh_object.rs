//! New mesh objects with one of the fixed shapes and one material: [`MeshObject`]. New objects that
//! show a mesh from elsewhere, or nothing: [`SceneObject`]; [`new_mesh`] is the block of a mesh for
//! the first.
//!
//! `data/mesh_objects.json` has the shapes, and the fields of an object and a mesh that Blender
//! has just made (recorded with `blender_addon/scripts/mesh_object_data.py` at the tag
//! `last-material-builder`). The edges are made here: Blender gives them no fixed order.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use starbreaker_blend::constraint::CopyRotation;
use starbreaker_blend::dna::{layout, Record};
use starbreaker_blend::{
    allocate_idprop_blocks, build_attribute, build_attribute_array, write_block, write_idprop_blocks, IdPropValue, PtrAlloc,
    ATTR_DOMAIN_CORNER, ATTR_DOMAIN_EDGE, ATTR_DOMAIN_FACE, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT,
    ATTR_TYPE_INT32_2D, NodesModifier,
};

use crate::data::record;
use crate::view::{camera_object, light_object};

const MESH_OBJECTS_JSON: &str = include_str!("../data/mesh_objects.json");
/// `CD_PROP_BOOL` as an `Attribute.data_type`.
const ATTR_TYPE_BOOL: i16 = 0;
/// `OB_WIRE` in `Object.dt`.
const DRAW_WIRE: f64 = 2.0;
/// `OB_EMPTY` in `Object.type`, and `OB_PLAINAXES` and `OB_CUBE` in `Object.empty_drawtype`.
const EMPTY: f64 = 0.0;
const DRAW_AXES: f64 = 2.0;
const DRAW_CUBE: f64 = 5.0;
/// `Object.ima_ofs` of a new empty. Blender sets it to 0 for every other type, so the stored mesh object has 0.
const EMPTY_IMAGE_OFFSET: [f32; 2] = [-0.5; 2];

/// `OB_HIDE_*` in `Object.visibility_flag`: the viewport, the render, and the rays that do not see the object.
pub const HIDE_VIEWPORT: i16 = 1 << 0;
pub const HIDE_RENDER: i16 = 1 << 2;
pub const HIDE_DIFFUSE: i16 = 1 << 4;
pub const HIDE_GLOSSY: i16 = 1 << 5;
pub const HIDE_SHADOW: i16 = 1 << 8;

/// A mesh that is the same each time.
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
pub(crate) struct ShapeData {
    pub(crate) vertices: Vec<[f32; 3]>,
    pub(crate) faces: Vec<Vec<i32>>,
    pub(crate) attributes: BTreeMap<String, AttributeData>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AttributeData {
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
        let mesh_ptr = ptrs.alloc();
        let object = SceneObject {
            name: self.name,
            shows: Shows::Mesh { ptr: mesh_ptr, slots: &[0] },
            parent: self.parent,
            location: self.location,
            rotation: self.rotation,
            scale: self.scale,
            turns_with: 0,
            hidden_from: self.hidden_from,
            wire: self.wire,
            properties: self.properties,
        };
        let object_ptr = object.write(ptrs, out);
        write_mesh(ptrs, out, mesh_ptr, self.name, self.shape.data(), self.vertex_scale, self.material);
        object_ptr
    }
}

/// What an object shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows<'a> {
    /// The mesh at this address. `slots`: the material that the object has in each slot, 0 for the one of the mesh.
    Mesh { ptr: u64, slots: &'a [u64] },
    /// The mesh at this address through a modifier with this name.
    Modified { ptr: u64, name: &'a str, modifier: NodesModifier },
    /// An empty: the box from -1 to 1.
    Cube,
    /// An empty: its three axes.
    Axes,
    /// The camera at this address.
    Camera(u64),
    /// The light at this address.
    Light(u64),
}

/// One object without its mesh.
#[derive(Debug, Clone)]
pub struct SceneObject<'a> {
    pub name: &'a str,
    pub shows: Shows<'a>,
    /// The address of the parent.
    pub parent: u64,
    pub location: [f32; 3],
    /// XYZ Euler angles, in radians.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    /// The address of an object whose rotation in the world this one takes, 0 for none.
    pub turns_with: u64,
    /// `HIDE_*` bits.
    pub hidden_from: i16,
    /// Blender draws only the edges in the viewport.
    pub wire: bool,
    pub properties: Vec<(String, IdPropValue)>,
}

impl SceneObject<'_> {
    /// Write the datablock. Gives its address.
    pub fn write(self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>) -> u64 {
        let object_ptr = ptrs.alloc();
        let properties = allocate_idprop_blocks(ptrs, self.properties);
        let mut object = record("Object", match self.shows {
            Shows::Camera(_) => camera_object(),
            Shows::Light(_) => light_object(),
            Shows::Mesh { .. } | Shows::Modified { .. } | Shows::Cube | Shows::Axes => &mesh_objects().object,
        });
        let new_flags = object.whole_number("restrictflag") as i16;
        object
            .text("id.name", &format!("OB{}", self.name))
            .ptr("id.properties", properties.as_ref().map_or(0, |p| p.root_ptr))
            .ptr("parent", self.parent)
            .floats("loc", &self.location)
            .floats("rot", &self.rotation)
            .floats("size", &self.scale)
            .i16("restrictflag", new_flags | self.hidden_from);
        if self.wire {
            object.number("dt", DRAW_WIRE);
        }
        let constraint = (self.turns_with != 0).then(|| CopyRotation::new(self.turns_with, ptrs));
        if let Some(constraint) = &constraint {
            object.list("constraints", &[constraint.ptr]);
        }
        let mut slots = None;
        match self.shows {
            Shows::Mesh { ptr, slots: own } => {
                object.ptr("data", ptr);
                if !own.is_empty() {
                    let [materials, links] = std::array::from_fn(|_| ptrs.alloc());
                    object.ptr("mat", materials).ptr("matbits", links).i32("totcol", own.len() as i32).i32("actcol", 1);
                    slots = Some((materials, links, own));
                }
            }
            Shows::Modified { ptr, modifier, .. } => _ = object.ptr("data", ptr).list("modifiers", &[modifier.ptr]),
            Shows::Camera(ptr) | Shows::Light(ptr) => _ = object.ptr("data", ptr),
            Shows::Cube => _ = object.number("type", EMPTY).number("empty_drawtype", DRAW_CUBE).floats("ima_ofs", &EMPTY_IMAGE_OFFSET),
            Shows::Axes => _ = object.number("type", EMPTY).number("empty_drawtype", DRAW_AXES).floats("ima_ofs", &EMPTY_IMAGE_OFFSET),
        }
        object.write(out, b"OB\0\0", object_ptr);
        if let Some(properties) = &properties {
            write_idprop_blocks(out, properties);
        }
        if let Some(constraint) = constraint {
            constraint.write(out);
        }
        if let Shows::Modified { name, modifier, .. } = self.shows {
            modifier.write(out, name, (0, 0), 0, true);
        }
        if let Some((materials, links, own)) = slots {
            let mut is_linked: Vec<u8> = own.iter().map(|material| (*material != 0).into()).collect();
            is_linked.resize(own.len().next_multiple_of(8), 0);
            write_block(out, b"DATA", 0, materials, 1, &own.iter().flat_map(|material| material.to_le_bytes()).collect::<Vec<_>>());
            write_block(out, b"DATA", 0, links, 1, &is_linked);
        }
        object_ptr
    }
}

/// The `Mesh` block of a mesh that Blender has just made.
pub fn new_mesh() -> Record {
    record("Mesh", &mesh_objects().mesh)
}

/// One attribute of a mesh, as the file has it.
pub(crate) struct Attribute<'a> {
    pub(crate) name: &'a str,
    pub(crate) data_type: i16,
    pub(crate) domain: u8,
    pub(crate) count: usize,
    pub(crate) data: Vec<u8>,
}

pub(crate) fn write_mesh(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, shape: &ShapeData, vertex_scale: [f32; 3], material: u64) {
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
    let mut mesh = new_mesh();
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
    write_attributes(ptrs, out, attributes_ptr, &attributes, texts);
    write_block(out, b"DATA", 0, offsets_ptr, 1, &int_bytes(&offsets));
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

pub(crate) fn int_bytes(values: &[i32]) -> Vec<u8> {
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
    fn an_empty_shows_a_box_and_an_object_shows_a_mesh_from_elsewhere() {
        let write = |shows: Shows| {
            let object = SceneObject {
                name: "thing", shows, parent: 0x20, location: [1.0, 2.0, 3.0], rotation: [0.0; 3], scale: [4.0; 3], turns_with: 0, hidden_from: 0,
                wire: false, properties: Vec::new(),
            };
            let mut out = BLEND_MAGIC.to_vec();
            object.write(&mut PtrAlloc::new(0x1000), &mut out);
            BlendFile::parse(&out).unwrap()
        };
        let at = |field: &str| layout("Object").offset(field);
        let numbers = |file: &BlendFile| {
            let object = file.ids(b"OB").next().unwrap();
            (ptr_at(object.data, at("data")), object.data[at("type")], object.data[at("empty_drawtype")], i32_at(object.data, at("totcol")))
        };
        assert_eq!(numbers(&write(Shows::Cube)), (0, 0, 5, 0));
        assert_eq!(numbers(&write(Shows::Axes)), (0, 0, 2, 0));
        let file = write(Shows::Mesh { ptr: 0x99, slots: &[0, 0, 0, 0, 0, 0, 0, 0, 0x77] });
        assert_eq!(numbers(&file), (0x99, 1, 2, 9));
        let object = file.ids(b"OB").next().unwrap();
        let image_offset = |file: &BlendFile| [0, 4].map(|i| f32_at(file.ids(b"OB").next().unwrap().data, at("ima_ofs") + i));
        assert_eq!([Shows::Cube, Shows::Axes].map(|shows| image_offset(&write(shows))), [[-0.5; 2]; 2], "as Blender makes an empty");
        assert_eq!(image_offset(&file), [0.0; 2], "as Blender makes a mesh object");
        assert_eq!(file.ptr_array(ptr_at(object.data, at("mat"))), [0, 0, 0, 0, 0, 0, 0, 0, 0x77]);
        assert_eq!(file.block(ptr_at(object.data, at("matbits"))).unwrap().data[..9], [0, 0, 0, 0, 0, 0, 0, 0, 1], "the object has a material of its own");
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
