//! The rule and the flat layer of the clouds against numbers of a separate Python copy of the rule. The body is made up.

use glam::DMat3;

use super::*;
use crate::planet::cloud_volume::Volume;
use crate::planet::clouds::VolumeClouds;
use crate::planet::tests::volume_clouds;
use crate::planet::{CloudNoise, CloudWind, ale};

const LAYER: [f64; 2] = [GAME_RADIUS * 1.01, GAME_RADIUS * 1.03];

fn clouds() -> VolumeClouds {
    let part = ale::volume_clouds(volume_clouds()).unwrap().unwrap();
    let noise = |range| CloudNoise { path: String::new(), range, level_bias: -1.0 };
    let mut clouds = VolumeClouds {
        heights: [part.general.bottom, part.general.top], property_map: String::new(), u_offset: 0.0, type_map: String::new(), tint_gradient: None, dynamic: true,
        stencil: None, type_offset: None, shape_noise: noise([0.1, 1.1]), erosion_noise: noise([0.0, 1.0]), scattering: part.scattering, shape: part.shape, in_air: part.in_air, sun_map: part.sun_map,
        wind: CloudWind { speed: part.animation.wind_speed, noise_ratio: part.animation.noise_ratio },
    };
    clouds.scattering.scatter = Some([0.05, 0.04, 0.03]);
    clouds
}

fn map(size: [usize; 2], texels: &[[f32; 4]], repeats: bool) -> Map {
    Map { size, texels: texels.to_vec(), repeats }
}

#[test]
fn the_game_copy_has_the_mean_of_each_pair_of_rows() {
    let size = [2048, 2048];
    let value = |column: usize, row: usize| [column as f32 / 2048.0, row as f32 / 2048.0, (row % 2) as f32, 1.0];
    let copy = Map { size, texels: (0..size[0] * size[1]).map(|index| value(index % size[0], index / size[0])).collect(), repeats: true }.game_copy();
    assert_eq!((copy.size, copy.texels.len()), ([2048, 1024], 2048 * 1024));
    for [column, row] in [[0, 0], [2047, 0], [5, 511], [2047, 1023]] {
        let texel = copy.texels[row * 2048 + column];
        assert_eq!(texel, [column as f32 / 2048.0, (2 * row) as f32 / 2048.0 + 0.5 / 2048.0, 0.5, 1.0], "{column} {row}");
    }
}

#[test]
fn a_small_property_map_stays_as_it_is() {
    let texels: Vec<_> = (0..1024 * 1024).map(|index| [index as f32; 4]).collect();
    let copy = Map { size: [1024, 1024], texels: texels.clone(), repeats: true }.game_copy();
    assert!(copy.size == [1024, 1024] && copy.texels == texels);
}

/// Two halves with other clouds. The stencil takes a fifth of the cover, and the noise is even.
fn rule(clouds: &VolumeClouds) -> CloudRule<'_> {
    CloudRule {
        clouds,
        property: map([2, 1], &[[0.25, 0.2, 1.0, 1.0], [0.75, 0.8, 0.9, 1.0]], true),
        types: map([2, 2], &[[0.9, 0.5, 0.0, 1.0], [0.8, 0.2, 1.0, 0.6], [0.6, 0.8, 0.5, 0.4], [0.9, 0.6, 0.0, 0.2]], false),
        stencil: Some(map([1, 1], &[[0.8; 4]], true)),
        type_offset: None,
        shape_noise: Volume::even([0.6, 0.4]),
        erosion_noise: Volume::even([0.3; 2]),
        layer: LAYER,
        levels: [0.0; 2],
        local_length: 7.0,
        drift: 0.0,
        lean: 0.0,
    }
}

fn near(got: f64, wanted: f64) {
    assert!((got - wanted).abs() < 2e-5, "{got}, not {wanted}");
}

