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
//! - The wind turns the property map around the axis of the body, and the shape noise by a part of that ([`CloudWind`]).
//!   The stencil map, the type offset map and the erosion noise stay.
//! - A fixed wind leans both noises, more to the top of the layer ([`CloudLean`]). It does not depend on the time.
//!
//! Lengths in this file are kilometres on a planet of [`GAME_RADIUS`], as in the game: heights are scaled with the
//! radius of the body, coefficients and noise are not.

use std::f64::consts::TAU;

use glam::{DMat3, DVec3};
use serde::{Deserialize, Serialize};

use super::air::GAME_RADIUS;
use super::cloud_volume::Volume;

/// The part of the extinction that is scatter, for the files that do not name it (`stanton2`, `pyro2`, `pyro5`,
/// `ellis3`). Each file that has `Albedo` has this value, and so has the game in a GPU frame of `stanton2` (WOR-4761).
const ALBEDO: f32 = 0.9;

/// `MaxNumCloudMsOctaves` of the shader.
const MOST_OCTAVES: u32 = 4;

/// The clouds move with this part of `WindSpeed`. It is not in the settings of the clouds and in no shader, which gets the finished
/// shift (`GlobalPropertyMapUOffset`). Measured: 5 GPU frames of `stanton4` and `stanton1`, up to 574 s, agree to the last digits
/// of their 32-bit numbers (WOR-4973).
const DRAWN_WIND: f64 = 1.0 / 6.0;

/// Kilometres per hour in one metre per second.
const KMH: f64 = 3.6;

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
    pub in_air: CloudsInAir,
    pub sun_map: SunMap,
    pub wind: CloudWind,
}

/// How the wind moves the clouds. The time is that of the engine, 0 when the game starts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct CloudWind {
    /// `WindSpeed`, in kilometres per hour. 0 for clouds that do not move.
    pub speed: f32,
    /// `ShapeNoiseWindSpeedRatio`: the shape noise turns by this part of the turn of the property map.
    pub noise_ratio: f32,
}

impl VolumeClouds {
    /// What a second adds to the shift [`Self::u_offset`]: a part of a turn, at the top of the layer over a ground of the air
    /// with this radius in metres.
    pub fn turns_per_second(&self, radius: f64) -> f64 {
        -f64::from(self.wind.speed) / KMH * DRAWN_WIND / (TAU * (radius + f64::from(self.heights[1]) * 1000.0))
    }

    /// The turn of both noises by [`CloudLean::max_offset`], as a part of a turn, over a ground of the air with this radius in metres.
    /// 5 GPU frames have it: `stanton4`, `stanton1`, and `stanton2`, whose clouds do not move (WOR-4998).
    pub fn lean(&self, radius: f64) -> f64 {
        -f64::from(self.shape.lean.max_offset) * 1000.0 / (TAU * (radius + f64::from(self.heights[1]) * 1000.0))
    }

    /// If the wind moves them.
    pub fn moves(&self) -> bool {
        self.wind.speed != 0.0
    }
}

/// How the game keeps the sunlight in the clouds: `Shadows` of the file. The nodes have the rule (`planet_clouds_sun.rs` of `starbreaker-nodes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SunMap {
    #[serde(rename(deserialize = "OpticalDensityWeight"))]
    pub weight: f32,
    /// The map does not go under this part of the light.
    #[serde(rename(deserialize = "FullShadowTransmittanceThreshold"))]
    pub darkest: f32,
    #[serde(rename(deserialize = "LocalShadows"))]
    pub near: SunMapNear,
}

/// The real steps over the last part of the way to a point. Where they are off the map goes to the point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SunMapNear {
    #[serde(rename(deserialize = "Enabled"))]
    pub enabled: bool,
    #[serde(rename(deserialize = "NumSteps"))]
    pub steps: u32,
    /// In kilometres of the body: GPU frames of `stanton1`, `stanton2` and `stanton4` have it as `LocalShadowOffset` × `RangeDepth` (WOR-5100).
    #[serde(rename(deserialize = "TotalDistance"))]
    pub length: f32,
    #[serde(rename(deserialize = "Nonlinearity"))]
    pub growth: f32,
}

/// The mean cloud layer that the game puts into its table of the light that the air scatters many times (`AtmosphereLuts`). It is
/// for the whole body, and apart from the clouds that you see. `air::clouded` has the rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudsInAir {
    /// Factors on [`VolumeClouds::heights`].
    #[serde(rename(deserialize = "MinCloudHeightScale"))]
    pub bottom_scale: f32,
    #[serde(rename(deserialize = "MaxCloudHeightScale"))]
    pub top_scale: f32,
    /// On `Beta` or `BetaEx` of [`CloudScattering`], the one that the file has.
    #[serde(rename(deserialize = "BetaScale"))]
    pub scale: f32,
    /// An older layout has this factor on the extinction in place of `Albedo`.
    #[serde(rename(deserialize = "BetaExScale"))]
    pub extinction_scale: Option<f32>,
    #[serde(rename(deserialize = "Albedo"))]
    pub albedo: Option<f32>,
    #[serde(rename(deserialize = "Coverage"))]
    pub cover: f32,
    #[serde(rename(deserialize = "DensityMean"))]
    pub density: f32,
    #[serde(rename(deserialize = "DensityStd"))]
    pub density_spread: f32,
    /// How sudden the bottom and the top of the layer are.
    #[serde(rename(deserialize = "DensityGradientControl"))]
    pub edge: f32,
    /// The length of a cloud, for a layer of height 1. The older layout does not have it, and each file that has it has 1.
    #[serde(rename(deserialize = "CloudPatchSize"), default = "one")]
    pub patch_size: f32,
}

