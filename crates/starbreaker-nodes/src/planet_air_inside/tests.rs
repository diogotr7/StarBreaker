//! The nodes against the same sum with many fine steps, for a made-up air and light.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::NodeTree;

use super::*;
use crate::planet::tests::{assert_near, Picture, Reader, AIR};
use crate::{AirShell, Ground, PlanetSurface};

pub(crate) const RADIUS: f64 = 1000.0;
/// The numbers of microTech, with an absorbing layer.
pub(crate) const AIR_INSIDE: AirInside = AirInside {
    light: "//inside.exr", sky: "//sky.exr", ground_radius: RADIUS, top: 1.032,
    rayleigh: AirPart { scale: 0.0035, scatter: [36.9, 85.9, 210.5], extinction: [36.9, 85.9, 210.5] },
    mie: AirPart { scale: 0.001, scatter: [25.4; 3], extinction: [28.3; 3] },
    mie_g: 0.5, mie_ramp: [0.0, 0.0157],
    layer: Some(AirLayer { height: 0.004, half_thickness: 0.003, extinction: [5.0, 3.0, 1.0] }), fog: None, sun_disc: 0.0, glow: None, sun: [2.0, 3.0, 4.0],
};

/// A light that changes with both coordinates of the image.
pub(crate) fn light_at(band: LightInside, radius: f64, sun_height: f64) -> [f64; 3] {
    let (height, day) = ((radius - 1.0) / 0.032, (sun_height + 1.0) / 2.0);
    match band {
        LightInside::Rayleigh => [0.5 + 0.5 * height, day, 1.0],
        LightInside::Mie => [day, 0.3, 0.2 + 0.8 * height],
        LightInside::Many => [0.05, 0.1 * day, 0.2 * (1.0 - height)],
    }
}

pub(crate) fn picture() -> Picture {
    let layout = AirInsideLayout::new(AIR_INSIDE.top);
    let [columns, lines] = AirInsideLayout::SIZE;
    let texel = |index: usize| {
        let (band, radius, sun_height) = layout.place([index % columns, index / columns]);
        light_at(band, radius, sun_height)
    };
    Picture { size: AirInsideLayout::SIZE, texels: (0..columns * lines).map(texel).collect() }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn along(from: [f64; 3], way: [f64; 3], length: f64) -> [f64; 3] {
    std::array::from_fn(|axis| from[axis] + way[axis] * length)
}

/// The light and what comes through, from `camera` for `length`, with the sun at +Z. Ground radii.
pub(crate) fn sum(camera: [f64; 3], sight: [f64; 3], length: f64) -> [[f64; 3]; 2] {
    let AirInside { rayleigh, mie, mie_g: g, mie_ramp: [start, distance], sun, .. } = AIR_INSIDE;
    let layer = AIR_INSIDE.layer.unwrap();
    let ramp = ((length - start) / distance).clamp(0.0, 1.0);
    let cosine = sight[2];
    let phases = [3.0 / (16.0 * PI) * (1.0 + cosine * cosine), ramp * 3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g) * (1.0 + cosine * cosine) / (1.0 + g * g - 2.0 * g * cosine).powf(1.5)];
    let (mut light, mut through, steps) = ([0.0; 3], [1.0; 3], 4000);
    let step = length / f64::from(steps);
    for index in 0..steps {
        let point = along(camera, sight, step * (f64::from(index) + 0.5));
        let radius = dot(point, point).sqrt();
        let height = radius - 1.0;
        let [thick, thin] = [rayleigh, mie].map(|part| (-height / part.scale).exp());
        let absorbs = (-6.0 * ((height - layer.height) / layer.half_thickness).abs().powf(2.5)).exp();
        let [one, two, many] = [LightInside::Rayleigh, LightInside::Mie, LightInside::Many].map(|band| light_at(band, radius, point[2] / radius));
        for channel in 0..3 {
            let source = rayleigh.scatter[channel] * thick * (one[channel] * phases[0] + many[channel])
                + mie.scatter[channel] * thin * (two[channel] * phases[1] + many[channel] * ramp);
            let extinction = rayleigh.extinction[channel] * thick + mie.extinction[channel] * thin + layer.extinction[channel] * absorbs;
            light[channel] += through[channel] * source * step * sun[channel];
            through[channel] *= (-extinction * step).exp();
        }
    }
    [light, through]
}

