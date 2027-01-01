//! The nodes against the same sum with many fine steps, each with its own way to the sun, for an even cloud.

use std::f64::consts::{PI, TAU};

use starbreaker_blend::node_tree::NodeTree;

use super::*;
use crate::has_setting;
use crate::planet::tests::{Picture, Reader, AIR};
use crate::planet_air_inside::tests::{light_at, picture, AIR_INSIDE, RADIUS};
use crate::planet_sky_light::tests::{drawn, shaded, sky_picture};
use crate::planet_clouds_density::{tests::CLOUDS, ByShape};
use crate::{AirShell, Ground, GroundAir, LightInside, PlanetSurface};

pub(crate) const AXES: [u64; 3] = [0xE1, 0xE2, 0xE3];
pub(crate) const EXTINCTION: [f64; 3] = [0.03, 0.02, 0.01];
pub(crate) const COVER: f64 = 0.5;

pub(crate) fn clouds() -> CloudShade<'static> {
    // The noise does not count: the cloud is as dense as the maps say.
    let density = CloudDensity { erosion: 0.0, shape_control: 1e6, detail: ByShape { scale: 1.0, bias: 0.0 }, ..CLOUDS };
    CloudShade { density, extinction: EXTINCTION, sun_shell: AIR.shell, sun_axes: AXES, controls: CloudControls { object: 0xD1, volume: "clouds_3d", space: "clouds_3d_space", time: Some(("cloud_time", 0.25)) } }
}

fn shell() -> (Library, NodeTree) {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: AIR_INSIDE.top, mie_g: 0.5, sun: AIR_INSIDE.sun };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, Some(&AIR_INSIDE), Some(&clouds()));
    (library, tree)
}

fn ground() -> (Library, NodeTree) {
    let mut library = Library::default();
    let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
    let surface = PlanetSurface { ground, sea: None, reflectance: [0.03; 3], air: GroundAir { inside: Some(AIR_INSIDE), clouds: Some(clouds()), ..AIR } };
    let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &surface);
    (library, tree)
}

pub(crate) type Turn = [[f64; 3]; 3];

/// The axes of an object that is turned by these parts of a turn around Z and then around X.
pub(crate) fn axes(first: f64, second: f64) -> Turn {
    let ((a, b), (c, d)) = ((TAU * first).sin_cos(), (TAU * second).sin_cos());
    [[b, a * d, a * c], [-a, b * d, b * c], [0.0, -c, d]]
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub(crate) fn along(from: [f64; 3], way: [f64; 3], length: f64) -> [f64; 3] {
    std::array::from_fn(|axis| from[axis] + way[axis] * length)
}

/// The places of the empties with these addresses, from the centre.
pub(crate) fn empties(addresses: [u64; 3], axes: Turn) -> Vec<(u64, [f64; 3])> {
    addresses.into_iter().zip(axes.map(|axis| axis.map(|part| part * RADIUS))).collect()
}

/// The images of [`clouds`], which are as dense everywhere.
pub(crate) fn pictures_of_clouds() -> Vec<(&'static str, Picture)> {
    let maps = [("Cloud Property", [0.5, 0.5, 1.0]), ("Cloud Still", [0.0, 1.0, 0.0]), ("Cloud Types", [COVER, 0.0, 0.0]), ("Cloud Types Alpha", [1.0; 3])];
    let noises = ["Cloud Shape Noise", "Cloud Shape Noise Alpha", "Cloud Erosion Noise", "Cloud Erosion Noise Alpha"].map(|label| (label, [1.0; 3]));
    maps.into_iter().chain(noises).map(|(label, texel)| (label, Picture::one(texel))).collect()
}

/// The light and what comes through for a point at `length` ground radii from the camera, by the label of the group. The sun is at +Z.
fn seen(shell: &(Library, NodeTree), label: &str, line: [[f64; 3]; 2], length: f64, is_on: bool) -> [[f64; 3]; 2] {
    seen_by(shell, label, line, length, is_on, true)
}

/// The same for a ray of the camera, or for a diffuse ray that starts at a surface. The camera is not on the line of the second one.
fn seen_by((library, tree): &(Library, NodeTree), label: &str, [camera, sight]: [[f64; 3]; 2], length: f64, is_on: bool, is_camera_ray: bool) -> [[f64; 3]; 2] {
    let (air, of_clouds) = (picture(), pictures_of_clouds());
    let mut pictures: Vec<_> = of_clouds.iter().map(|(label, picture)| (*label, picture)).collect();
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air)));
    let point = along(camera, sight, length).map(|axis| axis * RADIUS);
    let values = [("Clouds As Volume", [f64::from(is_on); 3]), ("Turn Of Clouds", [0.0; 3]), ("Is Diffuse Ray", [f64::from(!is_camera_ray); 3])];
    let empties = empties(AXES, axes(0.2, 0.15));
    let reader = Reader {
        incoming: sight.map(|axis| -axis), ray_length: length * RADIUS, view_distance: if is_camera_ray { length * RADIUS } else { 7.0 }, is_camera_ray, in_shell: point, empties: &empties, instance: &values, library: Some(library),
        ..Reader::of_body(tree, point, &pictures)
    };
    let group = reader.node(label);
    [0, 1].map(|output| reader.output((group, output)))
}

