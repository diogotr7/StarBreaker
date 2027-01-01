//! What a ray gets from the shell of the air, and what the ground still gives by itself.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::planet_air::side_of;
use crate::planet::tests::{assert_near, Picture, Reader, AIR};
use crate::planet_air_inside::tests::{light_at, picture, AIR_INSIDE, RADIUS};
use crate::{has_setting, AirInside, AirInsideLayout, AirShell, Ground, GroundAir, Library, LightInside, PlanetSurface, Sea, SeaLook, Water};

const SUN: [f64; 3] = [PI, 2.0 * PI, 3.0 * PI];
const TOP: f64 = RADIUS * AIR_INSIDE.top;

/// The surface of the output that Cycles or EEVEE draws. Blender takes the output for the engine before the one for all.
pub(crate) fn drawn(tree: &NodeTree, in_cycles: bool) -> SocketRef {
    let outputs: Vec<usize> = (0..tree.nodes().len()).filter(|node| tree.node_ref(*node).idname() == "ShaderNodeOutputMaterial").collect();
    let of = |target: &str| outputs.iter().find(|node| has_setting(tree.node_ref(**node), "target", target)).copied();
    let output = of("CYCLES").filter(|_| in_cycles).or_else(|| of("ALL"));
    tree.source((output.expect("an output"), 0)).expect("a surface")
}

/// The light of the shader, and what it lets through.
pub(crate) fn shaded(reader: &Reader, (node, _): SocketRef) -> [[f64; 3]; 2] {
    let shader = |input: usize| shaded(reader, reader.tree.source((node, input)).unwrap());
    let both = |a: [[f64; 3]; 2], b: [[f64; 3]; 2], [first, second]: [f64; 2]| -> [[f64; 3]; 2] {
        std::array::from_fn(|part| std::array::from_fn(|channel| a[part][channel] * first + b[part][channel] * second))
    };
    match reader.tree.node_ref(node).idname() {
        "ShaderNodeAddShader" => both(shader(0), shader(1), [1.0, 1.0]),
        "ShaderNodeMixShader" => match reader.input(node, 0)[0] {
            // Cycles does not work out the side with no part, and the images of these tests have no answer for it.
            0.0 => shader(1),
            1.0 => shader(2),
            part => both(shader(1), shader(2), [1.0 - part, part]),
        },
        "ShaderNodeEmission" => {
            let strength = reader.input(node, 1)[0];
            [reader.input(node, 0).map(|light| light * strength), [0.0; 3]]
        }
        "ShaderNodeBsdfTransparent" => [[0.0; 3], reader.tree.source((node, 0)).map_or([1.0; 3], |from| reader.output(from))],
        idname => panic!("{idname}"),
    }
}

/// The light of the sky on flat ground at each height of the air, made up.
fn sky_at(radius: f64, sun_height: f64) -> [f64; 3] {
    [0.1 + 0.05 * sun_height, 0.05, 0.2 - 5.0 * (radius - 1.0)]
}

/// The image with it.
pub(crate) fn sky_picture() -> Picture {
    let size @ [columns, lines] = AirInsideLayout::SKY_SIZE;
    let texel = |index: usize| {
        let (radius, sun_height) = AirInsideLayout::new(AIR_INSIDE.top).sky_place([index % columns, index / columns]);
        sky_at(radius, sun_height)
    };
    Picture { size, texels: (0..columns * lines).map(texel).collect() }
}

/// Places with the sun over the horizon, on the ground of the air and high over it, in radii: the radius and the height of the sun. They are
/// texels of the images, so nothing is between two texels.
fn places() -> [(f64, f64); 3] {
    [[100, 63], [100, 40], [80, 12]].map(|texel| AirInsideLayout::new(AIR_INSIDE.top).sky_place(texel))
}

#[derive(Clone, Copy, PartialEq)]
enum Ray {
    Camera,
    /// From a surface to a lamp.
    Shadow,
    /// From a surface, for the light that comes from all around.
    Bounce,
}

/// What a ray gets that starts at `from` and leaves the air at `to`, in units of the scene. The sun is at +Z.
fn leaves(from: [f64; 3], to: [f64; 3], ray: Ray, in_cycles: bool) -> [[f64; 3]; 2] {
    leaves_air(&AIR_INSIDE, from, to, ray, in_cycles)
}

