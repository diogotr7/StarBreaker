//! The nodes against the same sum with many fine steps, and against the rule of the game for one place.

use std::f64::consts::{LN_2, PI};

use starbreaker_blend::node_tree::NodeTree;

use super::*;
use crate::object_air::{AIR_CENTER, TO_SUN};
use crate::planet::tests::{assert_near, Picture, Reader};
use crate::planet_air_inside::tests::{light_at, picture, AIR_INSIDE, RADIUS};
use crate::planet_air_shadow::tests::{along, axes, clouds, dot, empties, pictures_of_clouds, AXES, COVER, EXTINCTION};
use crate::planet_clouds_density::tests::CLOUDS;
use crate::{AirInside, AirShell, CloudShade, LightInside};

/// The map of the tests: the top is at half of its heights.
pub(crate) const MAP: [f64; 3] = [0.5, 0.8, 0.0];
/// The axes of the body in those of the shell, in parts of a turn.
const TURN: [f64; 2] = [0.2, 0.15];

/// The numbers of microTech.
pub(crate) const THIN: GroundFog = GroundFog {
    map: "//fog.exr", bottom: 0.0005, height: 0.001,
    rayleigh: Some(FogPart { length: 0.0005, doublings: 10.0, scatter: [36.9, 85.9, 210.0], extinction: [36.9, 85.9, 210.0] }),
    mie: Some(FogPart { length: 0.0005, doublings: 4.8, scatter: [25.4; 3], extinction: [28.3; 3] }),
    mie_g: 0.3, loss: None, dims_sun: true, sky_tint: None, sun_axes: AXES, body_axes: [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
};
/// Those of ArcCorp, with the loss of Nyx I.
pub(crate) const THICK: GroundFog = GroundFog {
    bottom: 0.0, height: 0.002,
    rayleigh: Some(FogPart { length: 0.001, doublings: 2.3, scatter: [63.6; 3], extinction: [63.6; 3] }),
    mie: Some(FogPart { length: 0.001, doublings: 5.8, scatter: [318.0; 3], extinction: [353.0; 3] }),
    mie_g: 0.8, loss: Some(FogLoss { scale: 0.6, slope: 10.0, bias: 0.1, turn: 0.0625 }), ..THIN
};
/// A fog with one part, on a body with no clouds.
const ONE_PART: GroundFog = GroundFog { rayleigh: None, dims_sun: false, ..THIN };

/// The density of each part at a height, and the sum over it in very small steps, with the map of the tests.
pub(crate) fn rule(fog: &GroundFog, height: f64, up: [f64; 3], to_sun: [f64; 3]) -> [[f64; 2]; 2] {
    rule_of(MAP, fog, height, up, to_sun)
}

/// The same where the map has this texel.
fn rule_of([red, green, _]: [f64; 3], fog: &GroundFog, height: f64, up: [f64; 3], to_sun: [f64; 3]) -> [[f64; 2]; 2] {
    let amount = match fog.loss {
        Some(loss) => {
            let (sine, cosine) = (TAU * loss.turn).sin_cos();
            let sun = [to_sun[0] * cosine - to_sun[1] * sine, to_sun[0] * sine + to_sun[1] * cosine, to_sun[2]];
            green - loss.scale * (-((-loss.slope * (dot(up, sun) + loss.bias)).exp2())).exp2()
        }
        None => green,
    };
    let top = fog.bottom + red * fog.height;
    fog.parts().map(|part| {
        let Some(part) = part else { return [0.0; 2] };
        let at = |height: f64| amount.clamp(0.0, 1.0) * (((top - height) / part.length).clamp(0.0, 1.0) * part.doublings * LN_2).exp_m1() / (part.doublings * LN_2).exp_m1();
        let (steps, way) = (400, (top - height).max(0.0));
        let column = (0..steps).map(|step| at(height + way * (f64::from(step) + 0.5) / f64::from(steps))).sum::<f64>() * way / f64::from(steps);
        [at(height), column]
    })
}

pub(crate) fn body() -> [[f64; 3]; 3] {
    axes(TURN[0], TURN[1])
}

pub(crate) fn to_body(vector: [f64; 3]) -> [f64; 3] {
    body().map(|axis| dot(axis, vector))
}

#[test]
fn a_place_has_the_density_of_the_game_and_all_that_is_over_it() {
    for fog in [THIN, THICK, ONE_PART] {
        // By day, near the change, and by night.
        for sun in [[0.0, 0.6, 0.8], [0.995, 0.0, -0.0999], [0.0, -0.6, -0.8]] {
            let mut library = Library::default();
            let (mut ptrs, mut tree) = (PtrAlloc::new(0x1000), NodeTree::default());
            let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
            let place = builder.position_from(0);
            let radius = builder.measure("LENGTH", &[place.into()], "");
            let height = builder.number("SUBTRACT", &[radius.into(), 1.0.into()], "");
            let sun_node = builder.vector("ADD", &[sun.into(), [0.0; 3].into()], "");
            let loss_sun = builder.loss_sun(&fog, sun_node);
            let here = library.fog_at(&mut builder, &fog, place, height, loss_sun);
            for height in [0.0, 0.0003, 0.0008, 0.0009999, 0.0012] {
                let up = [0.6, 0.0, 0.8];
                let map = Picture::one(MAP);
                let pictures = [("Ground Fog Map", &map)];
                let reader = Reader { library: Some(&library), ..Reader::of_body(&tree, up.map(|axis| axis * (1.0 + height)), &pictures) };
                for (index, [density, column]) in rule(&fog, height, up, sun).into_iter().enumerate() {
                    let [got, over] = [here.density, here.column].map(|sockets| reader.output(sockets[index])[0]);
                    assert!((got - density).abs() < 1e-6, "{height} {sun:?} part {index}: density {got}, not {density}");
                    assert!((over - column).abs() < 1e-4 * 0.001, "{height} {sun:?} part {index}: column {over}, not {column}");
                }
            }
        }
    }
}

/// Where the map has the place with this direction from the centre, in the axes of the body.
pub(crate) fn map_place([x, y, z]: [f64; 3]) -> [f64; 2] {
    [0.5 + (-y).atan2(-x) / TAU, 0.5 + z.asin() / PI]
}

/// The light and what comes through, as in `planet_air_inside/tests.rs`, with the fog of the `air`, and with the even cloud of `planet_air_shadow/tests.rs` if `clouded`.
/// The steps are short near the camera and near the lowest point.
pub(crate) fn sum(air: &AirInside, camera: [f64; 3], sight: [f64; 3], length: f64, clouded: bool) -> [[f64; 3]; 2] {
    sum_with(&Picture::one(MAP), air, camera, sight, length, clouded)
}

/// The same with this map of the fog.
pub(crate) fn sum_with(map: &Picture, air: &AirInside, camera: [f64; 3], sight: [f64; 3], length: f64, clouded: bool) -> [[f64; 3]; 2] {
    let AirInside { rayleigh, mie, mie_g, mie_ramp: [start, distance], layer, sun, .. } = *air;
    let fog = &air.fog.unwrap();
    let ramp = ((length - start) / distance).clamp(0.0, 1.0);
    let cosine = sight[2];
    let thin_phase = 3.0 / (16.0 * PI) * (1.0 + cosine * cosine);
    let phase = |g: f64| ramp * 2.0 * thin_phase * (1.0 - g * g) / (2.0 + g * g) / (1.0 + g * g - 2.0 * g * cosine).powf(1.5);
    let steps = 6000;
    let edge = |index: i32| {
        let part = f64::from(index) / f64::from(steps);
        length * (1.0 - (PI * part).cos()) / 2.0
    };
    let (mut light, mut through) = ([0.0; 3], [1.0; 3]);
    for index in 0..steps {
        let (from, to) = (edge(index), edge(index + 1));
        let point = along(camera, sight, (from + to) / 2.0);
        let radius = dot(point, point).sqrt();
        let (height, up) = (radius - 1.0, point.map(|axis| axis / radius));
        let [[rayleigh_fog, rayleigh_column], [mie_fog, mie_column]] = rule_of(map.sample(map_place(to_body(up)), true), fog, height.max(0.0), to_body(up), to_body([0.0, 0.0, 1.0]));
        let [thick, thin] = [rayleigh, mie].map(|part| (-height / part.scale).exp());
        let absorbed = layer.map_or([0.0; 3], |layer| layer.extinction.map(|extinction| extinction * (-6.0 * ((height - layer.height) / layer.half_thickness).abs().powf(2.5)).exp()));
        let [one, two, many] = [LightInside::Rayleigh, LightInside::Mie, LightInside::Many].map(|band| light_at(band, radius, up[2]));
        let of = |part: Option<FogPart>| part.map_or([[0.0; 3]; 2], |part| [part.scatter, part.extinction]);
        let ([of_rayleigh, more_rayleigh], [of_mie, more_mie]) = (of(fog.rayleigh), of(fog.mie));

        let m = up[2].clamp(0.0, 1.0);
        let fog_depth = if fog.dims_sun { ((rayleigh_column * more_rayleigh.iter().copied().fold(0.0, f64::max) + mie_column * more_mie[0]) / m.max(0.05)).min(11.5) } else { 0.0 };
        let [bottom, top] = CLOUDS.layer.map(|sphere| {
            let sphere = sphere / CLOUDS.ground;
            if radius < sphere { ((point[2] * point[2] - radius * radius + sphere * sphere).sqrt() - point[2]) * CLOUDS.ground } else { 0.0 }
        });
        let depth = (fog_depth + if clouded { (top - bottom) * COVER * EXTINCTION[0] } else { 0.0 }).min(11.5);
        let lets = (-depth).exp();
        let under = (2.0 + 3.0 * m + (2.0 - 3.0 * m) * (-0.75 * depth).exp()) / (4.0 + 3.0 * depth * m);
        let more = m * (under - lets).clamp(0.0, 1.0) / (2.0 * PI);
        for channel in 0..3 {
            let taken = mie_column * (more_mie[channel] - of_mie[channel]);
            let sideways = rayleigh_column * of_rayleigh[channel] + mie_column * of_mie[channel] * (1.0 - fog.mie_g);
            let left = (-(3.0 * taken * (taken + sideways)).sqrt()).exp();
            let even = many[channel] * left / (1.0 + 0.75 * sideways) + two[channel] * more * left;
            let (sunlight, night) = (two[channel] * lets, one[channel] - two[channel]);
            let (air, air_mie) = (rayleigh.scatter[channel] * thick, mie.scatter[channel] * thin);
            let (fog_air, fog_mie) = (of_rayleigh[channel] * rayleigh_fog, of_mie[channel] * mie_fog);
            let source = (air + fog_air) * (sunlight * thin_phase + even) + air * night * thin_phase
                + air_mie * (sunlight * phase(mie_g) + even * ramp) + fog_mie * (sunlight * phase(fog.mie_g) + even * ramp);
            let extinction = rayleigh.extinction[channel] * thick + mie.extinction[channel] * thin + absorbed[channel]
                + more_rayleigh[channel] * rayleigh_fog + more_mie[channel] * mie_fog;
            let lets = (-extinction * (to - from)).exp();
            light[channel] += through[channel] * source * (1.0 - lets) / extinction * sun[channel];
            through[channel] *= lets;
        }
    }
    [light, through]
}

/// The air of the other tests with this fog.
fn with(fog: GroundFog) -> AirInside {
    AirInside { fog: Some(fog), ..AIR_INSIDE }
}

pub(crate) fn shell(air: AirInside, clouds: Option<&CloudShade>) -> (Library, NodeTree) {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: air.top, mie_g: air.mie_g, sun: air.sun };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, Some(&air), clouds);
    (library, tree)
}

