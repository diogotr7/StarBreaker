//! The geometry is that of the old add-on in Blender, bit for bit:
//! `tests/data/projected_decals_fixture.py` runs its code (tag `last-material-builder`) and says how to
//! read its records. Then hand-made cases of the cut.

use std::collections::HashSet;
use std::iter::Peekable;
use std::str::Lines;
use std::sync::Arc;

use super::clip::clip_to_box;
use super::*;
use crate::blender_bmesh::Layer;
use crate::blender_matrix::Mat4;
use crate::relief_hosts::Mesh;

const FIXTURE: &str = include_str!("../../tests/data/projected_decals.txt");

fn bytes(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn numbers<const W: usize, T>(text: &str, read: fn([u8; W]) -> T) -> Vec<T> {
    bytes(text).chunks_exact(W).map(|chunk| read(chunk.try_into().unwrap())).collect()
}

fn rows<const W: usize, const N: usize, T: Copy>(text: &str, read: fn([u8; W]) -> T) -> Vec<[T; N]> {
    numbers(text, read).chunks_exact(N).map(|row| std::array::from_fn(|i| row[i])).collect()
}

fn frame(text: &str) -> Frame {
    rows(text, f64::from_le_bytes).try_into().unwrap()
}

fn point(text: &str) -> [f64; 3] {
    rows(text, f64::from_le_bytes)[0]
}

/// A matrix by columns from its rows.
fn matrix(text: &str) -> Mat4 {
    let by_rows: Vec<[f32; 4]> = rows(text, f32::from_le_bytes);
    std::array::from_fn(|column| std::array::from_fn(|row| by_rows[row][column]))
}

fn some<'a, T>(text: &'a str, read: impl Fn(&'a str) -> T) -> Option<T> {
    (text != "-").then(|| read(text))
}

fn list(text: &str) -> Vec<u32> {
    some(text, |text| text.split(',').map(|number| number.parse().unwrap()).collect()).unwrap_or_default()
}

/// The records that start with `kind`, as words.
fn records(kind: &str) -> Vec<Vec<&'static str>> {
    FIXTURE.lines().map(|line| line.split(' ').collect::<Vec<_>>()).filter(|words| words[0] == kind).collect()
}

fn layer(kind: &str, text: &str) -> Layer {
    match kind {
        "f1" => Layer::Float(numbers(text, f32::from_le_bytes)),
        "f2" => Layer::Float2(rows(text, f32::from_le_bytes)),
        "f3" => Layer::Float3(rows(text, f32::from_le_bytes)),
        "f4" => Layer::FloatColor(rows(text, f32::from_le_bytes)),
        "b4" => Layer::ByteColor(rows(text, u8::from_le_bytes)),
        "s2" => Layer::Short2(rows(text, i16::from_le_bytes)),
        "i1" => Layer::Int(numbers(text, i32::from_le_bytes)),
        "t1" => Layer::Bool(bytes(text).into_iter().map(|byte| byte != 0).collect()),
        kind => panic!("type {kind}"),
    }
}

/// A mesh of the fixture, and the names of its face layers.
fn read_mesh(lines: &mut Peekable<Lines>) -> (Mesh, Vec<String>) {
    let (mut mesh, mut face_names) = (Mesh::default(), Vec::new());
    mesh.arrays.face_offsets = numbers(lines.next().unwrap().strip_prefix("offsets ").unwrap(), i32::from_le_bytes);
    while let Some(line) = lines.next_if(|line| line.starts_with("attribute ")) {
        let (head, values) = line.rsplit_once(' ').unwrap();
        let words: Vec<&str> = head.splitn(4, ' ').collect();
        let (domain, kind, name) = (words[1], words[2], words[3]);
        let arrays = &mut mesh.arrays;
        let flags = || bytes(values).into_iter().map(|byte| byte != 0).collect();
        match name {
            "position" => arrays.positions = rows(values, f32::from_le_bytes),
            ".edge_verts" => arrays.edges = rows(values, u32::from_le_bytes),
            ".corner_vert" => arrays.corner_verts = numbers(values, u32::from_le_bytes),
            ".corner_edge" => arrays.corner_edges = numbers(values, u32::from_le_bytes),
            "material_index" => arrays.material_index = numbers(values, i32::from_le_bytes),
            "sharp_face" => arrays.sharp_face = flags(),
            "sharp_edge" => arrays.sharp_edge = flags(),
            _ => {
                let (names, layers) = match domain {
                    "P" => (&mut mesh.vert_names, &mut arrays.vert_layers),
                    "F" => (&mut face_names, &mut arrays.face_layers),
                    "C" => (&mut mesh.corner_names, &mut arrays.corner_layers),
                    _ => continue,
                };
                names.push(name.to_string());
                layers.push(layer(kind, values));
            }
        }
    }
    (mesh, face_names)
}

