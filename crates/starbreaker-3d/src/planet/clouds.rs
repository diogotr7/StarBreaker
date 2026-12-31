//! The clouds of a body, by the rule of the game: [`VolumeClouds`] has the values, [`CloudRule`] the rule.
//!
//! The game draws its clouds as a volume (`PlanetVolumetricClouds` shaders, `GetCloudProperties`). At each point
//! (WOR-4738, compared with a frame of microTech and one of Hurston):
//!
//! - The property map of the body gives a type, a place on the tint gradient and a cover. Where the game changes
//!   that map (`dynamic`), it adds the type offset map to the type and multiplies the cover by the stencil map.
//!   No sun and no weather come into it: `WindMap` is empty on each body.
//! - The type map has a row for each depth in the cloud layer and a column for each type: density, shape, kind of
//!   noise and occlusion.
//! - Two noise volumes cut into the density. Far away they are read at a high level, where they are almost even.
//!
//! Lengths in this file are kilometres on a planet of [`GAME_RADIUS`], as in the game: heights are scaled with the
//! radius of the body, coefficients and noise are not.

use glam::DVec3;
use serde::{Deserialize, Serialize};

use super::air::GAME_RADIUS;
use super::cloud_volume::Volume;

/// The part of the extinction that is scatter, for the files that do not name it (`stanton2`, `pyro2`, `pyro5`,
/// `ellis3`). Not proven: each file that has `Albedo` has this value, and so has the Mie part of the air.
const ALBEDO: f32 = 0.9;

/// The most octaves that the game draws. Not in the game data: on a frame of microTech, whose data has 4, the light of the
/// clouds is that of 3 octaves within 3 %, and 4 are 30 % too bright (WOR-4738).
const MOST_OCTAVES: u32 = 3;

/// The volumetric clouds, which also colour a gas giant. Images are P4k paths.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VolumeClouds {
    /// The bottom and the top of the layer, in kilometres.
    pub heights: [f32; 2],
    /// Type, place on the tint gradient and cover, by longitude and latitude.
    pub property_map: String,
    /// The game reads the property map this far to the right. The stencil and the type offset have no shift.
    pub u_offset: f32,
    /// Type across, depth down.
    pub type_map: String,
    pub tint_gradient: Option<String>,
    /// The game changes the property map at run time, with the two maps below.
    pub dynamic: bool,
    pub stencil: Option<String>,
    pub type_offset: Option<String>,
    pub shape_noise: CloudNoise,
    pub erosion_noise: CloudNoise,
    pub scattering: CloudScattering,
    pub shape: CloudShape,
}

/// A noise volume.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloudNoise {
    pub path: String,
    /// What the values 0 and 1 of the volume stand for.
    pub range: [f32; 2],
    pub level_bias: f32,
}

/// How the clouds scatter light. The names are those of the game data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudScattering {
    /// The scatter per kilometre. A newer layout has `BetaEx`, the extinction, in its place.
    #[serde(rename(deserialize = "Beta"))]
    pub scatter: Option<[f32; 3]>,
    #[serde(rename(deserialize = "BetaEx"))]
    pub extinction: Option<[f32; 3]>,
    #[serde(rename(deserialize = "Albedo"))]
    pub albedo: Option<f32>,
    #[serde(rename(deserialize = "FwdEccentricity"))]
    pub forward: f32,
    #[serde(rename(deserialize = "BwdEccentricity"))]
    pub backward: f32,
    #[serde(rename(deserialize = "PreferredScatteringDirection"))]
    pub preferred: f32,
    /// The light that is scattered many times is a sum of weaker and more even copies of the first scatter.
    #[serde(rename(deserialize = "NumOctaves"))]
    pub octaves: u32,
    #[serde(rename(deserialize = "OctaveAttenuation"))]
    pub octave_attenuation: f32,
    #[serde(rename(deserialize = "OctaveContribution"))]
    pub octave_contribution: f32,
    #[serde(rename(deserialize = "OctaveEccentricityAttenuation"))]
    pub octave_eccentricity: f32,
    #[serde(rename(deserialize = "EdgeAlbedoControl"))]
    pub edge: CloudEdge,
}

