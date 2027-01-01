//! What a 3D material reads to draw the clouds of a body as the volume that they are: [`VolumeImages`].
//!
//! The values are those of [`CloudRule`], and the images are PNG files with 8 bits that hold linear numbers in each channel, alpha too:
//!
//! - `<container>.cloud_property.png`: type, place on the tint gradient and cover. The wind turns it.
//! - `<container>.cloud_still.png`: type offset in red and stencil in green, which the wind does not turn.
//! - `<container>.cloud_types.png`: the type map. Its alpha is the occlusion.
//! - `<noise>.slices.png`, beside the noise in the game data: all levels of a noise volume, see [`Atlas`].

use serde_json::{Value as Json, json};
use starbreaker_nodes::{ByShape, CloudDensity, CloudEdgeRule, CloudNoiseImage, CloudSunMap, NearSteps, extinction_to_sun};
use starbreaker_p4k::MappedP4k;

use super::air::GAME_RADIUS;
use super::cloud_volume::Volume;
use super::clouds::{CloudNoise, CloudRule, Map, VolumeClouds};
use super::images::color_exr;
use super::{Planet, planet_error};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, normalize_source_path, replace_extension};
use crate::pipeline::{encode_png_rgba, tag_png_color_encoding};

/// A repeating volume as one flat image. Each level has its slices in rows of [`Self::ACROSS`], the largest level at the top.
/// The cell of slice z has that slice in red and green and the next one, which for the last is the first, in blue and alpha: one
/// read gives both sides of a filter in depth. Around each cell is a border of one texel from its other side.
#[derive(Debug)]
struct Atlas {
    size: [usize; 2],
    /// The side of each level and the row of texels where it starts, from the top.
    levels: Vec<[usize; 2]>,
    texels: Vec<u8>,
}

impl Atlas {
    const ACROSS: usize = 16;

    /// `None` if a level is no cube.
    fn of(volume: &Volume) -> Option<Self> {
        let cubes = volume.cubes()?;
        let width = Self::ACROSS * (volume.width() + 2);
        let (mut levels, mut height) = (Vec::new(), 0);
        for (side, _) in &cubes {
            levels.push([*side, height]);
            height += side.div_ceil(Self::ACROSS) * (side + 2);
        }
        let mut texels = vec![0; 4 * width * height];
        for ((side, cube), [_, top]) in cubes.into_iter().zip(&levels) {
            let cell = side + 2;
            for slice in 0..side {
                let [left, top] = [slice % Self::ACROSS * cell, top + slice / Self::ACROSS * cell];
                for (row, column) in (0..cell).flat_map(|row| (0..cell).map(move |column| (row, column))) {
                    // The border: the texel before the first is the last.
                    let [x, y] = [column, row].map(|place| (place + side - 1) % side);
                    let [[red, green], [blue, alpha]] = [slice, (slice + 1) % side].map(|z| cube[(z * side + y) * side + x]);
                    let start = 4 * ((top + row) * width + left + column);
                    texels[start..start + 4].copy_from_slice(&[red, green, blue, alpha].map(byte));
                }
            }
        }
        Some(Self { size: [width, height], levels, texels })
    }
}

fn byte(value: f32) -> u8 {
    (value * 255.0).round() as u8
}

/// Type offset in red and stencil in green, with the larger size of the two. `None` for a body with neither.
fn still(rule: &CloudRule) -> Option<([usize; 2], Vec<u8>)> {
    let maps = [(&rule.type_offset, 0.0), (&rule.stencil, 1.0)];
    let side = |axis: usize| maps.iter().filter_map(|(map, _)| map.as_ref()).map(|map| map.size[axis]).max();
    let size = [side(0)?, side(1)?];
    let texels = (0..size[0] * size[1]).flat_map(|texel| {
        let uv = [(texel % size[0]) as f64 + 0.5, (texel / size[0]) as f64 + 0.5];
        let uv = [uv[0] / size[0] as f64, uv[1] / size[1] as f64];
        // A map that the body lacks changes nothing.
        let [offset, stencil] = maps.each_ref().map(|(map, none)| map.as_ref().map_or(*none, |map| map.at(uv)[0]) as f32);
        [offset, stencil, 0.0, 1.0].map(byte)
    });
    Some((size, texels.collect()))
}