/// The layers by name, and their bits: a zero of the other sign is another value.
fn layers(names: &[String], layers: &[Layer]) -> Vec<(String, String)> {
    let mut out: Vec<_> = names.iter().cloned().zip(layers.iter().map(|layer| format!("{layer:?}"))).collect();
    out.sort();
    out
}

fn assert_same_mesh(what: &str, (got, got_faces): (&Mesh, &[String]), (want, want_faces): (&Mesh, &[String])) {
    let bits = |mesh: &Mesh| mesh.arrays.positions.iter().map(|position| position.map(f32::to_bits)).collect::<Vec<_>>();
    // Blender numbers the edges in another order.
    let edges = |mesh: &Mesh| {
        let mut edges: Vec<_> = mesh.arrays.edges.iter().map(|&[a, b]| [a.min(b), a.max(b)]).collect();
        edges.sort_unstable();
        edges
    };
    assert_eq!(got.arrays.face_offsets, want.arrays.face_offsets, "{what}: faces");
    assert_eq!(got.arrays.corner_verts, want.arrays.corner_verts, "{what}: corners");
    assert_eq!(edges(got), edges(want), "{what}: edges");
    assert_eq!(bits(got), bits(want), "{what}: positions");
    assert_eq!(got.arrays.material_index, want.arrays.material_index, "{what}: slots");
    assert_eq!(got.arrays.sharp_face, want.arrays.sharp_face, "{what}: sharp faces");
    assert_eq!(got.arrays.sharp_edge, want.arrays.sharp_edge, "{what}: sharp edges");
    assert_eq!(layers(&got.vert_names, &got.arrays.vert_layers), layers(&want.vert_names, &want.arrays.vert_layers), "{what}: vertices");
    assert_eq!(layers(&got.corner_names, &got.arrays.corner_layers), layers(&want.corner_names, &want.arrays.corner_layers), "{what}: corners");
    assert_eq!(layers(got_faces, &got.arrays.face_layers), layers(want_faces, &want.arrays.face_layers), "{what}: faces");
}

#[test]
fn frames_are_those_of_the_add_on() {
    let cases = records("frame");
    assert_eq!(cases.len(), 12);
    for words in cases {
        let transform = some(words[4], frame);
        let container = container_frame(point(words[1]), rows(words[2], f64::from_le_bytes)[0], some(words[3], |text| numbers(text, f64::from_le_bytes)[0]), transform.as_ref());
        assert_eq!(container.map(|row| row.map(f64::to_bits)), frame(words[5]).map(|row| row.map(f64::to_bits)));
        assert_eq!(local_matrix(&container).map(|column| column.map(f32::to_bits)), matrix(words[6]).map(|column| column.map(f32::to_bits)));
        let want: Vec<[f64; 3]> = rows(words[7], f64::from_le_bytes);
        assert_eq!(axes(&container).to_vec(), want);
    }
}

#[test]
fn layers_and_touches_are_those_of_the_add_on() {
    let mut wanted = records("layer").into_iter();
    for words in records("boxes") {
        let boxes: Vec<Frame> = words[2..].iter().map(|text| frame(text)).collect();
        for layer in decal_layers(&lower_overlaps(&boxes), words[1].parse().unwrap()) {
            let want = wanted.next().unwrap();
            let chain: Vec<usize> = list(want[1]).into_iter().map(|index| index as usize).collect();
            assert_eq!(layer, DecalLayer { chain, depth: want[2].parse().unwrap(), dropped: want[3].parse().unwrap() });
        }
    }
    assert!(wanted.next().is_none());
    let mut answers = [0, 0];
    for words in records("touch") {
        let touches = Reach::new(&frame(words[1])).touches((point(words[2]), point(words[3])));
        assert_eq!(touches, words[4] == "1");
        answers[usize::from(touches)] += 1;
    }
    assert!(answers[0] > 5 && answers[1] > 5, "{answers:?}");
}

