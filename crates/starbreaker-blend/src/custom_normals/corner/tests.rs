//! Tests of the per-corner encoding: hand-made fans for each rule, the older
//! Blender 5.1 reference read back bit for bit, and the reference that
//! `tests/data/corner_normals_fixture.py` writes.

use super::*;

/// A mesh with its edges numbered in the order the faces use them.
#[derive(Default)]
struct Mesh {
    positions: Vec<V3>,
    corner_verts: Vec<u32>,
    corner_edges: Vec<u32>,
    offsets: Vec<i32>,
    edges: Vec<[u32; 2]>,
}

impl Mesh {
    fn new(positions: &[V3], faces: &[&[u32]]) -> Self {
        let mut mesh = Mesh { positions: positions.to_vec(), offsets: vec![0], ..Mesh::default() };
        for face in faces {
            for (i, &vert) in face.iter().enumerate() {
                let next = face[(i + 1) % face.len()];
                let edge = [vert.min(next), vert.max(next)];
                let index = mesh.edges.iter().position(|&e| e == edge).unwrap_or_else(|| {
                    mesh.edges.push(edge);
                    mesh.edges.len() - 1
                });
                mesh.corner_verts.push(vert);
                mesh.corner_edges.push(index as u32);
            }
            mesh.offsets.push(mesh.corner_verts.len() as i32);
        }
        mesh
    }

    fn view<'a>(&'a self, sharp_edges: &'a [bool], sharp_faces: &'a [bool]) -> CornerMesh<'a> {
        CornerMesh {
            positions: &self.positions,
            corner_verts: &self.corner_verts,
            corner_edges: &self.corner_edges,
            offsets: &self.offsets,
            sharp_edges,
            sharp_faces,
        }
    }

    fn sharp(&self, tags: &[bool]) -> Vec<[u32; 2]> {
        self.edges.iter().zip(tags).filter(|(_, sharp)| **sharp).map(|(&edge, _)| edge).collect()
    }
}

/// Three triangles in one open fan around vertex 0, not flat. The fan runs from
/// the first face to the last.
fn open_fan() -> Mesh {
    let positions = [[0.0, 0.0, 0.3], [1.0, 0.0, 0.0], [0.7, 0.7, 0.1], [0.0, 1.0, 0.0], [-0.7, 0.7, 0.05]];
    Mesh::new(&positions, &[&[0, 1, 2], &[0, 2, 3], &[0, 3, 4]])
}

fn bits(v: V3) -> [u32; 3] {
    v.map(f32::to_bits)
}

fn assert_near(got: V3, want: V3, limit: f32) {
    assert!((0..3).all(|i| (got[i] - want[i]).abs() < limit), "{got:?} vs {want:?}");
}

const A: V3 = [0.6, 0.0, 0.8];
const B: V3 = [0.0, 0.6, 0.8];

#[test]
fn equal_normals_make_no_edge_sharp() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let view = mesh.view(&smooth, &[]);
    let got = encode_corner_normals(&view, None, &[A; 9]).unwrap();
    assert_eq!(got.sharp_edges, smooth);
    for normal in decode_mesh_normals(&view, &got.data).unwrap() {
        assert_near(normal, A, 1e-3);
    }
}

/// Below the threshold (cosine 1 - 1e-4) the fan keeps one, average normal.
#[test]
fn a_small_difference_is_averaged_and_a_larger_one_splits() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let view = mesh.view(&smooth, &[]);
    let tilted = |angle: f32| {
        let mut normals = [[0.0, 0.0, 1.0]; 9];
        normals[0] = [angle.sin(), 0.0, angle.cos()];
        encode_corner_normals(&view, None, &normals).unwrap()
    };
    let near = tilted(0.0139);
    assert_eq!(near.sharp_edges, smooth);
    assert_eq!(near.data[0], near.data[3]);
    let far = tilted(0.0145);
    assert!(mesh.sharp(&far.sharp_edges).contains(&[0, 2]));
    assert_ne!(far.data[0], far.data[3]);
}

/// The first corner of the fan differs: its edge to the second one is sharp. The
/// check of the two ends then also cuts off the last corner, as in Blender.
#[test]
fn a_different_first_corner_also_cuts_off_the_last() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let mut normals = [B; 9];
    normals[0] = A;
    let got = encode_corner_normals(&mesh.view(&smooth, &[]), None, &normals).unwrap();
    assert_eq!(mesh.sharp(&got.sharp_edges), [[0, 2], [0, 3]]);
    let decoded = decode_mesh_normals(&mesh.view(&got.sharp_edges, &[]), &got.data).unwrap();
    for (got, want) in decoded.iter().zip(&normals) {
        assert_near(*got, *want, 1e-3);
    }
}

