//! The nodes of the clouds against numbers of a separate Python copy of the rule.

use starbreaker_blend::node_tree::NodeTree;

use super::*;
use crate::has_setting;
use crate::planet::tests::{assert_near, Picture, Reader, AIR};

/// The body has the radius 100 and the shell 120: the clouds are at 101, and their light comes from 102.
const SHELL: f64 = 120.0;
const PHASES: CloudPhases = CloudPhases {
    forward: 0.8, backward: -0.3, preferred: 0.5, octaves: 3, attenuation: 0.5, contribution: 0.6, eccentricity: 0.7, air_octaves: true, forward_through: [0.7, 0.8, 0.9],
};

fn shell(phases: CloudPhases, tint: Option<&str>) -> CloudShell<'_> {
    let air = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: 102.0, top: 1.1, mie_g: 0.5, sun: [2.0, 3.0, 4.0] };
    CloudShell {
        layer: "//layer.exr", tint, air, radius: 101.0, thickness: 0.01, scatter: [0.9, 0.8, 0.7], extinction: [1.0, 0.9, 0.8], light_tint: [1.0, 0.5, 0.9],
        sun_color: [1.0; 3], phases, sun_shell: AIR.shell, sun_axes: AIR.sun_axes, controls: CloudControls { object: 0xD1, volume: "clouds_3d", space: "clouds_3d_space", time: None }, air_gives_shadow: false,
    }
}

fn tree(phases: CloudPhases, tint: Option<&str>) -> NodeTree {
    tree_of(&shell(phases, tint))
}

fn tree_of(shell: &CloudShell) -> NodeTree {
    Library::default().cloud_tree(&mut PtrAlloc::new(0x1000), shell)
}

/// The colour of the emission with its strength, and that of the transparent node.
fn seen(reader: &Reader) -> [[f64; 3]; 2] {
    let at = |idname: &str| reader.tree.nodes().iter().position(|node| node.idname() == idname).unwrap();
    let strength = reader.input(at("ShaderNodeEmission"), 1)[0];
    [reader.input(at("ShaderNodeEmission"), 0).map(|channel| channel * strength), reader.input(at("ShaderNodeBsdfTransparent"), 0)]
}

/// The sun has the direction `sun`. The sight is straight down on the shell at `point`.
fn reader<'a>(tree: &'a NodeTree, point: [f64; 3], sun: [f64; 3], pictures: &'a [(&'a str, &'a Picture)]) -> Reader<'a> {
    Reader { in_shell: [0.0, 0.0, 5.0], incoming: point, sun, ..Reader::of_body(tree, point.map(|axis| axis * SHELL), pictures) }
}

const THROUGH: [f64; 3] = [0.100_258_843_7, 0.122_456_428_3, 0.149_568_619_2];

#[test]
fn the_light_is_that_of_the_rule() {
    let [layer, none, through, sunlight, even] = [[2.0, 0.3, 0.5], [0.0; 3], [1.0, 0.8, 0.6], [0.9, 0.8, 0.7], [0.05, 0.06, 0.07]].map(Picture::one);
    let pictures = [
        ("Cloud Layer", &layer), ("Air Rayleigh", &none), ("Air Mie", &none), ("Air Through", &through), ("Sun On Clouds", &sunlight), ("Even Light On Clouds", &even),
    ];
    let aside = [0.75f64.sqrt(), 0.0, 0.5];
    for (sun, phases, light) in [
        ([0.0, 0.0, 1.0], PHASES, [0.220_408_029, 0.119_838_938, 0.195_556_374]),
        (aside, PHASES, [0.132_954_828, 0.074_857_721, 0.125_826_014]),
        // All octaves have the same depth, as on microTech.
        (aside, CloudPhases { attenuation: 1.0, ..PHASES }, [0.104_473_388, 0.057_923_724, 0.096_251_558]),
        (aside, CloudPhases { air_octaves: false, ..PHASES }, [0.124_882_674, 0.065_948_103, 0.104_307_765]),
        // Half of the forward part goes into the backward part.
        (aside, CloudPhases { preferred: 0.25, octaves: 2, ..PHASES }, [0.076_770_589, 0.045_232_384, 0.079_299_175]),
    ] {
        let tree = tree(phases, None);
        let [got, got_through] = seen(&reader(&tree, [0.0, 0.0, 1.0], sun, &pictures));
        assert_near(got, light);
        assert_near(got_through, THROUGH);
    }
    // The tint colours only the light.
    let tree = tree(PHASES, Some("//tint.exr"));
    let tint = Picture::one([0.5, 1.0, 0.0]);
    let pictures = [pictures.as_slice(), &[("Cloud Tint", &tint)]].concat();
    let [got, got_through] = seen(&reader(&tree, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], &pictures));
    assert_near(got, [0.110_204_015, 0.119_838_938, 0.0]);
    assert_near(got_through, THROUGH);
}

