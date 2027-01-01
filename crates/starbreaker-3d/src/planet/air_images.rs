//! The air of a body as three linear float EXR files: [`AirImages::of`]. [`AirImages::over_clouds`] has only the air over
//! the clouds, as if they were the ground. [`image_inside`] is the one image that a camera inside the air needs, and [`image_of_sky`] has the light
//! of the sky for all that stands in the air.
//!
//! Where each number goes comes from [`AirLayout`] and [`AirInsideLayout`], which the nodes that read the images share.

use glam::DVec3;
use rayon::prelude::*;
use starbreaker_nodes::{AirInsideLayout, AirLayout};

use super::air::Air;
use crate::decomposed::rgb_to_exr;

/// The bytes of the files.
pub(super) struct AirImages {
    /// The light of the air to the viewer, without the phase: [`AirLayout::VIEW_SIZE`].
    pub rayleigh: Vec<u8>,
    pub mie: Vec<u8>,
    /// The other three numbers: [`AirLayout::LIGHT_SIZE`].
    pub light: Vec<u8>,
}

impl AirImages {
    /// `ground`: the distance from the centre to the ground that you see, which has the light. `None`: a file could not be
    /// written.
    pub(super) fn of(air: &Air, ground: f64) -> Option<Self> {
        Self::down_to(air, ground, |sun_height| [air.sun_on_surface(ground, sun_height), air.sky_light(ground, sun_height)])
    }

    /// For clouds at the distance `radius` from the centre. The light image has [`Air::cloud_light`] in its two lower bands.
    pub(super) fn over_clouds(air: &Air, radius: f64) -> Option<Self> {
        Self::down_to(air, radius, |sun_height| air.cloud_light(radius, sun_height))
    }

    fn down_to(air: &Air, floor: f64, on_floor: impl Fn(f64) -> [DVec3; 2] + Sync) -> Option<Self> {
        let [rayleigh, mie] = views(air, floor);
        let light = light(air, floor, on_floor);
        Some(Self { rayleigh: exr(AirLayout::VIEW_SIZE, &rayleigh)?, mie: exr(AirLayout::VIEW_SIZE, &mie)?, light: exr(AirLayout::LIGHT_SIZE, &light)? })
    }
}

/// The light at each height of the air: [`AirInsideLayout::SIZE`]. `None`: the file could not be written.
pub(super) fn image_inside(air: &Air) -> Option<Vec<u8>> {
    let layout = AirInsideLayout::new(air.top);
    let [columns, lines] = AirInsideLayout::SIZE;
    let texel = |index: usize| {
        let (light, radius, sun_height) = layout.place([index % columns, index / columns]);
        air.light_inside(light, radius, sun_height).as_vec3().to_array()
    };
    exr(AirInsideLayout::SIZE, (0..columns * lines).map(texel).collect::<Vec<_>>().as_flattened())
}

/// The light of the sky on flat ground at each height of the air: [`AirInsideLayout::SKY_SIZE`]. `None`: the file could not be written.
pub(super) fn image_of_sky(air: &Air) -> Option<Vec<u8>> {
    let layout = AirInsideLayout::new(air.top);
    let [columns, lines] = AirInsideLayout::SKY_SIZE;
    let texel = |index: usize| {
        let (radius, sun_height) = layout.sky_place([index % columns, index / columns]);
        air.sky_light(radius, sun_height).as_vec3().to_array()
    };
    exr(AirInsideLayout::SKY_SIZE, (0..columns * lines).into_par_iter().map(texel).collect::<Vec<_>>().as_flattened())
}

fn views(air: &Air, floor: f64) -> [Vec<f32>; 2] {
    let layout = AirLayout::new(air.top / floor);
    let [columns, lines] = AirLayout::VIEW_SIZE;
    let eyes: Vec<_> = (0..columns * lines)
        .into_par_iter()
        .map(|texel| {
            let view = layout.view([texel % columns, texel / columns]);
            air.eye(floor, view.sight.nearest * floor, view.sight.hits_ground, view.sun_height, view.to_sun())
        })
        .collect();
    [eyes.iter().flat_map(|eye| eye.rayleigh.as_vec3().to_array()).collect(), eyes.iter().flat_map(|eye| eye.mie.as_vec3().to_array()).collect()]
}

fn light(air: &Air, floor: f64, on_floor: impl Fn(f64) -> [DVec3; 2] + Sync) -> Vec<f32> {
    let layout = AirLayout::new(air.top / floor);
    let [columns, _] = AirLayout::LIGHT_SIZE;
    let through = (0..columns).map(|column| layout.sight(column)).map(|sight| air.eye_through(floor, sight.nearest * floor, sight.hits_ground));
    let (sun, sky): (Vec<_>, Vec<_>) = (0..columns).into_par_iter().map(|column| on_floor(AirLayout::sun_height(column)).into()).unzip();
    let lines = through.chain(sun).chain(sky).map(|light| light.as_vec3().to_array()).collect::<Vec<_>>();
    lines.chunks_exact(columns).flat_map(|line| std::iter::repeat_n(line.as_flattened(), AirLayout::LIGHT_BAND)).flatten().copied().collect()
}

fn exr([width, height]: [usize; 2], rgb: &[f32]) -> Option<Vec<u8>> {
    rgb_to_exr(width as u32, height as u32, rgb, false, exr::prelude::Encoding::SMALL_LOSSLESS)
}
