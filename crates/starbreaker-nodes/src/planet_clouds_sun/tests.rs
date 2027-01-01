//! The nodes against a plain copy of the rule in the export contract, in the order in which the game does it.

use std::f64::consts::TAU;

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::*;
use crate::planet::tests::{Picture, Reader};
use crate::planet_air_shadow::tests::{along, dot, pictures_of_clouds, sources};
use crate::planet_clouds_density::{tests as density, CloudDensity};
use crate::planet_clouds_volume::tests::volume;

const EXTINCTION: f64 = 0.06;
const MAP: CloudSunMap = CloudSunMap { weight: 8.0, deepest: 9.0, to_ground: true, near: Some(NearSteps { count: 4, length: 6.0, growth: 3.0 }) };

/// The depth from the point on the mesh. The other inputs are values by name.
fn depth_to_sun(clouds: &CloudVolume) -> (Library, NodeTree) {
    let (mut library, mut ptrs, mut tree) = (Library::default(), PtrAlloc::new(0x1000), NodeTree::default());
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let position = builder.position_from(0);
    let [to_sun, level, jitter, turn, random] = ["To Sun", "Level", "Jitter", "Turn", "Random"].map(|label| (builder.labelled("ShaderNodeValue", label), 0));
    let view = builder.cloud_view(&clouds.density, Some(turn), random);
    library.cloud_sun_depth(&mut builder, clouds, [position, to_sun, level, jitter], view);
    library.mark_used(&tree);
    (library, tree)
}

fn read((library, tree): &(Library, NodeTree), pictures: &[(&str, &Picture)], point: [f64; 3], sun: [f64; 3], [pixel, jitter, turn, random]: [f64; 4]) -> f64 {
    let values = [("To Sun", sun), ("Level", [pixel.log2(); 3]), ("Jitter", [jitter; 3]), ("Turn", [turn; 3]), ("Random", [random; 3])];
    let reader = Reader { instance: &values, library: Some(library), ..Reader::of_body(tree, point, pictures) };
    reader.output((reader.node("Cloud To Sun"), 0))[0]
}

/// The contract, step by step. `cloud` is the density × extinction at a point, for a length between two pixels.
fn rule(density: &CloudDensity, map: &CloudSunMap, p: [f64; 3], sun: [f64; 3], pixel: f64, jitter: f64, cloud: &dyn Fn([f64; 3], f64) -> f64) -> f64 {
    let away = dot(p, sun);
    let square = |radius: f64| away * away - dot(p, p) + radius * radius;
    let root = |radius: f64| square(radius).max(0.0).sqrt();
    let [bottom, top] = density.layer;
    let before = root(top) - away;
    let meets_ground = square(density.ground) > 0.0 && away > 0.0;
    let behind = if meets_ground { away - root(bottom) } else { away + root(top) };
    let here = |place: f64, pixel: f64| cloud(along(p, sun, before - place), pixel);

    // Parts of the ray from the top of the layer: start, end and extinction.
    let mut parts: Vec<[f64; 3]> = vec![];
    let mut first = None;
    for index in 0..STEPS_BEFORE {
        let [from, to] = [index, index + 1].map(|edge| before * (1.0 - (1.0 - edge as f64 / STEPS_BEFORE as f64).powf(1.75)));
        let extinction = here(from + jitter * (to - from), 2.0);
        if extinction > 0.0 && first.is_none() {
            first = Some((from + (jitter - 0.5) * (to - from)).max(0.0));
        }
        parts.push([from, to, extinction]);
    }
    let mut end = before;
    for index in 0..STEPS_BEHIND {
        let [from, to] = [index, index + 1].map(|edge| before + behind * (edge as f64 / STEPS_BEHIND as f64).powf(1.25));
        let extinction = here(from + jitter * (to - from), 2.0);
        if extinction > 0.0 {
            end = (from + (jitter + 0.5) * (to - from)).min(before + behind);
        }
        parts.push([from, to, extinction]);
    }
    if map.to_ground && meets_ground {
        end = before + away - root(density.ground);
    }
    parts.push([before + behind, end.max(before + behind), 0.0]);

    let near = map.near.map_or(0.0, |near| near.length);
    let mut light = 1.0;
    if let Some(first) = first {
        let place = |at: f64| ((at - first) / (end - first)).clamp(0.0, 1.0);
        let read_at = place(before - near);
        let (mut depth, mut sum) = (0.0, 0.0);
        for [from, to, extinction] in parts {
            let size = extinction * (to - from);
            let mean = (-(depth + size / 2.0) / map.weight).exp();
            let [from, to] = [from, to].map(place);
            let waves = [1.0, 2.0, 3.0].map(|wave| wave * PI).map(|turn| 2.0 * (turn * read_at).cos() * ((turn * to).sin() - (turn * from).sin()) / turn);
            sum += (mean - 1.0) * (to - from + waves.iter().sum::<f64>());
            depth += size;
        }
        light = (1.0 + sum * (read_at / 0.01).min(1.0)).clamp(0.0, 1.0);
    }
    let far = (-map.weight * light.ln()).min(map.deepest);
    far + map.near.map_or(0.0, |near| {
        let edge = |index: u32| near.length * (2.0_f64.powf(near.growth * f64::from(index) / f64::from(near.count)) - 1.0) / (2.0_f64.powf(near.growth) - 1.0);
        (0..near.count).map(|index| [edge(index), edge(index + 1)]).map(|[from, to]| cloud(along(p, sun, (from + to) / 2.0), pixel) * (to - from)).sum::<f64>()
    })
}

