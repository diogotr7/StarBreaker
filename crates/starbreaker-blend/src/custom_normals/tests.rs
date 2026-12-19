//! Tests of the custom-normal encoder and decoder: bit-exact against a
//! Blender 5.1 reference on a triangle list, and round trips on polygons.

use super::*;

struct Fixture {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u32>,
    custom: Vec<[i16; 2]>,
    corner_normals: Vec<[f32; 3]>,
}

/// The Blender 5.1 reference written by `tests/data/custom_normals_blender51.py`
/// (`normals_split_custom_set_from_vertices` on a mesh with cyclic and open
/// fans, a split seam, a non-manifold fin, flipped winding and a zero-area face).
fn fixture() -> Fixture {
    let text = include_str!("../../tests/data/custom_normals_blender51.txt");
    let mut f = Fixture { positions: vec![], normals: vec![], indices: vec![], custom: vec![], corner_normals: vec![] };
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split_whitespace();
        let tag = parts.next().unwrap();
        let nums: Vec<f64> = parts.map(|p| p.parse().unwrap()).collect();
        let v3 = |s: &[f64]| [s[0] as f32, s[1] as f32, s[2] as f32];
        match tag {
            "v" => {
                f.positions.push(v3(&nums[0..3]));
                f.normals.push(v3(&nums[3..6]));
            }
            "t" => f.indices.extend(nums.iter().map(|&i| i as u32)),
            "c" => {
                f.custom.push([nums[0] as i16, nums[1] as i16]);
                f.corner_normals.push(v3(&nums[2..5]));
            }
            other => panic!("unknown fixture tag {other}"),
        }
    }
    f
}

fn max_diff(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max)
}

#[test]
fn encode_matches_blender_reference() {
    let f = fixture();
    let custom = encode_vertex_normals(&f.positions, &f.indices, &f.normals).unwrap();
    assert_eq!(custom.len(), f.indices.len());
    for (corner, (got, want)) in custom.iter().zip(&f.custom).enumerate() {
        assert_eq!(got, want, "corner {corner}: bit-exact with Blender");
    }
}

#[test]
fn decode_matches_blender_corner_normals() {
    let f = fixture();
    let normals = decode_corner_normals(&f.positions, &f.indices, &f.custom).unwrap();
    for (corner, (got, want)) in normals.iter().zip(&f.corner_normals).enumerate() {
        assert!(max_diff(*got, *want) < 1e-5, "corner {corner}: {got:?} vs Blender {want:?}");
    }
}

#[test]
fn round_trip_reproduces_vertex_normals() {
    let f = fixture();
    let custom = encode_vertex_normals(&f.positions, &f.indices, &f.normals).unwrap();
    let normals = decode_corner_normals(&f.positions, &f.indices, &custom).unwrap();
    // The zero-area triangle (last face) cannot carry a custom normal in
    // Blender either: its corner spaces are degenerate.
    let checked = f.indices.len() - 3;
    for corner in 0..checked {
        let want = f.normals[f.indices[corner] as usize];
        assert!(max_diff(normals[corner], want) < 1e-3, "corner {corner}: {:?} vs {want:?}", normals[corner]);
    }
}

#[test]
fn normal_equal_to_the_default_encodes_as_zero() {
    // A flat quad: the default corner normal is +Z everywhere.
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let indices = [0, 1, 2, 0, 2, 3];
    let custom = encode_vertex_normals(&positions, &indices, &[[0.0, 0.0, 1.0]; 4]).unwrap();
    assert!(custom.iter().all(|c| *c == [0, 0]), "{custom:?}");
}

#[test]
fn non_unit_normals_are_normalized() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let indices = [0, 1, 2, 0, 2, 3];
    let unit = [0.6f32, 0.0, 0.8];
    let scaled = [unit[0] * 3.0, unit[1] * 3.0, unit[2] * 3.0];
    let a = encode_vertex_normals(&positions, &indices, &[unit; 4]).unwrap();
    let b = encode_vertex_normals(&positions, &indices, &[scaled; 4]).unwrap();
    assert_eq!(a, b);
}

#[test]
fn mismatched_lengths_are_errors() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
    assert!(encode_vertex_normals(&positions, &[0, 1, 2], &[[0.0, 0.0, 1.0]; 2]).is_err());
    assert!(encode_vertex_normals(&positions, &[0, 1, 3], &[[0.0, 0.0, 1.0]; 3]).is_err());
    assert!(encode_vertex_normals(&positions, &[0, 1], &[[0.0, 0.0, 1.0]; 3]).is_err());
    assert!(decode_corner_normals(&positions, &[0, 1, 2], &[[0, 0]; 2]).is_err());
}

#[test]
fn degenerate_repeated_vertex_does_not_panic() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
    let indices = [0, 0, 1, 0, 1, 2];
    let custom = encode_vertex_normals(&positions, &indices, &[[0.0, 0.0, 1.0]; 3]).unwrap();
    assert_eq!(custom.len(), 6);
}

#[test]
fn short2_data_is_little_endian_pairs() {
    assert_eq!(short2_data(&[[1, -2], [0x1234, 0]]), vec![1, 0, 0xfe, 0xff, 0x34, 0x12, 0, 0]);
}

/// A non-planar hexagon (Newell's face normal), a quad (diagonals) and a
/// triangle sharing corners: the polygon encoding decodes to the given
/// normals. (Checked against Blender 5.1's `corner_normals` for WOR-2582: equal
/// to 2e-7.)
#[test]
fn polygon_round_trip_reproduces_vertex_normals() {
    let mut positions: Vec<[f32; 3]> = (0..6)
        .map(|i| {
            let a = i as f32 * 1.047;
            [a.cos(), a.sin(), 0.05 * (i as f32 * 2.1).sin()]
        })
        .collect();
    positions.extend([[2.0, 0.0, 0.0], [3.0, 0.0, 0.1], [3.0, 1.0, 0.0], [2.0, 1.0, 0.05]]);
    let normals: Vec<[f32; 3]> = (0..10)
        .map(|i| {
            let a = i as f32 * 0.7;
            normalize([0.3 * a.cos(), 0.3 * a.sin(), 1.0])
        })
        .collect();
    let corner_verts = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 1, 0, 6];
    let offsets = [0, 6, 10, 13];
    let custom = encode_polygon_normals(&positions, &corner_verts, &offsets, &normals).unwrap();
    let decoded = decode_polygon_normals(&positions, &corner_verts, &offsets, &custom).unwrap();
    for (corner, &vertex) in corner_verts.iter().enumerate() {
        let want = normals[vertex as usize];
        assert!(max_diff(decoded[corner], want) < 1e-3, "corner {corner}: {:?} vs {want:?}", decoded[corner]);
    }
}

/// Offsets that leave a face under three corners or miss the end are errors.
#[test]
fn bad_face_offsets_are_errors() {
    let positions = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
    let normals = [[0.0, 0.0, 1.0]; 4];
    let corner_verts = [0, 1, 2, 3];
    for offsets in [&[0, 2, 4][..], &[0, 3][..], &[1, 4][..]] {
        assert!(encode_polygon_normals(&positions, &corner_verts, offsets, &normals).is_err(), "{offsets:?}");
    }
}
