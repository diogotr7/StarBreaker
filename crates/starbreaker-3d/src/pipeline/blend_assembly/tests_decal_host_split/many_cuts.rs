//! Faces that one border, or the borders of several lights, cut many times
//! (WOR-4159): each cut makes the splitter try the border on every part again,
//! and it skips a part whose polygon is still the one it tried. Each scene is
//! cut flat and tilted.

use super::*;

/// `points` turned about the y axis, 3-4-5: x goes to (0.6, 0, 0.8).
fn tilted(points: &[[f32; 3]]) -> Vec<[f32; 3]> {
    points.iter().map(|&[x, y, z]| [0.6 * x - 0.8 * z, y, 0.8 * x + 0.6 * z]).collect()
}

fn sorted_areas(mesh: &Mesh, parts: &[Vec<u32>]) -> Vec<f64> {
    let mut areas = parts.iter().map(|poly| polygon_area(mesh, poly)).collect::<Vec<_>>();
    areas.sort_by(f64::total_cmp);
    areas
}

/// A zigzag border between slots 0 and 2, up and down through a decal strip
/// eight times: eight cuts and nine parts, each on one side of the border.
#[test]
fn a_zigzag_border_cuts_a_strip_once_per_crossing() {
    let mut positions = (0..9).map(|i| [i as f32, if i % 2 == 0 { 0.0 } else { 3.0 }, 0.0]).collect::<Vec<_>>();
    positions.extend([[8.0, -1.0, 0.0], [0.0, -1.0, 0.0], [8.0, 4.0, 0.0], [0.0, 4.0, 0.0]]);
    positions.extend([[0.2, 1.0, 0.001], [7.8, 1.0, 0.001], [7.8, 2.0, 0.001], [0.2, 2.0, 0.001]]);
    let faces: [(u32, &[u32]); 3] = [
        (0, &[10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]),
        (2, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 11, 12]),
        (DECAL, &[13, 14, 15, 16]),
    ];
    for positions in [tilted(&positions), positions] {
        let mut scene = Scene::new(&positions, &faces);
        let (cuts, parts) = scene.cut();
        assert_eq!((cuts, parts.len()), (8, 9), "{parts:?}");
        let areas = sorted_areas(&scene.mesh, &parts);
        for (area, expected) in areas.iter().zip([0.3, 0.3, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]) {
            assert!((area - expected).abs() < 1e-5, "areas {areas:?}");
        }
        assert_eq!(scene.cut().0, 0, "a second cut along the zigzag cuts nothing");
    }
}

/// Two small lights (slot 2) inside one decal face: no run of a light's border
/// cuts the face, so it is cut through each light first (WOR-3643), and the
/// border then cuts the two parts there: three cuts per light.
#[test]
fn two_lights_inside_a_face_are_each_cut_out() {
    let light = |x: f32, y: f32| {
        [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]].map(|[dx, dy]: [f32; 2]| [x + dx, y + dy, 0.0])
    };
    let mut positions = vec![[-1.0, -1.0, 0.0], [5.0, -1.0, 0.0], [5.0, 3.0, 0.0], [-1.0, 3.0, 0.0]];
    positions.extend(light(1.0, 0.4).into_iter().chain(light(3.0, 0.5)));
    positions.extend([[0.0, 0.0, 0.001], [4.0, 0.0, 0.001], [4.0, 2.0, 0.001], [0.0, 2.0, 0.001]]);
    for positions in [tilted(&positions), positions] {
        let faces: [(u32, &[u32]); 4] =
            [(0, &[0, 1, 2, 3]), (2, &[4, 5, 6, 7]), (2, &[8, 9, 10, 11]), (DECAL, &[12, 13, 14, 15])];
        let mut scene = Scene::new(&positions, &faces);
        let mut parent = vec![0, 1, 2, 3];
        let lights = [false, true, true, false];
        let cuts =
            cut_decal_faces(&mut scene.mesh, &mut scene.faces, &mut parent, &[3], &[0, 1, 2], &scene.slots, &lights);
        let areas = sorted_areas(&scene.mesh, &scene.faces[3..]);
        assert_eq!((cuts, areas.len()), (6, 7), "areas {areas:?}");
        assert!(areas[..4].iter().all(|&area| (area - 0.02).abs() < 1e-5), "two halves of each light: {areas:?}");
        assert!((areas.iter().sum::<f64>() - 8.0).abs() < 1e-5, "areas {areas:?}");
    }
}