#[test]
fn the_depth_to_the_sun_is_that_of_the_contract() {
    let (maps, shape, erosion) = (density::maps(), density::atlas(20.0), density::atlas(40.0));
    let pictures = density::pictures(&maps, &shape, &erosion);
    for map in [MAP, CloudSunMap { to_ground: false, near: None, ..MAP }] {
        let clouds = CloudVolume { density: density::CLOUDS, sun_map: map, extinction: [0.02, EXTINCTION, 0.04], ..volume() };
        let tree = depth_to_sun(&clouds);
        let (mut shaded, mut clear, mut deepest) = (0, 0, 0);
        for index in 0..150 {
            let random = |channel: usize| density::wave(70.0, index, channel, 0);
            let turned = |[x, y, z]: [f64; 3], angle: f64| [x * angle.cos() - y * angle.sin(), x * angle.sin() + y * angle.cos(), z];
            let longitude = TAU * random(0);
            let point = turned([6374.0 + 60.0 * random(1), 0.0, 0.0], longitude);
            // Also a sun under the horizon, whose light comes from below.
            let (up, flat) = [1.0_f64, 6.0, 40.0, 90.0, -2.0][index % 5].to_radians().sin_cos();
            let compass = TAU * random(2);
            let sun = turned([up, flat * compass.cos(), flat * compass.sin()], longitude);
            let (pixel, jitter, turn, level) = (0.1 * 100.0_f64.powf(random(3)), random(4), random(5) - 0.5, random(6));
            let cloud = |place: [f64; 3], pixel: f64| EXTINCTION * density::rule(&clouds.density, &maps, place, pixel, level, turn)[0];
            let wanted = rule(&clouds.density, &map, point, sun, pixel, jitter, &cloud);
            let got = read(&tree, &pictures, point, sun, [pixel, jitter, turn, level]);
            // The sockets have 32 bits, see the test of the density.
            assert!((got - wanted).abs() < 2e-3 * (1.0 + wanted), "{index}: {got}, not {wanted}");
            shaded += usize::from(wanted > 0.1);
            clear += usize::from(wanted < 1e-6);
            deepest += usize::from(wanted >= map.deepest);
        }
        println!("{shaded} in shade, {clear} clear, {deepest} at the limit");
        assert!(shaded > 50, "{shaded} points in the shade");
    }
}

/// The waves smear the light along the ray: this is what the game does, and the exact depth does not (WOR-5097).
#[test]
fn a_cloud_behind_a_point_darkens_it() {
    let clouds = CloudVolume { sun_map: CloudSunMap { to_ground: false, ..MAP }, extinction: [0.6; 3], ..volume() };
    let tree = depth_to_sun(&clouds);
    let of_clouds = pictures_of_clouds();
    // The point and the sun are over the equator, the sun 6 degrees over the horizon to the east. A column is a degree, about 110 km.
    let depth = |cloudy: &[(usize, f64)]| {
        let shift = (clouds.density.shift * 360.0).round() as usize;
        let field = Picture { size: [360, 1], texels: (0..360).map(|column| [0.5, 0.5, cloudy.iter().find(|(place, _)| (place + shift) % 360 == column).map_or(0.0, |(_, cover)| *cover)]).collect() };
        let pictures: Vec<_> = of_clouds.iter().map(|(label, picture)| (*label, if *label == "Cloud Property" { &field } else { picture })).collect();
        let (up, flat) = 6.0_f64.to_radians().sin_cos();
        let (sine, cosine) = (100.5_f64.to_radians()).sin_cos();
        let (point, sun) = ([6400.0 * cosine, 6400.0 * sine, 0.0], [up * cosine - flat * sine, up * sine + flat * cosine, 0.0]);
        (0..8).map(|index| read(&tree, &pictures, point, sun, [1.0, (f64::from(index) + 0.5) / 8.0, 0.0, 0.5])).sum::<f64>() / 8.0
    };
    let (thin, thick) = ((101, 0.05), [(99, 1.0), (98, 1.0)]);
    let [clear, before, both, behind] = [&[][..], &[thin], &[thin, thick[0], thick[1]], &thick[1..]].map(depth);
    assert_eq!(clear, 0.0);
    assert!(before > 0.1 && both > before + 0.1, "{before}, and {both} with clouds behind");
    // The waves start at the first cloud, so clouds that are only behind the point do nothing.
    assert_eq!(behind, 0.0);
}

/// With each step that starts on its own Cycles holds the places of all at the same time, and has no room for them.
#[test]
fn a_step_waits_for_the_one_before_it() {
    let (library, _) = depth_to_sun(&CloudVolume { sun_map: MAP, ..volume() });
    let tree = &library.groups().find(|group| group.name() == "SB Cloud To Sun").unwrap().tree;
    let steps = |label: &str| (0..tree.nodes().len()).filter(|node| tree.node_ref(*node).label == label).collect::<Vec<_>>();
    for (label, count) in [("Cloud Density", STEPS_BEHIND + STEPS_BEFORE + 4), ("Part Of Waves", STEPS_BEFORE + STEPS_BEHIND + 1)] {
        let steps = steps(label);
        assert_eq!(steps.len(), count, "{label}");
        for pair in steps.windows(2) {
            // The density has its place as the first input, and a part of the waves its start.
            assert!(sources(tree, tree.source((pair[1], 0)).unwrap()).iter().any(|(node, _)| *node == pair[0]) || pair[1] == steps[count - 1], "{label}");
        }
    }
}