/// What clouds with the density [`COVER`] and this extinction to the sun change of the light, in fine steps.
pub(crate) fn change(camera: [f64; 3], sight: [f64; 3], length: f64, extinction_to_sun: f64) -> [f64; 3] {
    let crate::AirInside { rayleigh, mie, mie_g: g, mie_ramp: [start, distance], sun, .. } = AIR_INSIDE;
    let layer = AIR_INSIDE.layer.unwrap();
    let ramp = ((length - start) / distance).clamp(0.0, 1.0);
    let cosine = sight[2];
    let both = 1.0 + cosine * cosine;
    let phases = [3.0 / (16.0 * PI) * both, ramp * 3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g) * both / (1.0 + g * g - 2.0 * g * cosine).powf(1.5)];
    let (mut change, mut through, steps) = ([0.0; 3], [1.0; 3], 4000);
    let step = length / f64::from(steps);
    for index in 0..steps {
        let point = along(camera, sight, step * (f64::from(index) + 0.5));
        let radius = dot(point, point).sqrt();
        let height = radius - 1.0;
        let [thick, thin] = [rayleigh, mie].map(|part| (-height / part.scale).exp());
        let absorbs = (-6.0 * ((height - layer.height) / layer.half_thickness).abs().powf(2.5)).exp();
        let sunlight = light_at(LightInside::Mie, radius, point[2] / radius);

        // To the sun, in kilometres of the game.
        let [bottom, top] = CLOUDS.layer.map(|sphere| {
            let sphere = sphere / CLOUDS.ground;
            if radius < sphere { ((point[2] * point[2] - radius * radius + sphere * sphere).sqrt() - point[2]) * CLOUDS.ground } else { 0.0 }
        });
        let depth = ((top - bottom) * COVER * extinction_to_sun).min(11.5);
        let (lets, m) = ((-depth).exp(), (point[2] / radius).clamp(0.0, 1.0));
        let under = (2.0 + 3.0 * m + (2.0 - 3.0 * m) * (-0.75 * depth).exp()) / (4.0 + 3.0 * depth * m);
        let more = m * (under - lets).clamp(0.0, 1.0) / (2.0 * PI);
        for channel in 0..3 {
            let [first, second] = [rayleigh.scatter[channel] * thick, mie.scatter[channel] * thin];
            let source = (first * phases[0] + second * phases[1]) * (lets - 1.0) + (first + second * ramp) * more;
            let extinction = rayleigh.extinction[channel] * thick + mie.extinction[channel] * thin + layer.extinction[channel] * absorbs;
            change[channel] += through[channel] * source * sunlight[channel] * step * sun[channel];
            through[channel] *= (-extinction * step).exp();
        }
    }
    change
}

const SHADED: &str = "Air In Front With Shadow";

/// The mean of many samples is the sum with a way to the sun in each step. The layer is from 0.0019 to 0.012 over the ground.
#[test]
fn the_picked_steps_stand_for_all() {
    let shell = shell();
    let up = [0.6, 0.0, 0.8];
    for (height, sight, length) in [(0.0002, [0.0, 0.6, 0.8], 0.03), (0.0002, [-0.8, 0.0, 0.6], 0.2), (0.02, [-0.6, 0.0, -0.8], 0.019), (0.006, [0.0, 0.6, 0.8], 0.02)] {
        let camera = up.map(|axis| axis * (1.0 + height));
        let samples = 500;
        let [mut with, mut plain] = [[0.0; 3]; 2];
        for index in 0..samples {
            // Other random numbers for nearly the same line.
            let line = [camera, along(sight, [1e-7, 0.0, 0.0], f64::from(index))];
            let [light, through] = seen(&shell, SHADED, line, length, true);
            let [plain_light, plain_through] = seen(&shell, "Air In Front", line, length, true);
            assert!((0..3).all(|channel| (through[channel] - plain_through[channel]).abs() < 1e-5), "{through:?}, not {plain_through:?}");
            with = along(with, light, 1.0 / f64::from(samples));
            plain = along(plain, plain_light, 1.0 / f64::from(samples));
        }
        let wanted = change(camera, sight, length, EXTINCTION[0]);
        for channel in 0..3 {
            let got = with[channel] - plain[channel];
            assert!((got - wanted[channel]).abs() < 0.02 * plain[channel], "{height} {sight:?}: {got} and {wanted:?} of {plain:?}");
        }
        // The case says something: the clouds change more than the test lets pass.
        assert!(wanted.iter().zip(plain).any(|(change, plain)| change.abs() > 0.06 * plain), "{height} {sight:?}: {wanted:?} of {plain:?}");
    }
}