#[test]
fn a_different_last_corner_is_cut_off_alone() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let mut normals = [B; 9];
    normals[6] = A;
    let got = encode_corner_normals(&mesh.view(&smooth, &[]), None, &normals).unwrap();
    assert_eq!(mesh.sharp(&got.sharp_edges), [[0, 3]]);
}

/// A closed fan needs two sharp edges to separate one corner.
#[test]
fn one_corner_of_a_closed_fan_gets_both_its_edges_sharp() {
    let positions = [[0.0, 0.0, 0.4], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    let mesh = Mesh::new(&positions, &[&[0, 1, 2], &[0, 2, 3], &[0, 3, 4], &[0, 4, 1]]);
    let smooth = vec![false; mesh.edges.len()];
    for face in 0..4 {
        let mut normals = [B; 12];
        normals[face * 3] = A;
        let got = encode_corner_normals(&mesh.view(&smooth, &[]), None, &normals).unwrap();
        let (first, second) = (face as u32 + 1, (face as u32 + 1) % 4 + 1);
        let mut want = [[0, first], [0, second]];
        want.sort_unstable();
        let mut sharp = mesh.sharp(&got.sharp_edges);
        sharp.sort_unstable();
        assert_eq!(sharp, want, "face {face}");
    }
}

#[test]
fn existing_sharp_edges_stay_and_split_the_fan() {
    let mesh = open_fan();
    let tags: Vec<bool> = mesh.edges.iter().map(|&edge| edge == [0, 2]).collect();
    let view = mesh.view(&tags, &[]);
    let got = encode_corner_normals(&view, None, &[A; 9]).unwrap();
    assert_eq!(got.sharp_edges, tags);
    assert_ne!(got.data[0], got.data[3], "two fans, two spaces");
    // The default normal of the corner alone is its face normal.
    let default = decode_mesh_normals(&view, &[[0, 0]; 9]).unwrap();
    assert_eq!(bits(default[0]), bits(newell_normal(&mesh.positions, &mesh.corner_verts[..3])));
}

#[test]
fn a_sharp_face_stands_alone_and_its_edges_are_not_tagged() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let faces = [false, true, false];
    let view = mesh.view(&smooth, &faces);
    let normals: Vec<V3> = (0..9).map(|corner| if corner / 3 == 1 { A } else { B }).collect();
    let got = encode_corner_normals(&view, None, &normals).unwrap();
    assert_eq!(got.sharp_edges, smooth);
    for (got, want) in decode_mesh_normals(&view, &got.data).unwrap().iter().zip(&normals) {
        assert_near(*got, *want, 1e-3);
    }
}

#[test]
fn a_zero_normal_keeps_the_normal_the_corner_has() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let view = mesh.view(&smooth, &[]);
    let zero = [[0.0; 3]; 9];
    assert_eq!(encode_corner_normals(&view, None, &zero).unwrap().data, [[0, 0]; 9]);
    let first = encode_corner_normals(&view, None, &[A; 9]).unwrap();
    let again = encode_corner_normals(&view, Some(&first.data), &zero).unwrap();
    assert_eq!(again.sharp_edges, smooth);
    for (got, want) in again.data.iter().zip(&first.data) {
        assert!((0..2).all(|i| (i32::from(got[i]) - i32::from(want[i])).abs() <= 8), "{got:?} vs {want:?}");
    }
}

#[test]
fn components_are_clamped_before_the_normal_is_normalized() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let view = mesh.view(&smooth, &[]);
    let encode = |normal: V3| encode_corner_normals(&view, None, &[normal; 9]).unwrap();
    assert_eq!(encode([0.3, 0.0, 0.4]), encode(A));
    assert_eq!(encode([1.8, 0.0, 2.4]), encode([1.0, 0.0, 1.0]));
}

