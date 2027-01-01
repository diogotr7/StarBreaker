//! Pictures of the ground of a body from above, to choose an [`Area`] on: [`GroundView`].
//!
//! They have the colours that the package of an area gets for its far ground ([`BodyGround`]), with the sea as [`Sea`] has it. The water has its
//! authored colour: in the package it also depends on the sun and the sight. There is no air and there are no clouds.

use std::f64::consts::PI;

use glam::DVec3;
use rayon::prelude::*;
use starbreaker_p4k::MappedP4k;

use super::ground::{Area, BodyGround, highest_ground, longitude_latitude_uv};
use super::places::direction;
use super::sea::{Sea, SeaLook};
use super::{Planet, planet_error};
use crate::Error;
use starbreaker_gfx::uimesh_look::linear_to_srgb;

/// Texels of the globe from pole to pole. On a body of 1000 km one is 3 km, half of a texel of its climate map.
const GLOBE_ROWS: u32 = 1024;
/// Where the light of a relief picture comes from, as east, north and up: the north-west, 45 degrees high, as on a map.
const LIGHT: DVec3 = DVec3::new(-0.5, 0.5, std::f64::consts::FRAC_1_SQRT_2);

/// A picture with 8 bits of sRGB per channel. The rows go from the top to the bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// The ground of a body with its sea, ready to draw. It is as large as a [`BodyGround`].
pub struct GroundView {
    pub(super) ground: BodyGround,
    radius: f64,
    highest: f64,
    /// The sea and its height over the radius of the body, in metres.
    sea: Option<(Sea, f64)>,
}

impl GroundView {
    /// It fails for a body whose ground is not known ([`Planet::ground_block`]). `season` is that of [`BodyGround::load`].
    pub fn load(p4k: &MappedP4k, planet: &Planet, season: f64) -> Result<Self, Error> {
        let sea = Sea::load(p4k, planet)?.map(|sea| {
            let height = (sea.level - f64::from(planet.height_negative_offset)) * f64::from(planet.height_scale);
            (sea, height)
        });
        Ok(Self { ground: BodyGround::load(p4k, planet, season)?, radius: planet.radius.into(), highest: highest_ground(planet)?, sea })
    }

    /// The whole body: the longitude goes from -180 on the left to 180 on the right, the latitude from 90 at the top to
    /// -90 at the bottom.
    pub fn globe(&self) -> Picture {
        let step = PI * self.radius / f64::from(GLOBE_ROWS);
        let degrees = |index: u32| (f64::from(index) + 0.5) * 180.0 / f64::from(GLOBE_ROWS);
        let rgb = (0..GLOBE_ROWS).into_par_iter()
            .flat_map_iter(|row| (0..2 * GLOBE_ROWS).flat_map(move |column| {
                let up = direction(90.0 - degrees(row), degrees(column) - 180.0);
                self.color(up.into(), step, self.ground.height(up, step)).map(to_byte)
            }))
            .collect();
        Picture { width: 2 * GLOBE_ROWS, height: GLOBE_ROWS, rgb }
    }

    /// `area` from above, a pixel for each of its points, with the shade of its relief. North is at the top, east on the
    /// right.
    pub fn relief(&self, area: &Area) -> Picture {
        let side = area.side() as usize;
        let heights = self.ground.heights(area);
        let ground = heights.as_slice();
        let sea = self.sea.as_ref().map_or(f64::NEG_INFINITY, |(_, height)| *height);
        // At the edge the slope is that of the way inside.
        let slope = |low: usize, high: usize, steps: usize| {
            let height = |index: usize| f64::from(ground[index]).max(sea);
            (height(high) - height(low)) / (steps as f64 * area.step())
        };
        let rgb = (0..side).into_par_iter()
            .flat_map_iter(|line| {
                let row = side - 1 - line;
                (0..side).flat_map(move |column| {
                    let [(west, east), (south, north)] = [column, row].map(|index| (index.saturating_sub(1), (index + 1).min(side - 1)));
                    let slope = [
                        slope(row * side + west, row * side + east, east - west),
                        slope(south * side + column, north * side + column, north - south),
                    ];
                    let up = area.direction(column as u32, row as u32).into();
                    let light = shade(slope) as f32;
                    self.color(up, area.step(), ground[row * side + column].into()).map(|channel| to_byte(channel * light))
                })
            })
            .collect();
        Picture { width: area.side(), height: area.side(), rgb }
    }

