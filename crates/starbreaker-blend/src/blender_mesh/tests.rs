//! Tests of the tessellation and the normals: hand-made cases from the rules of
//! Blender's source, and the values that Blender gave (`fixture`).

use super::fixture::cases;
use super::*;

const UP: V3 = [0.0, 0.0, 1.0];

/// One face with its corners in the plane z = 0.
fn triangles_of(face: &[[f32; 2]]) -> Vec<[u32; 3]> {
    let positions: Vec<V3> = face.iter().map(|p| [p[0], p[1], 0.0]).collect();
    let corners: Vec<u32> = (0..face.len() as u32).collect();
    loop_triangles(&positions, &corners, &[0, face.len() as i32], None)
}

fn double_area(p: &[[f32; 2]], [a, b, c]: [u32; 3]) -> f32 {
    let [a, b, c] = [a, b, c].map(|i| p[i as usize]);
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[test]
fn a_convex_quad_splits_from_its_first_to_its_third_corner() {
    assert_eq!(triangles_of(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]), [[0, 1, 2], [0, 2, 3]]);
    // Corner 2 pulled in: the diagonal 0-2 is still inside.
    assert_eq!(triangles_of(&[[0.0, 0.0], [1.0, 0.0], [0.2, 0.2], [0.0, 1.0]]), [[0, 1, 2], [0, 2, 3]]);
}

#[test]
fn a_quad_concave_at_its_second_or_fourth_corner_takes_the_other_diagonal() {
    assert_eq!(triangles_of(&[[0.0, 0.0], [0.4, 0.6], [1.0, 1.0], [0.0, 1.0]]), [[0, 1, 3], [1, 2, 3]]);
    assert_eq!(triangles_of(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.6, 0.4]]), [[0, 1, 3], [1, 2, 3]]);
}

#[test]
fn a_quad_with_a_corner_on_its_diagonal_does_not_flip() {
    assert_eq!(triangles_of(&[[0.0, 0.0], [0.5, 0.5], [1.0, 1.0], [0.0, 1.0]]), [[0, 1, 2], [0, 2, 3]]);
}

#[test]
fn triangles_of_later_faces_count_from_their_first_corner() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let triangles = loop_triangles(&positions, &[0, 1, 2, 0, 1, 2, 3], &[0, 3, 7], None);
    assert_eq!(triangles, [[0, 1, 2], [3, 4, 5], [3, 5, 6]]);
}

#[test]
fn concave_polygons_are_covered_without_a_flipped_triangle() {
    // A comb: teeth on a bar.
    let mut comb: Vec<[f32; 2]> = Vec::new();
    for i in 0..15 {
        comb.push([i as f32, if i % 2 == 0 { 0.5 } else { 3.0 + (i % 5) as f32 * 0.1 }]);
    }
    comb.extend([[14.0, -1.0], [0.0, -1.0]]);
    comb.reverse();
    let area = |triangles: &[[u32; 3]]| triangles.iter().map(|&t| double_area(&comb, t)).sum::<f32>();
    let triangles = triangles_of(&comb);
    assert_eq!(triangles.len(), comb.len() - 2);
    assert!(triangles.iter().all(|&t| double_area(&comb, t) > 0.0), "{triangles:?}");
    let wanted: f32 = (0..comb.len())
        .map(|i| {
            let (a, b) = (comb[i], comb[(i + 1) % comb.len()]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum();
    assert!((area(&triangles) - wanted).abs() < 1e-3);
}

#[test]
fn polyfill_finds_the_sign_itself_and_takes_degenerate_polygons() {
    let square = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    let reversed: Vec<[f32; 2]> = square.iter().rev().copied().collect();
    assert_eq!(polyfill(&square, 0), polyfill(&square, 1));
    assert_eq!(polyfill(&reversed, 0), polyfill(&reversed, -1));
    assert_eq!(polyfill(&square[..2], 0), Vec::<[u32; 3]>::new());
    assert_eq!(polyfill(&[[1.0, 1.0]; 7], 1).len(), 5);
    assert_eq!(polyfill(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0].map(|x| [x, x]), 1).len(), 4);
}

#[test]
fn a_face_without_area_has_the_normal_plus_z() {
    let line: Vec<V3> = (0..5).map(|i| [i as f32, 0.0, 0.0]).collect();
    let corners = [0, 1, 2, 3, 4];
    for len in 3..=5 {
        assert_eq!(polygon_normal(&line, &corners[..len]), UP);
        assert_eq!(polygon_normals(&line, &corners[..len], &[0, len as i32]), [UP]);
        // A BMesh face keeps the zero.
        assert_eq!(bmesh_face_normal(&line[..len]), [0.0; 3]);
    }
}

#[test]
fn a_vertex_normal_weighs_faces_by_angle_and_a_loose_vertex_points_outwards() {
    // At vertex 0: a right angle facing +Z and half of one facing +X.
    let positions = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 3.0, 4.0]];
    let (corners, offsets) = ([0, 1, 2, 0, 2, 3], [0, 3, 6]);
    let normals = vertex_normals(&positions, &corners, &offsets);
    assert!((normals[0][2] / normals[0][0] - 2.0).abs() < 1e-3, "{normals:?}");
    assert_eq!(normals[1], UP);
    assert_eq!(normals[4], [0.0, 3.0 / 5.0, 4.0 / 5.0]);
}

