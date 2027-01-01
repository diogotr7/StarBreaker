//! What the game changes in the colour of the ground by its distance from the camera (`GetAlbedo_V4` and
//! `ApplyGroundLayer_V4` of the shader `PlanetTerrain`): [`GroundTextures`] and [`Breakup`].
//!
//! Close by, a ground texture lies over the colour as an overlay. The texture repeats every few metres, which is too small
//! for the points of an area. But most textures also change the mean colour, and moss does so by much: it takes more than half
//! of the blue away. [`Overlay`] has that mean for each colour under the texture. The images themselves are for a camera near the ground:
//! [`TextureTypes`] says which one a point has, and `texture_atlas` puts them into the package.
//!
//! From some distance on, the middle colour table shows in patches whose edges come from a noise image. Between two points
//! of an area there are many patches, so [`Breakup::share`] is the mean of the noise and not one texel of it.

use rayon::prelude::*;
use starbreaker_p4k::MappedP4k;

use super::map::Map;
use super::mapping::TilePlace;
use super::one_byte_texels;
use crate::Error;
use crate::pipeline::palette::srgb_to_linear;
use crate::planet::images::{colors, read_dds};
use crate::planet::material::image_path;
use crate::planet::{Planet, planet_error};

/// `TerrainGroundLayerFadeDist` of the shader, and the same with `TerrainGroundLayerFadeRange`: the metres from the camera
/// between which the ground texture goes away.
pub(in crate::planet) const TEXTURE_FADE: [f64; 2] = [50.0, 300.0];
/// `PLANET_GROUNDLAYERID_BITMASK`: the bits of a value of `groundTexIDLUT` that are the number of the texture.
const TEXTURE_BITS: u8 = 0x1f;
/// The texture that the shader puts on bedrock.
const BEDROCK_TEXTURE: u8 = 0;
/// What the names of the textures are relative to.
pub(super) const TEXTURES: &str = "textures/planets/surface/ground";
/// The texels across of the levels of a texture that count, half each. An overlay is not linear, so the mean colour depends on
/// the level that the game reads, and that on the distance: these are about the levels for 6 to 14 m. Chosen, for all distances:
/// the mean over 0 to 50 m is then within 2 of 255 of a GPU frame of sand (WOR-4847).
const TEXTURE_LEVELS: [u32; 2] = [256, 128];
/// The image that the shader names for `PlanetBreakupTex`.
const BREAKUP: &str = r"Engine\EngineAssets\Textures\Planets\far_lut_breakup_noise.dds";

/// The mean of the overlay `OverlayBlendApprox` (`layerLib`) of a texture over a colour `c`: the three numbers of each channel
/// are the factors of 1, of the square root of `c`, and of `c`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Overlay([[f64; 3]; 3]);

impl Overlay {
    /// `texels` are linear RGB.
    pub(super) fn of(texels: &[[f32; 3]]) -> Self {
        // The names of the shader: `x` is the square root of the grey that changes nothing.
        let x = f64::from(srgb_to_linear(0.5)).sqrt();
        let z = 1.0 / (1.0 - x);
        Self(std::array::from_fn(|channel| {
            let mut sum = [0.0; 3];
            for texel in texels {
                let a = f64::from(texel[channel]).sqrt();
                // Both sides of the shader are the square of `flat + slope * sqrt(c)`.
                let (flat, slope) = if a < x { (0.0, a / x) } else { (z * a - (z - 1.0), z * (1.0 - a)) };
                sum[0] += flat * flat;
                sum[1] += 2.0 * flat * slope;
                sum[2] += slope * slope;
            }
            sum.map(|sum| sum / texels.len() as f64)
        }))
    }

    pub(super) fn over(&self, color: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|channel| {
            let [one, root, whole] = self.0[channel];
            one + root * color[channel].sqrt() + whole * color[channel]
        })
    }
}

/// The texture of each climate of a body, with no images.
pub(in crate::planet) struct TextureTypes {
    /// The place in `files` for each climate: the humidity goes to the right and the temperature down.
    pub table: Vec<u8>,
    /// The P4k paths of the textures.
    pub files: Vec<String>,
    /// The place in `files` of the one on bedrock.
    pub bedrock: u8,
}

