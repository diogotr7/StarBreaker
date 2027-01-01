//! The rule of the air against numbers of another program: a numpy copy of the game's shaders that
//! was compared with a frame of the game (WOR-4664). The body is made up.

use starbreaker_nodes::AirInsideLayout;

use super::*;
use crate::planet::air_images::image_of_sky;
use crate::planet::images::tests::read;
use crate::planet::{Absorption, GroundBounce, Mie, NightSky, Rayleigh, Shading, SunHalo, ale, tests::volume_clouds};

fn atmosphere() -> Atmosphere {
    Atmosphere {
        height: 40.0,
        ground: GroundBounce { reflectance: 0.5, tint: [1.0, 0.8, 0.6] },
        rayleigh: Rayleigh { height_scale: 4.0, beta: [0.004, 0.009, 0.02] },
        mie: Mie { height_scale: 1.5, beta: [0.005, 0.004, 0.003], g: 0.6, ramp_start: 100.0, ramp_distance: 2000.0 },
        absorption: Absorption { layer_height: 6.0, layer_thickness: 8.0, beta: [0.002, 0.001, 0.0005] },
        shading: Shading { sky_boost: 1.5, night_sky_boost: 3.0, inscatter_tint: [1.0, 0.9, 0.8], sun_radius: 0.0 },
        night_sky: NightSky { brightness: 0.01, tint: [0.2, 0.3, 0.5] },
        solar_irradiance: false,
        new_multiscatter: true,
        extended_light_pass: false,
        sun_by_altitude: None,
        sun_halo: SunHalo { intensity: 0.02, g: 0.97, height_scale: 1.25 },
    }
}

const RADIUS: f64 = 800_000.0;

/// Within 1.5 %, or a millionth of the sun.
fn assert_light(got: DVec3, wanted: [f64; 3], what: &str) {
    let wanted = DVec3::from_array(wanted);
    let near = (got - wanted).abs().cmple(wanted * 0.015 + 1e-6);
    assert!(near.all(), "{what}: {got}, not {wanted}");
}

fn seen(air: &Air, nearest: f64, hits_ground: bool, sun_height: f64, to_sun: f64) -> DVec3 {
    let Eye { rayleigh, mie } = air.eye(1.0, nearest, hits_ground, sun_height, to_sun);
    rayleigh * rayleigh_phase(to_sun) + mie * mie_phase(air.mie_g, to_sun)
}

#[test]
fn the_light_is_that_of_the_shaders() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    assert_light(air.sun_through(1.0, 1.0), [0.77994, 0.693, 0.50184], "sun 1");
    assert_light(air.sun_through(1.0, 0.2), [0.322, 0.18751, 0.04323], "sun 0.2");
    assert_eq!(air.sun_through(1.0, -0.1), DVec3::ZERO);

    assert_light(air.sky_light(1.0, 1.0), [0.13996, 0.22185, 0.31448], "sky 1");
    assert_light(air.sky_light(1.0, 0.2), [0.060144, 0.086957, 0.089296], "sky 0.2");
    assert_light(air.sky_light(1.0, -0.1), [0.0031096, 0.0043929, 0.0039017], "sky -0.1");
    // Only the night light, with a part of its own factor.
    assert_light(air.sky_light(1.0, -0.6), [0.0002072, 0.00060373, 0.0015664], "sky -0.6");

    let eyes = [
        (0.3, true, 0.8, -0.9, [0.018014, 0.033153, 0.054521], [0.77071, 0.68094, 0.48556]),
        (0.95, true, 0.3, 0.2, [0.020476, 0.034145, 0.046109], [0.46529, 0.32331, 0.11993]),
        (0.999, true, 0.05, 0.9, [0.020086, 0.017973, 0.012245], [0.056471, 0.013836, 0.00034291]),
        (1.003, false, 0.1, 0.95, [0.0496, 0.039482, 0.024534], [0.011074, 0.0010814, 1.8665e-06]),
        (1.003, false, -0.1, 0.95, [0.00080374, 0.00046009, 0.00050096], [0.011074, 0.0010814, 1.8665e-06]),
        (1.02, false, 0.5, -0.3, [0.0069951, 0.013825, 0.025881], [0.91979, 0.82863, 0.6586]),
    ];
    for (nearest, hits_ground, sun_height, to_sun, light, through) in eyes {
        let what = format!("{nearest} {sun_height}");
        assert_light(seen(&air, nearest, hits_ground, sun_height, to_sun), light, &what);
        assert_light(air.eye_through(1.0, nearest, hits_ground), through, &what);
    }
}