/// The colour of the sun is a factor on the octaves, not in their powers of what the air lets through, and the even light has it already.
#[test]
fn the_colour_of_the_sun_is_on_the_sunlight_only() {
    let sun_color = [0.5, 1.25, 1.5];
    let [white, colored] = [[1.0; 3], sun_color].map(|sun_color| tree_of(&CloudShell { sun_color, ..shell(PHASES, None) }));
    let [layer, none, through, sunlight, even] = [[2.0, 0.3, 0.5], [0.0; 3], [1.0, 0.8, 0.6], [0.9, 0.8, 0.7], [0.05, 0.06, 0.07]].map(Picture::one);
    let light = |tree: &NodeTree, sunlight: &Picture, even: &Picture| {
        let pictures = [
            ("Cloud Layer", &layer), ("Air Rayleigh", &none), ("Air Mie", &none), ("Air Through", &through), ("Sun On Clouds", sunlight), ("Even Light On Clouds", even),
        ];
        seen(&reader(tree, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], &pictures))[0]
    };
    let [direct, scattered] = [light(&white, &sunlight, &none), light(&white, &none, &even)];
    assert!(direct.iter().chain(&scattered).all(|light| *light > 0.0));
    assert_near(light(&colored, &sunlight, &even), std::array::from_fn(|channel| direct[channel] * sun_color[channel] + scattered[channel]));
}

/// Where there is no cloud the shell shows nothing; the clouds hide the air behind them and keep that in front.
#[test]
fn the_air_in_front_belongs_to_the_clouds() {
    let tree = tree(PHASES, None);
    let [air, none, dark] = [[1.0; 3], [0.0; 3], [0.0; 3]].map(Picture::one);
    // By day the Rayleigh phase is 3 / 8 pi for a sun straight above, and the sun is 2, 3 and 4.
    let front = [2.0, 3.0, 4.0].map(|sun| sun * 3.0 / (8.0 * PI));
    for (layer, hidden) in [([2.0, 0.3, 0.5], THROUGH.map(|through| 1.0 - through)), ([0.0, 0.0, 0.7], [0.0; 3])] {
        let layer = Picture::one(layer);
        let pictures = [
            ("Cloud Layer", &layer), ("Air Rayleigh", &air), ("Air Mie", &none), ("Air Through", &air), ("Sun On Clouds", &dark), ("Even Light On Clouds", &dark),
        ];
        let [light, through] = seen(&reader(&tree, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], &pictures));
        assert_near(light, std::array::from_fn(|channel| hidden[channel] * front[channel]));
        assert_near(through, hidden.map(|hidden| 1.0 - hidden));
    }
}

/// A slanted line crosses the clouds at two places. The outer side of the shell has the near one, and the inner side the
/// far one, for the shadow.
#[test]
fn each_side_has_its_own_place_on_the_map() {
    let tree = tree(PHASES, None);
    // A ray to the sun has the largest extinction for each colour, and no absorption at the edge.
    let layer = Picture::one([0.5, 0.3, 1.0]);
    let pictures = [("Cloud Layer", &layer)];
    // A line along -Y that passes the centre at 60.6 on the +X side, 0.6 radii of the clouds.
    let across = 60.6;
    let half = (SHELL * SHELL - across * across).sqrt();
    let way = 2.01 / ((0.64f64 + 0.0201).sqrt() + 0.8);
    let to_viewer = [1.0, 0.9, 0.8].map(|extinction: f64| (-(0.5 * extinction + 0.3) * way).exp());
    let to_sun = [(-0.5 * way).exp(); 3];
    for (y, is_back, is_shadow_ray, u, through) in [
        // `u` is 0.5 + atan2(-y, -x) / 2 pi: the near place is at y = 0.8, the far one at -0.8.
        (half, false, false, 0.5 - 126.869_898 / 360.0, to_viewer),
        (-half, true, false, 0.5 + 126.869_898 / 360.0, [1.0; 3]),
        (-half, true, true, 0.5 + 126.869_898 / 360.0, to_sun),
    ] {
        let reader = Reader { incoming: [0.0, 1.0, 0.0], is_back, is_shadow_ray, ..reader(&tree, [across / SHELL, y / SHELL, 0.0], [0.0, 0.0, 1.0], &pictures) };
        let [got_u, got_v, _] = reader.input(reader.node("Cloud Layer"), 0);
        assert_near([got_u, got_v], [u, 0.5]);
        assert_near(reader.output((reader.node("Seen Through Clouds"), 0)), through);
    }
    // A line that passes the clouds, on both sides of the shell.
    for (y, is_back) in [(1.0, false), (-1.0, true)] {
        let point = [101.5 / SHELL, y * (1.0 - (101.5f64 / SHELL).powi(2)).sqrt(), 0.0];
        let reader = Reader { incoming: [0.0, 1.0, 0.0], is_back, is_shadow_ray: is_back, ..reader(&tree, point, [0.0, 0.0, 1.0], &pictures) };
        assert_near(reader.output((reader.node("Seen Through Clouds"), 0)), [1.0; 3]);
    }
}