/// `f32` arithmetic alone gives other bits for some of these.
#[test]
fn vector_normalized_rounds_the_length_once() {
    let mut differs = 0;
    for i in 1..200 {
        let v = [i as f32 * 0.37, 1.0 / i as f32, (i as f32).sqrt() - 5.0];
        let len = (f64::from(v[0]).powi(2) + f64::from(v[1]).powi(2) + f64::from(v[2]).powi(2)).sqrt() as f32;
        let got = vector_normalized(v);
        assert_near(got, [v[0] / len, v[1] / len, v[2] / len], 3e-7);
        differs += usize::from(bits(got) != bits(normalize(v)));
    }
    assert!(differs > 0);
    assert_eq!(vector_normalized([0.0; 3]), [0.0; 3]);
    assert_eq!(vector_normalized([1e-18, 0.0, 0.0]), [0.0; 3]);
    assert_eq!(vector_normalized([f32::NAN, 0.0, 1.0]), [0.0; 3]);
}

#[test]
fn counts_that_do_not_fit_are_errors() {
    let mesh = open_fan();
    let smooth = vec![false; mesh.edges.len()];
    let view = mesh.view(&smooth, &[]);
    assert!(encode_corner_normals(&view, None, &[A; 8]).is_err());
    assert!(encode_corner_normals(&view, Some(&[[0, 0]; 8]), &[A; 9]).is_err());
    assert!(encode_corner_normals(&mesh.view(&smooth[1..], &[]), None, &[A; 9]).is_err());
    assert!(encode_corner_normals(&mesh.view(&smooth, &[true]), None, &[A; 9]).is_err());
    assert!(encode_corner_normals(&CornerMesh { corner_edges: &[0; 3], ..view }, None, &[A; 9]).is_err());
    assert!(decode_mesh_normals(&view, &[[0, 0]; 8]).is_err());
}

/// The older reference (`normals_split_custom_set_from_vertices`, triangles
/// only, no sharp edge). `sinf` and `cosf` come from the C library, as in
/// Blender, and that reference was made with a library that rounds about one
/// result in seventy in another way than glibc. So a few corners may be one such
/// rounding off; all others are equal to the last bit.
#[test]
fn decode_matches_the_vertex_normal_reference() {
    let (mut positions, mut faces, mut data, mut want) = (vec![], vec![], vec![], vec![]);
    let text = include_str!("../../../tests/data/custom_normals_blender51.txt");
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (tag, rest) = line.split_once(' ').unwrap();
        let n: Vec<f64> = rest.split_whitespace().map(|word| word.parse().unwrap()).collect();
        let v3 = |at: usize| [n[at] as f32, n[at + 1] as f32, n[at + 2] as f32];
        match tag {
            "v" => positions.push(v3(0)),
            "t" => faces.push([n[0] as u32, n[1] as u32, n[2] as u32]),
            _ => {
                data.push([n[0] as i16, n[1] as i16]);
                want.push(v3(2));
            }
        }
    }
    let faces: Vec<&[u32]> = faces.iter().map(|face| &face[..]).collect();
    let mesh = Mesh::new(&positions, &faces);
    let got = decode_mesh_normals(&mesh.view(&vec![false; mesh.edges.len()], &[]), &data).unwrap();
    for (got, want) in got.iter().zip(&want) {
        assert_near(*got, *want, 1.2e-7);
    }
    let exact = got.iter().zip(&want).filter(|(got, want)| bits(**got) == bits(**want)).count();
    assert!(exact * 10 >= want.len() * 9, "only {exact} of {} corners are bit-exact", want.len());
}

/// The encoder of one normal per vertex gives the data of the corner encoder, which is
/// checked bit for bit against Blender. The face is flat, so the face normal of both is
/// exactly +Z, and the angle to each edge is Blender's acos of 0: its π/2 (WOR-3896).
#[test]
fn the_vertex_encoder_agrees_with_the_corner_encoder_on_a_flat_face() {
    let mesh = Mesh::new(&[[0.0, 0.0, 0.0], [1.0, 0.25, 0.0], [1.5, 1.0, 0.0], [0.0, 0.75, 0.0]], &[&[0, 1, 2, 3]]);
    let smooth = vec![false; mesh.edges.len()];
    let mut different = Vec::new();
    for step in 0..2000 {
        let angle = step as f32 * 0.37;
        let normals = [[0.5 * angle.cos(), 0.5 * angle.sin(), 0.2 + step as f32 * 0.0004]; 4];
        let vertex =
            super::super::encode_polygon_normals(&mesh.positions, &mesh.corner_verts, &mesh.offsets, &normals).unwrap();
        let corner = encode_corner_normals(&mesh.view(&smooth, &[]), None, &normals).unwrap();
        if vertex != corner.data {
            different.push((step, vertex, corner.data));
        }
    }
    assert!(different.is_empty(), "{} of 2000 normals differ, first {:?}", different.len(), different.first());
}

