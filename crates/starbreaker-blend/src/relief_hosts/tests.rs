//! Tests of what the recorded passes (`tests/relief_hosts.rs`) do not show by themselves.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{Answer, HostLayer, Material, Mesh, Object, SOURCE_SIZE_LAYER, Scene, Slot, Variant, find_foreign_hosts, srgb};
use crate::blender_bmesh::{Layer, MeshArrays};
use crate::blender_matrix::IDENTITY;

#[test]
fn a_colour_that_no_face_changes_keeps_its_bytes() {
    // The reference reads and writes the whole layer; the port writes only the corners of bound
    // faces.
    for value in 0..=255 {
        let bytes = [value, 255 - value, value / 2, value];
        assert_eq!(srgb::to_bytes(srgb::from_bytes(bytes)), bytes);
    }
}

#[test]
fn a_colour_near_the_border_of_two_bytes_gets_the_byte_of_blender() {
    // Blender 5.1.2 stores 235 for this float. A constant that is one float too high gives 236. The
    // value is far enough from the border to give 235 on each processor (`inverse_root`).
    let value = f32::from_bits(0x3f55_b8d8); // 0.83485174
    assert_eq!(srgb::to_bytes([value; 4])[..3], [235; 3]);
}

/// A square of 1 m at height `z`, with all its corners in slot 0.
fn square(z: f32) -> Arc<Mesh> {
    squares(&[(0.0, z, 0)])
}

/// Squares of 1 m: the place along x, the height and the slot of each.
fn squares(all: &[(f32, f32, i32)]) -> Arc<Mesh> {
    let count = all.len() as u32;
    let of_square = |values: [u32; 4]| (0..count).flat_map(move |square| values.map(|value| 4 * square + value)).collect::<Vec<_>>();
    let arrays = MeshArrays {
        positions: all.iter().flat_map(|&(x, z, _)| [[x, 0.0, z], [x + 1.0, 0.0, z], [x + 1.0, 1.0, z], [x, 1.0, z]]).collect(),
        edges: (0..count).flat_map(|square| [[0, 1], [1, 2], [2, 3], [0, 3]].map(|edge| edge.map(|vert| 4 * square + vert))).collect(),
        corner_verts: of_square([0, 1, 2, 3]),
        corner_edges: of_square([0, 1, 2, 3]),
        face_offsets: (0..=count as i32).map(|square| 4 * square).collect(),
        material_index: all.iter().map(|&(_, _, slot)| slot).collect(),
        corner_layers: vec![Layer::Float2([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].repeat(all.len()))],
        ..MeshArrays::default()
    };
    Arc::new(Mesh { arrays, vert_names: Vec::new(), corner_names: vec!["UVMap".to_string()] })
}

pub(super) fn object(mesh: Arc<Mesh>, material: u32) -> Object {
    Object {
        mesh,
        matrix: IDENTITY,
        is_drawn: true,
        takes_decals: true,
        decal_lift: 0.002,
        lift_group: None,
        items: Vec::new(),
        slots: vec![Slot::Material(material)],
        added_slots: Vec::new(),
    }
}

/// Rectangles (low x, low y, high x, high y, height, slot) that share the points at one place.
pub(super) fn rectangles(faces: &[([f32; 4], f32, i32)]) -> Arc<Mesh> {
    let mut arrays = MeshArrays { face_offsets: vec![0], ..MeshArrays::default() };
    for &([left, low, right, high], z, slot) in faces {
        let corners = [[left, low, z], [right, low, z], [right, high, z], [left, high, z]].map(|point| {
            let place = arrays.positions.iter().position(|own| *own == point);
            place.unwrap_or_else(|| {
                arrays.positions.push(point);
                arrays.positions.len() - 1
            }) as u32
        });
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let place = arrays.edges.iter().position(|edge| *edge == [a, b] || *edge == [b, a]);
            arrays.corner_edges.push(place.unwrap_or_else(|| {
                arrays.edges.push([a, b]);
                arrays.edges.len() - 1
            }) as u32);
        }
        arrays.corner_verts.extend(corners);
        arrays.face_offsets.push(arrays.corner_verts.len() as i32);
        arrays.material_index.push(slot);
    }
    arrays.corner_layers = vec![Layer::Float2(vec![[0.0; 2]; arrays.corner_verts.len()])];
    Arc::new(Mesh { arrays, vert_names: Vec::new(), corner_names: vec!["UVMap".to_string()] })
}

