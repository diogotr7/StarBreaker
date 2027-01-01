//! The nodes against the formulas of the script that was checked in Blender (WOR-5000, `tools/clouds5.py`, function `material`).

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::*;
use crate::planet::tests::Reader;
use crate::planet_clouds_camera::DOME_RADIUS;
use crate::planet_clouds_density::tests::CLOUDS;
use crate::planet_clouds_volume::tests::{length, view, volume, SCALE};

/// The air ends at this distance from the centre, in kilometres. A socket has 32 bits, and so has the scale in [`script`].
const AIR: f64 = (1.032 * 6360.0) as f32 as f64;
const MESHES: [CloudMesh; 4] = [CloudMesh::Inner, CloudMesh::Dome, CloudMesh::Top, CloudMesh::Space];

/// A ray that meets a mesh of the clouds. Lengths are in units of the mesh, `objects` from the start of the ray.
#[derive(Debug, Clone, Copy)]
struct Hit<'a> {
    start: [f64; 3],
    sight: [f64; 3],
    length: f64,
    mesh: CloudMesh,
    is_back: bool,
    objects: &'a [f64],
    active_camera: [f64; 3],
    dome: f64,
}

/// What the script draws: if it shows clouds, and from where to where in kilometres. `rad`, `rl` and so on are its names.
fn script(part: CloudPart, hit: &Hit) -> Option<[f64; 2]> {
    let [bot, top] = CLOUDS.layer;
    let scale = f64::from(SCALE as f32);
    let o = hit.start.map(|axis| axis * scale);
    let b: f64 = o.iter().zip(hit.sight).map(|(a, b)| a * b).sum();
    let (rr, rl) = (length(o), hit.length * scale);
    let roots = |rad: f64| {
        let q2 = b * b - (rr - rad) * (rr + rad);
        let q = q2.max(0.0).sqrt();
        (-b - q, -b + q, q2 > 0.0)
    };
    let ((a0, a1, _), (i0, i1, hits)) = (roots(top), roots(bot));
    let (in_air, below, above) = (rr < AIR, rr < bot, rr > top);
    let inside = !below && !above;
    let through = hits && i1 > 0.0;
    let enter = if below { i1 } else { a0.max(0.0) };
    let leave = if through && !below { i0 } else { a1 };
    let ways = hit.objects.iter().map(|object| object * scale);
    let (on, t0, t1) = match part {
        CloudPart::First => {
            let object = ways.filter(|way| *way > rl).fold(f64::INFINITY, f64::min);
            let on = match hit.mesh {
                CloudMesh::Inner => below && hit.is_back,
                CloudMesh::Dome => inside && hit.is_back,
                CloudMesh::Top => above && in_air && !hit.is_back,
                CloudMesh::Space => !in_air && !hit.is_back,
            };
            (on && a1 > 0.0, enter, leave.min(object))
        }
        CloudPart::Rest => {
            let dome = hit.dome * scale;
            let apart: [f64; 3] = std::array::from_fn(|axis| o[axis] - hit.active_camera[axis] * scale);
            let miss = inside && length(apart) > dome * 0.98;
            // The script has the shell in space, 0.4 over the air, in place of the air.
            let s0 = if !in_air { roots(AIR).0.max(0.0) } else if inside { dome * 0.97 } else { enter };
            let last = ways.filter(|way| *way < rl && *way >= s0).reduce(f64::max);
            let down = through && !below;
            let t0 = match last {
                _ if miss => enter,
                Some(last) if !down || last < i0 => last,
                _ if down => i1,
                _ => enter,
            };
            (hit.is_back && hit.mesh == CloudMesh::Top && (last.is_some() || down || miss), t0, a1)
        }
    };
    (on && t1 - t0 > 1e-6).then_some([t0, t1])
}

fn nodes(part: CloudPart) -> (NodeTree, CloudPiece) {
    let mut tree = NodeTree::default();
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let line = builder.cloud_sight(SCALE);
    let piece = builder.cloud_piece(&volume(), &line, part);
    (tree, piece)
}

