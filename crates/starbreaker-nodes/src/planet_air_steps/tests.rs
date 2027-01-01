//! The steps in the low fog and in the air of two bodies against the same sum with many fine steps, in numbers of 32 bits as in Blender.

use std::f64::consts::TAU;

use starbreaker_blend::node_tree::NodeTree;

use crate::library::Library;
use crate::planet::tests::Picture;
use crate::planet_air_fog::tests::{map_place, seen_with, shell, sum_with, to_body, MAP, THICK, THIN};
use crate::planet_air_inside::tests::AIR_INSIDE;
use crate::{AirInside, AirLayer, AirPart, FogLoss, FogPart, GroundFog};

const fn clear(beta: [f64; 3]) -> [f64; 3] {
    // `f64` has no `map` in a constant.
    [beta[0] / 0.9, beta[1] / 0.9, beta[2] / 0.9]
}

/// Nyx I: a fog of up to 45 optical depths straight up, of which the sun takes a part away by day. Its air ends at the height of the air of the other tests,
/// because the light of the tests does.
const NYX: AirInside = AirInside {
    rayleigh: AirPart { scale: 0.007, scatter: [19.08, 54.06, 104.94], extinction: [19.08, 54.06, 104.94] },
    mie: AirPart { scale: 0.004, scatter: [31.8; 3], extinction: clear([31.8; 3]) },
    mie_g: 0.6, mie_ramp: [0.0005, 0.003], layer: None,
    fog: Some(GroundFog {
        bottom: 0.0, height: 0.006,
        rayleigh: Some(FogPart { length: 0.0015, doublings: 1.5, scatter: [10176.0, 21624.0, 33072.0], extinction: [10176.0, 21624.0, 33072.0] }),
        mie: Some(FogPart { length: 0.0015, doublings: 1.5, scatter: [2544.0, 2226.0, 1908.0], extinction: clear([2544.0, 2226.0, 1908.0]) }),
        mie_g: 0.8, loss: Some(FogLoss { scale: 0.6, slope: 10.0, bias: 0.1, turn: 0.0625 }), ..THICK
    }),
    ..AIR_INSIDE
};
/// Hurston: the fog is thin, and the layer that absorbs is thick and near the ground.
const HURSTON: AirInside = AirInside {
    rayleigh: AirPart { scale: 0.01, scatter: [14.31, 22.26, 28.62], extinction: [14.31, 22.26, 28.62] },
    mie: AirPart { scale: 0.002, scatter: [25.44; 3], extinction: clear([25.44; 3]) },
    mie_g: 0.5, mie_ramp: [0.0, 0.0],
    layer: Some(AirLayer { height: 0.001, half_thickness: 0.003, extinction: [127.2, 190.8, 254.4] }),
    fog: Some(GroundFog {
        bottom: 0.0005, height: 0.0030722,
        rayleigh: Some(FogPart { length: 0.0005, doublings: 7.2135, scatter: [57.24, 44.52, 57.24], extinction: [57.24, 44.52, 57.24] }),
        mie: Some(FogPart { length: 0.0005, doublings: 3.60675, scatter: [14.31, 22.26, 28.62], extinction: clear([14.31, 22.26, 28.62]) }),
        mie_g: 0.5, loss: None, ..THICK
    }),
    ..AIR_INSIDE
};

/// From the ground, in the middle of the fog, and over it: the sky and the ground, mostly near the horizon. The sun is 53 degrees high.
fn lines(air: &AirInside) -> Vec<(f64, [[f64; 3]; 2], f64)> {
    let (up, side) = ([0.6, 0.0, 0.8], [0.0, 1.0, 0.0]);
    let fog = air.fog.unwrap();
    let top = fog.bottom + fog.height / 2.0;
    let heights = [0.000_002, top / 2.0, top + 0.000_005, top + 0.0003];
    heights.into_iter().flat_map(|height| {
        [90.0_f64, 20.0, 5.0, 1.0, 0.0, -0.3, -1.0, -3.0, -10.0, -30.0].map(|angle| {
            let (rise, flat) = angle.to_radians().sin_cos();
            let radius = 1.0 + height;
            let along = radius * rise;
            let root = |sphere: f64| (along * along - radius * radius + sphere * sphere).sqrt();
            let to_ground = -along - root(1.0);
            let length = if rise < 0.0 && to_ground.is_finite() { to_ground } else { root(air.top) - along };
            (angle, [up.map(|axis| axis * radius), std::array::from_fn(|axis| up[axis] * rise + side[axis] * flat)], length)
        })
    }).collect()
}

/// The views where the nodes are not within 5 % of the light of the sum, or not within 0.015 of what comes through.
fn wrong(name: &str, air: &AirInside, map: &Picture, shell: &(Library, NodeTree), angle: f64, line: [[f64; 3]; 2], length: f64) -> Vec<String> {
    let [[light, through], [wanted, lets]] = [seen_with(shell, map, "Air In Front", line, length, true), sum_with(map, air, line[0], line[1], length, false)];
    let height = line[0][0] / 0.6 - 1.0;
    (0..3).filter_map(|channel| {
        let error = light[channel] / wanted[channel] - 1.0;
        (error.abs() >= 0.05 || (through[channel] - lets[channel]).abs() >= 0.015)
            .then(|| format!("{name} {height:.6} {angle} {channel}: light {:+.1} %, through {:.3}, not {:.3}", 100.0 * error, through[channel], lets[channel]))
    }).collect()
}