/// The cloud time turns the map, and the camera sees the volume in place of the layer only if the user wants that.
#[test]
fn the_time_turns_the_layer_and_the_volume_hides_it() {
    let moving = CloudShell { controls: CloudControls { object: 0xD1, volume: "clouds_3d", space: "clouds_3d_space", time: Some(("cloud_time", -0.001)) }, ..shell(PHASES, None) };
    let (still, moving) = (tree(PHASES, None), tree_of(&moving));
    let u = |reader: &Reader| reader.input(reader.node("Cloud Layer"), 0)[0];
    let point = [0.6, 0.0, 0.8];
    let values = [("Turn Of Clouds", [-0.1; 3]), ("Clouds As Volume", [1.0; 3])];
    let turned = Reader { instance: &values, ..reader(&moving, point, [0.0, 0.0, 1.0], &[]) };
    assert_near([u(&turned)], [u(&reader(&still, point, [0.0, 0.0, 1.0], &[])) - 0.1]);

    let drivers: Vec<_> = moving.drivers().map(|(_, expression, variables)| (expression.to_string(), variables[0].object, variables[0].data_path.clone())).collect();
    assert_eq!(drivers, [
        ("value * -0.00100000000000000".into(), Some(0xD1), "[\"cloud_time\"]".into()), ("value".into(), Some(0xD1), "[\"clouds_3d_space\"]".to_string()),
    ]);
    for (is_camera_ray, volume, hidden) in [(true, 1.0, 1.0), (true, 0.0, 0.0), (false, 1.0, 0.0)] {
        let values = [("Clouds As Volume", [volume; 3])];
        let reader = Reader { instance: &values, is_camera_ray, ..reader(&moving, point, [0.0, 0.0, 1.0], &[]) };
        assert_near([reader.output((reader.node("Volume Shows Instead"), 0))[0]], [hidden]);
    }
}

/// The shell of the air shades what is in the air, so there the layer must not do it a second time. All else keeps the shadow of the layer (WOR-5082).
#[test]
fn the_layer_lets_rays_from_the_air_through_if_the_air_shades_them() {
    let trees = [true, false].map(|air_gives_shadow| tree_of(&CloudShell { air_gives_shadow, ..shell(PHASES, None) }));
    // The air ends at 112.2 and the ray at the shell, at 120. The unit of `ray_length` is that of the scene.
    for (air_gives_shadow, is_shadow_ray, volume, ray_length, hidden) in [
        (true, true, 1.0, 19.0, 1.0), (true, true, 1.0, 8.0, 1.0), (true, true, 1.0, 7.0, 0.0), (true, true, 0.0, 19.0, 0.0), (true, false, 1.0, 19.0, 0.0), (false, true, 1.0, 19.0, 0.0),
    ] {
        let values = [("Clouds As Volume", [volume; 3])];
        let tree = &trees[usize::from(!air_gives_shadow)];
        // From below straight up to the sun.
        let reader = Reader { incoming: [0.0, 0.0, -1.0], is_back: true, is_camera_ray: false, is_shadow_ray, ray_length, instance: &values, ..reader(tree, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], &[]) };
        let (mix, _) = tree.source((tree.nodes().iter().position(|node| has_setting(node, "target", "CYCLES")).unwrap(), 0)).unwrap();
        assert_near([reader.input(mix, 0)[0]], [hidden]);
    }
}
