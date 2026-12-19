//! The Aurora Mk2 cases of the decal host border cut (child of
//! `tests_decal_host_split`): the add-on's extracted float32 fixtures
//! (WOR-2522) and the faces of WOR-2550, each checked on its polygon parts.

use super::*;

/// The fixture as a polygon scene (its POM decal slot is [`DECAL`], every other
/// slot `s` is `s + 2`) and the slot count.
fn fixture(json: &str) -> (Scene, u32) {
    let data: serde_json::Value = serde_json::from_str(json).unwrap();
    let positions = data["verts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| [0, 1, 2].map(|k| v[k].as_f64().unwrap() as f32))
        .collect::<Vec<_>>();
    let slots = data["material_index"].as_array().unwrap().iter().map(|s| s.as_u64().unwrap() as u32).collect::<Vec<_>>();
    let decal = slots[data["decal_faces"][0].as_u64().unwrap() as usize];
    let slots = slots.iter().map(|&s| if s == decal { DECAL } else { s + 2 }).collect::<Vec<_>>();
    let faces = data["faces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let faces = faces.iter().zip(&slots).map(|(face, &slot)| (slot, face.as_slice())).collect::<Vec<_>>();
    (Scene::new(&positions, &faces), slots.iter().max().unwrap() + 1)
}

/// The add-on's check on the polygon parts (the cut ends, keeps the area, leaves
/// no zero-area part, and a second cut finds nothing), then the exporter's
/// split of the same mesh as triangles keeps the area.
///
/// The second cut is checked on the polygon parts, as in the add-on: on the
/// foyer wall a border runs out and back along one line through different
/// vertices, so a part overlaps itself in a zero-width spike, and no
/// triangulation of it is free of slivers a second triangle pass could cut.
fn check_fixture(json: &str) {
    let (mut scene, count) = fixture(json);
    let mesh = scene.triangle_mesh();
    let area = |mesh: &Mesh, polys: &[Vec<u32>]| polys.iter().map(|p| polygon_area(mesh, p)).collect::<Vec<_>>();
    let decal_polys = scene.faces.iter().zip(&scene.slots).filter(|(_, s)| **s == DECAL).map(|(f, _)| f.clone()).collect::<Vec<_>>();
    let before = area(&scene.mesh, &decal_polys).iter().sum::<f64>();
    let (cuts, parts) = scene.cut();
    assert!(cuts > 0);
    let after = area(&scene.mesh, &parts);
    assert!(after.iter().all(|&a| a > 0.0), "a zero-area part: {after:?}");
    let total = after.iter().sum::<f64>();
    assert!((total - before).abs() <= 1e-3 * before, "area {before} -> {total}");
    assert_eq!(scene.cut().0, 0, "a second cut cut again");

    let mut mesh = mesh;
    let mtl = materials(count, DECAL);
    assert!(split_decal_faces_at_host_borders(&mut mesh, &mtl, false).is_some());
    let total = faces_of(&mesh, DECAL).into_iter().map(|f| polygon_area(&mesh, &triangle(&mesh, f))).sum::<f64>();
    assert!((total - before).abs() <= 1e-3 * before, "triangle area {before} -> {total}");
}

#[test]
fn the_nose_sliver_split_ends_and_keeps_its_area() {
    check_fixture(include_str!("../../../../tests/fixtures/decal_host/relief_pom_host_split_sliver_fixture.json"));
}

#[test]
fn the_foyer_wall_spike_split_ends_and_keeps_its_area() {
    check_fixture(include_str!("../../../../tests/fixtures/decal_host/relief_pom_host_split_spike_fixture.json"));
}

/// True when two edges of the polygon that share no corner cross, in the
/// polygon's own plane.
fn crosses_itself(mesh: &Mesh, poly: &[u32]) -> bool {
    let p = poly.iter().map(|&v| point(mesh, v)).collect::<Vec<_>>();
    let mut n = [0.0f64; 3];
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        n = [n[0] + (a[1] - b[1]) * (a[2] + b[2]), n[1] + (a[2] - b[2]) * (a[0] + b[0]), n[2] + (a[0] - b[0]) * (a[1] + b[1])];
    }
    // Drop the axis the normal is nearest to.
    let axis = (0..3).max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs())).unwrap();
    let flat = p.iter().map(|q| { let k = [0, 1, 2].into_iter().filter(|&k| k != axis).collect::<Vec<_>>(); [q[k[0]], q[k[1]]] }).collect::<Vec<_>>();
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
    let sub = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let m = flat.len();
    (0..m).any(|i| {
        (i + 2..m).filter(|&j| (j + 1) % m != i).any(|j| {
            let (a, b, c, d) = (flat[i], flat[(i + 1) % m], flat[j], flat[(j + 1) % m]);
            let denominator = cross(sub(b, a), sub(d, c));
            if denominator == 0.0 {
                return false;
            }
            let s = cross(sub(c, a), sub(d, c)) / denominator;
            let t = cross(sub(c, a), sub(b, a)) / denominator;
            s > 0.0 && s < 1.0 && t > 0.0 && t < 1.0
        })
    })
}

/// WOR-2550, Aurora Mk2 node 136: decal face 202197 (a long thin face, float32
/// corners as the cut met it) over a small host border loop of the same node
/// 7.7 cm under it. In the face plane the loop crosses itself (a figure 8): a
/// cut along that run leaves a part that crosses itself, and the parts cut
/// from it are cut again without end. No decal part crosses itself.
#[test]
fn a_border_that_crosses_itself_in_the_face_plane_leaves_no_part_that_crosses_itself() {
    let positions = [
        [-0.455_611_8, 0.017_390_966, -0.137_999_24],
        [-0.478_260_28, -1.752_164_5, -0.138_263_7],
        [-0.456_803_83, -1.751_594_4, -0.138_131_5],
        [-0.456_583_86, -1.425_150_6, -0.138_107_08],
        [-0.456_583_8, -1.425_068_7, -0.138_107_08],
        [-0.456_583_62, -1.424_797_4, -0.138_107_06],
        [-0.456_572_03, -1.407_576_2, -0.138_105_78],
        [-0.455_781_97, -0.235_114_62, -0.138_018_12],
        [-0.455_722_8, -0.147_332_15, -0.138_011_56],
        [-0.455_644_67, -0.031_381_786, -0.138_002_89],
        [-0.455_644_58, -0.031_257_965, -0.138_002_87],
        // The host border loop.
        [-0.453_095_3, -1.426_126_2, -0.212_026_9],
        [-0.459_055_42, -1.423_276_3, -0.215_728_28],
        [-0.457_466_07, -1.425_271_3, -0.214_670_78],
        [-0.459_055_42, -1.423_846_2, -0.215_728_28],
    ];
    let mut scene = Scene::new(&positions, &[(DECAL, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]), (2, &[11, 12, 13, 14])]);
    let (_, decal) = scene.cut();
    let crossing = decal.iter().filter(|poly| crosses_itself(&scene.mesh, poly)).collect::<Vec<_>>();
    assert!(crossing.is_empty(), "parts that cross themselves: {crossing:?}");
}
