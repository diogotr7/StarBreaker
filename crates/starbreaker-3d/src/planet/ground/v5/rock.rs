//! The soil and the rock of a tech v5 body: [`GroundV5::soil`] says how much soil lies on a point, and [`GroundV5::rock`]
//! where the rock comes through and how far it stands out or in.
//!
//! Rock shows where there is little soil. The game lays an image of relief on each of its three sides, takes the one
//! that stands out most, and moves the ground along its normal. Near the edge of the rock the soil can win: then the ground is only a little lower.

use glam::{DVec2, DVec3};

use super::super::mapping::{longitude_latitude_uv, pole_axes};
use super::super::tile_value;
use super::GroundV5;
use super::relief::{Shape, from_above};
use super::scatter::BEACH_SOIL;

/// From this value of the mask down the ground is rock, and from the second one down its images have their full strength.
pub(super) const ROCK_MASK: f64 = 0.5;
const FULL_ROCK_MASK: f64 = 0.325;
/// The game divides the soil of a tile by it (`localClimateYInf`). It comes from a captured GPU frame of the one v5 body (WOR-4842).
/// The field of the `.ale` with that name, `localTemperatureInfluence`, has another value there. `fMaxSoilDepth` is 2 too, but it is
/// not proven that the game takes it from there.
const TILE_SOIL: f64 = 2.0;
/// The distances over which the game takes the slope: a part of a cell of the middle grid, and at least this many metres.
const TAP: f64 = 0.02;
const SHORTEST_TAP: f64 = 0.05;
/// `BedrockTriplanarHeightScale` and `BedrockInwardProjectionPortion`.
pub(super) const SIDE_SCALE: f64 = 0.0125;
const INWARD: f64 = 0.35;
/// The metres of ground for which the images of the sides were made.
const SIDE_METRES: f64 = 160.0;
/// The rock has to be this strong before its soil gets lower.
const SOIL_STRENGTH: f64 = 0.42;

pub(super) struct Soil {
    /// The soil of the global map and of the tiles, 0 to 1.
    pub total: f64,
    /// The soil of the tiles, 0.5 on average.
    pub tile: f64,
    /// The same with the middle layer.
    pub local: f64,
    /// The soil of the middle layer.
    pub middle: f64,
    /// Small where rock shows: [`ROCK_MASK`].
    pub mask: f64,
    /// The size of the loose rocks, 0 to 1.
    pub size: f64,
    /// The number of the soil.
    pub number: usize,
}

/// What comes through the soil.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Rock {
    None,
    /// Rock that the soil covers.
    Covered,
    /// The image of the side (0) or of the top (1), and the place in it.
    Shown { image: usize, uv: [f64; 2] },
}