#[test]
fn the_air_does_not_change_with_the_unit_of_length() {
    let of = |factor: f32| {
        let mut atmosphere = atmosphere();
        for length in [
            &mut atmosphere.height, &mut atmosphere.rayleigh.height_scale, &mut atmosphere.mie.height_scale,
            &mut atmosphere.absorption.layer_height, &mut atmosphere.absorption.layer_thickness,
        ] {
            *length *= factor;
        }
        Air::new(&atmosphere, RADIUS * f64::from(factor)).unwrap()
    };
    let [small, large] = [1.0, 8.0].map(of);
    assert!((small.top - large.top).abs() < 1e-12);
    let [first, second] = [&small, &large].map(|air| [seen(air, 0.95, true, 0.3, 0.2), seen(air, 1.003, false, 0.1, 0.95), air.sky_light(1.0, 0.5)]);
    assert!(first.iter().zip(second).all(|(a, b)| a.abs_diff_eq(b, 1e-12)), "{first:?} {second:?}");
}

#[test]
fn a_layer_with_no_thickness_absorbs_nothing() {
    let mut atmosphere = atmosphere();
    atmosphere.absorption.layer_thickness = 0.0;
    let empty = Air::new(&atmosphere, RADIUS).unwrap();
    atmosphere.absorption = Absorption { layer_height: 6.0, layer_thickness: 8.0, beta: [0.0; 3] };
    let clear = Air::new(&atmosphere, RADIUS).unwrap();
    assert_eq!(empty.sun_through(1.0, 0.7), clear.sun_through(1.0, 0.7));
    assert!(empty.sun_through(1.0, 0.7).x > Air::new(&self::atmosphere(), RADIUS).unwrap().sun_through(1.0, 0.7).x);
}

#[test]
fn a_height_of_zero_is_an_error() {
    let mut atmosphere = atmosphere();
    atmosphere.mie.height_scale = 0.0;
    assert_eq!(Air::new(&atmosphere, RADIUS).err().unwrap(), "Mie.HeightScale of the air is 0");
}

/// The air of `stanton2b` (`atmoParams` of its `.ale`). Its ground is at 294 634 m (`ViewScale` of a GPU frame, WOR-4743), and the
/// ground that you see at 295 000 m. The numbers are those of the numpy copy for this ground.
#[test]
fn the_ground_that_you_see_can_be_over_the_ground_of_the_air() {
    let atmosphere = Atmosphere {
        height: 5.0,
        ground: GroundBounce { reflectance: 0.1, tint: [1.0; 3] },
        rayleigh: Rayleigh { height_scale: 0.5, beta: [0.0006, 0.0007, 0.001] },
        mie: Mie { height_scale: 0.5, beta: [0.014, 0.019, 0.025], g: 0.2, ramp_start: 8.0, ramp_distance: 30.0 },
        absorption: Absorption { layer_height: 0.0, layer_thickness: 0.0, beta: [0.0; 3] },
        shading: Shading { sky_boost: 1.0, night_sky_boost: 2.0, inscatter_tint: [1.0; 3], sun_radius: 0.0 },
        night_sky: NightSky { brightness: 0.009, tint: [0.65, 0.85, 1.0] },
        solar_irradiance: false,
        new_multiscatter: true,
        extended_light_pass: false,
        sun_by_altitude: None,
        sun_halo: SunHalo { intensity: 0.02, g: 0.97, height_scale: 1.25 },
    };
    let (air, ground) = (Air::new(&atmosphere, 294_634.0).unwrap(), 295_000.0 / 294_634.0);
    assert_light(air.sun_through(ground, 1.0), [0.91957, 0.89296, 0.86125], "sun 1");
    assert_light(air.sun_through(ground, 0.3), [0.75959, 0.68988, 0.61275], "sun 0.3");
    assert_light(air.sky_light(ground, 0.7), [0.048051, 0.063464, 0.081437], "sky 0.7");
    assert_light(air.sky_light(ground, 0.2), [0.034631, 0.043702, 0.053039], "sky 0.2");
    for (nearest, hits_ground, sun_height, to_sun, light, through) in [
        (0.3, true, 0.8, -0.7, [0.0059419, 0.0081175, 0.010883], [0.91587, 0.88813, 0.8551]),
        (0.99, true, 0.3, 0.2, [0.027258, 0.03424, 0.041356], [0.59062, 0.49119, 0.39141]),
        (1.004, false, 0.2, 0.5, [0.057355, 0.067441, 0.075686], [0.36521, 0.25669, 0.16625]),
    ] {
        let Eye { rayleigh, mie } = air.eye(ground, nearest, hits_ground, sun_height, to_sun);
        assert_light(rayleigh * rayleigh_phase(to_sun) + mie * mie_phase(air.mie_g, to_sun), light, &format!("light at {nearest}"));
        assert_light(air.eye_through(ground, nearest, hits_ground), through, &format!("through at {nearest}"));
    }
}

