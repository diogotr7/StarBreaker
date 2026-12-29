//! The geometry is that of the old add-on in Blender, bit for bit:
//! `tests/data/projected_decals_fixture.py` runs its code (tag `last-material-builder`) and says how to
//! read its records. The lift is not that of the add-on, so its records have none. Then hand-made cases of the cut and
//! of the lift.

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

/// The sides of a pipe along y with a decal on all of it. Each face has its own vertices.
fn pipe(sides: usize, radius: f64) -> Mesh {
    let mut mesh = Mesh::default();
    let ring = |side: usize| (side % sides) as f64 * std::f64::consts::TAU / sides as f64;
    for side in 0..sides {
        for (angle, y) in [(ring(side), 0.0), (ring(side), 1.0), (ring(side + 1), 1.0), (ring(side + 1), 0.0)] {
            mesh.arrays.positions.push([(radius * angle.cos()) as f32, y, (radius * angle.sin()) as f32]);
        }
    }
    mesh.arrays.corner_verts = (0..4 * sides as u32).collect();
    mesh.arrays.face_offsets = (0..=sides as i32).map(|face| 4 * face).collect();
    mesh
}

/// The same faces, and each of them again from behind.
fn with_back(mut mesh: Mesh) -> Mesh {
    let arrays = &mut mesh.arrays;
    let back: Vec<u32> = arrays.corner_verts.chunks(4).flat_map(|face| face.iter().rev().copied()).collect();
    arrays.corner_verts.extend(back);
    arrays.face_offsets = (0..=arrays.corner_verts.len() as i32 / 4).map(|face| 4 * face).collect();
    mesh
}

/// A box from -1 to 1 whose sides lean in by `lean` at the top. Each face has its own vertices.
fn block(lean: f32) -> Mesh {
    let mut mesh = Mesh::default();
    for face in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
        mesh.arrays.positions.extend(face.map(|corner: u8| {
            let sign = |axis: u8| if corner >> axis & 1 == 0 { -1.0 } else { 1.0 };
            [sign(0) * if corner < 4 { 1.0 } else { 1.0 - lean }, sign(1), sign(2)]
        }));
    }
    mesh.arrays.corner_verts = (0..24).collect();
    mesh.arrays.face_offsets = (0..=6).map(|face| 4 * face).collect();
    mesh
}

/// The corners of each face.
fn faces_of(cut: &Cut) -> Vec<Vec<[f64; 3]>> {
    let arrays = &cut.mesh.arrays;
    arrays.face_offsets.windows(2).map(|ends| arrays.positions[ends[0] as usize..ends[1] as usize].iter().map(|position| position.map(f64::from)).collect()).collect()
}

fn far(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum::<f64>().sqrt()
}

/// The edges that no other face has in the other direction.
fn open_edges(faces: &[Vec<[f64; 3]>]) -> usize {
    let edges: Vec<_> = faces.iter().flat_map(|face| (0..face.len()).map(|i| (face[i], face[(i + 1) % face.len()]))).collect();
    edges.iter().filter(|(a, b)| !edges.iter().any(|(c, d)| far(*a, *d) < 1e-6 && far(*b, *c) < 1e-6)).count()
}

fn cut_of(mesh: Mesh, place: &Frame, height: f64) -> Cut {
    Receiver::plain(mesh).cuts(&[(place, 1)], &[0], height).unwrap().remove(0).unwrap()
}

/// WOR-4391: each face moved along its own normal, and the bare surface showed between them.
#[test]
fn a_lifted_decal_has_no_gap_between_its_faces() {
    let everything = cube([0.0; 3], 3.0);
    for height in [0.001, 0.005] {
        assert_eq!(open_edges(&faces_of(&cut_of(block(0.0), &everything, height))), 0, "a box at {height}");
        assert_eq!(open_edges(&faces_of(&cut_of(block(0.9), &everything, height))), 0, "a wedge at {height}");
        // The two ends of each side are open.
        assert_eq!(open_edges(&faces_of(&cut_of(pipe(12, 0.05), &everything, height))), 24, "a pipe at {height}");
        // The planes of the box cut the pipe in the middle of its sides.
        let part = cut_of(pipe(12, 0.05), &cube([0.0, 0.5, 0.0], 0.2), height);
        assert_eq!(open_edges(&faces_of(&part)), 24, "a part of a pipe at {height}");
    }
}

