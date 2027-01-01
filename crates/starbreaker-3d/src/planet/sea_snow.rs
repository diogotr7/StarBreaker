//! Where snow lies on the ice of a frozen sea: [`SnowRule::share`], and as an image [`SnowRule::png`].
//!
//! The rule is that of the shader `FrozenOcean` (`PlanetOceanZPassPS`, `CFBMNoise_frozenOcean`): the mask
//! times the sum of itself and a noise, then a smooth step. The noise takes the last digits of 32-bit
//! numbers, so the steps here are in `f32` and in the order of the shader. With them the pattern is that
//! of the game (WOR-4665).

use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use rayon::prelude::*;

/// What the snow of a sea depends on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SnowRule {
    /// The width, the height and the values of the mask, from the top left.
    pub mask: ([usize; 2], Vec<f32>),
    /// The mean of the image with the small noise.
    pub small_noise: f32,
    pub octaves: u32,
    pub threshold: f32,
    pub falloff: f32,
}

impl SnowRule {
    /// The size of the image. On a body of 1000 km a texel at the equator is 1.5 km wide: less than a pixel of a picture from
    /// orbit, and a sixth of the largest cells of the noise.
    pub(super) const SIZE: [usize; 2] = [4096, 2048];

    /// How much of the ice the snow covers at a place on the global maps, `v` from the top.
    pub(super) fn share(&self, u: f32, v: f32) -> f32 {
        let mask = self.mask_at(u, v).clamp(0.0, 1.0);
        let snow = mask * ((noise(u, v, self.octaves) + self.small_noise * 0.05) + mask);
        let [low, high] = [self.threshold - self.falloff, self.threshold + self.falloff].map(|edge| edge.clamp(0.0, 1.0));
        let step = ((snow - low) / (high - low)).clamp(0.0, 1.0);
        step * step * (3.0 - 2.0 * step)
    }

    /// Linear filtering between the centres of the texels. The mask repeats at its edges.
    fn mask_at(&self, u: f32, v: f32) -> f32 {
        let ([width, height], values) = &self.mask;
        let axis = |place: f32, size: usize| {
            let place = place * size as f32 - 0.5;
            let texel = |step: i64| (place.floor() as i64 + step).rem_euclid(size as i64) as usize;
            (texel(0), texel(1), place - place.floor())
        };
        let ((left, right, across), (top, bottom, down)) = (axis(u, *width), axis(v, *height));
        let row = |line: usize| mix(values[line * width + left], values[line * width + right], across);
        mix(row(top), row(bottom), down)
    }

    /// The share as a grey image of 8 bits. Each texel is the mean of four places in it.
    pub(super) fn png(&self) -> Option<Vec<u8>> {
        let [width, height] = Self::SIZE;
        let mut texels = vec![0u8; width * height];
        texels.par_chunks_exact_mut(width).enumerate().for_each(|(line, row)| {
            for (column, texel) in row.iter_mut().enumerate() {
                let places = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
                let sum: f32 = places.iter()
                    .map(|(x, y)| self.share((column as f32 + x) / width as f32, (line as f32 + y) / height as f32))
                    .sum();
                *texel = (sum / places.len() as f32 * 255.0).round() as u8;
            }
        });
        let mut file = Vec::new();
        PngEncoder::new(&mut file).write_image(&texels, width as u32, height as u32, ExtendedColorType::L8).ok()?;
        Some(file)
    }
}

fn mix(a: f32, b: f32, part: f32) -> f32 {
    a + (b - a) * part
}

fn fraction(value: f32) -> f32 {
    value - value.floor()
}

/// `CFBMNoise_frozenOcean (uv * 25, octaves, 1, 5)`.
fn noise(u: f32, v: f32, octaves: u32) -> f32 {
    let [u, v] = [u, v].map(|place| place * 25.0 * 5.0);
    let (mut sum, mut weights, mut weight, mut frequency) = (0.0f32, 0.0f32, 1.0f32, 5.0f32);
    for _ in 0..octaves {
        weights += weight;
        sum += cell_noise(u * frequency, v * frequency) * weight;
        weight *= 0.5;
        frequency = frequency * 2.0 - 0.01;
    }
    sum / weights
}

/// `CGradientNoise`: random values at whole numbers, smooth between them.
fn cell_noise(x: f32, y: f32) -> f32 {
    let (column, line) = (x.floor(), y.floor());
    let [across, down] = [fraction(x), fraction(y)].map(|part| part * part * (3.0 - 2.0 * part));
    let row = |line: f32| mix(hash(column, line), hash(column + 1.0, line), across);
    mix(row(line), row(line + 1.0), down)
}

fn hash(x: f32, y: f32) -> f32 {
    // The number of the shader, not a closer value of 1 / 2 pi.
    #[allow(clippy::approx_constant, clippy::excessive_precision)]
    const TAU_INV: f32 = 0.15915494;
    #[allow(clippy::excessive_precision)]
    const SCALE: f32 = 105430.96928;
    let turn = fraction((x * 17.0 + y * 171.0) * TAU_INV) * 2.0 + 1.0;
    fraction((-turn * turn.abs() + turn) * SCALE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(mask: ([usize; 2], Vec<f32>)) -> SnowRule {
        SnowRule { mask, small_noise: 0.4, octaves: 16, threshold: 0.28, falloff: 0.06 }
    }

    #[test]
    fn the_noise_is_that_of_a_second_copy_of_the_shader() {
        // From `CIGNoiseLib` in numpy, with 32-bit numbers. That copy gives the pattern of the game frame (WOR-4665).
        for ([u, v], octaves, wanted) in [
            ([0.216, 0.479], 16, 0.389750), ([0.801, 0.822], 16, 0.469689), ([0.699, 0.905], 16, 0.350123),
            ([0.556, 0.307], 4, 0.511420), ([0.82, 0.195], 4, 0.530210), ([0.14, 0.555], 1, 0.554787),
        ] {
            let got = noise(u, v, octaves);
            assert!((got - wanted).abs() < 1e-3, "{u} {v} {octaves}: {got}, not {wanted}");
        }
    }

    #[test]
    fn the_mask_decides_between_ice_and_snow() {
        assert_eq!(rule(([1, 1], vec![0.0])).share(0.3, 0.4), 0.0);
        assert_eq!(rule(([1, 1], vec![1.0])).share(0.3, 0.4), 1.0);
        // The west half has no snow, and the map meets itself at its edges.
        let halves = rule(([4, 1], vec![0.0, 0.0, 1.0, 1.0]));
        assert_eq!([0.25, 0.75].map(|u| halves.share(u, 0.5)), [0.0, 1.0]);
        assert_eq!([0.0, 1.0, 0.5].map(|u| halves.mask_at(u, 0.5)), [0.5; 3]);
    }

    #[test]
    fn a_wide_falloff_gives_some_snow_everywhere() {
        // The values of `pyro6`: the step goes from 0 to 1.
        let wide = SnowRule { threshold: 1.0, falloff: 1.0, small_noise: 0.0, ..rule(([1, 1], vec![0.5])) };
        let snow = 0.5 * (noise(0.3, 0.4, 16) + 0.5);
        assert!((wide.share(0.3, 0.4) - snow * snow * (3.0 - 2.0 * snow)).abs() < 1e-6);
    }
}
