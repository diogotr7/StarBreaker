//! The light of the sky under the low fog against the rule of the game for one colour at a time.

use crate::planet::tests::{Picture, Reader};
use crate::planet_air::side_of;
use crate::planet_air_fog::tests::{body, rule, shell, to_body, MAP, THICK, THIN};
use crate::planet_air_inside::tests::{picture, AIR_INSIDE, RADIUS};
use crate::planet_air_shadow::tests::{along, empties, AXES};
use crate::{AirInside, FogPart, GroundFog};

const TINT: [f64; 3] = [0.6, 0.6, 1.0];
const SKY: [f64; 3] = [0.05, 0.1, 0.2];
/// How high the place is over the ground.
const HEIGHT: f64 = 0.0003;

/// Dense as on Nyx I.
const DENSE: GroundFog = GroundFog {
    rayleigh: Some(FogPart { length: 0.0015, doublings: 1.5, scatter: [10176.0, 21624.0, 33072.0], extinction: [10176.0, 21624.0, 33072.0] }),
    mie: Some(FogPart { length: 0.0015, doublings: 1.5, scatter: [2544.0, 2226.0, 1908.0], extinction: [2826.667, 2473.333, 2120.0] }),
    sky_tint: Some(TINT), ..THICK
};

/// The sky under the fog, for the `sun` and the sky over it.
fn game(fog: &GroundFog, sun_height: f64, sun: [f64; 3], tint: [f64; 3]) -> [f64; 3] {
    let up = [side_of(sun_height), 0.0, sun_height];
    let [[_, of_rayleigh], [_, of_mie]] = rule(fog, HEIGHT, to_body(up), to_body([0.0, 0.0, 1.0]));
    std::array::from_fn(|channel| {
        let scatter = |part: Option<FogPart>, column: f64| part.map_or(0.0, |part| part.scatter[channel] * column);
        let (first, second) = (scatter(fog.rayleigh, of_rayleigh), scatter(fog.mie, of_mie));
        let absorbed = fog.mie.map_or(0.0, |part| (part.extinction[channel] - part.scatter[channel]) * of_mie);
        let aside = first + second * (1.0 - fog.mie_g);
        let depth = (3.0 * absorbed * (absorbed + aside)).sqrt();
        let lets = (-depth).exp();
        let back = if depth == 0.0 { 2.0 } else { (1.0 - lets * lets) / depth };
        let through = 2.0 * lets / (1.0 + lets * lets + (0.75 * aside + 1.75 * absorbed) * back);
        let m = sun_height.clamp(0.0, 1.0);
        let beam = (-(first + second) / m.max(0.05)).exp();
        let under = (2.0 + 3.0 * m + (2.0 - 3.0 * m) * beam) / (4.0 + 3.0 * aside);
        let down = ((under - beam) * through * (1.0 + 0.75 * aside)).clamp(0.0, 1.0);
        SKY[channel] * through + if fog.dims_sun { sun[channel] * m * down * tint[channel] } else { 0.0 }
    })
}

/// What a ray from a place under the fog finds: the sun over the fog, and the light of the sky under it.
fn under(fog: GroundFog, sun_height: f64, label: &str) -> [[f64; 3]; 2] {
    let (library, tree) = shell(AirInside { fog: Some(fog), ..AIR_INSIDE }, None);
    let (air, map, sky) = (picture(), Picture::one(MAP), Picture::one(SKY));
    let pictures = [("Sun Through Air", &air), ("Ground Fog Map", &map), ("Sky Light", &sky)];
    let empties = empties(AXES, body());
    let place = [side_of(sun_height), 0.0, sun_height].map(|axis| axis * (1.0 + HEIGHT));
    let (point, length) = (along(place, [0.0, 0.0, 1.0], 0.04).map(|axis| axis * RADIUS), 0.04 * RADIUS);
    let reader = Reader {
        incoming: [0.0, 0.0, -1.0], ray_length: length, in_shell: point, empties: &empties, library: Some(&library), in_32_bits: true, ..Reader::of_body(&tree, point, &pictures)
    };
    [reader.output((reader.node("Sun Through Air"), 0)), reader.output((reader.node(label), 0))]
}

#[test]
fn the_sky_under_the_fog_is_that_of_the_game() {
    let all_scattered = GroundFog { mie: DENSE.mie.map(|part| FogPart { extinction: part.scatter, ..part }), ..DENSE };
    // Also a fog with no Mie part, and one that absorbs nothing.
    for fog in [DENSE, GroundFog { sky_tint: Some(TINT), ..THIN }, GroundFog { mie: None, ..DENSE }, all_scattered] {
        let mut least = 1.0_f64;
        for sun_height in [0.95, 0.5, 0.1, 0.02, -0.3] {
            let [sun, sky] = under(fog, sun_height, "Sky And Sun Under Fog");
            let wanted = game(&fog, sun_height, sun, TINT);
            for channel in 0..3 {
                assert!((sky[channel] / wanted[channel] - 1.0).abs() < 2e-3, "{sun_height}: {sky:?}, not {wanted:?}");
                least = least.min(wanted[channel] / SKY[channel]);
            }
        }
        // The case says something: at night the fog takes some of the sky.
        assert!(least < 0.97, "{least}");
    }
}

/// With no clouds the fog has no shadow, and nothing of the sun comes down in the light of the sky.
#[test]
fn a_body_with_no_clouds_has_only_the_sky_through_the_fog() {
    let fog = GroundFog { dims_sun: false, ..DENSE };
    let [sun, sky] = under(fog, 0.5, "Sky Under Fog");
    let wanted = game(&fog, 0.5, sun, TINT);
    assert!((0..3).all(|channel| (sky[channel] / wanted[channel] - 1.0).abs() < 2e-3), "{sky:?}, not {wanted:?}");
    let (_, tree) = shell(AirInside { fog: Some(fog), ..AIR_INSIDE }, None);
    assert!(tree.nodes().iter().all(|node| !["Sun Under Fog", "Sky And Sun Under Fog"].contains(&&*node.label)));
}

/// The pass is off on most bodies, and their light of the sky does not know of the fog.
#[test]
fn without_the_pass_the_sky_has_no_fog() {
    let (_, tree) = shell(AirInside { fog: Some(THIN), ..AIR_INSIDE }, None);
    let labels: Vec<_> = tree.nodes().iter().map(|node| node.label.to_string()).collect();
    assert!(labels.iter().any(|label| label == "Sun Under Fog") && labels.iter().all(|label| label != "Sky Under Fog"));
}