/// The decal offset of the object moves each face along its own normal, so the object is open at its edges. The gap does
/// not grow with the height of the decal.
#[test]
fn a_gap_of_the_object_itself_does_not_grow() {
    let mesh = block(0.0);
    let mut shown = mesh.arrays.positions.clone();
    for (face, normal) in shown.chunks_mut(4).zip([[0.0, 0.0, -1.0f32], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]) {
        face.iter_mut().for_each(|position| *position = std::array::from_fn(|axis| position[axis] + 0.001 * normal[axis]));
    }
    let points = mesh.arrays.positions.clone();
    let cut = Receiver::plain(mesh).moved_to(shown.clone()).cuts(&[(&cube([0.0; 3], 3.0), 1)], &[0], 0.005).unwrap().remove(0).unwrap();
    for ((corner, shown), point) in faces_of(&cut).into_iter().flatten().zip(shown).zip(points) {
        // The corners of the faces at one point of the box all move the same way.
        let want = std::array::from_fn(|axis| f64::from(shown[axis]) + 0.005 * f64::from(point[axis].signum()));
        assert!(far(corner, want) < 1e-6, "{corner:?} {want:?}");
    }
}

/// Each face is in its own plane, moved by the height: the shared point is where the planes meet.
#[test]
fn a_lifted_face_stays_in_its_plane() {
    let cut = cut_of(block(0.0), &cube([0.0; 3], 3.0), 0.005);
    for face in faces_of(&cut) {
        for corner in face {
            assert!(corner.iter().all(|c| (c.abs() - 1.005).abs() < 1e-6), "{corner:?}");
        }
    }
    for face in faces_of(&cut_of(pipe(12, 0.05), &cube([0.0; 3], 3.0), 0.005)) {
        for corner in face {
            let (across, middle) = (corner[0].hypot(corner[2]), (std::f64::consts::PI / 12.0).cos());
            assert!((across * middle - (0.05 * middle + 0.005)).abs() < 1e-6, "{corner:?}");
        }
    }
}

/// The front and the back of a sheet have the same points. Each side stays whole and on its own side.
#[test]
fn the_two_sides_of_a_sheet_go_apart() {
    let faces = faces_of(&cut_of(with_back(pipe(8, 0.05)), &cube([0.0; 3], 3.0), 0.005));
    let (front, back) = faces.split_at(8);
    assert_eq!((open_edges(front), open_edges(back)), (16, 16));
    let across = |faces: &[Vec<[f64; 3]>]| faces.iter().flatten().map(|corner| corner[0].hypot(corner[2])).collect::<Vec<_>>();
    assert!(across(front).iter().all(|&across| across > 0.054), "{front:?}");
    assert!(across(back).iter().all(|&across| across < 0.046), "{back:?}");
}