fn hex3<'a>(words: &mut impl Iterator<Item = &'a str>) -> V3 {
    std::array::from_fn(|_| f32::from_bits(u32::from_str_radix(words.next().unwrap(), 16).unwrap()))
}

fn numbers<T: std::str::FromStr>(rest: &str) -> Vec<T>
where
    T::Err: std::fmt::Debug,
{
    rest.split_whitespace().map(|word| word.parse().unwrap()).collect()
}

fn flags(rest: &str) -> Vec<bool> {
    rest.trim().bytes().map(|byte| byte == b'1').collect()
}

/// `f32::sin` and `f32::cos`, which decode a normal, call the C library of the system. The
/// Blender that wrote the fixture used glibc, so only glibc gives all its bits.
const REFERENCE_SINE: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// The limit for another C library, such as the one of Windows, that rounds some sines and
/// cosines the other way. With each of the four of a normal one last bit off, in any
/// direction, no component of the fixture moves more than 2.384e-7 (WOR-4677).
const SINE_ROUNDING: f32 = 2.4e-7;

/// One call of `normals_split_custom_set`, as the fixture records it.
#[derive(Default)]
struct Case {
    name: String,
    edges_before: Vec<bool>,
    faces_before: Vec<bool>,
    existing: Option<Vec<[i16; 2]>>,
    given: Vec<V3>,
    data: Vec<[i16; 2]>,
    read_back: Vec<V3>,
}

impl Case {
    fn check(&self, mesh: &Mesh, edges_after: &[bool]) {
        let name = &self.name;
        let view = mesh.view(&self.edges_before, &self.faces_before);
        let got = encode_corner_normals(&view, self.existing.as_deref(), &self.given).unwrap();
        assert_eq!(got.sharp_edges, edges_after, "{name}: sharp_edge");
        assert_eq!(got.data.len(), self.data.len(), "{name}: corner count");
        for (corner, (got, want)) in got.data.iter().zip(&self.data).enumerate() {
            assert_eq!(got, want, "{name}: custom_normal of corner {corner}");
        }
        let read = decode_mesh_normals(&mesh.view(edges_after, &self.faces_before), &self.data).unwrap();
        for (corner, (got, want)) in read.iter().zip(&self.read_back).enumerate() {
            if REFERENCE_SINE {
                assert_eq!(bits(*got), bits(*want), "{name}: corner normal {corner}: {got:?} vs {want:?}");
            } else {
                let is_near = (0..3).all(|i| (got[i] - want[i]).abs() < SINE_ROUNDING);
                assert!(is_near, "{name}: corner normal {corner}: {got:?} vs {want:?}");
            }
        }
    }
}

/// Every case of `tests/data/corner_normals.txt` (see the generator for the format).
#[test]
fn matches_blender_bit_for_bit() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR names the crate's folder");
    let path = std::path::Path::new(&root).join("tests/data/corner_normals.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let (mut mesh, mut case, mut cases, mut vectors) = (Mesh::default(), Case::default(), 0, 0);
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut words = rest.split_whitespace();
        match tag {
            "n" => {
                let (from, want) = (hex3(&mut words), hex3(&mut words));
                assert_eq!(bits(vector_normalized(from)), bits(want), "Vector({from:?}).normalized()");
                vectors += 1;
            }
            "mesh" => mesh = Mesh::default(),
            "v" => mesh.positions.push(hex3(&mut words)),
            "offsets" => mesh.offsets = numbers(rest),
            "corner_vert" => mesh.corner_verts = numbers(rest),
            "corner_edge" => mesh.corner_edges = numbers(rest),
            "case" => case = Case { name: rest.to_owned(), ..Case::default() },
            "edges_before" => case.edges_before = flags(rest),
            "faces_before" => case.faces_before = flags(rest),
            "existing" => case.existing = Some(numbers(rest).chunks_exact(2).map(|pair| [pair[0], pair[1]]).collect()),
            "c" => {
                case.given.push(hex3(&mut words));
                case.data.push(std::array::from_fn(|_| words.next().unwrap().parse().unwrap()));
                case.read_back.push(hex3(&mut words));
            }
            "edges_after" => {
                case.check(&mesh, &flags(rest));
                cases += 1;
            }
            other => panic!("unknown fixture tag {other}"),
        }
    }
    assert!(cases >= 40 && vectors >= 50, "{cases} cases and {vectors} vectors");
}
