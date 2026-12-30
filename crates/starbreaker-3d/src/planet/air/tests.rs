//! The rule of the air against numbers of another program: a numpy copy of the game's shaders that
//! was compared with a frame of the game (WOR-4664). The body is made up.

use super::*;
use crate::planet::{Absorption, GroundBounce, Mie, NightSky, Rayleigh, Shading};

fn atmosphere() -> Atmosphere {
    Atmosphere {
        height: 40.0,
        ground: GroundBounce { reflectance: 0.5, tint: [1.0, 0.8, 0.6] },
        rayleigh: Rayleigh { height_scale: 4.0, beta: [0.004, 0.009, 0.02] },
        mie: Mie { height_scale: 1.5, beta: [0.005, 0.004, 0.003], g: 0.6, ramp_start: 100.0, ramp_distance: 2000.0 },
        absorption: Absorption { layer_height: 6.0, layer_thickness: 8.0, beta: [0.002, 0.001, 0.0005] },
        shading: Shading { sky_boost: 1.5, night_sky_boost: 3.0, inscatter_tint: [1.0, 0.9, 0.8] },
        night_sky: NightSky { brightness: 0.01, tint: [0.2, 0.3, 0.5] },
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
    let Eye { rayleigh, mie } = air.eye(nearest, hits_ground, sun_height, to_sun);
    rayleigh * rayleigh_phase(to_sun) + mie * mie_phase(air.mie_g, to_sun)
}

#[test]
fn the_light_is_that_of_the_shaders() {
    let air = Air::new(&atmosphere(), RADIUS).unwrap();
    assert_light(air.sun_light(1.0), [0.77994, 0.693, 0.50184], "sun 1");
    assert_light(air.sun_light(0.2), [0.322, 0.18751, 0.04323], "sun 0.2");
    assert_eq!(air.sun_light(-0.1), DVec3::ZERO);

    assert_light(air.sky_light(1.0), [0.13996, 0.22185, 0.31448], "sky 1");
    assert_light(air.sky_light(0.2), [0.060144, 0.086957, 0.089296], "sky 0.2");
    assert_light(air.sky_light(-0.1), [0.0031096, 0.0043929, 0.0039017], "sky -0.1");
    // Only the night light, with a part of its own factor.
    assert_light(air.sky_light(-0.6), [0.0002072, 0.00060373, 0.0015664], "sky -0.6");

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
        assert_light(air.eye_through(nearest, hits_ground), through, &what);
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
    let [first, second] = [&small, &large].map(|air| [seen(air, 0.95, true, 0.3, 0.2), seen(air, 1.003, false, 0.1, 0.95), air.sky_light(0.5)]);
    assert!(first.iter().zip(second).all(|(a, b)| a.abs_diff_eq(b, 1e-12)), "{first:?} {second:?}");
}

#[test]
fn a_layer_with_no_thickness_absorbs_nothing() {
    let mut atmosphere = atmosphere();
    atmosphere.absorption.layer_thickness = 0.0;
    let empty = Air::new(&atmosphere, RADIUS).unwrap();
    atmosphere.absorption = Absorption { layer_height: 6.0, layer_thickness: 8.0, beta: [0.0; 3] };
    let clear = Air::new(&atmosphere, RADIUS).unwrap();
    assert_eq!(empty.sun_light(0.7), clear.sun_light(0.7));
    assert!(empty.sun_light(0.7).x > Air::new(&self::atmosphere(), RADIUS).unwrap().sun_light(0.7).x);
}

#[test]
fn a_height_of_zero_is_an_error() {
    let mut atmosphere = atmosphere();
    atmosphere.mie.height_scale = 0.0;
    assert_eq!(Air::new(&atmosphere, RADIUS).err().unwrap(), "Mie.HeightScale of the air is 0");
}