/// The air down to the clouds and the air below them make the whole.
#[test]
fn a_floor_cuts_the_air_in_two() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    let (floor, to_sun) = (1.01, 0.3);
    // Straight down with the sun at `to_sun` from the line: `sun_height` is the same all the way.
    let front = air.eye_through(floor, 0.0, true);
    let below = air.through(air.depth(&air.ray(1.0, 1.0, 0.0, 0.0)) - air.depth(&air.ray(floor, 1.0, 0.0, 0.0)));
    assert_light(front * below, air.eye_through(1.0, 0.0, true).to_array(), "through");
    let [near, whole] = [floor, 1.0].map(|floor| air.eye(floor, 0.0, true, -to_sun, to_sun).rayleigh);
    assert!(near.cmpgt(DVec3::ZERO).all() && near.cmplt(whole).all(), "{near} {whole}");
    // A line that only touches the clouds goes through the same air on the other side of them.
    assert_light(air.eye_through(floor, floor, true).powf(2.0), air.eye_through(1.0, floor, false).to_array(), "at the edge");
}

#[test]
fn a_cloud_has_the_sun_of_its_height() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    let [sun, even] = air.cloud_light(1.0, 0.5);
    assert_light(sun, air.sun_through(1.0, 0.5).to_array(), "at the ground");
    assert!(even.cmpgt(DVec3::ZERO).all());
    assert!(air.cloud_light(1.01, 0.5)[0].cmpgt(sun).all());
    // Over the ground the sun sets later.
    assert_eq!(air.cloud_light(1.0, -0.05)[0], DVec3::ZERO);
    assert!(air.cloud_light(1.01, -0.05)[0].x > 0.0);
}

/// The horizon covers a part of a wide sun on a surface only (WOR-5082). At `SunAngularRadius` 1 and the ground the part is the smooth step of 0.5 + sine / 2.
#[test]
fn a_wide_sun_is_weaker_on_a_surface_only() {
    let [hard, narrow, wide] = [0.0, 0.05, 1.0].map(|sun_radius| {
        let mut atmosphere = atmosphere();
        atmosphere.shading.sun_radius = sun_radius;
        Air::new(&atmosphere, RADIUS).unwrap()
    });
    for (sun_height, part) in [(0.1, 0.57475), (0.5, 0.84375), (0.8, 0.972), (1.0, 1.0)] {
        let sun = hard.sun_light(1.0, sun_height);
        assert_eq!(hard.sun_on_surface(1.0, sun_height), sun);
        assert!(narrow.sun_on_surface(1.0, sun_height).abs_diff_eq(sun, 1e-12));
        assert!(wide.sun_on_surface(1.0, sun_height).abs_diff_eq(sun * part, 1e-7), "{sun_height}");
        assert_eq!(wide.sun_light(1.0, sun_height), sun);
        assert_eq!(wide.sky_light(1.0, sun_height), hard.sky_light(1.0, sun_height));
    }
}

/// The clouds of `planet::tests` in the made-up air. The numbers are those of a copy of the shader with 8192 rays (WOR-4803). They are
/// at samples of the table of the game, which has 32 heights and 64 suns.
#[test]
fn clouds_change_the_light_that_the_air_scatters_many_times() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    let part = ale::volume_clouds(volume_clouds()).unwrap().unwrap();
    let layer = CloudedLayer::new([part.general.bottom, part.general.top], &part.scattering, &part.in_air, RADIUS).unwrap();
    // Under the clouds, in them and over them. With no clouds the first is [0.0606, 0.0632, 0.0710].
    for (level, sun, wanted) in [
        (6.0, 55.0, [0.006443, 0.006978, 0.008488]),
        (9.0, 50.0, [0.013129, 0.014486, 0.015044]),
        (14.0, 57.0, [0.020721, 0.020119, 0.020333]),
        (24.0, 45.0, [0.011643, 0.012261, 0.013587]),
        (28.0, 60.0, [0.017826, 0.018094, 0.018975]),
    ] {
        let radius = (1.0 + (level / 31.0 * air.horizon).powi(2)).sqrt();
        let got = air.many_under_clouds(&layer, radius, 2.0 * sun / 63.0 - 1.0);
        // The rays go by chance: with 1024 of them the copy itself is up to 2.3 % off here.
        let near = (got - DVec3::from_array(wanted)).abs().cmple(DVec3::from_array(wanted) * 0.03);
        assert!(near.all(), "{level} {sun}: {got}, not {wanted:?}");
    }
}