/// What the nodes draw. `more`: values for other nodes, by name.
fn drawn((tree, piece): &(NodeTree, CloudPiece), hit: &Hit, switches: [f64; 2], more: &[(&str, f64)], is_camera_ray: bool) -> Option<[f64; 2]> {
    let mut values = vec![
        ("Clouds As Volume", [switches[0]; 3]), ("Clouds As Volume In Space", [switches[1]; 3]), ("Object Index", [f64::from(hit.mesh.index()); 3]), (CLOUD_CAMERA, hit.active_camera),
        (CLOUD_DOME, [hit.dome; 3]),
    ];
    values.extend(more.iter().map(|(name, value)| (*name, [*value; 3])));
    let point = std::array::from_fn(|axis| hit.start[axis] + hit.sight[axis] * hit.length);
    let reader = Reader {
        incoming: hit.sight.map(|axis| -axis), ray_length: hit.length, is_back: hit.is_back, objects: hit.objects, instance: &values, is_camera_ray, ..Reader::of_body(tree, point, &[])
    };
    let [shows, from, to] = [piece.shows, piece.from, piece.to].map(|socket| reader.output(socket)[0]);
    assert!(shows == 0.0 || shows == 1.0, "{hit:?}: {shows}");
    (shows == 1.0).then_some([from, to])
}

