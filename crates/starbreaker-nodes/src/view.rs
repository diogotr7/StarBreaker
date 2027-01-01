//! What a scene needs to show one body: [`write_sphere`], [`Camera`] and [`Sun`].
//!
//! `data/view_objects.json` has the fields of a camera and a sun lamp that Blender has just made,
//! and of their objects (`blender_addon/scripts/view_object_data.py`).

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};
use starbreaker_blend::PtrAlloc;

use crate::data::record;
use crate::mesh_object::{write_mesh, ShapeData};

/// The parts of the sphere along the equator and from pole to pole. The outline of a sphere that
/// fills a picture of 1080 lines is then less than 0.05 pixels off. A chosen value, not game data.
const SEGMENTS: usize = 256;
const RINGS: usize = 128;

#[derive(Debug, Deserialize)]
struct ViewObjects {
    camera: Map<String, Value>,
    camera_object: Map<String, Value>,
    light: Map<String, Value>,
    light_object: Map<String, Value>,
}

fn view_objects() -> &'static ViewObjects {
    static DATA: LazyLock<ViewObjects> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../data/view_objects.json")).expect("view_objects.json is as the dump script writes it")
    });
    &DATA
}

/// The fields of a new camera object.
pub(crate) fn camera_object() -> &'static Map<String, Value> {
    &view_objects().camera_object
}

/// The fields of a new light object.
pub(crate) fn light_object() -> &'static Map<String, Value> {
    &view_objects().light_object
}

/// The data of a perspective camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera<'a> {
    pub name: &'a str,
    /// The focal length and the width of the sensor, in millimetres.
    pub lens: f32,
    pub sensor_width: f32,
    /// In units of the scene.
    pub clip_start: f32,
    pub clip_end: f32,
}

impl Camera<'_> {
    /// Write the datablock at `ptr`.
    pub fn write(&self, out: &mut Vec<u8>, ptr: u64) {
        record("Camera", &view_objects().camera)
            .text("id.name", &format!("CA{}", self.name))
            .f32("lens", self.lens)
            .f32("sensor_x", self.sensor_width)
            .f32("clipsta", self.clip_start)
            .f32("clipend", self.clip_end)
            .write(out, b"CA\0\0", ptr);
    }
}

/// The data of a sun lamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sun<'a> {
    pub name: &'a str,
    pub color: [f32; 3],
    /// W/m2 on a surface that faces the lamp.
    pub strength: f32,
    /// The angular diameter, in radians.
    pub angle: f32,
}

impl Sun<'_> {
    /// Write the datablock at `ptr`.
    pub fn write(&self, out: &mut Vec<u8>, ptr: u64) {
        let [red, green, blue] = self.color;
        record("Lamp", &view_objects().light)
            .text("id.name", &format!("LA{}", self.name))
            .f32("r", red)
            .f32("g", green)
            .f32("b", blue)
            .f32("energy", self.strength)
            .f32("energy_new", self.strength)
            .f32("sun_angle", self.angle)
            // The lamp has no node tree.
            .number("use_nodes", 0.0)
            .write(out, b"LA\0\0", ptr);
    }
}

/// Write the mesh of a smooth sphere around the origin, with its poles on Z, at `ptr`.
pub fn write_sphere(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, radius: f32, material: u64) {
    write_mesh(ptrs, out, ptr, name, &sphere(), [radius; 3], material);
}

/// The radius of such a mesh that has the sphere with this radius inside it, with a small gap. The middle of a flat face
/// is nearer to the centre than its corners.
pub fn radius_around(radius: f64) -> f64 {
    let face = (std::f64::consts::PI / SEGMENTS as f64).cos().powi(2);
    radius / (face * face)
}