/// The place in the picked step is anywhere in it, each as often. With only its middle, a small change of the steps moves all places where the clouds can take light, and the
/// sky has hard edges: in low fog the length of a step jumps where the top of the fog is over or under its start (WOR-5108).
#[test]
fn the_shadow_is_at_any_place_of_the_picked_step() {
    let (mut ptrs, mut tree) = (PtrAlloc::new(0x1000), NodeTree::default());
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let [seed, step, sum, way, start, length, direct, even] =
        ["Seed", "Step", "Sum", "Way", "Start", "Length", "Direct", "Even"].map(|label| (builder.labelled("ShaderNodeValue", label), 0));
    let [_, picked, ..] = builder.pick_step([seed, step], [sum, way, even, even], &SunlitStep { start, length, direct, even });
    let way = |seed: [f64; 3], light: f64| {
        let numbers = [("Step", 2.0), ("Sum", 3.0), ("Way", 9.0), ("Start", 2.0), ("Length", 4.0), ("Direct", light), ("Even", 1.0)].map(|(label, number)| (label, [number; 3]));
        let values: Vec<_> = numbers.into_iter().chain([("Seed", seed)]).collect();
        Reader { instance: &values, ..Reader::of_body(&tree, [0.0; 3], &[]) }.output(picked)[0]
    };
    // The step has a quarter of the light up to its end.
    let (mut parts, mut kept) = ([0; 4], 0);
    for index in 0..4000 {
        match way([0.3, 0.5, 0.7].map(|axis| axis * (1.0 + f64::from(index) * 0.137)), 1.0) {
            9.0 => kept += 1,
            way => parts[((way - 2.0) as usize).min(3)] += 1,
        }
    }
    assert!((2800..3200).contains(&kept), "{kept}");
    assert!(parts.iter().all(|part| (190..310).contains(part)), "{parts:?}");
    // A step with nearly no light is not taken, and the place is still a number.
    assert_eq!(way([0.3; 3], 1e-320), 9.0);
}

/// With the property of the clouds at 0 a camera in the air sees none of them, and no shadow of them.
#[test]
fn clouds_that_are_off_give_no_shadow() {
    let line = [[0.6, 0.0, 0.8].map(|axis| axis * 1.0002), [0.0, 0.6, 0.8]];
    let shell = shell();
    let [off, plain, on] = [(SHADED, false), ("Air In Front", true), (SHADED, true)].map(|(label, is_on)| seen(&shell, label, line, 0.03, is_on));
    let near = |one: [[f64; 3]; 2]| one.into_iter().flatten().zip(plain.into_iter().flatten()).all(|(one, plain)| (one - plain).abs() < 1e-5);
    assert!(near(off) && !near(on), "{off:?}, {on:?} and {plain:?}");
}

/// The light from all around on a surface has the sky with the clouds in it: such a ray gets what a camera at its start would see. With the clouds off it gets
/// nothing here, and the even light of the sky in the shell (WOR-5073).
#[test]
fn a_ray_for_the_light_from_all_around_sees_the_air_as_a_camera_does() {
    let line = [[0.6, 0.0, 0.8].map(|axis| axis * 1.0002), [0.0, 0.6, 0.8]];
    let shell = shell();
    let of = |is_on, is_camera_ray| seen_by(&shell, SHADED, line, 0.03, is_on, is_camera_ray);
    assert_eq!(of(true, false), of(true, true));
    assert!(of(true, false)[0][2] > 0.0);
    assert_eq!(of(false, false), [[0.0; 3], [1.0; 3]]);
    assert_eq!(seen_by(&shell, "Air In Front", line, 0.03, true, false), [[0.0; 3], [1.0; 3]], "the air with no shadow is for a camera");
}

