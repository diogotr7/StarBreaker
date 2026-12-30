//! Tests of the BMesh cuts: hand-made cases from the rules of Blender's source,
//! and scripted cuts that Blender did too (`blender_mesh::fixture`).

use super::*;
use crate::blender_mesh::fixture::{Case, cases, parse_floats};
use crate::blender_mesh::loop_triangles;

/// A 2 x 2 square (face 0) and a triangle on its edge from vertex 1 to 2 (face 1).
fn square_and_triangle() -> MeshArrays {
    MeshArrays {
        positions: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0], [4.0, 1.0, 0.0]],
        edges: vec![[0, 1], [1, 2], [2, 3], [3, 0], [1, 4], [4, 2]],
        corner_verts: vec![0, 1, 2, 3, 1, 4, 2],
        corner_edges: vec![0, 1, 2, 3, 4, 5, 1],
        face_offsets: vec![0, 4, 7],
        material_index: vec![2, 0],
        sharp_edge: vec![false, true, false, false, false, false],
        uv_seam: vec![false, true, false, false, false, false],
        vertex_groups: Some(vec![vec![(0, 1.0)], vec![(0, 0.5), (1, 1.0)], vec![(1, 0.5), (3, 0.0)], vec![], vec![]]),
        corner_layers: vec![
            Layer::Float2(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [5.0, 0.0], [6.0, 0.0], [7.0, 4.0]]),
            Layer::Short2((0..7).map(|i| [i, -i]).collect()),
        ],
        ..MeshArrays::default()
    }
}

fn uv(mesh: &MeshArrays) -> &[[f32; 2]] {
    match &mesh.corner_layers[0] {
        Layer::Float2(values) => values,
        other => panic!("{other:?}"),
    }
}