/// The sphere of radius 1. A mesh is smooth when it does not say that its faces are flat.
fn sphere() -> ShapeData {
    let mut vertices = vec![[0.0, 0.0, 1.0]];
    for ring in 1..RINGS {
        let (radius, height) = (PI * ring as f32 / RINGS as f32).sin_cos();
        vertices.extend((0..SEGMENTS).map(|segment| {
            let (sin, cos) = (TAU * segment as f32 / SEGMENTS as f32).sin_cos();
            [radius * cos, radius * sin, height]
        }));
    }
    let south = vertices.len() as i32;
    vertices.push([0.0, 0.0, -1.0]);
    let at = |ring: usize, segment: usize| (1 + (ring - 1) * SEGMENTS + segment % SEGMENTS) as i32;
    let mut faces = Vec::with_capacity(SEGMENTS * RINGS);
    for segment in 0..SEGMENTS {
        faces.push(vec![0, at(1, segment), at(1, segment + 1)]);
        faces.extend((1..RINGS - 1).map(|ring| vec![at(ring, segment), at(ring + 1, segment), at(ring + 1, segment + 1), at(ring, segment + 1)]));
        faces.push(vec![at(RINGS - 1, segment), south, at(RINGS - 1, segment + 1)]);
    }
    ShapeData { vertices, faces, attributes: BTreeMap::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_object::{SceneObject, Shows};
    use starbreaker_blend::dna::layout;
    use starbreaker_blend::reader::{f32_at, i32_at, ptr_at, BlendFile};
    use starbreaker_blend::BLEND_MAGIC;

    #[test]
    fn the_sphere_is_closed_and_its_faces_look_out() {
        let sphere = sphere();
        assert_eq!((sphere.vertices.len(), sphere.faces.len()), (2 + 127 * 256, 128 * 256));
        let mut sides = std::collections::HashSet::new();
        for face in &sphere.faces {
            for (from, to) in face.iter().zip(face.iter().cycle().skip(1)) {
                assert!(sides.insert((*from, *to)), "each side belongs to one face in this direction");
            }
            let [a, b, c] = [0, 1, 2].map(|corner| sphere.vertices[face[corner] as usize].map(f64::from));
            let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1], p[2] - a[2]]);
            let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            assert!(normal.iter().zip(&a).map(|(n, a)| n * a).sum::<f64>() > 0.0, "{face:?}");
        }
        assert!(sides.iter().all(|(from, to)| sides.contains(&(*to, *from))), "the other face has the same side");
        for vertex in &sphere.vertices {
            assert!((vertex.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn the_sphere_has_the_radius_and_no_flat_faces() {
        let mut out = BLEND_MAGIC.to_vec();
        write_sphere(&mut PtrAlloc::new(0x1000), &mut out, 0x500, "body", 295.0, 0x10);
        let file = BlendFile::parse(&out).unwrap();
        let mesh = file.ids(b"ME").next().unwrap();
        assert_eq!((mesh.id_name(), mesh.old_ptr), ("body", 0x500));
        assert_eq!(i32_at(mesh.data, layout("Mesh").offset("totvert")), 2 + 127 * 256);
        // position, .edge_verts, .corner_vert and .corner_edge: no `sharp_face`.
        assert_eq!(i32_at(mesh.data, layout("Mesh").offset("attribute_storage.dna_attributes_num")), 4);
        let positions = file.blocks().find(|block| block.data.len() == (2 + 127 * 256) * 12).unwrap();
        assert_eq!([0, 4, 8].map(|at| f32_at(positions.data, at)), [0.0, 0.0, 295.0], "the north pole");
    }

    #[test]
    fn a_camera_and_a_sun_have_their_settings_and_objects() {
        let (mut ptrs, mut out) = (PtrAlloc::new(0x1000), BLEND_MAGIC.to_vec());
        for (name, shows) in [("eye", Shows::Camera(0x10)), ("star", Shows::Light(0x20))] {
            let object = SceneObject {
                name, shows, parent: 0, location: [1.0, 2.0, 3.0], rotation: [0.5, 0.0, 0.25], scale: [1.0; 3], turns_with: 0, hidden_from: 0, index: 0, wire: false,
                properties: Vec::new(),
                followers: Vec::new(),
            };
            object.write(&mut ptrs, &mut out);
        }
        Camera { name: "eye", lens: 50.0, sensor_width: 36.0, clip_start: 2.0, clip_end: 4000.0 }.write(&mut out, 0x10);
        Sun { name: "star", color: [1.0, 0.5, 0.25], strength: 4.5, angle: 0.07 }.write(&mut out, 0x20);
        let file = BlendFile::parse(&out).unwrap();
        let objects: Vec<_> = file.ids(b"OB").collect();
        let at = |field: &str| layout("Object").offset(field);
        assert_eq!(objects.iter().map(|o| (o.data[at("type")], ptr_at(o.data, at("data")))).collect::<Vec<_>>(), [(11, 0x10), (10, 0x20)]);
        assert_eq!([0, 4, 8].map(|i| f32_at(objects[0].data, at("rot") + i)), [0.5, 0.0, 0.25]);
        assert_eq!(objects[1].data[at("restrictflag")], 8, "a new lamp object is hidden from the camera");
        let camera = file.ids(b"CA").next().unwrap();
        let value = |field: &str| f32_at(camera.data, layout("Camera").offset(field));
        assert_eq!(["lens", "sensor_x", "sensor_y", "clipsta", "clipend"].map(value), [50.0, 36.0, 24.0, 2.0, 4000.0]);
        let sun = file.ids(b"LA").next().unwrap();
        let value = |field: &str| f32_at(sun.data, layout("Lamp").offset(field));
        assert_eq!(["r", "g", "b", "energy_new", "sun_angle"].map(value), [1.0, 0.5, 0.25, 4.5, 0.07]);
        assert_eq!(sun.data[layout("Lamp").offset("type")], 1, "a sun");
    }
}
