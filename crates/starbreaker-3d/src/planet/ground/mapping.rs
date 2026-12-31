//! Where a place on a body falls in its maps and its ground tiles: [`Mapping::spot`].
//!
//! This is the arithmetic of the shader `PlanetTerrain` (`Planet_CalculateUVCoords`) for a body of tech v4 or v5
//! without the hemisphere mapping. Two mappings put the tiles on the ground: one by latitude and longitude near the equator, and
//! one from above each pole. Between them the ground is a mix of both.

use std::f64::consts::{PI, TAU};

use glam::DVec3;

/// The numbers of the mapping of a body.
pub(super) struct Mapping {
    pub radius: f64,
    /// Cells of the splat map, across and down.
    pub cells: [usize; 2],
    /// Tiles from pole to pole.
    pub tiles: f64,
    pub offsets_in_2d: bool,
    /// Take the arctangent of the shader for the longitude, and not the exact one. The shaders of all bodies do, but the
    /// packages of the older bodies are made with the exact one. The two are up to 0.6 m apart on a body of 1000 km.
    pub shader_longitude: bool,
}

/// The place of a point.
pub(super) struct Spot {
    /// In the global maps, 0 to 1.
    pub global: [f64; 2],
    /// In the tiles of the two mappings, 1 per tile, and the size of a tile in metres.
    pub equator: TilePlace,
    pub pole: TilePlace,
    /// How much of the mix is the pole mapping, 0 to 1.
    pub pole_part: f64,
    /// The four cells around the point, as indices of the splat map, and their parts of the mix.
    pub cells: [(usize, f64); 4],
}

pub(super) struct TilePlace {
    pub uv: [f64; 2],
    pub size: f64,
}

impl Mapping {
    /// `up` has the length 1.
    pub(super) fn spot(&self, up: DVec3) -> Spot {
        let [width, height] = self.cells;
        let mut global = longitude_latitude_uv(up);
        if self.shader_longitude {
            global[0] = 0.5 + game_atan2(-up.y, -up.x) / TAU;
        }
        // Seen from the pole on the side of the point.
        let above = 1.0 + up.z.abs();
        // With 2D offsets the shader makes the tiles of the pole mapping smaller.
        let pole_tiles = if self.offsets_in_2d { self.tiles * 1.11 } else { self.tiles };

        let (x, y) = (global[0] * width as f64, global[1] * height as f64);
        let column = |right: f64| (x.floor() + right).rem_euclid(width as f64) as usize;
        let row = |down: f64| (y.floor() + down).clamp(0.0, (height - 1) as f64) as usize;
        let (right, down) = (fade(x - x.floor()), fade(y - y.floor()));
        Spot {
            global,
            equator: TilePlace { uv: [global[0] * 2.0 * self.tiles, global[1] * self.tiles], size: PI * self.radius / self.tiles },
            pole: TilePlace {
                uv: [up.x, up.y].map(|at| (0.5 + 0.5 * at / above) * pole_tiles),
                size: 2.0 * self.radius * above / pole_tiles,
            },
            pole_part: (10.0 * up.z * up.z - 1.5).clamp(0.0, 1.0),
            cells: [
                (row(0.0) * width + column(0.0), (1.0 - right) * (1.0 - down)),
                (row(0.0) * width + column(1.0), right * (1.0 - down)),
                (row(1.0) * width + column(0.0), (1.0 - right) * down),
                (row(1.0) * width + column(1.0), right * down),
            ],
        }
    }

    /// How far the tile of a cell is moved, in tiles. `random` is the value of the cell in the offset map.
    pub(super) fn offset(&self, random: u8) -> [f64; 2] {
        if self.offsets_in_2d {
            [random & 15, random >> 4].map(|step| f64::from(step) / 16.0)
        } else {
            [f64::from(random) / 256.0; 2]
        }
    }

    /// The smallest distance in metres between texels at `up`, for tiles with `rows` texels.
    pub(super) fn texel(&self, up: DVec3, rows: usize) -> f64 {
        let spot = self.spot(up);
        let size = match spot.pole_part {
            0.0 => spot.equator.size,
            1.0 => spot.pole.size,
            _ => spot.equator.size.min(spot.pole.size),
        };
        size / rows as f64
    }
}

/// The place of a direction in the global maps, 0 to 1. `up` has the length 1.
pub(in crate::planet) fn longitude_latitude_uv(up: DVec3) -> [f64; 2] {
    [0.5 + (-up.y).atan2(-up.x) / TAU, 0.5 - game_asin(up.z) / PI]
}

/// The directions on the ground in which the two numbers of the equator mapping grow: east and south.
pub(super) fn equator_axes(up: DVec3) -> [DVec3; 2] {
    let east = DVec3::new(-up.y, up.x, 0.0).normalize();
    [east, east.cross(up)]
}

/// The same for the pole mapping.
pub(super) fn pole_axes(up: DVec3) -> [DVec3; 2] {
    let (above, side) = (1.0 + up.z.abs(), up.z.signum());
    let mixed = -up.x * up.y / above;
    [
        DVec3::new(1.0 - up.x * up.x / above, mixed, -side * up.x),
        DVec3::new(mixed, 1.0 - up.y * up.y / above, -side * up.y),
    ]
}

