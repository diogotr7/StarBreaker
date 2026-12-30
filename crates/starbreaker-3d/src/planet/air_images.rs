//! The air of a body as three linear float EXR files: [`AirImages::of`].
//!
//! Where each number goes comes from [`AirLayout`], which the nodes that read the images share.

use rayon::prelude::*;
use starbreaker_nodes::AirLayout;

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
    /// `None`: a file could not be written.
    pub(super) fn of(air: &Air) -> Option<Self> {
        let [rayleigh, mie] = views(air);
        Some(Self { rayleigh: exr(AirLayout::VIEW_SIZE, &rayleigh)?, mie: exr(AirLayout::VIEW_SIZE, &mie)?, light: exr(AirLayout::LIGHT_SIZE, &light(air))? })
    }
}

fn views(air: &Air) -> [Vec<f32>; 2] {
    let layout = AirLayout::new(air.top);
    let [columns, lines] = AirLayout::VIEW_SIZE;
    let eyes: Vec<_> = (0..columns * lines)
        .into_par_iter()
        .map(|texel| {
            let view = layout.view([texel % columns, texel / columns]);
            air.eye(view.sight.nearest, view.sight.hits_ground, view.sun_height, view.to_sun())
        })
        .collect();
    [eyes.iter().flat_map(|eye| eye.rayleigh.as_vec3().to_array()).collect(), eyes.iter().flat_map(|eye| eye.mie.as_vec3().to_array()).collect()]
}

fn light(air: &Air) -> Vec<f32> {
    let layout = AirLayout::new(air.top);
    let [columns, _] = AirLayout::LIGHT_SIZE;
    let through = (0..columns).map(|column| layout.sight(column)).map(|sight| air.eye_through(sight.nearest, sight.hits_ground));
    let sun = (0..columns).map(|column| air.sun_light(AirLayout::sun_height(column)));
    let sky: Vec<_> = (0..columns).into_par_iter().map(|column| air.sky_light(AirLayout::sun_height(column))).collect();
    let lines = through.chain(sun).chain(sky).map(|light| light.as_vec3().to_array()).collect::<Vec<_>>();
    lines.chunks_exact(columns).flat_map(|line| std::iter::repeat_n(line.as_flattened(), AirLayout::LIGHT_BAND)).flatten().copied().collect()
}

fn exr([width, height]: [usize; 2], rgb: &[f32]) -> Option<Vec<u8>> {
    rgb_to_exr(width as u32, height as u32, rgb, false, exr::prelude::Encoding::SMALL_LOSSLESS)
}
