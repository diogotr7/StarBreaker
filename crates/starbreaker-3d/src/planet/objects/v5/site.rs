//! What the rule reads at a point of a tech v5 body: [`ObjectRulesV5::site`].
//!
//! The ground comes from [`GroundV5::scatter_site`]. The climate here has the parts of the height, the soil and the side of
//! the slope, and the history of a place is noise of three sizes.

use glam::{DVec2, DVec3};

use super::super::cells::on_face;
use super::ObjectRulesV5;
use super::points::{Cell, DEPTHS};
use crate::planet::GroundV5;
use crate::planet::ground::ScatterSite;

/// Degrees that a metre of height makes colder (`TempChangePerMeter`).
const COLDER: f64 = 0.003;
/// Degrees that a slope away from the sun is colder at most: `AspectTempInfluence`, a default of the console, in no file.
const SHADE_COLDER: f64 = 0.75;
/// The game reads the climate on a grid of points for each level, with this many steps along a patch, and mixes them. The
/// patches are a side of the cube cut in half this often, for levels 0 to 8 (`vBirthRegionLevelsPacked`, set by the program).
const PATCH_STEPS: f64 = 128.0;
const PATCH_LEVELS: [i32; *DEPTHS.end() as usize + 1] = [6, 6, 6, 8, 8, 9, 10, 11, 12];
/// Sizes and bands of the noise of the history: 1 / metres of the pattern of each size, and how far its bands are apart.
const HISTORY: [(f64, f64); 3] = [(0.001, 1000.0), (0.01, 200.0), (0.1, 20.0)];

/// The ground and the climate of a point.
pub(super) struct Site {
    pub up: DVec3,
    pub ground: ScatterSite,
    /// Metres.
    pub soil_depth: f64,
    /// Degrees Celsius and millimetres in a year.
    pub temperature: f64,
    pub rain: f64,
    /// How much of the sun the slope gets against flat ground, 0 to 1.
    pub aspect: f64,
    pub snow: bool,
    /// The seeds of the place, as a bit.
    pub seeds: u32,
    /// For each size of [`HISTORY`] its three bands, 0 to 1.
    pub history: [[f64; 3]; 3],
}

impl ObjectRulesV5 {
    /// The point in the direction `up`, for an object of level `depth` of `cell`. `at` is the same place on the side of the cube.
    pub(super) fn site(&self, ground: &GroundV5, cell: Cell, depth: u32, up: DVec3, at: DVec2) -> Site {
        self.site_in(ground.scatter_site(up), self.climate(ground, cell, depth, at), up, at)
    }

    /// The same for a point whose ground and climate (humidity and temperature of the global map) are known.
    pub(super) fn site_in(&self, site: ScatterSite, [humidity, warmth]: [f64; 2], up: DVec3, at: DVec2) -> Site {
        let [coldest, warmest] = self.temperature;
        let [driest, wettest] = self.rain;
        let part = |value: f64| value.clamp(0.0, 1.0);
        let middle = site.middle_soil - 0.5;

        let height = (-site.height.max(0.0) * COLDER / (warmest - coldest)).clamp(-1.0, 1.0);
        let warmth = part(warmth + height + self.tile_temperature * (0.5 - site.tile_soil));
        let temperature = coldest + warmth * (warmest - coldest);
        let humidity = part(humidity + self.middle_water * (1.0 - part(1.0 + 2.0 * middle)));
        let humidity = part(humidity + self.tile_water * (site.tile_soil - 0.5));
        // `GetSnow`.
        let snow = self.has_snow && !site.bare_rock && site.height > 0.0 && site.mask > -0.1
            && temperature < 3.0 * (site.local_soil - 0.5) - 0.5 * site.stones;

        // The planet has no tilt here, so the sun goes round its axis.
        let across = |direction: DVec3| part(1.0 - direction.z * direction.z).sqrt();
        let flat = across(up);
        let aspect = if flat > 1e-4 { part(across(site.normal) / flat) } else { 1.0 };
        Site {
            up,
            soil_depth: part(site.soil + self.middle_soil * middle) * self.most_soil,
            temperature: temperature - (1.0 - aspect) * SHADE_COLDER,
            rain: driest + humidity * (wettest - driest),
            aspect,
            snow,
            seeds: 1 << self.seeds[site.texel],
            history: history(at),
            ground: site,
        }
    }

    /// Humidity and temperature, 0 to 1: a mix of the four points around in the grid of the level, each in 8 bits.
    fn climate(&self, ground: &GroundV5, cell: Cell, depth: u32, at: DVec2) -> [f64; 2] {
        let step = 2.0 * self.radius / f64::from(PATCH_LEVELS[depth as usize]).exp2() / PATCH_STEPS;
        let first = (at / step).floor();
        let across = at / step - first;
        let mut sum = [0.0; 2];
        for (right, down) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let corner = DVec2::new(right, down);
            let weight = (1.0 - corner - across).abs().element_product();
            let values = ground.global_climate(on_face(self.radius, cell.side, ((first + corner) * step).to_array()));
            sum.iter_mut().zip(values).for_each(|(sum, value)| *sum += (value * 255.0).round() / 255.0 * weight);
        }
        sum
    }
}

/// How good each size and band of the past was for plants. The game does it in single precision.
fn history(at: DVec2) -> [[f64; 3]; 3] {
    let at = at.as_vec2().as_dvec2();
    HISTORY.map(|(frequency, apart)| {
        let band = |shift: DVec2, scale: f64| {
            let place = (at + shift * apart).as_vec2() * (frequency * scale) as f32 * 5.0;
            let value = value_noise(place.as_dvec2());
            (((value - 0.5) * 2.0 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0
        };
        [band(DVec2::ZERO, 1.0), band(DVec2::new(-5.0, 2.0), 0.95), band(DVec2::new(2.0, 5.0), 0.9)]
    })
}

/// A random value at each whole number, and a mix between them.
fn value_noise(at: DVec2) -> f64 {
    let cell = at.floor();
    let across = at - cell;
    let value = |right: i64, down: i64| {
        let [x, y] = [cell.x as i64 + right, cell.y as i64 + down].map(|place| place as u32);
        let mut hash = x.wrapping_mul(0x1f12_3bb5).wrapping_add(y.wrapping_mul(0x0549_1333));
        hash = (hash ^ hash >> 16).wrapping_mul(0x85eb_ca6b);
        hash = (hash ^ hash >> 13).wrapping_mul(0xc2b2_ae35);
        f64::from(hash ^ hash >> 16) / 4_294_967_296.0
    };
    let mix = |from: f64, to: f64, part: f64| from + (to - from) * part;
    mix(mix(value(0, 0), value(1, 0), across.x), mix(value(0, 1), value(1, 1), across.x), across.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_has_no_step_between_its_cells() {
        for at in [DVec2::new(3.0, 2.4), DVec2::new(-3.0, -7.6), DVec2::new(0.0, 0.0)] {
            let near = |shift: f64| value_noise(at + shift);
            assert!((near(1e-9) - near(-1e-9)).abs() < 1e-7, "{at}");
            assert!((0.0..1.0).contains(&near(0.3)));
        }
    }
}