fn leaves_air(air: &AirInside, from: [f64; 3], to: [f64; 3], ray: Ray, in_cycles: bool) -> [[f64; 3]; 2] {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: AIR_INSIDE.top, mie_g: 0.5, sun: SUN };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, Some(air), None);
    let way: [f64; 3] = std::array::from_fn(|axis| to[axis] - from[axis]);
    let length = way.iter().map(|axis| axis * axis).sum::<f64>().sqrt();
    let (inside, sky) = (picture(), sky_picture());
    let mut pictures = vec![("Sun Through Air", &inside), ("Sky Light", &sky)];
    pictures.extend(["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &inside)));
    let reader = Reader {
        incoming: way.map(|axis| -axis / length), ray_length: length, view_distance: length, is_back: true, is_camera_ray: ray == Ray::Camera,
        is_shadow_ray: ray == Ray::Shadow, library: Some(&library), ..Reader::of_body(&tree, to, &pictures)
    };
    shaded(&reader, drawn(&tree, in_cycles))
}

/// The nodes hold 1 / radius with 32 bits, which moves a place on the ground of the air by less than a tenth of a line of the image.
fn assert_light(got: [f64; 3], wanted: [f64; 3]) {
    assert!(got.iter().zip(wanted).all(|(got, wanted)| (got - wanted).abs() < 1e-4), "{got:?}, not {wanted:?}");
}

/// A plant, a rock or a ship gets the light of its place. That is not the light at the ground of the air: a mountain has more sun and a
/// darker sky (WOR-4995).
#[test]
fn a_ray_from_a_place_in_the_air_gets_the_sky_and_the_sun_of_that_place() {
    for (radius, sun_height) in places() {
        let place = [side_of(sun_height), 0.0, sun_height].map(|axis| axis * radius * RADIUS);
        let [red, green, blue] = sky_at(radius, sun_height);
        for to in [[TOP, 0.0, 0.0], [0.6 * TOP, 0.0, 0.8 * TOP], [0.8 * TOP, 0.6 * TOP, 0.0]] {
            let [sky, through] = leaves(place, to, Ray::Bounce, true);
            // Times the sun and over pi: 1, 2 and 3.
            assert_light(sky, [red, 2.0 * green, 3.0 * blue]);
            assert_near(through, [1.0; 3]);
            assert_light(leaves(place, to, Ray::Shadow, true)[1], light_at(LightInside::Mie, radius, sun_height));
        }
    }
}

/// The horizon covers a part of a wide sun for a surface, and the sky keeps its light (WOR-5082). The numbers are those of `ComputeSunDiscFraction`.
#[test]
fn a_wide_sun_is_weaker_on_a_surface() {
    for (radius, sun_height) in places() {
        let place = [side_of(sun_height), 0.0, sun_height].map(|axis| axis * radius * RADIUS);
        let to = [0.6 * TOP, 0.0, 0.8 * TOP];
        for disc in [1.0, 0.05] {
            let air = AirInside { sun_disc: disc, ..AIR_INSIDE };
            let (covers, horizon) = (1.0 / radius, -side_of(1.0 / radius));
            let part = ((sun_height - horizon + covers * disc) / (2.0 * covers * disc)).clamp(0.0, 1.0);
            let part = part * part * (3.0 - 2.0 * part);
            assert!(disc < 1.0 || sun_height > 0.99 || part < 0.999, "{sun_height} {part}");
            // 1 / radius has 32 bits in the nodes, so at the ground the horizon is exact to 3.5e-4, and the edge of the sun turns that into 1.5 / (2 disc) of it.
            let got = leaves_air(&air, place, to, Ray::Shadow, true)[1];
            for (got, full) in got.iter().zip(light_at(LightInside::Mie, radius, sun_height)) {
                assert!((got - full * part).abs() < 1e-4 + full * 3.5e-4 * 0.75 / disc, "{disc}: {got}, not {}", full * part);
            }
            assert_eq!(leaves_air(&air, place, to, Ray::Bounce, true), leaves(place, to, Ray::Bounce, true));
        }
    }
}

/// In EEVEE the ground has the two lights itself, and those of its height too.
#[test]
fn the_ground_of_an_area_has_the_light_of_its_height() {
    let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
    let surface = PlanetSurface { ground, sea: None, reflectance: [0.03; 3], air: GroundAir { inside: Some(AIR_INSIDE), ..AIR } };
    let tree = Library::default().planet_tree(&mut PtrAlloc::new(0x1000), &surface);
    let (inside, sky) = (picture(), sky_picture());
    for (radius, sun_height) in places() {
        let in_shell = [side_of(sun_height), 0.0, sun_height].map(|axis| axis * radius * RADIUS);
        let pictures = [("Sun Through Air", &inside), ("Sky Light", &sky)];
        let reader = Reader { in_shell, ..Reader::of_body(&tree, [radius * RADIUS, 0.0, 0.0], &pictures) };
        assert_light(reader.output((reader.node("Sun Through Air"), 0)), light_at(LightInside::Mie, radius, sun_height));
        assert_light(reader.output((reader.node("Sky Light"), 0)), sky_at(radius, sun_height));
    }
}

/// A ship over the air has the whole sun, and no sky around it.
#[test]
fn a_ray_from_outside_the_air_gets_nothing_on_its_way_out() {
    let (from, to) = ([-1.5 * RADIUS, 0.0, 1.02 * RADIUS], [(TOP * TOP - (1.02 * RADIUS).powi(2)).sqrt(), 0.0, 1.02 * RADIUS]);
    for ray in [Ray::Bounce, Ray::Shadow] {
        let [light, through] = leaves(from, to, ray, true);
        assert_near(light, [0.0; 3]);
        assert_near(through, [1.0; 3]);
    }
}

/// The camera sees the sky as it was. EEVEE has no rays that reach the shell, but its shell must not take light from the sun lamp.
#[test]
fn the_camera_and_eevee_see_the_sky_as_it_was() {
    let (from, to) = ([1.001 * RADIUS, 0.0, 0.0], [TOP, 0.0, 0.0]);
    let [light, through] = leaves(from, to, Ray::Camera, true);
    assert!(light[2] > 0.0 && through[2] < 0.9, "{light:?} {through:?}");
    assert_eq!(leaves(from, to, Ray::Camera, false), [light, through]);
    assert_eq!(leaves(from, to, Ray::Shadow, false), [[0.0; 3], [1.0; 3]]);
}

/// In an area the ground gets the two lights from the shell in Cycles, as all other things. It must not have them a second time.
#[test]
fn the_ground_of_an_area_has_its_own_light_in_eevee_only() {
    let water = Water { shore: [0.1; 3], deep: [0.2; 3], full_depth: 0.1 };
    let sea = Sea { height: "//height.exr", height_size: [4, 2], level: 0.25, look: SeaLook::Water(water) };
    let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
    let tree = |inside| {
        let surface = PlanetSurface { ground, sea: Some(sea), reflectance: [0.03; 3], air: GroundAir { inside, ..AIR } };
        Library::default().planet_tree(&mut PtrAlloc::new(0x1000), &surface)
    };
    // The nodes that the surface of the output reads.
    let reads = |tree: &NodeTree, in_cycles: bool| {
        let (mut nodes, mut open) = (Vec::new(), vec![drawn(tree, in_cycles).0]);
        while let Some(node) = open.pop() {
            if !nodes.contains(&node) {
                nodes.push(node);
                open.extend((0..tree.node_ref(node).inputs().len()).filter_map(|input| Some(tree.source((node, input))?.0)));
            }
        }
        let labels: Vec<String> = nodes.into_iter().map(|node| tree.node_ref(node).label.to_string()).collect();
        ["Sun Through Air", "Sky On Ground", "Air In Front", "Ground And Water"].map(|label| labels.iter().any(|other| other == label))
    };
    let area = tree(Some(AIR_INSIDE));
    assert_eq!([true, false].map(|in_cycles| reads(&area, in_cycles)), [[false, false, true, true], [true; 4]]);
    // The package of a whole body has one output with all.
    let body = tree(None);
    assert_eq!([true, false].map(|in_cycles| reads(&body, in_cycles)), [[true, true, false, true]; 2]);
}