fn one() -> f32 {
    1.0
}

impl CloudsInAir {
    /// The extinction per kilometre, and the part of it that is scatter. The two layouts agree: `stanton4` has the albedo that
    /// the older factors of the other bodies give, 0.81.
    pub(super) fn coefficients(&self, scattering: &CloudScattering) -> Result<(DVec3, f64), String> {
        let [scatter, extinction] = scattering.coefficients()?;
        let scale = f64::from(self.scale);
        match (self.albedo.map(f64::from), self.extinction_scale.map(f64::from)) {
            (Some(albedo), None) if scattering.scatter.is_some() => Ok((scatter * scale / albedo, albedo)),
            (Some(albedo), None) => Ok((extinction * scale, albedo)),
            (None, Some(extinction_scale)) if scattering.scatter.is_some() => {
                Ok((extinction * extinction_scale, scattering.albedo() * scale / extinction_scale))
            }
            _ => Err("AtmosphereLuts of the clouds needs one of Albedo and BetaExScale".into()),
        }
    }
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
    /// The air dims the sunlight of an octave as little as the cloud does, and it dims the forward part one time more.
    /// Most files do not name it: the game has it on for `stanton4`, which is one of them (WOR-4761).
    #[serde(rename(deserialize = "UseSunlightOctaveAttenuation"), default = "on")]
    pub air_octaves: bool,
    /// The cloud around a point dims the forward part over this length, in kilometres of the body.
    #[serde(rename(deserialize = "LocalAsymmetryEstimateUnitLength"))]
    pub local_length: f32,
    #[serde(rename(deserialize = "EdgeAlbedoControl"))]
    pub edge: CloudEdge,
    #[serde(rename(deserialize = "Ao"), default)]
    pub occlusion: CloudOcclusion,
}

fn on() -> bool {
    true
}

/// How much cloud takes the light of the sky.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudOcclusion {
    #[serde(rename(deserialize = "Strength"))]
    pub strength: f32,
    /// The part of the strength that goes with the density at the point.
    #[serde(rename(deserialize = "LocalInfluence"))]
    pub local: f32,
}

/// Only `nyx1` has the part `Ao`. These are its values, and the game has the same ones for `stanton4` (WOR-4761).
impl Default for CloudOcclusion {
    fn default() -> Self {
        Self { strength: 5.0, local: 0.5 }
    }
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
    #[serde(rename(deserialize = "Wind"))]
    pub lean: CloudLean,
}

/// The fixed wind that leans the clouds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudLean {
    /// How far the top of the layer moves, in kilometres.
    #[serde(rename(deserialize = "MaxOffset"))]
    pub max_offset: f32,
    /// The part of it that counts is the bias + the scale * the shape value of the type map, from 0 to 1.
    #[serde(rename(deserialize = "ShapeImpactScale"))]
    pub scale: f32,
    #[serde(rename(deserialize = "ShapeImpactBias"))]
    pub bias: f32,
}

impl CloudScattering {
    pub(super) fn drawn_octaves(&self) -> u32 {
        self.octaves.min(MOST_OCTAVES)
    }

    /// The factor on the depth to the sun from one octave to the next. The game never dims an octave less than it weakens
    /// it, or the cloud would give more light than it gets: for `stanton4`, with 0.25 and a contribution of 1, it has 1 (WOR-4761).
    pub(super) fn drawn_attenuation(&self) -> f32 {
        self.octave_attenuation.max(self.octave_contribution)
    }

    fn albedo(&self) -> f64 {
        self.albedo.unwrap_or(ALBEDO).into()
    }