fn png([width, height]: [usize; 2], texels: Vec<u8>) -> Option<Vec<u8>> {
    Some(tag_png_color_encoding(encode_png_rgba(width as u32, height as u32, texels)?, false))
}

/// The exported image of a noise, with the values that go with it.
struct NoiseFile {
    image: String,
    size: [usize; 2],
    /// [`Atlas::levels`].
    levels: Vec<[usize; 2]>,
    tiles: f32,
    level_bias: f32,
    range: [f32; 2],
}

impl NoiseFile {
    fn record(&self) -> Json {
        let levels: Vec<Json> = self.levels.iter().map(|[side, top]| json!({ "side": side, "top": top })).collect();
        json!({
            "image": self.image, "size": self.size, "slices_across": Atlas::ACROSS, "levels": levels, "tiles": self.tiles, "level_bias": self.level_bias, "range": self.range,
        })
    }

    fn nodes(&self) -> CloudNoiseImage<'_> {
        CloudNoiseImage {
            image: &self.image, size: self.size, across: Atlas::ACROSS, levels: &self.levels, tiles: self.tiles.into(), level_bias: self.level_bias.into(),
            range: self.range.map(f64::from),
        }
    }
}

/// The exported images, as export paths, and the values that go with them.
pub(super) struct VolumeImages {
    property: String,
    still: Option<String>,
    types: String,
    tint: Option<String>,
    /// The shape noise and the erosion noise.
    noises: [NoiseFile; 2],
    lean: f64,
    /// [`CloudRule::layer`].
    layer: [f64; 2],
}

impl VolumeImages {
    /// Writes the images below `Data/`. `radius` is that of the ground of the air in metres.
    pub(super) fn export(p4k: &MappedP4k, planet: &Planet, rule: &CloudRule, radius: f64, files: &mut OutputFiles) -> Result<Self, Error> {
        let clouds = rule.clouds;
        let failed = |path: &str| planet_error(path, "the image of the clouds could not be written as PNG");
        let source = |path: &str| normalize_source_path(p4k, path);
        let container = source(&planet.container);
        let of_body = |name: &str| replace_extension(&container, &format!(".{name}.png"));
        let map = |map: &Map, opaque: bool| {
            let texels = map.texels.iter().flat_map(|&[red, green, blue, alpha]| [red, green, blue, if opaque { 1.0 } else { alpha }].map(byte));
            png(map.size, texels.collect())
        };
        let mut noise = |noise: &CloudNoise, volume: &Volume, tiles: f32| {
            let atlas = Atlas::of(volume).ok_or_else(|| planet_error(&noise.path, "the noise of the clouds is no cube"))?;
            let image = png(atlas.size, atlas.texels).ok_or_else(|| failed(&noise.path))?;
            let image = insert_binary_file(files, replace_extension(&source(&noise.path), ".slices.png"), image);
            Ok::<_, Error>(NoiseFile { image, size: atlas.size, levels: atlas.levels, tiles, level_bias: noise.level_bias, range: noise.range })
        };
        let noises = [
            noise(&clouds.shape_noise, &rule.shape_noise, clouds.shape.shape_tiles)?,
            noise(&clouds.erosion_noise, &rule.erosion_noise, clouds.shape.erosion_tiles)?,
        ];
        let still = still(rule).map(|(size, texels)| png(size, texels).ok_or_else(|| failed(&planet.container))).transpose()?;
        Ok(Self {
            property: insert_binary_file(files, of_body("cloud_property"), map(&rule.property, true).ok_or_else(|| failed(&clouds.property_map))?),
            still: still.map(|image| insert_binary_file(files, of_body("cloud_still"), image)),
            types: insert_binary_file(files, of_body("cloud_types"), map(&rule.types, false).ok_or_else(|| failed(&clouds.type_map))?),
            // The same file as `surface.tint_gradient` of a gas giant.
            tint: clouds.tint_gradient.as_deref()
                .map(|path| Ok::<_, Error>(insert_binary_file(files, replace_extension(&source(path), ".exr"), color_exr(p4k, path)?)))
                .transpose()?,
            noises,
            lean: clouds.lean(radius),
            layer: rule.layer,
        })
    }