pub(super) fn with_slots(mesh: Arc<Mesh>, slots: &[u32]) -> Object {
    Object { slots: slots.iter().map(|&material| Slot::Material(material)).collect(), ..object(mesh, 0) }
}

/// The answer for a relief decal (material 0) on hosts of materials 1 and 2.
fn answer(objects: &[Object], refused: &[(u32, u32)]) -> Answer {
    let host = Material { is_host: true, ..Material::default() };
    let materials = [Material { is_relief: true, ..Material::default() }, host, host];
    find_foreign_hosts(&Scene {
        objects,
        materials: &materials,
        refused: &refused.iter().copied().collect::<BTreeSet<_>>(),
        alpha_map: &|_| None,
        layers: &[HostLayer { graph: "UVMap", host: "starbreaker_decal_host_uv", is_color: false }],
    })
    .unwrap()
}

fn host_of(answer: &Answer) -> Option<u32> {
    let object = answer.objects.iter().find(|object| object.object == 0)?;
    object.slots.iter().find_map(|slot| match slot {
        Slot::Variant { variant: Variant::Host(host), .. } => Some(*host),
        _ => None,
    })
}

#[test]
fn an_object_that_is_not_drawn_and_a_radar_card_are_no_hosts() {
    let scene = || vec![object(square(0.001), 0), object(square(0.0005), 1), object(square(0.0), 2)];
    assert_eq!(host_of(&answer(&scene(), &[])), Some(1));
    let mut hidden = scene();
    hidden[1].is_drawn = false;
    assert_eq!(host_of(&answer(&hidden, &[])), Some(2));
    let mut card = scene();
    card[1].takes_decals = false;
    assert_eq!(host_of(&answer(&card, &[])), Some(2));
}

#[test]
fn a_face_with_no_clone_stays_unbound() {
    let found = answer(&[object(square(0.001), 0), object(square(0.0), 1)], &[(0, 1)]);
    assert_eq!(host_of(&found), None);
    assert_eq!((found.objects[0].over.len(), found.objects[0].bound, found.objects[0].mesh.as_ref()), (1, 0, None));
}

/// The front stripes of the Golem (WOR-4186): the split of a paint adds a slot for a host of the object itself. The faces in
/// it are none of this pass, so a host on another object must not take that slot.
#[test]
fn an_added_slot_with_faces_that_stay_is_not_free() {
    let own = |host: u32| Slot::Variant { decal: 0, variant: Variant::Host(host) };
    let mut ship = object(squares(&[(0.0, 0.0, 1), (0.0, 0.001, 2), (2.0, 0.001, 0)]), 0);
    ship.slots.extend([Slot::Material(1), own(1)]);
    ship.added_slots = vec![2];
    let found = answer(&[ship, object(squares(&[(2.0, 0.0, 0)]), 2)], &[]);
    let ship = &found.objects[0];
    let slots = &ship.mesh.as_ref().unwrap().arrays.material_index;
    let drawn: Vec<Slot> = slots.iter().map(|&slot| ship.slots[slot as usize]).collect();
    assert_eq!(drawn, [Slot::Material(1), own(1), own(2)]);
    assert_eq!(ship.added_slots, [2, 3]);
}

/// WOR-4195: the border of a lamp cuts the relief round it into parts smaller than the distance to
/// the hull of another object. They keep the host of the face they were cut from.
#[test]
fn a_cut_part_reaches_as_far_as_the_face_it_was_cut_from() {
    let host = |source_size: Option<f32>| {
        let mut part = Arc::unwrap_or_clone(square(0.0));
        part.arrays.positions.iter_mut().for_each(|[x, y, z]| (*x, *y, *z) = (0.4 + 0.1 * *x, 0.4 + 0.1 * *y, 0.5));
        if let Some(size) = source_size {
            part.arrays.corner_layers.push(Layer::Float(vec![size; 4]));
            part.corner_names.push(SOURCE_SIZE_LAYER.to_string());
        }
        host_of(&answer(&[object(Arc::new(part), 0), object(square(0.0), 1)], &[]))
    };
    assert_eq!(host(Some(1.0)), Some(1), "cut from a face of 1 m, 0.5 m over the hull");
    assert_eq!(host(Some(0.3)), None, "cut from a face of 0.3 m");
    assert_eq!(host(Some(0.0)), None, "not cut");
    assert_eq!(host(None), None, "a mesh with no cut");
}