/// The game makes the light of the sky on the ground from the table with no clouds.
#[test]
fn clouds_in_the_air_do_not_change_the_light_of_the_sky_on_the_ground() {
    let clear = Air::new(&atmosphere(), RADIUS).unwrap();
    let mut clouded = Air::new(&atmosphere(), RADIUS).unwrap();
    clouded.clouded = Some(Table::fill([2, 2], |_| DVec3::ZERO));
    assert_eq!(clouded.sky_light(1.0, 0.5), clear.sky_light(1.0, 0.5));
    assert_eq!(clouded.cloud_light(1.0, 0.5), [clear.cloud_light(1.0, 0.5)[0], DVec3::ZERO]);
    assert!(clouded.eye(1.0, 0.95, true, 0.3, 0.2).rayleigh.cmplt(clear.eye(1.0, 0.95, true, 0.3, 0.2).rayleigh).all());
}

/// `UseSolarIrradiance` gives each light that comes from the sun its colour, and not the light of the night.
#[test]
fn the_sunlight_in_the_air_can_have_the_colour_of_the_sun() {
    for new_multiscatter in [true, false] {
        the_sunlight_has_its_colour_by(new_multiscatter);
    }
}

fn the_sunlight_has_its_colour_by(new_multiscatter: bool) {
    let of = |solar_irradiance: bool, night: f32| {
        let mut atmosphere = Atmosphere { solar_irradiance, new_multiscatter, ..atmosphere() };
        atmosphere.night_sky.brightness = night;
        Air::new(&atmosphere, RADIUS).unwrap()
    };
    let part = ale::volume_clouds(volume_clouds()).unwrap().unwrap();
    let layer = CloudedLayer::new([part.general.bottom, part.general.top], &part.scattering, &part.in_air, RADIUS).unwrap();
    let lights = |air: &Air, sun_height: f64| {
        let Eye { rayleigh, mie } = air.eye(1.0, 0.95, true, sun_height, 0.2);
        let inside = [LightInside::Rayleigh, LightInside::Mie, LightInside::Many].map(|light| air.light_inside(light, 1.01, sun_height));
        let clouded = air.many_under_clouds(&layer, 1.01, sun_height);
        let outside = [air.sun_light(1.0, sun_height), air.sky_light(1.0, sun_height), rayleigh, mie, air.cloud_light(1.01, sun_height)[1], clouded];
        outside.into_iter().chain(inside).collect::<Vec<_>>()
    };
    let assert_same = |got: Vec<DVec3>, wanted: Vec<DVec3>| {
        for (index, (got, wanted)) in got.into_iter().zip(wanted).enumerate() {
            assert!(got.abs_diff_eq(wanted, 1e-12), "light {index}: {got}, not {wanted}");
        }
    };

    // `SolarIrradiance` in a GPU frame of `stanton2`.
    let color = DVec3::new(0.98267, 1.2336, 1.27465);
    let [white, colored] = [false, true].map(|switch| of(switch, 0.0));
    assert_eq!(white.sun_color, DVec3::ONE);
    assert!(colored.sun_color.abs_diff_eq(color, 1e-5), "{}", colored.sun_color);
    let by_day = lights(&white, 0.5);
    assert!(by_day.iter().all(|light| light.cmpgt(DVec3::ZERO).all()), "{by_day:?}");
    assert_same(lights(&colored, 0.5), by_day.into_iter().map(|light| light * colored.sun_color).collect());

    // With the sun on the other side of the body only the night light is left.
    let [white, colored] = [false, true].map(|switch| of(switch, 0.01));
    let at_night = lights(&white, -1.0);
    assert!(at_night[1].cmpgt(DVec3::ZERO).all(), "{at_night:?}");
    assert_same(lights(&colored, -1.0), at_night);
    // The clouds need the part that the air lets through as it is.
    assert_eq!(colored.cloud_light(1.01, 0.5)[0], white.cloud_light(1.01, 0.5)[0]);
}

