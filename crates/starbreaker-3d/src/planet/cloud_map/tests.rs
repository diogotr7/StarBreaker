//! The rule and the flat layer of the clouds against numbers of a separate Python copy of the rule. The body is made up.

use super::*;
use crate::planet::cloud_volume::Volume;
use crate::planet::clouds::VolumeClouds;
use crate::planet::tests::volume_clouds;
use crate::planet::{CloudNoise, ale};

const LAYER: [f64; 2] = [GAME_RADIUS * 1.01, GAME_RADIUS * 1.03];

fn clouds() -> VolumeClouds {
    let part = ale::volume_clouds(volume_clouds()).unwrap().unwrap();
    let noise = |range| CloudNoise { path: String::new(), range, level_bias: -1.0 };
    let mut clouds = VolumeClouds {
        heights: [part.general.bottom, part.general.top], property_map: String::new(), u_offset: 0.0, type_map: String::new(), tint_gradient: None, dynamic: true,
        stencil: None, type_offset: None, shape_noise: noise([0.1, 1.1]), erosion_noise: noise([0.0, 1.0]), scattering: part.scattering, shape: part.shape, in_air: part.in_air,
    };
    clouds.scattering.scatter = Some([0.05, 0.04, 0.03]);
    clouds
}

fn map(size: [usize; 2], texels: &[[f32; 4]], repeats: bool) -> Map {
    Map { size, texels: texels.to_vec(), repeats }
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