    /// What the nodes read for the density.
    pub(super) fn density(&self, clouds: &VolumeClouds) -> CloudDensity<'_> {
        let (shape, occlusion) = (&clouds.shape, &clouds.scattering.occlusion);
        let [shape_noise, erosion_noise] = self.noises.each_ref().map(NoiseFile::nodes);
        CloudDensity {
            property_map: &self.property,
            still_map: self.still.as_deref(),
            type_map: &self.types,
            shape_noise,
            erosion_noise,
            ground: GAME_RADIUS,
            layer: self.layer,
            shift: clouds.u_offset.into(),
            noise_ratio: clouds.wind.noise_ratio.into(),
            improved_shaping: shape.improved,
            shape_control: shape.control.into(),
            erosion: shape.erosion.into(),
            detail: ByShape { scale: shape.blend_scale.into(), bias: shape.blend_bias.into() },
            lean_turns: self.lean,
            lean: ByShape { scale: shape.lean.scale.into(), bias: shape.lean.bias.into() },
            occlusion_strength: occlusion.strength.into(),
            occlusion_local: occlusion.local.into(),
        }
    }

    /// The record `clouds.volume`. Lengths are in metres, except in what counts for each kilometre of the game.
    pub(super) fn record(&self, planet: &Planet, extinction: [f64; 3]) -> Option<Json> {
        let clouds = planet.volume_clouds.as_ref()?;
        let (shape, scattering) = (&clouds.shape, &clouds.scattering);
        let [shape_noise, erosion_noise] = self.noises.each_ref().map(NoiseFile::record);
        let sunlight = sun_map(clouds, planet);
        Some(json!({
            "property_map": self.property,
            "still_map": self.still,
            "type_map": self.types,
            "tint_gradient": self.tint,
            "shape_noise": shape_noise,
            "erosion_noise": erosion_noise,
            "game_kilometres": GAME_RADIUS / planet.air_radius(),
            "shift": clouds.u_offset,
            "improved_shaping": shape.improved,
            "shape_control": shape.control,
            "erosion": shape.erosion,
            "detail": { "scale": shape.blend_scale, "bias": shape.blend_bias },
            "lean": { "turns": self.lean, "scale": shape.lean.scale, "bias": shape.lean.bias },
            "edge": scattering.edge,
            "occlusion": scattering.occlusion,
            "extinction_to_sun": extinction_to_sun(extinction),
            "sun_map": {
                "weight": clouds.sun_map.weight,
                "deepest": sunlight.deepest,
                "to_ground": sunlight.to_ground,
                "near": clouds.sun_map.near.enabled.then(|| json!({
                    "steps": clouds.sun_map.near.steps, "length": f64::from(clouds.sun_map.near.length) * 1000.0, "growth": clouds.sun_map.near.growth,
                })),
            },
            "local_length": f64::from(scattering.local_length) * 1000.0,
            "phases": {
                "forward": scattering.forward,
                "backward": scattering.backward,
                "preferred": scattering.preferred,
                "octaves": scattering.drawn_octaves(),
                "attenuation": scattering.drawn_attenuation(),
                "contribution": scattering.octave_contribution,
                "eccentricity": scattering.octave_eccentricity,
                "air_octaves": scattering.air_octaves,
            },
        }))
    }
}

/// `Shadows` for the nodes.
pub(super) fn sun_map(clouds: &VolumeClouds, planet: &Planet) -> CloudSunMap {
    let map = &clouds.sun_map;
    CloudSunMap {
        weight: map.weight.into(),
        deepest: -f64::from(map.darkest).ln(),
        // Rain counts as cloud too. Each body with rain volumes has the low fog.
        to_ground: planet.ground_fog.is_some(),
        near: map.near.enabled.then(|| NearSteps { count: map.near.steps, length: CloudRule::game_length(map.near.length, planet.air_radius()), growth: map.near.growth.into() }),
    }
}

/// `EdgeAlbedoControl` for the nodes.
pub(super) fn edge_rule(clouds: &VolumeClouds) -> CloudEdgeRule {
    let edge = &clouds.scattering.edge;
    CloudEdgeRule {
        amplitude: edge.amplitude.into(), density_ramp: edge.density_ramp.into(), density_falloff: edge.density_falloff.into(),
        depth_falloff: edge.depth_falloff.into(), occlusion: edge.occlusion.into(),
    }
}

#[cfg(test)]
mod tests;