/// The arcsine of the shader. It is off by up to 0.00009, which is 88 m on a body of 1000 km, so the exact one puts
/// the tiles in the wrong place.
fn game_asin(sine: f64) -> f64 {
    let a = sine.abs();
    let angle = PI / 2.0 - (1.0 - a).max(0.0).sqrt() * (1.570_796_327 + a * (-0.212_532_9 + a * (0.074_773_7 - 0.018_823_6 * a)));
    if sine < 0.0 { -angle } else { angle }
}

/// The arctangent of the shader. It is off by up to 0.0000006.
fn game_atan2(y: f64, x: f64) -> f64 {
    let (long, short) = (x.abs().max(y.abs()), x.abs().min(y.abs()));
    // A pole has no longitude. Any will do there: the maps have the same value along their edge.
    let t = if long > 0.0 { short / long } else { 0.0 };
    let factors = [
        -0.037_442_996_128_957_23, 0.084_354_102_704_482_36, -0.135_121_761_685_040_6, 0.198_873_211_761_122,
        -0.333_270_133_480_935_9, 0.999_999_416_633_555_7,
    ];
    let mut angle = factors.into_iter().fold(0.008_006_906_959_666_112, |sum, factor| sum * t * t + factor) * t;
    if y.abs() > x.abs() {
        angle = PI / 2.0 - angle;
    }
    if x < 0.0 {
        angle = PI - angle;
    }
    if y < 0.0 { -angle } else { angle }
}

fn fade(part: f64) -> f64 {
    part * part * part * (part * (part * 6.0 - 15.0) + 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(latitude: f64, longitude: f64) -> DVec3 {
        let (latitude, longitude) = (latitude.to_radians(), longitude.to_radians());
        DVec3::new(latitude.cos() * longitude.cos(), latitude.cos() * longitude.sin(), latitude.sin())
    }

    fn mapping(offsets_in_2d: bool) -> Mapping {
        Mapping { radius: 1000.0, cells: [8, 4], tiles: 2.0, offsets_in_2d, shader_longitude: false }
    }

    /// The two mappings move over the ground as their size and their axes say.
    #[test]
    fn the_size_and_the_axes_are_those_of_the_mapping() {
        for (latitude, longitude) in [(25.0, 10.0), (28.0, 200.0), (-26.0, 100.0), (-70.0, -30.0)] {
            for mapping in [mapping(true), mapping(false)] {
                let at = up(latitude, longitude);
                let spot = mapping.spot(at);
                let step = 1e-4;
                for (axes, place, uv) in [
                    (equator_axes(at), &spot.equator, (|spot| spot.equator.uv) as fn(Spot) -> [f64; 2]),
                    (pole_axes(at), &spot.pole, |spot| spot.pole.uv),
                ] {
                    for (axis, direction) in axes.into_iter().enumerate() {
                        assert!((direction.length() - 1.0).abs() < 1e-9 && direction.dot(at).abs() < 1e-9);
                        let moved = uv(mapping.spot((at + direction * step).normalize()));
                        let grown = [moved[0] - place.uv[0], moved[1] - place.uv[1]].map(|grown| grown * place.size / (step * mapping.radius));
                        // The tiles of the equator mapping get narrow away from the equator.
                        let narrow = if axis == 0 && std::ptr::eq(place, &spot.equator) { latitude.to_radians().cos() } else { 1.0 };
                        assert!((grown[axis] * narrow - 1.0).abs() < 2e-3 && grown[1 - axis].abs() < 2e-3, "{latitude} {axis} {grown:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_pole_mapping_takes_over_between_two_latitudes() {
        let part = |latitude: f64| mapping(true).spot(up(latitude, 40.0)).pole_part;
        assert_eq!([0.0, 22.7, 30.1, -30.1, 90.0].map(part), [0.0, 0.0, 1.0, 1.0, 1.0]);
        // 10 * sin^2 - 1.5 by hand.
        assert!((part(22.9) - 0.0142).abs() < 1e-4 && (part(-29.8) - 0.9699).abs() < 1e-4, "{} {}", part(22.9), part(-29.8));
    }

    #[test]
    fn the_arcsine_is_the_one_of_the_shader() {
        assert_eq!([game_asin(1.0), game_asin(-1.0)], [PI / 2.0, -PI / 2.0]);
        let largest = (0..=1000).map(|step| f64::from(step) / 1000.0).map(|sine| (game_asin(sine) - sine.asin()).abs()).fold(0.0, f64::max);
        assert!((5e-5..1e-4).contains(&largest), "{largest}");
    }

    #[test]
    fn the_arctangent_is_the_one_of_the_shader() {
        let angles = (-1799..=1800).map(|tenth| f64::from(tenth).to_radians() / 10.0);
        let largest = angles.map(|angle| (game_atan2(angle.sin(), angle.cos()) - angle).abs()).fold(0.0, f64::max);
        assert!((5e-7..6e-7).contains(&largest), "{largest}");
        assert!(game_atan2(0.0, 0.0).is_finite());
        // Only the longitude of a body that asks for it moves.
        let [exact, shader] = [false, true].map(|shader_longitude| Mapping { shader_longitude, ..mapping(true) }.spot(up(20.0, 65.0)).global);
        assert!((1e-9..1e-7).contains(&(exact[0] - shader[0]).abs()) && exact[1] == shader[1], "{exact:?} {shader:?}");
    }
}