#[test]
fn the_layer_has_the_sums_and_the_heights_of_the_rule() {
    let clouds = clouds();
    let rule = rule(&clouds);
    // At 0.3 of the way down.
    for (u, wanted) in [(0.25, [0.040_725, 0.859_159]), (0.75, [0.009_522, 0.363_330])] {
        let got = rule.density(&rule.place([u, 0.5]), DVec3::Z, LAYER[1] - 0.3 * (LAYER[1] - LAYER[0]));
        near(got[0], wanted[0]);
        near(got[1], wanted[1]);
    }
    let map = CloudMap::of(&rule, None).unwrap();
    assert_eq!((map.size, map.tints.is_none()), ([2, 1], true));
    for (got, wanted) in map.sums.iter().zip([[4.865_696, 0.332_465, 0.988_998], [0.604_570, 0.396_281, 0.389_592]]) {
        got.iter().zip(wanted).for_each(|(got, wanted)| near(f64::from(*got), wanted));
    }
    near(map.radius, 1.026_997_8);
    near(map.seen_radius, 1.026_967_3);
    near(map.cover(0.05), (0.437_717 + 0.347_216) / 2.0);
    map.forward_through.into_iter().zip([0.913_304, 0.919_144, 0.925_046]).for_each(|(got, wanted)| near(got, wanted));
}

/// `BetaEx` and `BetaExShadow` in GPU frames of `stanton2`, which has no `Albedo` in its file, and `stanton1` (WOR-4761).
#[test]
fn the_extinctions_are_those_that_the_game_binds() {
    for (scatter, albedo, view, sun) in [
        ([0.3, 0.9, 0.9], None, [0.333_333, 1.0, 1.0], 1.0),
        ([0.6, 0.7, 0.8], Some(0.9), [0.666_667, 0.777_778, 0.888_889], 0.888_889),
    ] {
        let mut scattering = clouds().scattering;
        (scattering.scatter, scattering.albedo) = (Some(scatter), albedo);
        let [_, extinction] = scattering.coefficients().unwrap();
        extinction.to_array().into_iter().zip(view).for_each(|(got, wanted)| near(got, wanted));
        near(extinction_to_sun(extinction.to_array()), sun);
    }
}

/// No cloud lets all the light of the sky through, whatever the type map has there.
#[test]
fn a_place_with_no_cloud_has_no_occlusion() {
    let clouds = clouds();
    let rule = CloudRule { stencil: Some(map([1, 1], &[[0.0; 4]], true)), ..rule(&clouds) };
    assert_eq!(rule.density(&rule.place([0.75, 0.5]), DVec3::Z, LAYER[0]), [0.0, 1.0]);
}

#[test]
fn a_shift_moves_only_the_property_map_and_the_type_offset_changes_the_type() {
    let mut clouds = clouds();
    clouds.u_offset = 0.5;
    let halves = map([2, 1], &[[1.0; 4], [0.5; 4]], true);
    let rule = CloudRule { stencil: Some(halves), type_offset: Some(map([1, 1], &[[0.125; 4]], true)), ..rule(&clouds) };
    let place = rule.place([0.25, 0.5]);
    near(place.kind, 0.875);
    near(place.tint, 0.8);
    near(place.cover, 0.9);
    // Without the newer shape the cover does not count.
    let mut old = clouds.clone();
    old.shape.improved = false;
    let rule = CloudRule { clouds: &old, ..rule };
    assert_eq!(rule.place([0.75, 0.5]).cover, 1.0);
}

/// What the game binds in GPU frames: `g_Time`, `GlobalPropertyMapUOffset` and the first two numbers of `RotZWindNoise2`, the turn
/// of the shape noise (WOR-4645, WOR-4761, WOR-4772). That turn has the shift of the file in it.
#[test]
fn the_wind_gives_the_shifts_that_the_game_binds() {
    let stanton4 = (0.0_f32, 12.0, 0.4_f32);
    let stanton1 = (0.3, 15.0, 0.3);
    for ((u_offset, top, noise_ratio), time, shift, [cosine, sine]) in [
        (stanton4, 286.737_335, -0.000_375_787_728, [0.999_999_583, 0.000_944_457_541]),
        (stanton4, 274.356_537, -0.000_359_561_905, [0.999_999_583, 0.000_903_677_603]),
        (stanton4, 573.732_483, -0.000_751_913_292, [0.999_998_212, 0.001_889_763_17]),
        (stanton1, 359.719_818, 0.299_529_97, [-0.308_174_312, -0.951_329_887]),
        (stanton1, 324.055_084, 0.299_576_581, [-0.308_258_027, -0.951_302_767]),
    ] {
        let mut clouds = clouds();
        (clouds.u_offset, clouds.heights[1], clouds.wind) = (u_offset, top, CloudWind { speed: 180.0, noise_ratio });
        let drift = clouds.turns_per_second(1e6) * time;
        // The numbers of the game have 32 bits.
        let got = f64::from(u_offset) + drift;
        assert!((got - shift).abs() < 3e-8, "{got}, not {shift}");
        let turn = TAU * (f64::from(u_offset) + f64::from(noise_ratio) * drift);
        assert!((turn.cos() - cosine).abs() < 1e-6 && (-turn.sin() - sine).abs() < 1e-6, "{turn}");
    }
}