fn short(mesh: &MeshArrays) -> &[[i16; 2]] {
    match &mesh.corner_layers[1] {
        Layer::Short2(values) => values,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_mesh_that_is_not_cut_comes_out_as_it_went_in() {
    let mesh = square_and_triangle();
    assert_eq!(BMesh::from_mesh(&mesh).unwrap().to_mesh(), mesh);
}

#[test]
fn an_edge_split_cuts_all_faces_of_the_edge() {
    let mut bm = BMesh::from_mesh(&square_and_triangle()).unwrap();
    assert_eq!(bm.edge_faces(1).len(), 2);
    let (edge, vert) = bm.split_edge(1, 1, 0.25).unwrap();
    assert_eq!((edge, vert), (6, 5));
    // The new edge starts at the given vertex, the old one keeps the other end.
    assert_eq!((bm.edge_verts(6), bm.edge_verts(1)), ([1, 5], [5, 2]));
    assert_eq!(bm.vert_position(5), [2.0, 0.5, 0.0]);
    assert_eq!(bm.vert_edges(5), [1, 6]);
    let out = bm.to_mesh();
    assert_eq!(out.face_offsets, [0, 5, 9]);
    assert_eq!(out.corner_verts, [0, 1, 5, 2, 3, 1, 4, 2, 5]);
    assert_eq!(out.corner_edges, [0, 6, 1, 2, 3, 4, 5, 1, 6]);
    // Each face mixes its own two corners.
    assert_eq!(uv(&out)[2], [1.0, 0.25]);
    assert_eq!(uv(&out)[8], [5.5, 1.0]);
    // An encoded normal is not mixed: it is the one of the corner before.
    assert_eq!((short(&out)[2], short(&out)[8]), ([1, -1], [6, -6]));
    assert_eq!(out.sharp_edge, [false, true, false, false, false, false, true]);
    assert_eq!(out.uv_seam, out.sharp_edge);
    // Reverse of the order in which the groups turn up; the zero weight of group 3 is gone.
    assert_eq!(out.vertex_groups.unwrap()[5], [(1, 0.875), (0, 0.375)]);
}

#[test]
fn an_edge_split_at_an_end_copies_its_groups() {
    let mut bm = BMesh::from_mesh(&square_and_triangle()).unwrap();
    let (_, near) = bm.split_edge(1, 1, 0.0).unwrap();
    let (_, far) = bm.split_edge(1, 2, -1.0).unwrap();
    let groups = bm.to_mesh().vertex_groups.unwrap();
    assert_eq!(groups[near as usize], [(0, 0.5), (1, 1.0)]);
    assert_eq!(groups[far as usize], [(1, 0.5), (3, 0.0)]);
}

#[test]
fn a_straight_face_split_makes_a_plain_edge() {
    let mut bm = BMesh::from_mesh(&square_and_triangle()).unwrap();
    let new = bm.split_face(0, 0, 2, &[]).unwrap();
    assert_eq!(new, 2);
    // The old face starts just after the cut, so the new one starts just before it.
    assert_eq!((bm.face_verts(0), bm.face_verts(2)), (vec![0, 1, 2], vec![3, 0, 2]));
    assert_eq!((bm.edge_verts(6), bm.edge_faces(6)), ([0, 2], vec![2, 0]));
    assert_eq!((bm.face_material(2), bm.face_normal(2)), (2, [0.0, 0.0, 1.0]));
    let out = bm.to_mesh();
    assert_eq!(out.sharp_edge, [false, true, false, false, false, false, false]);
    assert_eq!(out.material_index, [2, 0, 2]);
    assert_eq!(short(&out)[..3], [[0, 0], [1, -1], [2, -2]]);
    assert_eq!(short(&out)[6..], [[3, -3], [0, 0], [2, -2]]);
}

#[test]
fn a_straight_face_split_takes_an_edge_that_is_there() {
    let mut mesh = square_and_triangle();
    mesh.edges.push([2, 0]);
    mesh.sharp_edge.push(true);
    mesh.uv_seam.push(false);
    let mut bm = BMesh::from_mesh(&mesh).unwrap();
    bm.split_face(0, 0, 2, &[]).unwrap();
    let out = bm.to_mesh();
    assert_eq!(out.edges, mesh.edges);
    assert_eq!(out.sharp_edge, mesh.sharp_edge);
}

#[test]
fn points_of_a_face_split_mix_all_corners_of_the_old_face() {
    let mut bm = BMesh::from_mesh(&square_and_triangle()).unwrap();
    // On the second point the height is off the plane: it stays, and the normal does too.
    let points = [[1.0, 0.0, 0.0], [1.0, 1.0, 0.5], [0.0, 1.0, 0.0]];
    let new = bm.split_face(0, 0, 2, &points).unwrap();
    // The copy of the old face had the slots 5 to 8, so the points have 9 to 11.
    let out = bm.to_mesh();
    assert_eq!(out.positions[5..], points);
    assert_eq!(bm.face_normal(new), [0.0, 0.0, 1.0]);
    let place = |face: u32| bm.face_verts(face).iter().map(|&v| bm.vert_position(v)).collect::<Vec<_>>();
    let [p0, p1, p2] = points;
    assert_eq!(place(0), [[0.0; 3], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], p2, p1, p0]);
    assert_eq!(place(new), [[0.0, 2.0, 0.0], [0.0; 3], p0, p1, p2, [2.0, 2.0, 0.0]]);
    // On an edge the two corners of that edge count, not the neighbours in the cut.
    let first = out.corner_verts.iter().position(|&v| v == 5).unwrap();
    assert_eq!(uv(&out)[first], [0.5, 0.0]);
    let groups = out.vertex_groups.unwrap();
    assert_eq!(groups[5], [(1, 0.5), (0, 0.75)]);
    assert_eq!(groups[7], [(0, 0.5)]);
}

#[test]
fn a_later_vertex_takes_the_slot_that_was_freed_last() {
    let mut bm = BMesh::from_mesh(&square_and_triangle()).unwrap();
    bm.split_face(0, 0, 2, &[[1.0, 1.0, 0.0]]).unwrap();
    // The face copy took 5 to 8, the point 9; the copy died in the order 5 to 8.
    assert_eq!(bm.vert_position(9), [1.0, 1.0, 0.0]);
    let (_, vert) = bm.split_edge(4, 1, 0.5).unwrap();
    assert_eq!(vert, 8);
    // So the vertex that was made last comes first in the mesh.
    assert_eq!(bm.to_mesh().positions[5..], [[3.0, 0.5, 0.0], [1.0, 1.0, 0.0]]);
}

#[test]
fn impossible_splits_and_broken_meshes_are_errors() {
    let mesh = square_and_triangle();
    let mut bm = BMesh::from_mesh(&mesh).unwrap();
    assert!(bm.split_edge(1, 0, 0.5).is_err());
    assert!(bm.split_edge(99, 0, 0.5).is_err());
    assert!(bm.split_face(0, 0, 1, &[]).is_err());
    assert!(bm.split_face(0, 0, 3, &[]).is_err());
    assert!(bm.split_face(0, 0, 4, &[]).is_err());
    assert!(bm.split_face(0, 0, 0, &[[1.0, 1.0, 0.0]]).is_err());
    assert_eq!(bm.to_mesh(), mesh);
    assert!(BMesh::from_mesh(&MeshArrays { sharp_edge: vec![true], ..mesh.clone() }).is_err());
    assert!(BMesh::from_mesh(&MeshArrays { corner_edges: vec![0; 7], ..mesh }).is_err());
}

// ---- fixture ----

fn read_mesh(case: &Case, prefix: &str) -> MeshArrays {
    let key = |name: &str| format!("{prefix}{name}");
    let bools = |name: &str| case.ints::<u8>(&key(name)).into_iter().map(|v| v != 0).collect::<Vec<_>>();
    let mut material_index = case.ints::<i32>(&key("material_index"));
    if material_index.iter().all(|&index| index == 0) {
        material_index.clear();
    }
    let mut groups = case.ints::<u32>(&key("groups")).into_iter().zip(case.floats(&key("weights")));
    let vertex_groups = case.ints::<usize>(&key("group_counts")).into_iter().map(|n| groups.by_ref().take(n).collect());
    let mut corner_layers = vec![
        Layer::Float2(case.rows(&key("UV0"))),
        Layer::Float2(case.rows(&key("UV1"))),
        Layer::FloatColor(case.rows(&key("ColourF"))),
        Layer::ByteColor(case.int_rows(&key("ColourB"))),
        Layer::Float3(case.rows(&key("vectors"))),
    ];
    if case.has(&key("custom_normal")) {
        corner_layers.push(Layer::Short2(case.int_rows(&key("custom_normal"))));
    }
    MeshArrays {
        positions: case.rows(&key("positions")),
        edges: case.int_rows(&key("edges")),
        corner_verts: case.ints(&key("corner_verts")),
        corner_edges: case.ints(&key("corner_edges")),
        face_offsets: case.ints(&key("offsets")),
        material_index,
        sharp_face: bools("sharp_face"),
        sharp_edge: bools("sharp_edge"),
        uv_seam: bools("uv_seam"),
        vertex_groups: Some(vertex_groups.collect()),
        vert_layers: vec![Layer::Float(case.floats(&key("vfloat")))],
        edge_layers: vec![Layer::Float(case.floats(&key("efloat")))],
        face_layers: Vec::new(),
        corner_layers,
    }
}

/// The layer with floats as bits, so that -0 is not 0.
fn bits(layer: &Layer) -> Vec<Vec<u32>> {
    fn rows<const N: usize>(values: &[[f32; N]]) -> Vec<Vec<u32>> {
        values.iter().map(|value| value.iter().map(|v| v.to_bits()).collect()).collect()
    }
    match layer {
        Layer::Float(values) => values.iter().map(|v| vec![v.to_bits()]).collect(),
        Layer::Float2(values) => rows(values),
        Layer::Float3(values) => rows(values),
        Layer::FloatColor(values) => rows(values),
        Layer::ByteColor(values) => values.iter().map(|v| v.map(u32::from).to_vec()).collect(),
        Layer::Short2(values) => values.iter().map(|v| v.map(|x| x as u32).to_vec()).collect(),
        other => panic!("not in the fixture: {other:?}"),
    }
}

fn run_script(case: &Case, bm: &mut BMesh, face_count: u32) {
    let mut face_numbers: Vec<u32> = (0..face_count).collect();
    for op in case.all("op") {
        let number = |i: usize| op[i].parse::<usize>().expect("a number");
        let face = face_numbers[number(1)];
        let verts = bm.face_verts(face);
        if op[0] == "e" {
            let edge = bm.face_edges(face)[number(2)];
            let vert = verts[(number(2) + number(3)) % verts.len()];
            bm.split_edge(edge, vert, parse_floats(&op[4..])[0]).expect("an edge split");
        } else {
            let points: Vec<[f32; 3]> = parse_floats(&op[4..]).chunks(3).map(|p| [p[0], p[1], p[2]]).collect();
            let new = bm.split_face(face, verts[number(2)], verts[number(3)], &points).expect("a face split");
            face_numbers.push(new);
        }
    }
}

/// Names that `to_mesh` leaves on a mesh of the fixture.
fn attribute_names(mesh: &MeshArrays, custom_normal: bool) -> Vec<String> {
    let mut names = vec![
        ".corner_edge:CORNER:INT",
        ".corner_vert:CORNER:INT",
        ".edge_verts:EDGE:INT32_2D",
        ".uv_select_edge:CORNER:BOOLEAN",
        ".uv_select_face:FACE:BOOLEAN",
        ".uv_select_vert:CORNER:BOOLEAN",
        "ColourB:CORNER:BYTE_COLOR",
        "ColourF:CORNER:FLOAT_COLOR",
        "UV0:CORNER:FLOAT2",
        "UV1:CORNER:FLOAT2",
        "efloat:EDGE:FLOAT",
        "position:POINT:FLOAT_VECTOR",
        "vectors:CORNER:FLOAT_VECTOR",
        "vfloat:POINT:FLOAT",
    ];
    for (there, name) in [
        (custom_normal, "custom_normal:CORNER:INT16_2D"),
        (!mesh.material_index.is_empty(), "material_index:FACE:INT"),
        (!mesh.sharp_face.is_empty(), "sharp_face:FACE:BOOLEAN"),
        (!mesh.sharp_edge.is_empty(), "sharp_edge:EDGE:BOOLEAN"),
        (!mesh.uv_seam.is_empty(), "uv_seam:EDGE:BOOLEAN"),
    ] {
        if there {
            names.push(name);
        }
    }
    names.sort_unstable();
    names.into_iter().map(str::to_string).collect()
}

#[test]
fn scripted_cuts_match_blender() {
    for case in cases("cut") {
        let mesh = read_mesh(&case, "in.");
        let mut bm = BMesh::from_mesh(&mesh).unwrap_or_else(|error| panic!("case {}: {error}", case.name));
        run_script(&case, &mut bm, mesh.face_offsets.len() as u32 - 1);
        let (out, wanted) = (bm.to_mesh(), read_mesh(&case, "out."));

        case.assert_same("offsets", &out.face_offsets, &wanted.face_offsets);
        case.assert_same("corner_verts", &out.corner_verts, &wanted.corner_verts);
        case.assert_same("edges", &out.edges, &wanted.edges);
        case.assert_same("corner_edges", &out.corner_edges, &wanted.corner_edges);
        case.assert_rows("out.positions", &out.positions);
        case.assert_same("material_index", &out.material_index, &wanted.material_index);
        case.assert_same("sharp_face", &out.sharp_face, &wanted.sharp_face);
        case.assert_same("sharp_edge", &out.sharp_edge, &wanted.sharp_edge);
        case.assert_same("uv_seam", &out.uv_seam, &wanted.uv_seam);
        let groups = |mesh: &MeshArrays| -> Vec<Vec<(u32, u32)>> {
            let groups = mesh.vertex_groups.as_ref().expect("vertex groups");
            groups.iter().map(|vert| vert.iter().map(|&(group, weight)| (group, weight.to_bits())).collect()).collect()
        };
        case.assert_same("groups", &groups(&out), &groups(&wanted));
        let layers = |mesh: &MeshArrays| -> Vec<Layer> {
            [&mesh.vert_layers, &mesh.edge_layers, &mesh.corner_layers].into_iter().flatten().cloned().collect()
        };
        for (i, (found, wanted)) in layers(&out).iter().zip(&layers(&wanted)).enumerate() {
            case.assert_same(&format!("layer {i}"), &bits(found), &bits(wanted));
        }

        let normals: Vec<[f32; 3]> = bm.0.faces.live().iter().map(|&face| bm.face_normal(face)).collect();
        case.assert_rows("out.bmesh_normals", &normals);
        let (edges, faces) = (bm.0.edges.live(), bm.0.faces.live());
        let index = |live: &[u32], slot: u32| live.binary_search(&slot).expect("a live element");
        let links: Vec<usize> =
            bm.0.verts.live().iter().flat_map(|&v| bm.vert_edges(v)).map(|edge| index(&edges, edge)).collect();
        case.assert_same("vert_edges", &links, &case.ints("out.vert_edges"));
        let links: Vec<usize> = edges.iter().flat_map(|&e| bm.edge_faces(e)).map(|face| index(&faces, face)).collect();
        case.assert_same("edge_faces", &links, &case.ints("out.edge_faces"));
        let triangles = loop_triangles(&out.positions, &out.corner_verts, &out.face_offsets, None);
        case.assert_same("triangles", &triangles, &case.int_rows("out.triangles"));
        let names = attribute_names(&out, case.has("in.custom_normal"));
        // `from_pydata` selects what it makes. An export has no selection, and `BMesh` keeps none.
        let wanted: Vec<_> = case.words("out.attributes").iter().filter(|name| !name.starts_with(".select_")).cloned().collect();
        case.assert_same("attributes", &names, &wanted);
    }
}