impl TextureTypes {
    pub(in crate::planet) fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let lacks = |reason: String| planet_error(&planet.container, reason);
        let table = &planet.ground.texture_table;
        if table.is_empty() || table.iter().any(|row| row.len() != table.len()) {
            return Err(lacks("groundTexIDLUT is not a square".to_owned()));
        }
        let table: Vec<u8> = table.iter().flatten().map(|value| value & TEXTURE_BITS).collect();
        let mut used = table.clone();
        used.push(BEDROCK_TEXTURE);
        used.sort_unstable();
        used.dedup();
        let files = used.iter()
            .map(|number| {
                let name = planet.ground.textures.get(usize::from(*number))
                    .ok_or_else(|| lacks(format!("groundTexIDLUT has {number}, but there are {} ground textures", planet.ground.textures.len())))?;
                image_path(p4k, &planet.container, "groundLayers", &format!("{TEXTURES}/{name}"))
            })
            .collect::<Result<_, Error>>()?;
        let place = |number: u8| used.partition_point(|used| *used < number) as u8;
        Ok(Self { table: table.into_iter().map(place).collect(), files, bedrock: place(BEDROCK_TEXTURE) })
    }

    /// Entries on a side of the table.
    pub(in crate::planet) fn size(&self) -> usize {
        self.table.len().isqrt()
    }

    /// The place in `files` for a point of the ground: [`GroundColors::soil`](super::GroundColors::soil).
    pub(in crate::planet) fn of_point(&self, [humidity, temperature, bedrock]: [f32; 3]) -> u8 {
        if bedrock >= 0.0 { self.bedrock } else { self.table[entry(self.size(), [humidity, temperature].map(f64::from))] }
    }
}

/// The entry of a climate in a table with `size` entries on a side. The game takes one entry and mixes none.
fn entry(size: usize, climate: [f64; 2]) -> usize {
    let [column, row] = climate.map(|value| ((value * size as f64) as usize).min(size - 1));
    row * size + column
}

/// `groundscale` of the shader: repeats of a ground texture for one unit of the game's images on the ground.
pub(super) const GROUND_SCALE: f64 = 24.0;

/// How often a ground texture repeats on the whole pole mapping, from 0 to 1 (`Planet_CalculateUVCoords`). `radius` is in metres. The two numbers are
/// constants of the shader, and no body sets them (WOR-4945).
pub(in crate::planet) fn texture_repeats(radius: f64) -> f64 {
    (radius / 32.0).floor() * GROUND_SCALE
}

/// The mean colours of the ground textures of a body.
pub(super) struct GroundTextures {
    /// Entries on a side of `table`.
    size: usize,
    /// The place in `overlays` for each climate: the humidity goes to the right and the temperature down.
    table: Vec<u8>,
    overlays: Vec<Overlay>,
    bedrock: Overlay,
}

impl GroundTextures {
    pub(super) fn new(table: Vec<u8>, overlays: Vec<Overlay>, bedrock: Overlay) -> Self {
        Self { size: table.len().isqrt(), table, overlays, bedrock }
    }

    pub(super) fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let TextureTypes { table, files, bedrock } = TextureTypes::load(p4k, planet)?;
        let overlays = files.par_iter().map(|file| read_overlay(p4k, file)).collect::<Result<Vec<_>, Error>>()?;
        let bedrock = overlays[usize::from(bedrock)];
        Ok(Self::new(table, overlays, bedrock))
    }

    /// The texture of the soil at a climate.
    pub(super) fn soil(&self, climate: [f64; 2]) -> &Overlay {
        &self.overlays[usize::from(self.table[entry(self.size, climate)])]
    }

    pub(super) fn bedrock(&self) -> &Overlay {
        &self.bedrock
    }
}

fn read_overlay(p4k: &MappedP4k, path: &str) -> Result<Overlay, Error> {
    let image = read_dds(p4k, path)?;
    let mut texels = Vec::new();
    for size in TEXTURE_LEVELS {
        let level = (0..image.mip_count()).find(|level| image.dimensions(*level) == (size, size))
            .ok_or_else(|| planet_error(path, format!("the ground texture has no level of {size} x {size}")))?;
        let rgba = image.decode_rgba(level).map_err(|error| planet_error(path, error))?;
        // The game has them all in one array of sRGB images.
        let linear = colors(rgba.as_chunks::<4>().0, true);
        // Each level counts the same, so the smaller one is there as often as the larger one has texels for each of its own.
        let times = (TEXTURE_LEVELS[0] / size).pow(2);
        (0..times).for_each(|_| texels.extend_from_slice(linear.as_chunks::<3>().0));
    }
    Ok(Overlay::of(&texels))
}

/// The noise that says where the middle colour table shows.
pub(super) struct Breakup {
    image: Map<1>,
    /// The part of the texels that is under each value of a byte, and the sum of those texels, 0 to 1, over their number.
    under: Vec<(f64, f64)>,
}

impl Breakup {
    pub(super) fn load(p4k: &MappedP4k) -> Result<Self, Error> {
        let image = read_dds(p4k, BREAKUP)?;
        let texels = one_byte_texels(&image).ok_or_else(|| planet_error(BREAKUP, "the image is not one channel of 8 bits"))?;
        Self::new(image.dimensions(0).into(), texels).map_err(|reason| planet_error(BREAKUP, reason))
    }