#[test]
fn the_angle_has_the_bits_of_blenders_constants() {
    assert_eq!(acos_approx(0.0).to_bits(), 0x3fc9_0fdb);
    assert_eq!(acos_approx(1.0), 0.0);
    assert_eq!(acos_approx(-2.0), std::f32::consts::PI);
}

#[test]
fn triangle_area_and_center() {
    let corners = [[0.0, 0.0, 1.0], [3.0, 0.0, 1.0], [0.0, 3.0, 1.0]];
    assert_eq!(triangle_area(corners), 4.5);
    assert_eq!(triangle_center(corners), [1.0, 1.0, 1.0]);
}

#[test]
fn check_mesh_finds_broken_arrays() {
    assert!(check_mesh(3, &[0, 1, 2], &[0, 3]).is_ok());
    assert!(check_mesh(0, &[], &[0]).is_ok());
    assert!(check_mesh(2, &[0, 1, 2], &[0, 3]).is_err());
    assert!(check_mesh(3, &[0, 1, 2], &[0, 2]).is_err());
    assert!(check_mesh(3, &[0, 1], &[0, 2]).is_err());
    assert!(check_mesh(3, &[], &[]).is_err());
}

#[test]
fn tessellation_and_normals_match_blender() {
    for case in cases("tess") {
        let positions = case.rows::<3>("positions");
        let (corners, offsets) = (case.ints::<u32>("corner_verts"), case.ints::<i32>("offsets"));
        check_mesh(positions.len(), &corners, &offsets).expect("a good mesh");
        let face_normal: Vec<V3> = faces(&offsets).map(|face| polygon_normal(&positions, &corners[face])).collect();
        case.assert_rows("face_normal", &face_normal);
        case.assert_rows("polygon_normals", &polygon_normals(&positions, &corners, &offsets));
        case.assert_rows("vertex_normals", &vertex_normals(&positions, &corners, &offsets));
        let triangles = loop_triangles(&positions, &corners, &offsets, None);
        case.assert_same("triangles", &triangles, &case.int_rows("triangles"));
        let points = |t: &[u32; 3]| t.map(|corner| positions[corners[corner as usize] as usize]);
        let areas: Vec<[f32; 1]> = triangles.iter().map(|t| [triangle_area(points(t))]).collect();
        case.assert_rows("areas", &areas);
        let centers: Vec<V3> = triangles.iter().map(|t| triangle_center(points(t))).collect();
        case.assert_rows("centers", &centers);
    }
}

#[test]
fn custom_normals_change_the_normals_and_the_tessellation_as_in_blender() {
    for case in cases("tess_custom") {
        let positions = case.rows::<3>("positions");
        let (corners, offsets) = (case.ints::<u32>("corner_verts"), case.ints::<i32>("offsets"));
        let corner_normals = case.rows::<3>("corner_normals");
        let polygon = polygon_normals_from_corners(&offsets, &corner_normals);
        case.assert_rows("polygon_normals", &polygon);
        let vertex = vertex_normals_from_corners(&positions, &corners, &offsets, &corner_normals);
        case.assert_rows("vertex_normals", &vertex);
        for (key, normals) in [("triangles_fresh", None), ("triangles_after_normals", Some(&polygon[..]))] {
            let triangles = loop_triangles(&positions, &corners, &offsets, normals);
            case.assert_same(key, &triangles, &case.int_rows(key));
        }
    }
}