/// The light and what comes through for a point at `length` ground radii from the camera, by the label of the group.
fn seen(shell: &(Library, NodeTree), label: &str, line: [[f64; 3]; 2], length: f64) -> [[f64; 3]; 2] {
    seen_with(shell, &Picture::one(MAP), label, line, length, false)
}

/// The same with this map of the fog, and with each number `in_32_bits` or not. The random numbers of `clouds_and_fog_shade_the_air_together` need more of them.
pub(crate) fn seen_with((library, tree): &(Library, NodeTree), map: &Picture, label: &str, [camera, sight]: [[f64; 3]; 2], length: f64, in_32_bits: bool) -> [[f64; 3]; 2] {
    let (air, of_clouds) = (picture(), pictures_of_clouds());
    let mut pictures: Vec<_> = of_clouds.iter().map(|(label, picture)| (*label, picture)).chain([("Ground Fog Map", map)]).collect();
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air)));
    let point = along(camera, sight, length).map(|axis| axis * RADIUS);
    let values = [("Clouds As Volume", [1.0; 3]), ("Turn Of Clouds", [0.0; 3])];
    let empties = empties(AXES, body());
    let reader = Reader {
        incoming: sight.map(|axis| -axis), ray_length: length * RADIUS, view_distance: length * RADIUS, in_shell: point, empties: &empties, instance: &values, library: Some(library), in_32_bits,
        ..Reader::of_body(tree, point, &pictures)
    };
    let group = reader.node(label);
    [0, 1].map(|output| reader.output((group, output)))
}

