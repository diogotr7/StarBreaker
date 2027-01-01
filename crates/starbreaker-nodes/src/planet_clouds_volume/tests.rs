//! The steps against the same sum for an even cloud, whose density and light are known.

use std::f64::consts::PI;

use super::*;
use crate::planet::tests::{Picture, Reader, AIR};
use crate::planet_air_inside::tests::{picture, sum, AIR_INSIDE, RADIUS};
use crate::planet_air_shadow::tests::change;
use crate::planet_clouds_density::{tests::CLOUDS, ByShape};

/// The colour of the extinction is strong, so a mix-up of the channels shows.
const EXTINCTION: [f64; 3] = [0.06, 0.04, 0.02];
const SCATTER: [f64; 3] = [0.05, 0.03, 0.01];
const SUN: [f64; 3] = [2.0, 3.0, 4.0];
const PHASES: CloudPhases = CloudPhases {
    forward: 0.5, backward: -0.5, preferred: 0.5, octaves: 2, attenuation: 0.5, contribution: 0.6, eccentricity: 0.25, air_octaves: true, forward_through: [f64::NAN; 3],
};
/// Kilometres of the game in a unit of the mesh.
const SCALE: f64 = 6360.0 / RADIUS;

fn volume() -> CloudVolume<'static> {
    // The noise does not count: the cloud is as dense as the maps say.
    let density = CloudDensity { erosion: 0.0, shape_control: 1e6, detail: ByShape { scale: 1.0, bias: 0.0 }, ..CLOUDS };
    CloudVolume {
        density, air: AIR_INSIDE, tint: None, scatter: SCATTER, extinction: EXTINCTION,
        edge: CloudEdgeRule { amplitude: 0.0, density_ramp: 1.0, density_falloff: 12.0, depth_falloff: 0.05, occlusion: 0.5 },
        local_length: 2.0, phases: PHASES, light_tint: [1.0, 0.5, 0.9], sun_color: [1.0, 1.25, 0.5], sun: SUN, sun_shell: AIR.shell, sun_axes: AIR.sun_axes,
        controls: CloudControls { object: 0xD1, volume: "clouds_3d", time: Some(("cloud_time", 0.25)) },
    }
}

fn tree(clouds: &CloudVolume, side: CloudSide) -> (Library, NodeTree) {
    let mut library = Library::default();
    let tree = library.cloud_volume_tree(&mut PtrAlloc::new(0x1000), clouds, side);
    (library, tree)
}

struct Seen {
    shows: f64,
    light: [f64; 3],
    through: [f64; 3],
}

/// The density where there is cloud, and the occlusion of the type map.
const DENSITY: f64 = 0.5;
const OPEN: f64 = 0.25;

