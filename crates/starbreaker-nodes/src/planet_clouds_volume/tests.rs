//! The steps against the same sum for an even cloud, whose density and light are known.

use std::f64::consts::PI;

use super::*;
use crate::planet::tests::{Picture, Reader, AIR};
use crate::planet_air_inside::tests::{picture, sum, AIR_INSIDE, RADIUS};
use crate::planet_air_shadow::tests::change;
use crate::planet_clouds_camera::{CLOUD_CAMERA, CLOUD_DOME, DOME_RADIUS};
use crate::planet_clouds_density::{tests::CLOUDS, ByShape};
use crate::planet_clouds_sun::NearSteps;
use crate::planet_clouds_way::CloudMesh;

/// The colour of the extinction is strong, so a mix-up of the channels shows.
const EXTINCTION: [f64; 3] = [0.06, 0.04, 0.02];
const SCATTER: [f64; 3] = [0.05, 0.03, 0.01];
const SUN: [f64; 3] = [2.0, 3.0, 4.0];
const PHASES: CloudPhases = CloudPhases {
    forward: 0.5, backward: -0.5, preferred: 0.5, octaves: 2, attenuation: 0.5, contribution: 0.6, eccentricity: 0.25, air_octaves: true, forward_through: [f64::NAN; 3],
};
/// Kilometres of the game in a unit of the mesh.
pub(crate) const SCALE: f64 = 6360.0 / RADIUS;

pub(crate) fn volume() -> CloudVolume<'static> {
    // The noise does not count: the cloud is as dense as the maps say.
    let density = CloudDensity { erosion: 0.0, shape_control: 1e6, detail: ByShape { scale: 1.0, bias: 0.0 }, ..CLOUDS };
    CloudVolume {
        density, air: AIR_INSIDE, tint: None, scatter: SCATTER, extinction: EXTINCTION,
        edge: CloudEdgeRule { amplitude: 0.0, density_ramp: 1.0, density_falloff: 12.0, depth_falloff: 0.05, occlusion: 0.5 },
        sun_map: CloudSunMap { weight: 10.0, deepest: 11.5, to_ground: false, near: Some(NearSteps { count: 4, length: 7.0, growth: 3.0 }) },
        local_length: 2.0, phases: PHASES, light_tint: [1.0, 0.5, 0.9], sun_color: [1.0, 1.25, 0.5], sun: SUN, sun_shell: AIR.shell, sun_axes: AIR.sun_axes,
        controls: CloudControls { object: 0xD1, volume: "clouds_3d", space: "clouds_3d_space", time: Some(("cloud_time", 0.25)) },
    }
}

fn tree(clouds: &CloudVolume, part: CloudPart) -> (Library, NodeTree) {
    let mut library = Library::default();
    let tree = library.cloud_volume_tree(&mut PtrAlloc::new(0x1000), clouds, part);
    (library, tree)
}

struct Seen {
    /// 1 if the air in front of the clouds has their shadow.
    shadow: f64,
    shows: f64,
    light: [f64; 3],
    through: [f64; 3],
}

/// The density where there is cloud, and the occlusion of the type map.
const DENSITY: f64 = 0.5;
const OPEN: f64 = 0.25;

/// What a mesh of the clouds shows from `camera`, in units of the mesh. The sun is at +Z. `ray_length`: the way to the mesh. The camera is the active one.
fn see((library, tree): &(Library, NodeTree), camera: [f64; 3], sight: [f64; 3], (mesh, is_back, ray_length): (CloudMesh, bool, f64), objects: &[f64]) -> Seen {
    let [property, still, types, open, noise] = [[0.5, 0.5, 1.0], [0.0, 1.0, 0.0], [DENSITY, 0.0, 0.0], [OPEN; 3], [1.0; 3]].map(Picture::one);
    let air = picture();
    let mut pictures = vec![("Cloud Property", &property), ("Cloud Still", &still), ("Cloud Types", &types), ("Cloud Types Alpha", &open)];
    pictures.extend(["Cloud Shape Noise", "Cloud Shape Noise Alpha", "Cloud Erosion Noise", "Cloud Erosion Noise Alpha"].map(|label| (label, &noise)));
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air)));
    let values = [
        ("Clouds As Volume", [1.0; 3]), ("Clouds As Volume In Space", [1.0; 3]), ("Turn Of Clouds", [0.0; 3]), ("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3]),
        ("Object Index", [f64::from(mesh.index()); 3]), (CLOUD_CAMERA, camera), (CLOUD_DOME, [DOME_RADIUS; 3]),
    ];
    let point = std::array::from_fn(|axis| camera[axis] + sight[axis] * ray_length);
    let reader = Reader {
        in_shell: [0.0, 0.0, 5.0], incoming: sight.map(|axis| -axis), sun: [0.0, 0.0, 1.0], ray_length, is_back, instance: &values, objects, library: Some(library),
        ..Reader::of_body(tree, point, &pictures)
    };
    let of = |label: &str| reader.output((reader.node(label), 0));
    Seen { shadow: reader.input(reader.node("Air On Way"), 4)[0], shows: of("Shows Volume")[0], light: of("Light Of Clouds And Air"), through: of("Seen Through Clouds") }
}

pub(crate) fn length(vector: [f64; 3]) -> f64 {
    vector.iter().map(|axis| axis * axis).sum::<f64>().sqrt()
}

/// A camera at this height, in units of the mesh, that looks `angle` degrees over the horizon.
pub(crate) fn view(height: f64, angle: f64) -> ([f64; 3], [f64; 3]) {
    let (up, flat) = angle.to_radians().sin_cos();
    ([0.0, 0.0, RADIUS + height], [flat, 0.0, up])
}