/// The shell gives that ray its sky in place of the even light, only with the clouds on.
#[test]
fn the_shell_shows_its_sky_to_a_ray_for_the_light_from_all_around() {
    let (_, tree) = shell();
    let mix = tree.nodes().iter().position(|node| node.label == "Light Or Sky").unwrap();
    for (is_camera_ray, is_diffuse, is_on, sees_sky) in [(true, 0.0, 0.0, 1.0), (true, 0.0, 1.0, 1.0), (false, 1.0, 1.0, 1.0), (false, 1.0, 0.0, 0.0), (false, 0.0, 1.0, 0.0)] {
        let values = [("Clouds As Volume", [is_on; 3]), ("Is Diffuse Ray", [is_diffuse; 3])];
        let reader = Reader { is_camera_ray, instance: &values, ..Reader::of_body(&tree, [0.0; 3], &[]) };
        assert_eq!(reader.input(mix, 0)[0], sees_sky, "{is_camera_ray} {is_diffuse} {is_on}");
    }
}

/// A surface in the air gets the sun through the volume, and a place outside the air or with the clouds off gets none of their shadow (WOR-5082).
#[test]
fn a_ray_to_the_sun_goes_through_the_volume() {
    let (library, tree) = shell();
    let (air, sky, of_clouds, empties) = (picture(), sky_picture(), pictures_of_clouds(), empties(AXES, axes(0.2, 0.15)));
    let mut pictures: Vec<_> = of_clouds.iter().map(|(label, picture)| (*label, picture)).collect();
    pictures.push(("Sky Light", &sky));
    pictures.extend(["Sun Through Air", "Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air)));
    let gets = |from: [f64; 3], is_on: bool| {
        let length = (AIR_INSIDE.top.powi(2) - from[0] * from[0]).sqrt() - from[2];
        let point = along(from, [0.0, 0.0, 1.0], length).map(|axis| axis * RADIUS);
        let values = [("Clouds As Volume", [f64::from(is_on); 3]), ("Turn Of Clouds", [0.0; 3]), ("Is Diffuse Ray", [0.0; 3])];
        let reader = Reader {
            incoming: [0.0, 0.0, -1.0], ray_length: length * RADIUS, view_distance: 7.0, is_back: true, is_camera_ray: false, is_shadow_ray: true, in_shell: point, empties: &empties, instance: &values,
            library: Some(&library), ..Reader::of_body(&tree, point, &pictures)
        };
        shaded(&reader, drawn(&tree, true))[1]
    };
    let way = |from: [f64; 3], sphere: f64| (sphere.powi(2) - from[0] * from[0]).sqrt() - from[2];
    // Under the layer with a high and a low sun, in it, and over it.
    for (height, sun_height) in [(0.0002, 0.8f64), (0.0002, 0.4), (0.006, 0.8), (0.02, 0.8)] {
        let from = [(1.0 - sun_height * sun_height).sqrt(), 0.0, sun_height].map(|axis| axis * (1.0 + height));
        let [bottom, top] = CLOUDS.layer.map(|sphere| if 1.0 + height < sphere / CLOUDS.ground { way(from, sphere / CLOUDS.ground) * CLOUDS.ground } else { 0.0 });
        let lets = (-(top - bottom) * COVER * EXTINCTION[0]).exp();
        let [on, off] = [true, false].map(|is_on| gets(from, is_on));
        let sunlight = light_at(LightInside::Mie, 1.0 + height, sun_height);
        for channel in 0..3 {
            assert!((off[channel] - sunlight[channel]).abs() < 1e-3, "{height} {sun_height}: {off:?}, not {sunlight:?}");
            assert!((on[channel] - off[channel] * lets).abs() < 0.01 * off[channel], "{height} {sun_height}: {on:?} of {off:?}, not {lets}");
        }
        assert!((height > 0.015) == (lets == 1.0) && lets > 0.01, "{height} {sun_height}: {lets}");
    }
    let outside = [1.02, 0.0, -1.5];
    assert_eq!(gets(outside, true), [1.0; 3]);
}

/// The clouds have axes of their own: the user can turn them, and the shell of the air turns with the sun.
#[test]
fn the_line_of_sight_is_in_the_axes_of_the_clouds() {
    let (own, of_clouds) = (axes(0.35, 0.1), axes(0.2, 0.15));
    let (point, sight) = ([300.0, -500.0, 812.0], [0.36, 0.48, 0.8]);
    let to_shell = |vector: [f64; 3]| -> [f64; 3] { std::array::from_fn(|part| (0..3).map(|axis| vector[axis] * own[axis][part]).sum()) };
    let to_clouds = |vector: [f64; 3]| of_clouds.map(|axis| dot(axis, vector));
    let both: Vec<_> = empties(AIR.sun_axes, own).into_iter().chain(empties(AXES, of_clouds)).collect();
    let near = |got: [f64; 3], wanted: [f64; 3], size: f64| assert!((0..3).all(|axis| (got[axis] - wanted[axis]).abs() < 1e-9 * size), "{got:?}, not {wanted:?}");
    // The mesh of the sky has the axes of the shell, and that of the ground its own.
    for ((library, tree), in_shell, sight_in_shell) in [(ground(), to_shell(point), to_shell(sight)), (shell(), point, sight)] {
        let reader = Reader { incoming: sight.map(|axis| -axis), ray_length: 1.0, in_shell, empties: &both, library: Some(&library), ..Reader::of_body(&tree, point, &[]) };
        let of = |label: &str| reader.output((reader.node(label), 0));
        near(of("Position In Clouds"), to_clouds(in_shell), RADIUS);
        near(of("Sight In Clouds"), to_clouds(sight_in_shell), 1.0);
        let group = reader.node(SHADED);
        near(reader.input(group, 2), to_clouds([0.0, 0.0, 1.0]), 1.0);
    }
}

/// A camera in the air sees no clouds in EEVEE, so the air has no shadow there.
#[test]
fn only_cycles_has_the_shadow() {
    for (_, tree) in [shell(), ground()] {
        let output = |in_cycles: bool| tree.nodes().iter().position(|node| node.idname() == "ShaderNodeOutputMaterial" && has_setting(node, "target", "CYCLES") == in_cycles).unwrap();
        assert_eq!([true, false].map(|in_cycles| needs(&tree, output(in_cycles), |label| label == SHADED)), [true, false]);
    }
}

/// If the node needs one with such a label.
fn needs(tree: &NodeTree, node: usize, wanted: impl Fn(&str) -> bool) -> bool {
    let (mut open, mut needs) = (vec![node], std::collections::BTreeSet::new());
    while let Some(node) = open.pop() {
        if needs.insert(node) {
            open.extend(tree.links().filter(|(_, (to, _))| *to == node).map(|((from, _), _)| from));
        }
    }
    needs.into_iter().any(|node| wanted(&tree.node_ref(node).label))
}

/// As for the light in `planet_air_inside/tests.rs`: else all steps keep what they picked for the second shader, and Cycles has no room for it.
#[test]
fn what_comes_through_waits_for_the_shadow() {
    let (library, _) = shell();
    let tree = &library.groups().find(|group| group.name() == "SB Air On Way With Shadow").unwrap().tree;
    let end = tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    assert!(needs(tree, tree.source((end, 1)).unwrap().0, |label| label == "Change By Clouds"));
}

/// All sockets that this one needs, in the same tree.
pub(crate) fn sources(tree: &NodeTree, from: SocketRef) -> Vec<SocketRef> {
    let (mut open, mut sources) = (vec![from], vec![]);
    while let Some(socket) = open.pop() {
        if !sources.contains(&socket) {
            sources.push(socket);
            open.extend((0..tree.node_ref(socket.0).inputs().len()).filter_map(|index| tree.source((socket.0, index))));
        }
    }
    sources
}

/// Steps that do not wait for each other hold their numbers at the same time, and Cycles has no room for them: see [`Builder::start_after`].
#[test]
fn a_step_of_the_air_waits_for_the_one_before_it() {
    let (library, _) = shell();
    let tree = |name: &str| &library.groups().find(|group| group.name() == name).unwrap().tree;
    let step = tree("SB Air Step With Shadow");
    let end = step.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
    let start_after = 2 + PICKED.len();
    let waits_for = sources(step, step.source((end, start_after)).unwrap());
    for index in 0..start_after {
        assert!(waits_for.contains(&step.source((end, index)).unwrap()), "output {index}");
    }
    let way = tree("SB Air On Way With Shadow");
    let steps: Vec<usize> = (1..=12).map(|index| way.nodes().iter().position(|node| node.label == format!("Step {index}")).unwrap()).collect();
    for pair in steps.windows(2) {
        assert_eq!(way.source((pair[1], 2)), Some((pair[0], start_after)));
    }
}

/// The way to the sun as nodes, from the point on the mesh.
fn way_to_sun() -> (Library, NodeTree) {
    let (mut library, mut ptrs, mut tree) = (Library::default(), PtrAlloc::new(0x1000), NodeTree::default());
    let clouds = clouds().density;
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let position = builder.position_from(0);
    let [to_sun, jitter, turn] = ["To Sun", "Jitter", "Turn"].map(|label| (builder.labelled("ShaderNodeValue", label), 0));
    let view = builder.cloud_view(&clouds, Some(turn), jitter);
    let group = library.over_air_group(builder.ptrs, &clouds);
    library.group_with(&mut builder, group, "Clouds To Sun", [position, to_sun, jitter].map(Operand::from).into_iter().chain(view.operands()));
    library.mark_used(&tree);
    (library, tree)
}

/// At a low sun the way through the layer is many times as long as a cloud. Steps that are longer than a cloud miss it in some samples, and the mean of the
/// sunlight is then too bright (WOR-5077): with 8 steps the air in the shadow of clouds had up to twice the light of the game.
#[test]
fn a_low_sun_does_not_shine_through_small_clouds() {
    // A cloud of 40 km of the game in each 200 km along the equator, and through each comes about a third of the light.
    let (columns, apart) = (2000, 10);
    let cover = |column: usize| f64::from(u8::from(column % apart == 0));
    let field = Picture { size: [columns, 1], texels: (0..columns).map(|column| [0.5, 0.5, cover(column)]).collect() };
    let of_clouds = pictures_of_clouds();
    let pictures: Vec<_> = of_clouds.iter().map(|(label, picture)| (*label, if *label == "Cloud Property" { &field } else { picture })).collect();
    let (library, tree) = way_to_sun();
    let (extinction, density) = (0.05, clouds().density);
    for degrees in [1.0_f64, 6.0] {
        let (up, flat) = degrees.to_radians().sin_cos();
        let sun = [up, flat, 0.0];
        // From the air under the layer.
        let radius = 6362.0;
        let [mut got, mut wanted] = [0.0; 2];
        for index in 0..480 {
            let longitude = f64::from(index % 48) / 48.0 * apart as f64 * TAU / columns as f64;
            let turn = |[x, y, z]: [f64; 3]| [x * longitude.cos() - y * longitude.sin(), x * longitude.sin() + y * longitude.cos(), z];
            let (point, sun) = (turn([radius, 0.0, 0.0]), turn(sun));
            let jitter = (f64::from(index) * 0.618_033_988_75).fract();
            let values = [("To Sun", sun), ("Jitter", [jitter; 3]), ("Turn", [0.0; 3])];
            let reader = Reader { instance: &values, library: Some(&library), ..Reader::of_body(&tree, point, &pictures) };
            got += (-extinction * reader.output((reader.node("Clouds To Sun"), 0))[0]).exp();

            let end = (density.layer[1].powi(2) - (radius * flat).powi(2)).sqrt() - radius * up;
            let steps = 4000;
            let depth: f64 = (0..steps).map(|step| {
                let place = along(point, sun, end * (f64::from(step) + 0.5) / f64::from(steps));
                let at = dot(place, place).sqrt();
                let column = (place[1].atan2(place[0]) / TAU + density.shift).rem_euclid(1.0) * columns as f64 - 0.5;
                let texel = |column: f64| cover((column as usize) % columns);
                let here = texel(column.floor()) * (1.0 - column.fract()) + texel(column.floor() + 1.0) * column.fract();
                if at > density.layer[0] { COVER * here * end / f64::from(steps) } else { 0.0 }
            }).sum();
            wanted += (-extinction * depth).exp();
        }
        assert!((got / wanted - 1.0).abs() < 0.1, "{degrees} degrees: {} times the sunlight", got / wanted);
    }
}

/// As for the steps of the air: with each step that starts on its own Cycles holds the places of all at the same time.
#[test]
fn a_step_to_the_sun_waits_for_the_one_before_it() {
    let (library, _) = way_to_sun();
    let tree = &library.groups().find(|group| group.name() == "SB Clouds Over Air").unwrap().tree;
    let steps: Vec<usize> = (0..tree.nodes().len()).filter(|node| tree.node_ref(*node).label == "Cloud Density").collect();
    assert_eq!(steps.len(), 32);
    for pair in steps.windows(2) {
        assert!(sources(tree, tree.source((pair[1], 0)).unwrap()).contains(&(pair[0], 0)));
    }
}