/// Thin cloud absorbs more.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudEdge {
    #[serde(rename(deserialize = "Amplitude"))]
    pub amplitude: f32,
    #[serde(rename(deserialize = "DensityRamp"))]
    pub density_ramp: f32,
    #[serde(rename(deserialize = "DensityFalloff"))]
    pub density_falloff: f32,
    #[serde(rename(deserialize = "OpticalDepthFalloff"))]
    pub depth_falloff: f32,
    #[serde(rename(deserialize = "AmbientOcclusionInfluence"))]
    pub occlusion: f32,
}

/// How the noise cuts the clouds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudShape {
    /// Without it the cover does not count, and the shape noise has one channel.
    #[serde(rename(deserialize = "UseImprovedCloudShaping"))]
    pub improved: bool,
    /// Repeats of the noise per kilometre.
    #[serde(rename(deserialize = "ShapeNoiseTileFactor"))]
    pub shape_tiles: f32,
    #[serde(rename(deserialize = "ErosionNoiseTileFactor"))]
    pub erosion_tiles: f32,
    #[serde(rename(deserialize = "ErosionScale"))]
    pub erosion: f32,
    #[serde(rename(deserialize = "DetailedDensityBlendInScale"))]
    pub blend_scale: f32,
    #[serde(rename(deserialize = "DetailedDensityBlendInBias"))]
    pub blend_bias: f32,
    #[serde(rename(deserialize = "ShapeFactorControl"))]
    pub control: f32,
}

impl CloudScattering {
    pub(super) fn drawn_octaves(&self) -> u32 {
        self.octaves.min(MOST_OCTAVES)
    }

    /// Scatter and extinction per kilometre.
    pub(super) fn coefficients(&self) -> Result<[DVec3; 2], String> {
        let albedo = f64::from(self.albedo.unwrap_or(ALBEDO));
        let rgb = |values: [f32; 3]| DVec3::from_array(values.map(f64::from));
        match (self.scatter, self.extinction) {
            (Some(scatter), None) => Ok([rgb(scatter), rgb(scatter) / albedo]),
            (None, Some(extinction)) => Ok([rgb(extinction) * albedo, rgb(extinction)]),
            _ => Err("the clouds need one of Beta and BetaEx".into()),
        }
    }
}

/// An image with linear filtering, red to alpha.
pub(super) struct Map {
    pub size: [usize; 2],
    pub texels: Vec<[f32; 4]>,
    /// The game repeats a global map on both axes and holds the edges of the others.
    pub repeats: bool,
}

impl Map {
    pub(super) fn at(&self, [u, v]: [f64; 2]) -> [f64; 4] {
        let [(left, right, across), (top, bottom, down)] = [0, 1].map(|axis| {
            let size = self.size[axis] as i64;
            let at = [u, v][axis] * size as f64 - 0.5;
            let texel = |index: i64| if self.repeats { index.rem_euclid(size) } else { index.clamp(0, size - 1) } as usize;
            (texel(at.floor() as i64), texel(at.floor() as i64 + 1), at - at.floor())
        });
        let mix = |first: [f64; 4], second: [f64; 4], part: f64| std::array::from_fn(|channel| first[channel] + (second[channel] - first[channel]) * part);
        let row = |row: usize| mix(self.texel(left, row), self.texel(right, row), across);
        mix(row(top), row(bottom), down)
    }

    fn texel(&self, column: usize, row: usize) -> [f64; 4] {
        self.texels[row * self.size[0] + column].map(f64::from)
    }
}

/// What the maps say of a place on the body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CloudPlace {
    pub kind: f64,
    /// The place on the tint gradient.
    pub tint: f64,
    pub cover: f64,
}