/// All heights are further from the edges of the layer than the faces of the meshes.
#[test]
fn both_materials_draw_the_piece_that_the_script_draws() {
    let trees = [CloudPart::First, CloudPart::Rest].map(|part| (part, nodes(part)));
    let mut drawn_by = [[0; 2]; 2];
    for height in [0.1, 1.0, 3.0, 6.0, 11.0, 14.0, 25.0, 60.0, 300.0, 3000.0] {
        for angle in [-90.0, -60.0, -40.0, -14.0, -8.0, -3.0, 0.0, 4.0, 35.0, 90.0] {
            let (start, sight) = view(height, angle);
            for objects in [&[][..], &[0.01], &[4.0], &[4.0, 9.0], &[70.0, 150.0], &[250.0, 292.0, 1500.0]] {
                for (mesh, is_back, ray_length) in MESHES.into_iter().flat_map(|mesh| [(mesh, false, 0.02), (mesh, true, 0.02), (mesh, true, 9000.0)]) {
                    for active_camera in [start, [1.0, 2.0, 3.0]] {
                        let hit = Hit { start, sight, length: ray_length, mesh, is_back, objects, active_camera, dome: DOME_RADIUS };
                        for (index, (part, tree)) in trees.iter().enumerate() {
                            let (got, wanted) = (drawn(tree, &hit, [1.0; 2], &[], true), script(*part, &hit));
                            drawn_by[index][usize::from(wanted.is_some())] += 1;
                            match (got, wanted) {
                                (None, None) => {}
                                (Some(got), Some(wanted)) if got.iter().zip(wanted).all(|(got, wanted)| (got - wanted).abs() < 1e-3) => {}
                                _ => panic!("{part:?} {hit:?}: {got:?}, and the script {wanted:?}"),
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(drawn_by.as_flattened().iter().all(|count| *count > 100), "{drawn_by:?}");
}

/// A camera at the edge of the layer, between a face of a shell and the exact sphere, sees the clouds too.
#[test]
fn a_camera_at_the_edge_of_the_layer_has_one_first_surface() {
    let tree = nodes(CloudPart::First);
    let [bottom, top] = CLOUDS.layer.map(|radius| radius / SCALE - 1000.0);
    for (edge, angle) in [(bottom, 60.0), (top, -60.0)] {
        for step in -40..=40 {
            let (start, sight) = view(edge + 0.02 * f64::from(step), angle);
            let shown = MESHES.into_iter().filter(|mesh| {
                let is_back = matches!(mesh, CloudMesh::Inner | CloudMesh::Dome);
                drawn(&tree, &Hit { start, sight, length: 0.02, mesh: *mesh, is_back, objects: &[], active_camera: start, dome: DOME_RADIUS }, [1.0; 2], &[], true).is_some()
            });
            assert_eq!(shown.count(), 1, "{edge} {step}");
        }
    }
}

/// A camera in the air and one in space have their own switch, for both materials.
#[test]
fn each_switch_turns_off_its_own_view() {
    for (height, mesh, length, [with_air, with_space]) in [(6.0, CloudMesh::Dome, 0.02, [true, false]), (300.0, CloudMesh::Space, 1.0, [false, true])] {
        let (start, sight) = view(height, -90.0);
        let first = Hit { start, sight, length, mesh, is_back: mesh == CloudMesh::Dome, objects: &[], active_camera: start, dome: DOME_RADIUS };
        let rest = Hit { length: 4000.0, mesh: CloudMesh::Top, is_back: true, ..first };
        for (part, hit) in [(CloudPart::First, first), (CloudPart::Rest, rest)] {
            let tree = nodes(part);
            assert_eq!([[1.0, 0.0], [0.0, 1.0]].map(|switches| drawn(&tree, &hit, switches, &[], true).is_some()), [with_air, with_space], "{part:?} {height}");
        }
    }
}

/// The clouds are there through the glass of a ship, and not for the rays of a reflection.
#[test]
fn glass_shows_the_clouds_and_a_reflection_does_not() {
    let (start, sight) = view(6.0, 30.0);
    let hit = Hit { start, sight, length: 0.02, mesh: CloudMesh::Dome, is_back: true, objects: &[], active_camera: start, dome: DOME_RADIUS };
    let tree = nodes(CloudPart::First);
    let sees = |more: &[(&str, f64)]| drawn(&tree, &hit, [1.0; 2], more, false).is_some();
    assert!(!sees(&[]));
    assert!(sees(&[("Is Transmission Ray", 1.0)]));
    assert!(!sees(&[("Is Transmission Ray", 1.0), ("Diffuse Depth", 1.0)]) && !sees(&[("Is Transmission Ray", 1.0), ("Glossy Depth", 1.0)]));
}

/// The light from all around has the clouds in it, for a surface at each height in the air (WOR-5073). The dome is hidden from these rays, so a ray that
/// starts in it has all its clouds on the last shell. In space they have the flat layer.
#[test]
fn a_ray_for_the_light_from_all_around_has_the_clouds_one_time() {
    let trees = [CloudPart::First, CloudPart::Rest].map(nodes);
    for (height, angle, meshes) in [(0.1, 60.0, 1), (0.1, 5.0, 1), (6.0, 30.0, 1), (6.0, -30.0, 1), (20.0, -8.0, 1), (300.0, -90.0, 0)] {
        let (start, sight) = view(height, angle);
        for active_camera in [start, [1.0, 2.0, 3.0]] {
            // The two that such a ray can meet: the clouds start at the first one, or are all on the second one.
            let hit = Hit { start, sight, length: 0.02, mesh: CloudMesh::Inner, is_back: true, objects: &[], active_camera, dome: DOME_RADIUS };
            let hits = [(0, hit), (0, Hit { mesh: CloudMesh::Top, is_back: false, ..hit }), (1, Hit { length: 9000.0, mesh: CloudMesh::Top, ..hit })];
            let got: Vec<_> = hits.iter().filter_map(|(part, hit)| drawn(&trees[*part], hit, [1.0; 2], &[("Is Diffuse Ray", 1.0)], false)).collect();
            assert_eq!(got.len(), meshes, "{height} {angle}: {got:?}");
            assert!(hits.iter().all(|(part, hit)| drawn(&trees[*part], hit, [0.0; 2], &[("Is Diffuse Ray", 1.0)], false).is_none()), "off");
        }
    }
}

/// Cycles starts a ray at the clip start of the camera. The dome is twice as far away, and the rest still starts behind it.
#[test]
fn a_far_clip_start_keeps_the_dome() {
    let (camera, sight) = view(6.0, 30.0);
    let (clip, dome) = (0.055, 0.11);
    let start = std::array::from_fn(|axis| camera[axis] + sight[axis] * clip);
    let rest = nodes(CloudPart::Rest);
    let drawn_behind = |objects: &[f64]| {
        let hit = Hit { start, sight, length: 4000.0, mesh: CloudMesh::Top, is_back: true, objects, active_camera: camera, dome };
        drawn(&rest, &hit, [1.0; 2], &[], true).map(|[from, _]| from / SCALE)
    };
    assert_eq!(drawn_behind(&[]), None, "the dome drew it all");
    assert_eq!(drawn_behind(&[0.04]), None, "this object is in the dome");
    // Just behind the dome, which is 0.055 away.
    assert!((drawn_behind(&[0.06]).unwrap() - 0.06).abs() < 1e-3);
}