#[test]
fn the_wind_moves_the_property_map_and_not_the_stencil_or_the_type_offset() {
    let clouds = clouds();
    let halves = |first, second| Some(map([2, 1], &[[first; 4], [second; 4]], true));
    let turns = clouds.turns_per_second(1e6);
    assert!(turns < 0.0, "a wind over 0 takes from the shift");
    // The time of half a turn.
    let time = -0.5 / turns;
    let moved = CloudRule { stencil: halves(1.0, 0.5), type_offset: halves(0.125, 0.0), drift: turns * time, ..rule(&clouds) };
    // Type, tint and cover of the other half, with the stencil and the type offset of this one.
    let place = moved.place([0.25, 0.5]);
    near(place.kind, 0.75 + 0.125);
    near(place.tint, 0.8);
    near(place.cover, 0.9);
}

#[test]
fn the_wind_turns_the_shape_noise_by_its_part_and_not_the_erosion() {
    let mut clouds = clouds();
    (clouds.shape.shape_tiles, clouds.shape.erosion_tiles) = (1e-4, 1e-4);
    let uneven = || Volume::cube(4, (0..64).map(|texel| [0.75 + 0.2 * (texel as f32).sin(), 0.75 + 0.2 * (texel as f32).cos()]).collect());
    let radius = LAYER[1] - 0.3 * (LAYER[1] - LAYER[0]);
    let up = up_at([0.1, 0.4]);
    let place = rule(&clouds).place([0.25, 0.5]);
    let drift = 0.2;
    let turn = DMat3::from_rotation_z(TAU * drift * f64::from(clouds.wind.noise_ratio));

    let still = CloudRule { shape_noise: uneven(), ..rule(&clouds) };
    let [there, here] = [turn * up, up].map(|up| still.density(&place, up, radius)[0]);
    let moved = CloudRule { drift, ..still }.density(&place, up, radius)[0];
    assert!((moved - there).abs() < 1e-9 && (moved - here).abs() > 1e-3, "{moved}, {there} there and {here} here");

    let still = CloudRule { erosion_noise: uneven(), ..rule(&clouds) };
    let [there, here] = [turn * up, up].map(|up| still.density(&place, up, radius)[0]);
    let moved = CloudRule { drift, ..still }.density(&place, up, radius)[0];
    assert!((moved - here).abs() < 1e-9 && (moved - there).abs() > 1e-3, "{moved}, {there} there and {here} here");
}

/// `RotZWindNoise` in GPU frames of `stanton4`, `stanton1` and `stanton2`, which has no wind (WOR-4761, WOR-4772).
#[test]
fn the_lean_is_the_turn_that_the_game_binds() {
    for (max_offset, top, radius, [cosine, sine]) in [
        (10.0, 12.0, 1e6, [0.999_951_184, 0.009_881_261_74]),
        (5.0, 15.0, 1e6, [0.999_987_841, 0.004_926_089_2]),
        (35.0, 170.0, 7.448e6, [0.999_989_45, 0.004_594_359_55]),
    ] {
        let mut clouds = clouds();
        (clouds.heights[1], clouds.shape.lean.max_offset) = (top, max_offset);
        let turn = TAU * clouds.lean(radius);
        assert!((turn.cos() - cosine).abs() < 1e-7 && (-turn.sin() - sine).abs() < 1e-7, "{turn}");
    }
}