/// How much of the line between two distances from the camera is in the layer, in kilometres of the game.
fn in_layer(camera: [f64; 3], sight: [f64; 3], [from, to]: [f64; 2]) -> f64 {
    let steps = 200_000;
    let step = (to - from) / f64::from(steps);
    let layer = CLOUDS.layer.map(|radius| radius / SCALE);
    (0..steps).filter(|index| {
        let way = from + (f64::from(*index) + 0.5) * step;
        let radius = length(std::array::from_fn(|axis| camera[axis] + sight[axis] * way));
        radius > layer[0] && radius < layer[1]
    }).count() as f64 * step * SCALE
}

/// What comes through is the cloud up to the first object, and for a hole in it that from the last object to the end of the layer.
#[test]
fn an_object_in_the_layer_has_the_cloud_in_front_of_it_and_a_hole_shows_the_rest() {
    let [first, rest] = [CloudPart::First, CloudPart::Rest].map(|part| tree(&volume(), part));
    let far = 4000.0;
    // The layer is from 1.9 to 12 units over the ground, and the air ends at 32. The ground ends the lines that go down to it, so they have no rest.
    for (height, angle, mesh, objects, has_rest) in [
        (0.1, 60.0, CloudMesh::Inner, [5.0, 9.0], true), (0.1, 5.0, CloudMesh::Inner, [40.0, 60.0], true), (6.0, 30.0, CloudMesh::Dome, [3.0, 7.0], true),
        (6.0, -30.0, CloudMesh::Dome, [3.0, 5.0], false), (20.0, -60.0, CloudMesh::Top, [12.0, 15.0], false), (20.0, -8.0, CloudMesh::Top, [100.0, 150.0], true),
        (300.0, -90.0, CloudMesh::Space, [290.0, 295.0], false),
    ] {
        let (camera, sight) = view(height, angle);
        // The nodes only need a point of the line in front of the object.
        let is_back = matches!(mesh, CloudMesh::Inner | CloudMesh::Dome);
        let way = if mesh == CloudMesh::Dome { DOME_RADIUS } else { 1.0 };
        let mut pieces = vec![(see(&first, camera, sight, (mesh, is_back, way), &objects), [0.0, objects[0]])];
        if has_rest {
            pieces.push((see(&rest, camera, sight, (CloudMesh::Top, true, far), &objects), [objects[1], far]));
        }
        for (seen, ends) in pieces {
            assert_eq!(seen.shows, 1.0, "{height} {angle} {ends:?}");
            // The images of the air for a camera outside it have no shadow of the clouds.
            assert_eq!(seen.shadow, f64::from(height < 32.0), "{height} {angle} {ends:?}");
            let way = in_layer(camera, sight, ends);
            for (got, extinction) in seen.through.into_iter().zip(EXTINCTION) {
                // A step at an edge of the layer is in or out as a whole.
                let (got, wanted) = (-got.ln() / extinction, way * DENSITY);
                assert!((got - wanted).abs() < 0.08 * wanted + 0.1, "{height} {angle} {ends:?}: {got} and {wanted}");
            }
        }
    }
}

/// The mean of many samples is the light of a sum with fine steps.
#[test]
fn the_points_that_get_light_stand_for_all_steps() {
    let clouds = volume();
    let shell = tree(&clouds, CloudPart::First);
    // From under the layer, through the inner shell.
    let (camera, sight) = view(0.0, 50.0);
    let mesh = (CloudMesh::Inner, true, 2.0);
    let samples = 600;
    let mut mean = [0.0; 3];
    for index in 0..samples {
        // Other random numbers for nearly the same line.
        let (_, sight) = view(0.0, 50.0 + 1e-5 * f64::from(index));
        let seen = see(&shell, camera, sight, mesh, &[]);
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
    for (library, tree) in [CloudPart::First, CloudPart::Rest].map(|part| tree(&volume(), part)) {
        let steps = tree.nodes().iter().filter(|node| node.id_ptr == library.groups[library.group("SB Cloud Step").unwrap()].ptr()).count();
        assert!(steps > 0 && steps <= 32, "{steps}");
    }
}

/// Cycles leaves a node that nothing waits for to the end. So the edge that a step gives on has to wait for all that the step before it kept, or
/// the numbers of all steps are held at the same time and there is no room for 32 steps.
#[test]
fn a_step_waits_for_all_that_the_one_before_it_keeps() {
    for part in [CloudPart::First, CloudPart::Rest] {
        let (library, _) = tree(&volume(), part);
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
}

/// The time and the switch come from the object of the clouds, the size of a pixel from the camera of the scene: nothing is a fixed number.
#[test]
fn drivers_give_the_time_the_switch_and_the_camera() {
    let (_, tree) = tree(&volume(), CloudPart::First);
    let variables: Vec<_> = tree.drivers().flat_map(|(_, _, variables)| variables.into_iter().map(|variable| (variable.object, variable.data_path.clone())).collect::<Vec<_>>()).collect();
    for wanted in [(Some(0xD1), "[\"cloud_time\"]"), (Some(0xD1), "[\"clouds_3d\"]"), (Some(0xD1), "[\"clouds_3d_space\"]"), (None, "camera.data.lens"), (None, "render.resolution_x")] {
        assert!(variables.iter().any(|(object, path)| (*object, path.as_str()) == wanted), "{wanted:?}");
    }
    let still = CloudVolume { controls: CloudControls { time: None, ..volume().controls }, ..volume() };
    let (_, still) = self::tree(&still, CloudPart::First);
    assert_eq!(tree.drivers().count(), still.drivers().count() + 1);
}