#[test]
fn twelve_steps_are_the_whole_sum_in_thick_fog_and_in_air_that_absorbs() {
    let (map, mut all) = (Picture::one(MAP), Vec::new());
    for (name, air) in [("Nyx I", NYX), ("Hurston", HURSTON)] {
        let shell = shell(air, None);
        for (angle, line, length) in lines(&air) {
            all.extend(wrong(name, &air, &map, &shell, angle, line, length));
        }
    }
    assert!(all.is_empty(), "{} of 240 are wrong:\n{}", all.len(), all.join("\n"));
}

/// A map with a top at 0.3 of its heights over the place `from`, that gets higher on the way to `to` and lower behind: `steep` for each length along a line of latitude at
/// the equator.
fn slope(fog: &GroundFog, steep: f64, from: [f64; 3], to: [f64; 3]) -> Picture {
    const IN_ONE_TEXEL: f64 = 0.25;
    let columns = (steep * TAU / fog.height / IN_ONE_TEXEL).round();
    let [start, end] = [from, to].map(|up| map_place(to_body(up))[0]);
    let red = |column: usize| 0.3 + (column as f64 + 0.5 - start * columns) * (end - start).signum() * IN_ONE_TEXEL;
    Picture { size: [columns as usize, 1], texels: (0..columns as usize).map(|column| [red(column).clamp(0.0, 1.0), MAP[1], 0.0]).collect() }
}

/// The top of the fog gets higher on the way. A step that goes no further than the top over its start is then in the fog at its end, and so is the next one. All 12 must not be
/// used up in that way. Each slope is the one of the steepest place in the map of the body (WOR-5092).
#[test]
fn a_top_that_slopes_up_along_the_way_does_not_use_up_the_steps() {
    let (up, side) = ([0.6, 0.0, 0.8], [0.0, 1.0, 0.0]);
    let mut all = Vec::new();
    for (name, steep, air) in [("microTech", 0.21, AirInside { fog: Some(THIN), ..AIR_INSIDE }), ("Nyx I", 0.46, NYX), ("Hurston", 0.16, HURSTON)] {
        let (shell, fog) = (shell(air, None), air.fog.unwrap());
        let map = slope(&fog, steep, up, std::array::from_fn(|axis| up[axis] + 0.01 * side[axis]));
        let top = fog.bottom + fog.height * map.sample(map_place(to_body(up)), true)[0];
        for part in [0.5, 0.95, 0.99] {
            for angle in [0.3_f64, 1.0, 2.0, 5.0, 10.0, 20.0] {
                let (rise, flat) = angle.to_radians().sin_cos();
                let radius = 1.0 + top * part;
                let along = radius * rise;
                let length = (along * along - radius * radius + air.top * air.top).sqrt() - along;
                let line = [up.map(|axis| axis * radius), std::array::from_fn(|axis| up[axis] * rise + side[axis] * flat)];
                all.extend(wrong(name, &air, &map, &shell, angle, line, length));
            }
        }
    }
    assert!(all.is_empty(), "{} of 162 are wrong:\n{}", all.len(), all.join("\n"));
}

fn group<'a>(library: &'a Library, name: &str) -> &'a NodeTree {
    &library.groups().find(|group| group.name() == name).unwrap().tree
}

/// Each step starts where the one before it ends, also with no clouds. That start waits for all that the step before gives on: else Cycles works out the lengths of all
/// steps first and holds them ([`crate::builder::Builder::start_after`]).
#[test]
fn a_step_in_fog_starts_at_the_end_of_the_one_before_it() {
    let (library, _) = shell(NYX, None);
    let way = group(&library, "SB Air On Way");
    let steps: Vec<usize> = (1..=12).map(|index| way.nodes().iter().position(|node| node.label == format!("Step {index}")).unwrap()).collect();
    for pair in steps.windows(2) {
        assert_eq!(way.source((pair[1], 2)), Some((pair[0], 2)));
    }
    let step = group(&library, "SB Air Step");
    let end = step.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    let (mut open, mut needs) = (vec![step.source((end, 2)).unwrap()], Vec::new());
    while let Some(socket) = open.pop() {
        if !needs.contains(&socket) {
            needs.push(socket);
            open.extend((0..step.node_ref(socket.0).inputs().len()).filter_map(|index| step.source((socket.0, index))));
        }
    }
    assert!([0, 1].iter().all(|output| needs.contains(&step.source((end, *output)).unwrap())));
}

/// Without low fog the steps are fixed parts of the way.
#[test]
fn air_with_no_fog_has_the_steps_of_before() {
    let (library, _) = shell(AirInside { fog: None, ..NYX }, None);
    let step = library.groups().find(|group| group.name() == "SB Air Step").unwrap();
    let input = step.tree.nodes().iter().position(|node| node.idname() == "NodeGroupInput").unwrap();
    let names: Vec<_> = step.tree.node_ref(input).outputs().map(|socket| socket.name.to_string()).take(5).collect();
    assert_eq!(names, ["From", "To", "Start", "Rate", "Lowest"]);
}