fn smoothstep(from: f64, to: f64, at: f64) -> f64 {
    let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// The game keeps some numbers in 8 bits.
fn in_8_bits(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0
}

impl GroundV5 {
    /// The place in the global maps of the soil and the colours: half a cell of the splat map further.
    pub(super) fn color_place(&self, shape: &Shape) -> [f64; 2] {
        std::array::from_fn(|axis| shape.base.spot.global[axis] + 0.5 / self.mapping.cells[axis] as f64)
    }

    pub(super) fn soil(&self, shape: &Shape, step: f64) -> Soil {
        let [amount] = self.soil_amount.read_average(self.color_place(shape), step / self.global_texel(self.soil_amount.rows()));
        let [size, tile] = tile_value(&self.mapping, &self.cells, &self.tiles, &shape.base.spot, step, |tile| &tile.data);
        let tile = (tile - 0.5) * 2.0;
        let total = (amount + tile).clamp(0.0, 1.0);
        let sphere = &self.settings.sphere;
        let (mut size, mut number) = (size, shape.base.kinds.soil);
        if sphere.beach_additive > 0.0 && shape.beach > 0.0 && shape.base.kinds.beach > 0.0 {
            size += ((size + pebbles(shape.beach)).clamp(0.0, 1.0) - size) * shape.beach.clamp(0.0, 1.0);
            number = BEACH_SOIL;
        }
        let tile = tile / TILE_SOIL + 0.5;
        let [most, least] = self.settings.exposed_soil.map(f64::from);
        let middle = shape.middle[1] - 0.5;
        Soil {
            total,
            tile,
            local: tile + f64::from(sphere.middle_local_soil) * middle,
            middle: shape.middle[1],
            mask: tile + 0.5 - (least + (most - least) * amount.clamp(0.0, 1.0)),
            size: (size + f64::from(sphere.middle_rock_size) * (2.0 * middle).clamp(0.0, 1.0)).clamp(0.0, 1.0),
            number,
        }
    }

    /// The normal in the axes of the pole mapping, with up as the third.
    pub(super) fn normal(&self, up: DVec3, shape: &Shape, step: f64) -> DVec3 {
        let radius = self.mapping.radius;
        let near = (self.cell() * TAP).max(SHORTEST_TAP);
        let far = (std::f64::consts::TAU * radius / self.height.columns() as f64).max(near);
        let local = shape.height - shape.base.global;
        let [first, second] = pole_axes(up).map(|axis| {
            let beside = |distance: f64| (up * radius + axis * distance).normalize();
            let rise = (self.local_height(beside(near), step) - local) / near;
            let global = self.global(longitude_latitude_uv(beside(far)), step);
            -rise - (global - shape.base.global) / far
        });
        DVec3::new(first, second, 1.0).normalize()
    }

    /// The rock, and how far the ground moves along its normal, in metres.
    pub(super) fn rock(&self, up: DVec3, shape: &Shape, mask: f64, normal: DVec3, step: f64) -> (Rock, f64) {
        let strength = if mask <= ROCK_MASK { in_8_bits(smoothstep(ROCK_MASK, FULL_ROCK_MASK, mask)) } else { 0.0 };
        if strength == 0.0 {
            return (Rock::None, 0.0);
        }
        let projection = &self.settings.projection;
        let weights = side_weights(DVec3::new(normal.x, normal.y, normal.z * f64::from(projection.side_bias)).normalize());

        let scale = f64::from(projection.scale);
        let place = from_above(up) * self.units();
        let layer = self.rock_layer(up, place, shape.height * scale);
        let place = place * scale;
        let uvs = [[place.y, layer], [place.x, layer], place.to_array()];
        let images = &self.rock_images[self.rock_set(shape)];
        let repeats = step / self.repeat(up, scale);
        let relief = [f64::from(projection.side_relief), f64::from(projection.top_relief)];
        let weak = 0.5 * (1.0 - strength);
        let sides = [0, 1, 2].map(|side| {
            let image = side / 2;
            let map = &images[image].height;
            let [height] = map.read_average(uvs[side], repeats * map.rows() as f64);
            relief[image] * (height - (1.0 - 2.0 * weights[side]).clamp(0.0, 1.0) - INWARD - weak)
        });
        let covered = -(strength - SOIL_STRENGTH).clamp(0.0, 1.0) * 0.5 * relief[1];
        // The first of the highest ones.
        let mut highest = 0;
        for side in 1..3 {
            if sides[side] > sides[highest] {
                highest = side;
            }
        }
        if covered > sides[highest] {
            (Rock::Covered, covered)
        } else {
            (Rock::Shown { image: highest / 2, uv: uvs[highest] }, sides[highest])
        }
    }

    pub(super) fn rock_set(&self, shape: &Shape) -> usize {
        self.settings.rocks[shape.base.kinds.rock % self.settings.rocks.len()]
    }

    /// How far down the images of the sides a point is. The layers of the rock are not flat: waves bend them.
    fn rock_layer(&self, up: DVec3, place: DVec2, height: f64) -> f64 {
        let projection = &self.settings.projection;
        let waves = place * f64::from(projection.bend_frequency) * f64::from(projection.scale) * std::f64::consts::TAU;
        let bend = waves.x.sin() + waves.y.sin() + (SIDE_SCALE * height).sin();
        let size = SIDE_METRES * (self.units() * 0.5) / (2.0 * self.mapping.radius * (1.0 + up.z.abs()));
        -(height + f64::from(projection.bend) * bend) * size * SIDE_SCALE
    }
}

/// How much each side of the rock looks along `normal`, which the game stores in two numbers of 8 bits.
fn side_weights(normal: DVec3) -> [f64; 3] {
    let sum = normal.abs().element_sum();
    let [x, y] = [normal.x, normal.y].map(|part| in_8_bits(part / sum * 0.5 + 0.5) * 2.0 - 1.0);
    let stored = DVec3::new(x, y, 1.0 - x.abs() - y.abs()).normalize();
    let squares = stored * stored;
    (squares / squares.length()).to_array()
}

/// The small stones that the sea leaves on a beach in bands (`Planet_ApplyBeachSoilBedrock`).
fn pebbles(beach: f64) -> f64 {
    const BANDS: [f64; 4] = [13.0, 17.0, 23.0, 29.0];
    const SIZE: f64 = 0.2;
    let fract = |value: f64| value - value.floor();
    let mask = BANDS.map(|band| {
        let at = beach * 0.1 * band;
        (fract(at).min(fract(1.0 - at)) * 2.0).powi(2)
    });
    mask.into_iter().fold(0.0, f64::max).powi(2) * SIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_rock_looks_up_and_a_wall_to_its_side() {
        let near = |found: [f64; 3], wanted: [f64; 3]| found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() < 0.02);
        assert!(near(side_weights(DVec3::Z), [0.0, 0.0, 1.0]), "{:?}", side_weights(DVec3::Z));
        assert!(near(side_weights(DVec3::new(-1.0, 0.0, 0.0)), [1.0, 0.0, 0.0]));
        // Half-way, both have the same part, and the squares of the parts add up to 1.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        assert!(near(side_weights(DVec3::new(0.0, half, half)), [0.0, half, half]), "{:?}", side_weights(DVec3::new(0.0, half, half)));
    }

    #[test]
    fn the_edge_of_the_rock_is_smooth() {
        assert_eq!([0.6, 0.5, 0.325, 0.1].map(|mask| smoothstep(ROCK_MASK, FULL_ROCK_MASK, mask)), [0.0, 0.0, 1.0, 1.0]);
        assert!((smoothstep(ROCK_MASK, FULL_ROCK_MASK, 0.4125) - 0.5).abs() < 1e-12);
    }
}