fn shell() -> (Library, NodeTree) {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: AIR_INSIDE.top, mie_g: 0.5, sun: AIR_INSIDE.sun };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, Some(&AIR_INSIDE), None);
    (library, tree)
}

/// What the group of the shell gives where the camera sees a point at `length` ground radii.
fn seen(tree: &NodeTree, library: &Library, camera: [f64; 3], sight: [f64; 3], length: f64, is_camera_ray: bool) -> [[f64; 3]; 2] {
    let picture = picture();
    let pictures = ["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &picture));
    let point = along(camera, sight, length).map(|axis| axis * RADIUS);
    let reader = Reader {
        incoming: sight.map(|axis| -axis), view_distance: length * RADIUS, is_camera_ray, library: Some(library), ..Reader::of_body(tree, point, &pictures)
    };
    let group = reader.node("Air In Front");
    [reader.output((group, 0)), reader.output((group, 1))]
}

/// A direction at this angle over the horizon, for a camera on the X axis. The sun is `turn` degrees away around up.
fn direction(over_horizon: f64, turn: f64) -> [f64; 3] {
    let ((up, flat), (side, to_sun)) = (over_horizon.to_radians().sin_cos(), turn.to_radians().sin_cos());
    [up, flat * side, flat * to_sun]
}

#[test]
fn a_few_steps_are_the_whole_sum() {
    let (library, tree) = shell();
    let mut seen_cases = 0;
    for height in [0.0001, 0.001, 0.01, 0.025] {
        for (angle, turn) in [(90.0, 0.0), (30.0, 40.0), (5.0, 180.0), (0.0, 0.0), (-1.0, 90.0), (-30.0, 20.0), (-90.0, 0.0)] {
            let (camera, sight): ([f64; 3], _) = ([1.0 + height, 0.0, 0.0], direction(angle, turn));
            let (radius, up) = (camera[0], camera[0] * sight[0]);
            let root = |square: f64| (up * up - radius * radius + square).sqrt();
            let to_ground = -up - root(1.0);
            let length = if up < 0.0 && to_ground.is_finite() { to_ground } else { root(AIR_INSIDE.top.powi(2)) - up };
            // Also a point on the way, as a hill is.
            for length in [length, length * 0.3] {
                let wanted = sum(camera, sight, length);
                let got = seen(&tree, &library, camera, sight, length, true);
                for channel in 0..3 {
                    let [light, through] = [0, 1].map(|output| (got[output][channel] - wanted[output][channel]).abs());
                    assert!(light < 0.02 * wanted[0][channel] + 1e-4, "{height} {angle} {length}: light {got:?}, not {wanted:?}");
                    assert!(through < 0.01, "{height} {angle} {length}: through {got:?}, not {wanted:?}");
                }
                seen_cases += 1;
            }
        }
    }
    assert_eq!(seen_cases, 56);
}

/// Cycles makes all that one shader needs before the next shader, and it can hold 255 numbers. A surface needs only what comes
/// through and its haze needs the light, so the way must be one sum for both: else each step keeps its numbers for the haze.
#[test]
fn what_comes_through_waits_for_the_light() {
    let (library, _) = shell();
    let group = library.groups().find(|group| group.name() == "SB Air On Way").unwrap();
    let end = group.tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    let [light, through] = [0, 1].map(|output| group.tree.source((end, output)).unwrap().0);
    let (mut open, mut needs) = (vec![through], std::collections::BTreeSet::new());
    while let Some(node) = open.pop() {
        if needs.insert(node) {
            open.extend(group.tree.links().filter(|(_, (to, _))| *to == node).map(|((from, _), _)| from));
        }
    }
    assert!(needs.contains(&light));
}

/// The shell shows the air to a camera outside, and the ground has the light of the sky already.
#[test]
fn only_a_camera_in_the_air_sees_it() {
    let (library, tree) = shell();
    let down = [-1.0, 0.0, 0.0];
    let clear = [[0.0; 3], [1.0; 3]];
    assert_ne!(seen(&tree, &library, [1.03, 0.0, 0.0], down, 0.03, true), clear);
    assert_eq!(seen(&tree, &library, [1.03, 0.0, 0.0], down, 0.03, false), clear);
    assert_eq!(seen(&tree, &library, [1.04, 0.0, 0.0], down, 0.04, true), clear);
}

/// The inner side shows the sky and the outer one the air from outside, each with what is behind it.
#[test]
fn the_shell_has_two_sides() {
    let (_, tree) = shell();
    let mix = tree.nodes().iter().position(|node| node.label == "From Outside Or Inside").unwrap();
    let (side, output) = tree.source((mix, 0)).unwrap();
    assert_eq!(tree.node_ref(side).outputs().nth(output).unwrap().name, "Backfacing");
    let labels = [1, 2].map(|input| {
        let (sum, _) = tree.source((mix, input)).unwrap();
        [0, 1].map(|part| {
            let (shader, _) = tree.source((sum, part)).unwrap();
            tree.node_ref(tree.source((shader, 0)).unwrap().0).label.clone()
        })
    });
    assert_eq!(labels, [["Air Light", "Air Through"], ["Air In Front", "Air In Front"]]);
}

/// The ground loses what the air in front takes, and the light of that air comes on top. Without `inside` nothing changes.
#[test]
fn the_ground_is_behind_the_air() {
    let tree = |inside| {
        let mut library = Library::default();
        let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
        let surface = PlanetSurface { ground, sea: None, reflectance: [0.03, 0.04, 0.05], air: crate::GroundAir { inside, ..AIR } };
        let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &surface);
        (library, tree)
    };
    let (library, with_air) = tree(Some(AIR_INSIDE));
    let (inside, climate, color, light) = (picture(), Picture::one([0.5, 0.5, 0.0]), Picture::one([0.4, 0.3, 0.2]), Picture::one([1.0; 3]));
    let mut pictures = vec![("Climate Map", &climate), ("Colour Table Mip 0", &color), ("Colour Table Mip 1", &color), ("Sun Through Air", &light), ("Sky Light", &light)];
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &inside)));
    // Straight down from a height of 10 km. The sun is at +Z of the body, at the horizon.
    let (sight, length) = ([-1.0, 0.0, 0.0], 0.01);
    let reader = Reader {
        incoming: [1.0, 0.0, 0.0], view_distance: length * RADIUS, library: Some(&library), in_shell: [RADIUS, 0.0, 0.0], sun: [0.0, 0.0, RADIUS],
        ..Reader::of_body(&with_air, [RADIUS, 0.0, 0.0], &pictures)
    };
    let [haze, through] = sum([1.0 + length, 0.0, 0.0], sight, length);
    let near = |got: [f64; 3], wanted: [f64; 3]| (0..3).for_each(|channel| assert!((got[channel] - wanted[channel]).abs() < 0.02 * wanted[channel], "{got:?}, not {wanted:?}"));
    near(reader.output((reader.node("Sunlit Albedo"), 0)), std::array::from_fn(|channel| [0.4, 0.3, 0.2][channel] * through[channel]));
    near(reader.output((reader.node("Air In Front"), 0)), haze);
    let end = with_air.nodes().iter().position(|node| node.idname() == "ShaderNodeOutputMaterial").unwrap();
    let (sum, _) = with_air.source((end, 0)).unwrap();
    let (glow, _) = with_air.source((sum, 1)).unwrap();
    assert_eq!((&*with_air.node_ref(sum).label, with_air.node_ref(glow).idname()), ("Ground And Air", "ShaderNodeEmission"));

    let (_, plain) = tree(None);
    assert!(plain.nodes().iter().all(|node| !["Air In Front", "Ground And Air"].contains(&&*node.label)));
    let reader = Reader { in_shell: [RADIUS, 0.0, 0.0], ..Reader::of_body(&plain, [RADIUS, 0.0, 0.0], &pictures) };
    assert_near(reader.output((reader.node("Sunlit Albedo"), 0)), [0.4, 0.3, 0.2]);
}