#[test]
fn decal_meshes_are_those_of_the_add_on() {
    let mut lines = FIXTURE.lines().peekable();
    let (mut objects, mut cuts, mut empty) = (0, 0, 0);
    while let Some(line) = lines.next() {
        let words: Vec<&str> = line.split(' ').collect();
        if words[0] != "object" {
            continue;
        }
        objects += 1;
        let (mut mesh, face_names) = read_mesh(&mut lines);
        let groups: Vec<&str> = lines.next().unwrap().strip_prefix("groups ").unwrap().split(' ').collect();
        if groups[0] != "0" {
            let group = |text: &&str| {
                let of_vertex = text.split(';').filter(|text| *text != "-");
                of_vertex.map(|text| text.split_once(':').map(|(number, weight)| (number.parse().unwrap(), numbers(weight, f32::from_le_bytes)[0])).unwrap()).collect()
            };
            mesh.arrays.vertex_groups = Some(groups[1..].iter().map(group).collect());
        }
        let displace = some(words[3], |text| Displace { strength: numbers(text, f32::from_le_bytes)[0], group: some(words[4], |group| group.parse().unwrap()) });
        let (matrix, mesh) = (matrix(words[2]), Arc::new(mesh));
        let modifiers = Modifiers { removed: list(words[7]), panes: list(words[8]), armature: None, displace };
        let receiver = Receiver::new(mesh.clone(), &face_names, &matrix, &modifiers).unwrap();
        let bounds = receiver.bounds().unwrap();
        assert_eq!(bounds, (point(words[5]), point(words[6])), "{}: bounds", words[1]);
        let safe = safe_bounds(&mesh, &matrix, &modifiers).unwrap();
        assert!((0..3).all(|i| safe.0[i] <= bounds.0[i] && safe.1[i] >= bounds.1[i]), "{}: {safe:?} {bounds:?}", words[1]);
        // With no vertex left, Blender (5.1.2, 5.2.6) gives the box of the mesh with no modifier.
        let hidden = Receiver::new(mesh.clone(), &face_names, &matrix, &Modifiers { removed: vec![0, 1, 2], ..modifiers.clone() }).unwrap();
        assert_eq!(hidden.bounds(), safe_bounds(&mesh, &matrix, &Modifiers::default()), "{}: no face left", words[1]);
        while let Some(line) = lines.next_if(|line| line.starts_with("box ")) {
            let words: Vec<&str> = line.split(' ').collect();
            let cut = receiver.cuts(&[(&frame(words[1]), 1)], &list(words[3]), numbers(words[2], f64::from_le_bytes)[0]).unwrap().remove(0);
            let answer = lines.next().unwrap();
            let Some(slots) = answer.strip_prefix("cut ") else {
                assert!(cut.is_none(), "object {objects}: a cut that the add-on does not make");
                empty += 1;
                continue;
            };
            let (want, want_faces) = read_mesh(&mut lines);
            assert_eq!(lines.next(), Some("names UVMap Color Color"));
            let cut = cut.expect("a cut");
            assert_eq!(cut.slots, list(slots));
            assert_same_mesh(&format!("object {objects}, cut {cuts}"), (&cut.mesh, &cut.face_names), (&want, &want_faces));
            cuts += 1;
        }
    }
    assert!(objects == 6 && cuts >= 18 && empty >= 6, "{objects} objects, {cuts} cuts, {empty} empty");
}

#[test]
fn a_face_is_cut_at_each_plane_of_the_box() {
    let square = [[-2.0, -0.5, 0.0], [2.0, -0.5, 0.0], [2.0, 0.5, 0.0], [-2.0, 0.5, 0.0]];
    // The weights with the rounding of the reference.
    let want = [[(0, 0.7500000000000001), (1, 0.25)], [(0, 0.25), (1, 0.75)], [(2, 0.75), (3, 0.25)], [(2, 0.25), (3, 0.75)]];
    assert_eq!(clip_to_box(&square), want);
    // An edge on a plane of the box is inside, and it is not cut.
    let on_plane = [[1.0, 0.0, 0.0], [0.5, 0.5, 0.0], [0.5, -0.5, 0.0]];
    assert_eq!(clip_to_box(&on_plane), [[(0, 1.0)], [(1, 1.0)], [(2, 1.0)]]);
    // Its bounds reach the box, but it passes the corner.
    assert!(clip_to_box(&[[2.5, 0.0, 0.0], [0.0, 2.5, 0.0], [2.5, 2.5, 0.0]]).is_empty());
}

#[test]
fn a_mesh_without_authored_normals_is_an_error() {
    let mesh = Mesh { arrays: crate::blender_bmesh::MeshArrays { face_offsets: vec![0], ..Default::default() }, ..Mesh::default() };
    let error = Receiver::new(Arc::new(mesh), &[], &crate::blender_matrix::IDENTITY, &Modifiers::default()).unwrap_err();
    assert!(error.contains("normals"), "{error}");
}