/// From a camera at this height, over a place with the sun high: near and far points of the ground, and the sky.
fn lines(height: f64) -> Vec<([f64; 3], [f64; 3], f64)> {
    let (up, side) = ([0.6, 0.0, 0.8], [0.0, 1.0, 0.0]);
    let camera = up.map(|axis| axis * (1.0 + height));
    [(0.3, 0.02), (0.05, 0.06), (0.0, 0.03), (0.0, 0.005)].into_iter().map(|(rise, length): (f64, f64)| {
        let flat = (1.0 - rise * rise).sqrt();
        (camera, std::array::from_fn(|axis| up[axis] * rise + side[axis] * flat), length)
    }).collect()
}

#[test]
fn a_few_steps_are_the_whole_sum_in_the_fog() {
    for fog in [THIN, THICK, ONE_PART] {
        let shell = shell(with(fog), None);
        let mut most = 0.0_f64;
        for height in [0.00002, 0.0005, 0.0011] {
            for (camera, sight, length) in lines(height) {
                let [[light, through], [wanted, lets]] = [seen(&shell, "Air In Front", [camera, sight], length), sum(&with(fog), camera, sight, length, false)];
                let plain = sum(&with(GroundFog { rayleigh: None, mie: None, ..fog }), camera, sight, length, false);
                for channel in 0..3 {
                    assert!((light[channel] / wanted[channel] - 1.0).abs() < 0.03, "{height} {sight:?} {length}: light {light:?}, not {wanted:?}");
                    assert!((through[channel] - lets[channel]).abs() < 0.015, "{height} {sight:?} {length}: through {through:?}, not {lets:?}");
                    most = most.max((wanted[channel] / plain[0][channel] - 1.0).abs());
                }
            }
        }
        // The case says something: the fog changes three times more than the test lets pass.
        assert!(most > 0.09, "{fog:?}: {most}");
    }
}