    /// Scatter and extinction per kilometre.
    pub(super) fn coefficients(&self) -> Result<[DVec3; 2], String> {
        let albedo = self.albedo();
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
    /// The size of the copy of the property map that the game makes for a `dynamic` body (`GlobalPropertyMapGenCS`).
    /// It is the size of the bound map in the GPU frames of microTech and Hurston (WOR-4973, WOR-4976), and in no file.
    const GAME_COPY: [usize; 2] = [2048, 1024];

    /// The copy of a property map that the game makes for a `dynamic` body: a linear read at each texel of the copy, so a file with
    /// 2048 rows gives the mean of each pair of rows. A smaller file stays as it is: no frame shows what the game does with one.
    pub(super) fn game_copy(self) -> Self {
        let size @ [width, height] = Self::GAME_COPY;
        if self.size[0] < width || self.size[1] < height {
            return self;
        }
        let texel = |index: usize| self.at([((index % width) as f64 + 0.5) / width as f64, ((index / width) as f64 + 0.5) / height as f64]);
        Self { size, texels: (0..width * height).map(|index| texel(index).map(|value| value as f32)).collect(), repeats: self.repeats }
    }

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
    /// [`CloudScattering::local_length`] in kilometres of the game.
    pub local_length: f64,
    /// The turn of the property map since the cloud time 0: [`VolumeClouds::turns_per_second`] times the cloud time.
    pub drift: f64,
    /// [`VolumeClouds::lean`].
    pub lean: f64,
}

impl CloudRule<'_> {
    /// Where the noise is read when a picture has `length` between two pixels.
    pub(super) fn levels(clouds: &VolumeClouds, shape: &Volume, erosion: &Volume, length: f64) -> [f64; 2] {
        [(&clouds.shape_noise, clouds.shape.shape_tiles, shape), (&clouds.erosion_noise, clouds.shape.erosion_tiles, erosion)]
            .map(|(noise, tiles, volume)| (length * f64::from(tiles) * volume.width() as f64).log2() + f64::from(noise.level_bias))
    }

    /// The length `kilometres` of a body whose ground of the air has this radius in metres, on the planet of the game.
    pub(super) fn game_length(kilometres: f32, radius: f64) -> f64 {
        GAME_RADIUS * f64::from(kilometres) * 1000.0 / radius
    }

    /// The bottom and the top of the layer for a ground of the air with this radius in metres.
    pub(super) fn layer(clouds: &VolumeClouds, radius: f64) -> [f64; 2] {
        clouds.heights.map(|height| GAME_RADIUS + Self::game_length(height, radius))
    }

    pub(super) fn place(&self, [u, v]: [f64; 2]) -> CloudPlace {
        let [kind, tint, cover, _] = self.property.at([u + f64::from(self.clouds.u_offset) + self.drift, v]);
        let first = |map: &Option<Map>| map.as_ref().map(|map| map.at([u, v])[0]);
        let cover = if self.clouds.shape.improved { cover * first(&self.stencil).unwrap_or(1.0) } else { 1.0 };
        CloudPlace { kind: kind + first(&self.type_offset).unwrap_or(0.0), tint, cover }
    }

    /// The density and the occlusion at the distance `radius` from the centre in the direction `up`. No cloud has the occlusion 1.
    pub(super) fn density(&self, place: &CloudPlace, up: DVec3, radius: f64) -> [f64; 2] {
        let shape = &self.clouds.shape;
        let [bottom, top] = self.layer;
        let depth = (top - radius) / (top - bottom);
        let [density, shaping, noise_kind, occlusion] = self.types.at([place.kind, depth]);
        let density = density * place.cover;
        let lowest = 1.0 - (density * f64::from(shape.control) * (1.0 - shaping)).clamp(0.0, 1.0);
        if density <= 0.0 || lowest >= 1.0 {
            return [0.0, 1.0];
        }
        let noise = |volume: &Volume, up: DVec3, tiles: f32, level: f64| volume.at((up * radius * f64::from(tiles)).to_array(), level);
        let mix = |first: f64, second: f64, part: f64| first + (second - first) * part;
        let [low, high] = self.clouds.shape_noise.range.map(f64::from);
        let turn = |turns: f64, up: DVec3| DMat3::from_rotation_z(TAU * turns) * up;
        let part = (f64::from(shape.lean.bias) + f64::from(shape.lean.scale) * shaping).clamp(0.0, 1.0) * (1.0 - depth);
        let up = up.lerp(turn(self.lean, up), part).normalize();
        let turned = turn(f64::from(self.clouds.u_offset) + f64::from(self.clouds.wind.noise_ratio) * self.drift, up);
        let [first, second] = noise(&self.shape_noise, turned, shape.shape_tiles, self.levels[0]).map(|value| mix(low, high, value).clamp(0.0, 1.0));
        let cut = if shape.improved { mix(first, second, noise_kind) } else { first };
        let shaped = ((cut - lowest) / (1.0 - lowest)).clamp(0.0, 1.0);
        if shaped == 0.0 {
            return [0.0, 1.0];
        }
        let [erosion, _] = noise(&self.erosion_noise, up, shape.erosion_tiles, self.levels[1]);
        let erosion = f64::from(shape.erosion) * mix(1.0 - erosion, erosion, noise_kind);
        // A full erosion leaves nothing.
        let eroded = if erosion < 1.0 { ((shaped - erosion) / (1.0 - erosion)).clamp(0.0, 1.0) } else { 0.0 };
        let detail = (f64::from(shape.blend_bias) + f64::from(shape.blend_scale) * shaping).clamp(0.0, 1.0);
        let CloudOcclusion { strength, local } = self.clouds.scattering.occlusion;
        let taken = (1.0 - occlusion) * f64::from(strength) * mix(1.0, shaped, f64::from(local)) * place.cover;
        [eroded * mix(density, 1.0, detail), occlusion / (occlusion + taken)]
    }
}