/// The planes of the ridge of a roof meet more than two lifts away. There the faces lie lower, but never at the
/// surface, and a higher mesh is above a lower one in the same measure.
#[test]
fn a_sharp_edge_stays_near_the_surface_and_keeps_the_order() {
    let (receiver, everything) = (Receiver::plain(block(1.0)), cube([0.0; 3], 3.0));
    let [low, high] = receiver.cuts(&[(&everything, 1), (&everything, 2)], &[0], 0.001).unwrap().try_into().unwrap();
    let (low, high) = (faces_of(&low.unwrap()), faces_of(&high.unwrap()));
    assert_eq!((open_edges(&low), open_edges(&high)), (0, 0));
    let mut farthest = 0.0f64;
    for (low, high) in low.iter().flatten().zip(high.iter().flatten()) {
        // The ridge is at x = 0 and z = 1; the other corners are at 1 or -1.
        let base: [f64; 3] = std::array::from_fn(|axis| if axis == 0 && low[2] > 0.0 { 0.0 } else { low[axis].signum() });
        let moved = far(*low, base);
        assert!(moved > 0.0009 && moved < 0.002_001, "{low:?}");
        assert!((far(*high, base) - 2.0 * moved).abs() < 1e-6 && (far(*high, *low) - moved).abs() < 1e-6, "{low:?} {high:?}");
        farthest = farthest.max(moved);
    }
    assert!(farthest > 0.001_999, "{farthest}");
}

/// The sides of a needle look all ways at its tip, so they cannot all stay together there. The edges that open are the
/// ones with a large turn: two are enough. The flat ones stay closed, and so do the edges at the base.
#[test]
fn a_tip_opens_only_at_its_sharpest_edges() {
    let looks = [80.0f64, 100.0, 180.0, 260.0, 280.0, 360.0];
    let base = |side: usize| {
        let (before, after) = (looks[(side + 5) % 6] - if side % 6 == 0 { 360.0 } else { 0.0 }, looks[side % 6]);
        let (angle, across) = (((before + after) / 2.0).to_radians(), 0.01 / ((after - before) / 2.0).to_radians().cos());
        [(across * angle.cos()) as f32, (across * angle.sin()) as f32, 0.0]
    };
    let mut mesh = Mesh::default();
    mesh.arrays.positions = (0..6).flat_map(|side| [base(side), base(side + 1), [0.0, 0.0, 1.0]]).collect();
    mesh.arrays.corner_verts = (0..18).collect();
    mesh.arrays.face_offsets = (0..=6).map(|face| 3 * face).collect();
    let faces = faces_of(&cut_of(mesh, &cube([0.0; 3], 3.0), 0.005));
    // The six at the base have one face each. Each edge that opens counts for both of its faces.
    assert_eq!(open_edges(&faces), 6 + 2 * 2);
    for crease in [[0, 1], [3, 4]] {
        assert_eq!(open_edges(&crease.map(|side| faces[side].clone())), 4, "{crease:?}");
    }
}

/// The normals of a regular pyramid lie on one circle, but for the rounding of its points. All its sides can stay
/// together at the tip, whichever way it looks.
#[test]
fn a_shallow_tip_stays_closed() {
    for (sides, slope) in [(4, 15.0f64), (4, 45.0), (6, 15.0), (12, 30.0)] {
        for turn in 0..100 {
            let (about_z, about_x) = (f64::from(turn), f64::from(turn) * 0.37);
            let place = |around: f64, across: f64, up: f64| {
                let (x, y) = (across * (around + about_z).cos(), across * (around + about_z).sin());
                [x as f32, (y * about_x.cos() - up * about_x.sin()) as f32, (y * about_x.sin() + up * about_x.cos()) as f32]
            };
            let base = |side: usize| place((side % sides) as f64 * std::f64::consts::TAU / sides as f64, 0.1, 0.0);
            let tip = place(0.0, 0.0, 0.1 * slope.to_radians().tan());
            let mut mesh = Mesh::default();
            mesh.arrays.positions = (0..sides).flat_map(|side| [base(side), base(side + 1), tip]).collect();
            mesh.arrays.corner_verts = (0..3 * sides as u32).collect();
            mesh.arrays.face_offsets = (0..=sides as i32).map(|face| 3 * face).collect();
            let faces = faces_of(&cut_of(mesh, &cube([0.0; 3], 3.0), 0.005));
            // The edges at the base have one face each.
            assert_eq!(open_edges(&faces), sides, "{sides} sides, {slope} degrees, turn {turn}");
        }
    }
}