/// With clouds over it the fog has its part of the way to the sun once. The mean of many samples is the sum.
#[test]
fn clouds_and_fog_shade_the_air_together() {
    for fog in [THIN, THICK] {
        let clouds = clouds();
        let shell = shell(with(fog), Some(&clouds));
        for (camera, sight, length) in lines(0.0002).into_iter().skip(1) {
            let samples = 400;
            let mut change = [0.0; 3];
            for index in 0..samples {
                // Other random numbers for nearly the same line.
                let line = [camera, along(sight, [1e-7, 0.0, 0.0], f64::from(index))];
                let [shaded, plain] = ["Air In Front With Shadow", "Air In Front"].map(|label| seen(&shell, label, line, length)[0]);
                change = std::array::from_fn(|channel| change[channel] + (shaded[channel] - plain[channel]) / f64::from(samples));
            }
            let [clouded, plain] = [true, false].map(|clouded| sum(&with(fog), camera, sight, length, clouded)[0]);
            for channel in 0..3 {
                let wanted = clouded[channel] - plain[channel];
                assert!((change[channel] - wanted).abs() < 0.02 * plain[channel], "{sight:?} {length}: {change:?}, not {wanted} of {plain:?}");
            }
        }
    }
}

/// The ground and all that stands on it lose the sun that the fog takes, on a body with clouds.
#[test]
fn the_ground_has_the_sun_under_the_fog() {
    let place = [0.6, 0.0, 0.8].map(|axis| axis * 1.0003);
    let (air, map) = (picture(), Picture::one(MAP));
    let pictures = [("Sun Through Air", &air), ("Ground Fog Map", &map)];
    let empties = empties(AXES, body());
    for fog in [THIN, THICK] {
        let (library, tree) = shell(with(fog), None);
        // A ray from the place to the sun.
        let (point, length) = (along(place, [0.0, 0.0, 1.0], 0.04).map(|axis| axis * RADIUS), 0.04 * RADIUS);
        let reader = Reader { incoming: [0.0, 0.0, -1.0], ray_length: length, in_shell: point, empties: &empties, library: Some(&library), ..Reader::of_body(&tree, point, &pictures) };
        let [[_, of_rayleigh], [_, of_mie]] = rule(&fog, 0.0003, to_body([0.6, 0.0, 0.8]), to_body([0.0, 0.0, 1.0]));
        let depth = (of_rayleigh * fog.rayleigh.unwrap().extinction[2] + of_mie * fog.mie.unwrap().extinction[0]) / 0.8;
        let sun = reader.output((reader.node("Sun Through Air"), 0));
        let under = reader.output((reader.node("Sun Under Fog"), 0));
        // By day `THICK` has a quarter of its fog.
        assert!(depth > 50.0 * 1e-4, "{fog:?}: {depth}");
        (0..3).for_each(|channel| assert!((under[channel] / sun[channel] - (-depth).exp()).abs() < 1e-4, "{under:?} of {sun:?}, not {depth}"));
    }
    let (_, tree) = shell(with(ONE_PART), None);
    assert!(tree.nodes().iter().all(|node| node.label != "Sun Under Fog"));
}

/// The attributes of a placed object have the axes of the scene.
#[test]
fn a_placed_object_has_the_fog_in_the_axes_of_the_body() {
    let mut library = Library::default();
    let group = library.object_air(&mut PtrAlloc::new(0x1000), &AirInside { fog: Some(THIN), ..AIR_INSIDE });
    let tree = &library.groups[group].tree;
    let values = [(AIR_CENTER, [100.0, 0.0, 0.0]), (TO_SUN, [0.6, 0.0, 0.8])];
    let reader = Reader { incoming: [0.0, -1.0, 0.0], instance: &values, ..Reader::of_body(tree, [300.0, 50.0, 20.0], &[]) };
    let of = |label: &str| reader.output((reader.node(label), 0));
    assert_near(of("Position On Body"), [50.0, -200.0, 20.0]);
    assert_near(of("Sight On Body"), [1.0, 0.0, 0.0]);
    assert_near(of("Sun On Body"), [0.0, -0.6, 0.8]);
}