#[test]
fn the_lean_turns_both_noises_more_at_the_top_and_by_the_shape_value() {
    let mut clouds = clouds();
    (clouds.shape.shape_tiles, clouds.shape.erosion_tiles) = (1e-4, 1e-4);
    let uneven = || Volume::cube(4, (0..64).map(|texel| [0.75 + 0.2 * (texel as f32).sin(), 0.75 + 0.2 * (texel as f32).cos()]).collect());
    let up = up_at([0.1, 0.4]);
    let lean = -0.15;
    // The type map has the shape value 0.5 at a quarter of the way down for this place, and 0.65 in the middle.
    for (scale, bias, depth, part) in [(0.0, 1.0, 0.0, 1.0), (0.0, 1.0, 0.25, 0.75), (-1.0, 1.0, 0.25, 0.375), (-1.0, 1.0, 0.5, 0.175), (3.0, 0.7, 0.25, 0.75), (-5.0, 1.0, 0.25, 0.0)] {
        (clouds.shape.lean.scale, clouds.shape.lean.bias) = (scale, bias);
        let radius = LAYER[1] - depth * (LAYER[1] - LAYER[0]);
        for erosion in [false, true] {
            let noise = || if erosion { CloudRule { erosion_noise: uneven(), ..rule(&clouds) } } else { CloudRule { shape_noise: uneven(), ..rule(&clouds) } };
            let place = noise().place([0.25, 0.5]);
            let there = (up * (1.0 - part) + DMat3::from_rotation_z(TAU * lean) * up * part).normalize();
            let [wanted, still] = [there, up].map(|up| noise().density(&place, up, radius)[0]);
            let got = CloudRule { lean, ..noise() }.density(&place, up, radius)[0];
            // The shape value and the bias have 32 bits.
            assert!((got - wanted).abs() < 1e-7, "{got}, not {wanted}");
            // In the middle the erosion leaves no cloud, so no lean can show there.
            assert!(part == 0.0 || wanted == 0.0 || (got - still).abs() > 1e-4, "{got} and {still} with no lean");
        }
    }
}

/// The other tests have the numbers from before the rule knew the wind. The turn at the time 0 is exact: no bit changes.
#[test]
fn the_time_0_changes_nothing() {
    let clouds = clouds();
    let drift = clouds.turns_per_second(1e6) * 0.0;
    for uv in [[0.1, 0.4], [0.6, 0.2], [0.9, 0.95]] {
        assert_eq!(uv[0] + drift, uv[0]);
        assert_eq!(DMat3::from_rotation_z(TAU * drift) * up_at(uv), up_at(uv));
    }
}

#[test]
fn the_tint_is_the_first_row_of_the_gradient() {
    let clouds = clouds();
    let tint = map([2, 2], &[[0.0, 0.5, 1.0, 1.0], [1.0, 0.5, 0.0, 1.0], [9.0; 4], [9.0; 4]], false);
    let tints = CloudMap::of(&rule(&clouds), Some(&tint)).unwrap().tints.unwrap();
    // The places 0.2 and 0.8 are over the centres of the two texels.
    assert_eq!(tints, [[0.0, 0.5, 1.0], [1.0, 0.5, 0.0]]);
}

#[test]
fn a_body_with_no_cloud_is_an_error() {
    let clouds = clouds();
    let rule = CloudRule { stencil: Some(map([1, 1], &[[0.0; 4]], true)), ..rule(&clouds) };
    assert!(CloudMap::of(&rule, None).unwrap_err().contains("no cloud"));
}

/// The directions go with the longitude and latitude of the map.
#[test]
fn a_texel_has_its_direction() {
    for (uv, up) in [([0.5, 0.5], [-1.0, 0.0, 0.0]), ([0.75, 0.5], [0.0, -1.0, 0.0]), ([0.3, 0.0], [0.0, 0.0, 1.0])] {
        assert!(up_at(uv).abs_diff_eq(up.into(), 1e-12), "{uv:?}");
    }
}