/// What the shell shows from `camera`, in units of the mesh. The sun is at +Z.
fn see((library, tree): &(Library, NodeTree), camera: [f64; 3], sight: [f64; 3], is_back: bool, is_on: bool) -> Seen {
    let [property, still, types, open, noise] = [[0.5, 0.5, 1.0], [0.0, 1.0, 0.0], [DENSITY, 0.0, 0.0], [OPEN; 3], [1.0; 3]].map(Picture::one);
    let air = picture();
    let mut pictures = vec![("Cloud Property", &property), ("Cloud Still", &still), ("Cloud Types", &types), ("Cloud Types Alpha", &open)];
    pictures.extend(["Cloud Shape Noise", "Cloud Shape Noise Alpha", "Cloud Erosion Noise", "Cloud Erosion Noise Alpha"].map(|label| (label, &noise)));
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air)));
    let values = [("Clouds As Volume", [f64::from(is_on); 3]), ("Turn Of Clouds", [0.0; 3]), ("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3])];
    // Any point of the line is good: the nodes go back to the camera.
    let length = 50.0;
    let point = std::array::from_fn(|axis| camera[axis] + sight[axis] * length);
    let reader = Reader {
        in_shell: [0.0, 0.0, 5.0], incoming: sight.map(|axis| -axis), sun: [0.0, 0.0, 1.0], ray_length: length, is_back, instance: &values, library: Some(library),
        ..Reader::of_body(tree, point, &pictures)
    };
    let of = |label: &str| reader.output((reader.node(label), 0));
    Seen { shows: of("Shows Volume")[0], light: of("Light Of Clouds And Air"), through: of("Seen Through Clouds") }
}

fn length(vector: [f64; 3]) -> f64 {
    vector.iter().map(|axis| axis * axis).sum::<f64>().sqrt()
}

/// A camera at this height, in units of the mesh, that looks `angle` degrees over the horizon.
fn view(height: f64, angle: f64) -> ([f64; 3], [f64; 3]) {
    let (up, flat) = angle.to_radians().sin_cos();
    ([0.0, 0.0, RADIUS + height], [flat, 0.0, up])
}

/// How much of the line from the camera to `end` is in the layer, in kilometres of the game.
fn in_layer(camera: [f64; 3], sight: [f64; 3], end: f64) -> f64 {
    let steps = 200_000;
    let step = end / f64::from(steps);
    let layer = CLOUDS.layer.map(|radius| radius / SCALE);
    (0..steps).filter(|index| {
        let way = (f64::from(*index) + 0.5) * step;
        let radius = length(std::array::from_fn(|axis| camera[axis] + sight[axis] * way));
        radius > layer[0] && radius < layer[1]
    }).count() as f64 * step * SCALE
}

fn sides(clouds: &CloudVolume) -> [(Library, NodeTree); 3] {
    CloudSide::ALL.map(|side| tree(clouds, side))
}

/// What comes through all shells together is right from each place, and each piece of the line is in one of them.
#[test]
fn the_shells_show_each_piece_of_the_line_one_time() {
    let trees = sides(&volume());
    // The layer is from 1.9 to 12 units over the ground, and the air ends at 32.
    for (height, angle, showing) in [
        (0.1, 60.0, [0.0, 1.0, 0.0]), (0.1, 5.0, [0.0, 1.0, 0.0]), (6.0, 30.0, [0.0, 1.0, 0.0]), (6.0, -30.0, [1.0, 1.0, 0.0]), (20.0, -60.0, [1.0, 1.0, 0.0]),
        (20.0, -8.0, [0.0, 1.0, 0.0]), (20.0, 10.0, [0.0, 1.0, 0.0]), (300.0, -90.0, [0.0, 0.0, 1.0]), (300.0, -39.0, [0.0, 0.0, 1.0]), (300.0, -10.0, [0.0; 3]),
    ] {
        let (camera, sight) = view(height, angle);
        // The mesh of a shell has an outer side where the camera is outside it, and an inner side behind that.
        let seen = [see(&trees[0], camera, sight, false, true), see(&trees[1], camera, sight, true, true), see(&trees[2], camera, sight, false, true)];
        assert_eq!([0, 1, 2].map(|side| seen[side].shows), showing, "{height} {angle}");
        let mut through = [1.0; 3];
        for seen in seen.iter().filter(|seen| seen.shows == 1.0) {
            through = std::array::from_fn(|channel| through[channel] * seen.through[channel]);
        }
        // From outside the air the ground is behind the shell, so the far side of the layer does not count.
        let (near, half) = (-camera[2] * sight[2], ((camera[2] * sight[2]).powi(2) - camera[2].powi(2) + RADIUS * RADIUS).sqrt());
        let end = if height > 32.0 && half.is_finite() { near - half } else { 4000.0 };
        let way = in_layer(camera, sight, end);
        for (got, extinction) in through.into_iter().zip(EXTINCTION) {
            // A step at an edge of the layer is in or out as a whole.
            let (got, wanted) = (-got.ln() / extinction, way * DENSITY);
            assert!((got - wanted).abs() < 0.08 * wanted + 0.1, "{height} {angle}: {got} and {wanted}");
        }
    }
}

/// Without the property the camera sees none of the three.
#[test]
fn the_user_can_turn_the_volume_off() {
    let (camera, sight) = view(0.1, 60.0);
    assert_eq!(see(&tree(&volume(), CloudSide::Ceiling), camera, sight, true, false).shows, 0.0);
    // The other side of a shell shows nothing.
    assert_eq!(see(&tree(&volume(), CloudSide::Ceiling), camera, sight, false, true).shows, 0.0);
}

/// The mean of many samples is the light of a sum with fine steps.
#[test]
fn the_points_that_get_light_stand_for_all_steps() {
    let clouds = volume();
    let shell = tree(&clouds, CloudSide::Ceiling);
    let (camera, sight) = view(0.0, 50.0);
    let samples = 600;
    let mut mean = [0.0; 3];
    for index in 0..samples {
        // Other random numbers for nearly the same line.
        let (_, sight) = view(0.0, 50.0 + 1e-5 * f64::from(index));
        let seen = see(&shell, camera, sight, true, true);
        mean = std::array::from_fn(|channel| mean[channel] + seen.light[channel] / f64::from(samples));
    }

    let layer = CLOUDS.layer;
    let from = |way: f64| -> [f64; 3] { std::array::from_fn(|axis| camera[axis] * SCALE + sight[axis] * way) };
    let (steps, end) = (40_000, 200.0);
    let step = end / f64::from(steps);
    // Scattered light by octave, backward and forward, before the phases.
    let (mut through, mut lit, mut weight, mut middle) = ([1.0; 3], [[[0.0; 2]; 2]; 3], 0.0, 0.0);
    for index in 0..steps {
        let way = (f64::from(index) + 0.5) * step;
        let place = from(way);
        if length(place) < layer[0] || length(place) > layer[1] {
            continue;
        }
        let to_sun = ((layer[1].powi(2) - place[0].powi(2)).sqrt() - place[2]) * DENSITY * 0.06;
        for channel in 0..3 {
            let extinction = EXTINCTION[channel] * DENSITY;
            let taken = through[channel] * (1.0 - (-extinction * step).exp());
            through[channel] -= taken;
            weight += taken / 3.0;
            middle += taken / 3.0 * way;
            for (octave, attenuation) in [1.0, 0.5].into_iter().enumerate() {
                let scattered = taken * SCATTER[channel] / EXTINCTION[channel];
                lit[channel][octave][0] += scattered * (-to_sun * attenuation).exp();
                lit[channel][octave][1] += scattered * (-to_sun * (attenuation + 1.0) - extinction * clouds.local_length).exp();
            }
        }
    }
    let occlusion = OPEN / (OPEN + (1.0 - OPEN) * CLOUDS.occlusion_strength);
    let henyey = |g: f64| (1.0 - g * g) / (4.0 * PI) * (1.0 + g * g - 2.0 * g * sight[2]).powf(-1.5);
    let middle = middle / weight;
    let place = from(middle).map(|axis| axis / 6360.0);
    let radius = length(place);
    // The light of `planet_air_inside/tests.rs`.
    let (high, day) = ((radius - 1.0) / 0.032, (place[2] / radius + 1.0) / 2.0);
    let sunlight = [day, 0.3, 0.2 + 0.8 * high];
    let even = [0.05, 0.1 * day, 0.2 * (1.0 - high)];
    let (start, way) = (camera.map(|axis| axis / RADIUS), middle / 6360.0);
    let [air, air_through] = sum(start, sight, way);
    // The air in front of the clouds has their shadow.
    let shadow = change(start, sight, way, EXTINCTION[0]);
    let air: [f64; 3] = std::array::from_fn(|channel| air[channel] + shadow[channel]);
    let wanted: [f64; 3] = std::array::from_fn(|channel| {
        let color = clouds.sun_color[channel];
        let sun = |power: f64| (sunlight[channel] / color).powf(power) * color;
        let direct: f64 = [(0.5, 1.0, 1.0), (0.125, 0.6, 0.5)].into_iter().zip(lit[channel]).map(|((g, part, attenuation), [backward, forward])| {
            part * (henyey(-g) * backward * sun(attenuation) + (henyey(g) - henyey(-g)) * forward * sun(attenuation + 1.0))
        }).sum();
        let even = (1.0 - through[channel]) * SCATTER[channel] / EXTINCTION[channel] * occlusion * even[channel];
        (direct + even) * SUN[channel] * clouds.light_tint[channel] * air_through[channel] + (1.0 - through[channel]) * air[channel]
    });
    for channel in 0..3 {
        assert!((mean[channel] / wanted[channel] - 1.0).abs() < 0.03, "{mean:?}, not {wanted:?}");
    }
}

/// See [`MOST_STEPS`].
#[test]
fn there_are_never_more_than_32_steps() {
    for (library, tree) in sides(&volume()) {
        let steps = tree.nodes().iter().filter(|node| node.id_ptr == library.groups[library.group("SB Cloud Step").unwrap()].ptr()).count();
        assert!(steps > 0 && steps <= 32, "{steps}");
    }
}

/// Cycles leaves a node that nothing waits for to the end. So the edge that a step gives on has to wait for all that the step before it kept, or
/// the numbers of all steps are held at the same time and there is no room for 32 steps.
#[test]
fn a_step_waits_for_all_that_the_one_before_it_keeps() {
    let (library, _) = tree(&volume(), CloudSide::Ceiling);
    let step = &library.groups[library.group("SB Cloud Step").unwrap()].tree;
    let output = step.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    let input = step.nodes().iter().position(|node| node.idname() == "NodeGroupInput").unwrap();
    let (mut before, mut open) = (vec![], vec![step.source((output, 0)).unwrap()]);
    while let Some(socket) = open.pop() {
        if !before.contains(&socket) {
            before.push(socket);
            open.extend((0..step.node_ref(socket.0).inputs().len()).filter_map(|index| step.source((socket.0, index))));
        }
    }
    for (index, name) in STATE.iter().enumerate() {
        assert!(before.contains(&(input, STEP_INPUTS.len() + VIEW_INPUTS.len() + index)), "{name}");
    }
}

/// The time and the switch come from the object of the clouds, the size of a pixel from the camera of the scene: nothing is a fixed number.
#[test]
fn drivers_give_the_time_the_switch_and_the_camera() {
    let (_, tree) = tree(&volume(), CloudSide::Space);
    let variables: Vec<_> = tree.drivers().flat_map(|(_, _, variables)| variables.into_iter().map(|variable| (variable.object, variable.data_path.clone())).collect::<Vec<_>>()).collect();
    for wanted in [(Some(0xD1), "[\"cloud_time\"]"), (Some(0xD1), "[\"clouds_3d\"]"), (None, "camera.data.lens"), (None, "render.resolution_x")] {
        assert!(variables.iter().any(|(object, path)| (*object, path.as_str()) == wanted), "{wanted:?}");
    }
    let still = CloudVolume { controls: CloudControls { time: None, ..volume().controls }, ..volume() };
    let (_, still) = self::tree(&still, CloudSide::Space);
    assert_eq!(tree.drivers().count(), still.drivers().count() + 1);
}