/// Two squares side by side, in the slots 0 and 1, with the point layers `read` and `unread`.
fn two_squares() -> Receiver {
    let mut mesh = Mesh::default();
    mesh.arrays.positions = [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [0.0, 1.0], [1.0, 1.0], [2.0, 1.0]].map(|[x, y]| [x, y, 0.0]).to_vec();
    mesh.arrays.corner_verts = vec![0, 1, 4, 3, 1, 2, 5, 4];
    mesh.arrays.face_offsets = vec![0, 4, 8];
    mesh.arrays.material_index = vec![0, 1];
    mesh.vert_names = vec!["read".into(), "unread".into()];
    mesh.arrays.vert_layers = vec![Layer::Float(vec![1.0; 6]), Layer::Float(vec![2.0; 6])];
    Receiver::plain(mesh)
}

fn cube(center: [f64; 3], half: f64) -> Frame {
    std::array::from_fn(|row| std::array::from_fn(|column| if column == 3 { *center.get(row).unwrap_or(&1.0) } else if row == column { half } else { 0.0 }))
}

/// The later decal has the earlier one in its material. So only a solid surface hides what is under it, and only
/// where all of the face is under it.
#[test]
fn a_decal_has_no_face_under_a_solid_one() {
    let (all, second) = (cube([1.0, 0.5, 0.0], 2.0), cube([1.5, 0.5, 0.0], 0.9));
    let slots = |cut: Option<Cut>| cut.map_or(Vec::new(), |cut| cut.slots);
    let use_of = |is_solid| SlotUse { is_solid, layers: None };
    for (what, solid, top, want) in [
        ("both are solid", [true, true], &all, vec![]),
        ("the second lets light through", [true, false], &all, vec![1]),
        ("the first is only in part under it", [true, true], &second, vec![0]),
        ("nothing is known", [false, false], &all, vec![0, 1]),
    ] {
        let receiver = two_squares().with_uses(solid.map(use_of).to_vec(), Vec::new());
        let [under, over] = receiver.cuts(&[(&all, 1), (top, 2)], &[0, 1], 0.001).unwrap().try_into().unwrap();
        assert!(over.is_some());
        assert_eq!(slots(under), want, "{what}");
    }
}

/// A mesh lies just above those that are left under it. The boxes that overlap it do not matter (WOR-4056).
#[test]
fn a_decal_lies_one_step_above_the_decals_under_it() {
    let steps = |solid: [bool; 2], projectors: &[(&Frame, u32)]| -> Vec<Option<u32>> {
        let receiver = two_squares().with_uses(solid.map(|is_solid| SlotUse { is_solid, layers: None }).to_vec(), Vec::new());
        let height = |cut: Cut| (cut.mesh.arrays.positions[0][2] / 0.001).round() as u32;
        receiver.cuts(projectors, &[0, 1], 0.001).unwrap().into_iter().map(|cut| cut.map(height)).collect()
    };
    let (all, part) = (cube([1.0, 0.5, 0.0], 2.0), cube([1.5, 0.5, 0.0], 0.9));
    let (left, right) = (cube([0.4, 0.5, 0.0], 0.5), cube([1.6, 0.5, 0.0], 0.5));
    assert_eq!(steps([true; 2], &[(&all, 1), (&all, 2), (&all, 9)]), [None, None, Some(1)], "nothing is left under it");
    assert_eq!(steps([false; 2], &[(&all, 1), (&all, 2), (&all, 9)]), [Some(1), Some(2), Some(3)], "light passes through all");
    assert_eq!(steps([true; 2], &[(&all, 3), (&part, 7)]), [Some(1), Some(2)], "a part of the first is left");
    assert_eq!(steps([true; 2], &[(&right, 4), (&left, 1), (&left, 6)]), [Some(1), Some(1), Some(2)], "the first is on another face");
}

#[test]
fn a_decal_has_the_layers_that_its_materials_read() {
    let reads = |name: &str| SlotUse { is_solid: false, layers: Some(Arc::new(HashSet::from([name.to_string()]))) };
    let names = |uses: Vec<SlotUse>, shown: &[&str]| {
        let receiver = two_squares().with_uses(uses, shown.iter().map(|name| name.to_string()).collect());
        receiver.cuts(&[(&cube([0.5, 0.5, 0.0], 0.5), 1)], &[0], 0.0).unwrap().remove(0).unwrap().mesh.vert_names
    };
    assert_eq!(names(vec![reads("read"), reads("unread")], &[]), ["read"], "the mesh has no face of the second slot");
    assert_eq!(names(vec![reads("other")], &["unread"]), ["unread"]);
    assert_eq!(names(Vec::new(), &[]), ["read", "unread"]);
}