/// The images of [`VolumeClouds`] and what the rule needs of its values.
pub(super) struct CloudRule<'a> {
    pub clouds: &'a VolumeClouds,
    pub property: Map,
    pub types: Map,
    pub stencil: Option<Map>,
    pub type_offset: Option<Map>,
    pub shape_noise: Volume,
    pub erosion_noise: Volume,
    /// The distances of the bottom and the top of the layer from the centre.
    pub layer: [f64; 2],
    /// The levels at which the noise is read.
    pub levels: [f64; 2],
}

impl CloudRule<'_> {
    /// Where the noise is read when a picture has `length` between two pixels.
    pub(super) fn levels(clouds: &VolumeClouds, shape: &Volume, erosion: &Volume, length: f64) -> [f64; 2] {
        [(&clouds.shape_noise, clouds.shape.shape_tiles, shape), (&clouds.erosion_noise, clouds.shape.erosion_tiles, erosion)]
            .map(|(noise, tiles, volume)| (length * f64::from(tiles) * volume.width() as f64).log2() + f64::from(noise.level_bias))
    }

    /// The bottom and the top of the layer on a body with this radius in metres.
    pub(super) fn layer(clouds: &VolumeClouds, radius: f64) -> [f64; 2] {
        clouds.heights.map(|height| GAME_RADIUS * (1.0 + f64::from(height) * 1000.0 / radius))
    }

    pub(super) fn place(&self, [u, v]: [f64; 2]) -> CloudPlace {
        let [kind, tint, cover, _] = self.property.at([u + f64::from(self.clouds.u_offset), v]);
        let first = |map: &Option<Map>| map.as_ref().map(|map| map.at([u, v])[0]);
        let cover = if self.clouds.shape.improved { cover * first(&self.stencil).unwrap_or(1.0) } else { 1.0 };
        CloudPlace { kind: kind + first(&self.type_offset).unwrap_or(0.0), tint, cover }
    }

    /// The density and the occlusion at the distance `radius` from the centre in the direction `up`.
    pub(super) fn density(&self, place: &CloudPlace, up: DVec3, radius: f64) -> [f64; 2] {
        let shape = &self.clouds.shape;
        let [bottom, top] = self.layer;
        let [density, shaping, noise_kind, occlusion] = self.types.at([place.kind, (top - radius) / (top - bottom)]);
        let density = density * place.cover;
        let lowest = 1.0 - (density * f64::from(shape.control) * (1.0 - shaping)).clamp(0.0, 1.0);
        if density <= 0.0 || lowest >= 1.0 {
            return [0.0, occlusion];
        }
        let noise = |volume: &Volume, tiles: f32, level: f64| volume.at((up * radius * f64::from(tiles)).to_array(), level);
        let mix = |first: f64, second: f64, part: f64| first + (second - first) * part;
        let [low, high] = self.clouds.shape_noise.range.map(f64::from);
        let [first, second] = noise(&self.shape_noise, shape.shape_tiles, self.levels[0]).map(|value| mix(low, high, value).clamp(0.0, 1.0));
        let cut = if shape.improved { mix(first, second, noise_kind) } else { first };
        let shaped = ((cut - lowest) / (1.0 - lowest)).clamp(0.0, 1.0);
        if shaped == 0.0 {
            return [0.0, occlusion];
        }
        let [erosion, _] = noise(&self.erosion_noise, shape.erosion_tiles, self.levels[1]);
        let erosion = f64::from(shape.erosion) * mix(1.0 - erosion, erosion, noise_kind);
        // A full erosion leaves nothing.
        let eroded = if erosion < 1.0 { ((shaped - erosion) / (1.0 - erosion)).clamp(0.0, 1.0) } else { 0.0 };
        let detail = (f64::from(shape.blend_bias) + f64::from(shape.blend_scale) * shaping).clamp(0.0, 1.0);
        [eroded * mix(density, 1.0, detail), occlusion]
    }
}