    /// The distance of the ground or of the sea from the centre of the body, in metres.
    pub(super) fn surface(&self, up: DVec3, step: f64) -> f64 {
        let ground = self.ground.height(up.into(), step);
        self.radius + self.sea.as_ref().map_or(ground, |(_, level)| ground.max(*level))
    }

    /// No place of [`Self::surface`] is farther from the centre.
    pub(super) fn ceiling(&self) -> f64 {
        self.sea.as_ref().map_or(self.highest, |(_, level)| self.highest.max(self.radius + level))
    }

    /// The colour of the ground or of the sea, linear, for points that are `step` metres apart.
    pub(super) fn color_at(&self, up: DVec3, step: f64) -> [f32; 3] {
        self.color(up, step, self.ground.height(up.into(), step))
    }

    /// The colour of the ground or of the sea, linear. `height` is that of the ground.
    fn color(&self, up: DVec3, step: f64, height: f64) -> [f32; 3] {
        match &self.sea {
            Some((sea, level)) if height < *level => sea.look.color(up, (level - height) as f32),
            _ => self.ground.far_color(up, step),
        }
    }
}

impl SeaLook {
    /// The albedo of the sea, linear, `depth` metres over its ground.
    fn color(&self, up: DVec3, depth: f32) -> [f32; 3] {
        let mix = |from: [f32; 3], to: [f32; 3], part: f32| std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * part);
        match self {
            Self::Ice(sea) => {
                let [u, v] = longitude_latitude_uv(up).map(|at| at as f32);
                let snow = sea.snow_rule.share(u, v);
                mix(mix(sea.ice.albedo, sea.ice_under_snow, snow), sea.snow.albedo, snow)
            }
            Self::Water(sea) => mix(sea.shore, sea.deep, (depth / sea.full_depth).min(1.0)),
        }
    }
}

/// How bright a slope is next to flat ground. `slope` is the rise to the east and to the north.
fn shade([east, north]: [f64; 2]) -> f64 {
    DVec3::new(-east, -north, 1.0).normalize().dot(LIGHT).max(0.0) / LIGHT.z
}

fn to_byte(linear: f32) -> u8 {
    (linear_to_srgb(linear.clamp(0.0, 1.0)) * 255.0).round() as u8
}

impl Picture {
    /// The picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>, Error> {
        use image::ImageEncoder;
        let mut file = Vec::new();
        image::codecs::png::PngEncoder::new(&mut file)
            .write_image(&self.rgb, self.width, self.height, image::ExtendedColorType::Rgb8)
            .map_err(|error| planet_error("picture", error))?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slope_to_the_light_is_brighter_than_flat_ground() {
        assert!((shade([0.0, 0.0]) - 1.0).abs() < 1e-12);
        // Ground that falls to the west or to the north looks at the light.
        assert!(shade([0.2, 0.0]) > 1.0 && shade([0.0, -0.2]) > 1.0);
        assert!(shade([-0.2, 0.0]) < 1.0 && shade([0.0, 0.2]) < 1.0);
        // 45 degrees down to the south-east, away from the light by hand: (1, -1, sqrt 2) / 2 dot LIGHT is 0.
        assert!(shade([-std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2]).abs() < 1e-12);
    }

    #[test]
    fn a_picture_is_a_png_with_its_pixels() {
        let picture = Picture { width: 2, height: 1, rgb: vec![1, 2, 3, 250, 251, 252] };
        let read = image::load_from_memory(&picture.png().unwrap()).unwrap().to_rgb8();
        assert_eq!((read.dimensions(), read.into_raw()), ((2, 1), picture.rgb));
    }
}