/// The older rule of the game, with a ground that gives back 5 times the light that it gets and haze that scatters far forward. The numbers
/// are fine sums of a numpy copy of the shaders. On `stanton2` those are within 1 % of the bound `MultiScatteringTex` and 3 % of the bound
/// `IrradianceTex` of a GPU frame, as a mean over the day side (WOR-4881).
#[test]
fn the_older_rule_adds_four_orders() {
    let mut atmosphere = Atmosphere { new_multiscatter: false, ..atmosphere() };
    atmosphere.ground.reflectance = 5.0;
    atmosphere.mie.g = 0.8;
    let air = Air::new(&atmosphere, RADIUS).unwrap();
    // Without the factors of the light of the sky on the ground: the tint, and the day and the night.
    let sky = |sun_height: f64| air.sky_light(1.0, sun_height) / air.tint / (1.5 + 1.5 * (-sun_height).clamp(0.0, 1.0));
    let mut off = Vec::new();
    let mut check = |got: DVec3, wanted: [f64; 3], what: String| {
        let ratio = got / DVec3::from_array(wanted);
        if (ratio - 1.0).abs().max_element() > 0.02 {
            off.push(format!("{what}: {got} is {ratio} of {wanted:?}"));
        }
    };
    for (sun, on_ground, many) in [
        (-0.25, [0.000154, 0.0004, 0.00071], [[3.908244e-05, 8.476719e-05, 1.270211e-04], [6.347787e-05, 1.343427e-04, 2.176967e-04], [0.000125, 0.000209, 0.000278]]),
        (0.0625, [0.039077, 0.051831, 0.043311], [[0.010161, 0.010643, 0.007398], [0.015309, 0.01692, 0.012956], [0.010122, 0.014087, 0.015671]]),
        (0.25, [0.140529, 0.182772, 0.154437], [[0.036066, 0.039754, 0.028264], [0.050301, 0.056092, 0.045288], [0.029512, 0.035974, 0.034142]]),
        (0.625, [0.375518, 0.522794, 0.501547], [[0.089454, 0.111134, 0.094683], [0.135538, 0.154756, 0.132651], [0.080919, 0.094101, 0.079312]]),
        (1.0, [0.60655, 0.876549, 0.902703], [[0.142447, 0.184283, 0.170087], [0.223456, 0.258164, 0.228947], [0.134378, 0.156116, 0.129874]]),
    ] {
        check(sky(sun), on_ground, format!("sky {sun}"));
        for (level, wanted) in [0.0, 4.0 / 16.0, 10.0 / 16.0].into_iter().zip(many) {
            let radius = (1.0 + (level * air.horizon).powi(2)).sqrt();
            check(air.cloud_light(radius, sun)[1], wanted, format!("many {level} {sun}"));
        }
    }
    assert!(off.is_empty(), "{off:#?}");
}

/// Each row of the image of the sky is a height of the air. The lowest one is the ground of the air (WOR-4995).
#[test]
fn the_image_of_the_sky_has_the_light_of_each_height() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    let image = read(image_of_sky(&air).unwrap());
    let light = |texel: [usize; 2]| {
        let (radius, sun_height) = AirInsideLayout::new(air.top).sky_place(texel);
        let first = 3 * (texel[1] * AirInsideLayout::SKY_SIZE[0] + texel[0]);
        let got = rgb(std::array::from_fn(|channel| image[first + channel]));
        assert!(got.abs_diff_eq(air.sky_light(radius, sun_height), 1e-6), "{texel:?}: {got}");
        (radius, got)
    };
    // The same column has the sun lower at a height, by the dip of the horizon.
    let [ground, high] = [63, 30].map(|line| light([110, line]));
    assert_eq!(ground.0, 1.0);
    assert!(high.0 > 1.01 && high.1.cmplt(ground.1).all(), "{ground:?} {high:?}");
}

/// The height is scaled with the body, and the tint is that of the air. A body can have no glow.
#[test]
fn the_glow_of_the_sun_is_that_of_the_data() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    let halo = SunHalo { intensity: 0.5, g: 0.75, height_scale: 2.0 };
    let glow = |halo: &SunHalo| air.sun_glow(halo, RADIUS, 0.016, DVec3::splat(3.0));
    let wanted = SunGlow { amount: 0.5, scale: 0.0025, g: 0.75, disc: 0.016, sun: [3.0; 3], tint: air.tint.into() };
    assert_eq!(glow(&halo), Ok(Some(wanted)));
    assert_eq!(glow(&SunHalo { intensity: 0.0, ..halo }), Ok(None));
    for broken in [SunHalo { height_scale: 0.0, ..halo }, SunHalo { g: 1.0, ..halo }, SunHalo { intensity: -1.0, ..halo }] {
        assert!(glow(&broken).unwrap_err().contains("SunDisc"));
    }
}