    pub(super) fn new(size: [u32; 2], texels: &[u8]) -> Result<Self, String> {
        let mut counts = [0_u32; 256];
        texels.iter().for_each(|texel| counts[usize::from(*texel)] += 1);
        let mut under = vec![(0.0, 0.0)];
        let (mut count, mut sum) = (0.0, 0.0);
        for (value, texels_with) in counts.into_iter().enumerate() {
            let part = f64::from(texels_with) / texels.len() as f64;
            count += part;
            sum += part * value as f64 / 255.0;
            under.push((count, sum));
        }
        let image = Map::repeating(size, texels.iter().map(|texel| [f32::from(*texel) / 255.0]).collect(), 0.5)?;
        Ok(Self { image, under })
    }

    /// The noise at a place of the pole mapping, for points `step` metres apart. The image lies over two tiles.
    pub(super) fn at(&self, pole: &TilePlace, step: f64) -> f64 {
        let [value] = self.image.read_average(pole.uv.map(|at| at * 0.5), step * self.image.rows() as f64 / (2.0 * pole.size));
        value
    }

    /// How much of the ground has the colour of the middle table. `cover` is that of the table, and `noise` the one from
    /// [`Self::at`]. The shader has `saturate(4 * (m * (0.4 * noise + 0.6) - (1 - cover)))`, with `m` the same image again, repeated
    /// every few hundred metres. This is the mean over all `m`.
    pub(super) fn share(&self, cover: f64, noise: f64) -> f64 {
        let factor = 0.4 * noise + 0.6;
        let start = 1.0 - cover.clamp(0.0, 1.0);
        let texel = |value: f64| (value / factor * 255.0).min(256.0);
        // From `low` on it is over 0, and from `high` on it is 1.
        let low = self.under[(texel(start).floor() as usize + 1).min(256)];
        let high = self.under[texel(start + 0.25).ceil() as usize];
        let all = self.under[256].0;
        4.0 * (factor * (high.1 - low.1) - start * (high.0 - low.0)) + all - high.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay_of_the_shader(a: f64, b: f64) -> f64 {
        let x = f64::from(srgb_to_linear(0.5)).sqrt();
        let (y, z) = (1.0 / x, 1.0 / (1.0 - x));
        let w = z - 1.0;
        let (a, b) = (a.sqrt(), b.sqrt());
        let result = if a < x { y * a * b } else { z * a + z * b - z * a * b - w };
        result * result
    }

    #[test]
    fn an_overlay_is_the_mean_over_the_texels_and_not_that_of_their_mean() {
        let texels = [[0.05, 0.3, 0.9], [0.6, 0.1, 0.214]];
        let color = [0.04, 0.3, 0.8];
        let found = Overlay::of(&texels).over(color);
        for channel in 0..3 {
            let wanted = texels.iter().map(|texel| overlay_of_the_shader(f64::from(texel[channel]), color[channel])).sum::<f64>() / 2.0;
            assert!((found[channel] - wanted).abs() < 1e-6, "{channel}: {} is not {wanted}", found[channel]);
        }
        // The grey in the middle changes nothing.
        let grey = Overlay::of(&[[srgb_to_linear(0.5); 3]]).over(color);
        assert!(grey.iter().zip(color).all(|(found, wanted)| (found - wanted).abs() < 1e-6), "{grey:?}");
    }

    #[test]
    fn the_share_of_the_middle_table_is_the_mean_over_the_noise() {
        let texels: Vec<u8> = (0..256).map(|texel: u32| (texel * texel % 251) as u8).collect();
        let breakup = Breakup::new([16, 16], &texels).unwrap();
        for noise in [0.0, 0.3, 1.0] {
            for cover in [0.0, 0.1, 0.37, 0.5, 0.75, 0.9, 1.0] {
                let wanted = texels.iter()
                    .map(|texel| (4.0 * (f64::from(*texel) / 255.0 * (0.4 * noise + 0.6) - (1.0 - cover))).clamp(0.0, 1.0))
                    .sum::<f64>() / texels.len() as f64;
                let found = breakup.share(cover, noise);
                assert!((found - wanted).abs() < 1e-9, "{noise} {cover}: {found} is not {wanted}");
            }
        }
    }

    #[test]
    fn a_climate_has_the_texture_of_its_entry() {
        let overlays: Vec<Overlay> = [0.1, 0.2, 0.3, 0.4].map(|grey| Overlay::of(&[[grey; 3]])).into();
        let bedrock = Overlay::of(&[[0.7; 3]]);
        let textures = GroundTextures::new(vec![0, 1, 2, 3], overlays.clone(), bedrock);
        // The humidity goes to the right and the temperature down. 1 is still the last entry.
        for (climate, wanted) in [([0.2, 0.2], 0), ([0.5, 0.49], 1), ([0.49, 0.5], 2), ([1.0, 1.0], 3)] {
            assert_eq!(textures.soil(climate), &overlays[wanted], "{climate:?}");
        }
        assert_eq!(textures.bedrock(), &bedrock);
    }
}
