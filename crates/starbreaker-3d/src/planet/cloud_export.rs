//! Puts the clouds of a body into its package: [`CloudImages::export`].
//!
//! The package shows the property map as the game has it at the start: with its stencil and type offset, and with no
//! drift by the wind. The images are below `Data/`, beside the container of the body:
//!
//! - `<container>.clouds.exr`: the three sums of [`CloudMap`], with 16 bits,
//! - `<container>.cloud_tint.exr`: the colour, for a body with a tint gradient,
//! - `<container>.cloud_air_{rayleigh,mie,light}.exr`: the air over the clouds ([`AirImages::over_clouds`]),
//! - what the clouds as a volume need ([`VolumeImages`]).

use serde_json::{Value as Json, json};
use starbreaker_nodes::{AirInside, CloudPhases, CloudSunMap};
use starbreaker_p4k::MappedP4k;

use super::air::{Air, GAME_RADIUS};
use super::air_images::AirImages;
use super::cloud_images::{VolumeImages, edge_rule, sun_map};
use super::cloud_map::{CloudMap, texel_length};
use super::cloud_volume::Volume;
use super::clouds::{CloudRule, Map, VolumeClouds};
use super::images::read_map;
use super::{Planet, planet_error};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, normalize_source_path, replace_extension, rgb_to_exr};
use crate::pipeline::blend_assembly::{PlanetAir, PlanetCloudVolume, PlanetClouds};

/// The clouds of a body and their exported images, as export paths.
pub(super) struct CloudImages<'a> {
    clouds: &'a VolumeClouds,
    layer: String,
    tint: Option<String>,
    /// The air over the clouds: Rayleigh, Mie and light.
    air: [String; 3],
    /// In radii of the body: where the layer is, where the light that leaves it comes from, its top and its thickness.
    radius: f64,
    seen_radius: f64,
    top: f64,
    thickness: f64,
    /// Per kilometre of the game.
    scatter: [f64; 3],
    extinction: [f64; 3],
    /// See [`CloudMap`].
    forward_through: [f64; 3],
    /// `InscatterTint` of the air, which the game gives the light of the clouds too.
    light_tint: [f64; 3],
    /// The colour of the sunlight on the clouds.
    sun_color: [f64; 3],
    /// The part of the body that they hide.
    cover: f64,
    volume: VolumeImages,
    /// The turns of the clouds in a second, if the wind moves them.
    turns_per_second: Option<f64>,
    /// `LocalAsymmetryEstimateUnitLength` in kilometres of the game.
    local_length: f64,
    sun_map: CloudSunMap,
}

impl<'a> CloudImages<'a> {
    /// Writes the images below `Data/`. `None` for a body with no clouds.
    pub(super) fn export(p4k: &MappedP4k, planet: &'a Planet, air: &Air, files: &mut OutputFiles) -> Result<Option<Self>, Error> {
        let Some(clouds) = &planet.volume_clouds else { return Ok(None) };
        let failed = |reason: String| planet_error(&planet.container, reason);
        let rule = rule(p4k, clouds, planet.air_radius(), 0.0)?;
        let tint = clouds.tint_gradient.as_deref().map(|path| read_map(p4k, path, false)).transpose()?;
        let map = CloudMap::of(&rule, tint.as_ref()).map_err(failed)?;
        if map.seen_radius >= air.top {
            return Err(failed("the clouds are over the air".into()));
        }
        let [scatter, extinction] = clouds.scattering.coefficients().map_err(failed)?;
        let air_images = AirImages::over_clouds(air, map.seen_radius).ok_or_else(|| failed("the air over the clouds could not be written as EXR".into()))?;

        // From radii of the ground of the air to radii of the body.
        let scale = planet.air_radius() / f64::from(planet.radius);
        let container = normalize_source_path(p4k, &planet.container);
        let volume = VolumeImages::export(p4k, planet, &rule, planet.air_radius(), files)?;
        let mut write = |name: &str, image: Vec<u8>| insert_binary_file(files, replace_extension(&container, &format!(".{name}.exr")), image);
        let [width, height] = map.size.map(|size| size as u32);
        let image = |texels: &[[f32; 3]]| {
            rgb_to_exr(width, height, texels.as_flattened(), true, exr::prelude::Encoding::SMALL_LOSSLESS)
                .ok_or_else(|| failed("the clouds could not be written as EXR".into()))
        };
        Ok(Some(Self {
            clouds,
            layer: write("clouds", image(&map.sums)?),
            tint: map.tints.as_deref().map(&image).transpose()?.map(|image| write("cloud_tint", image)),
            air: [("cloud_air_rayleigh", air_images.rayleigh), ("cloud_air_mie", air_images.mie), ("cloud_air_light", air_images.light)]
                .map(|(name, image)| write(name, image)),
            radius: map.radius * scale,
            seen_radius: map.seen_radius * scale,
            top: rule.layer[1] / GAME_RADIUS * scale,
            thickness: (rule.layer[1] - rule.layer[0]) / GAME_RADIUS * scale,
            scatter: scatter.to_array(),
            extinction: extinction.to_array(),
            forward_through: map.forward_through,
            light_tint: planet.atmosphere.shading.inscatter_tint.map(f64::from),
            sun_color: air.sun_color.to_array(),
            cover: map.cover(extinction.element_sum() / 3.0),
            volume,
            turns_per_second: clouds.moves().then(|| clouds.turns_per_second(planet.air_radius())),
            local_length: rule.local_length,
            sun_map: sun_map(clouds, planet),
        }))
    }

    /// `inside` is the air of the body around them.
    pub(super) fn scene<'s>(&'s self, air: &PlanetAir, inside: AirInside<'s>) -> PlanetClouds<'s> {
        let [rayleigh, mie, light] = &self.air;
        let scattering = &self.clouds.scattering;
        PlanetClouds {
            layer: &self.layer,
            tint: self.tint.as_deref(),
            air: PlanetAir { rayleigh, mie, light, top: air.top / self.seen_radius, mie_g: air.mie_g },
            radius: self.radius,
            seen_radius: self.seen_radius,
            top: self.top,
            thickness: self.thickness,
            turns_per_second: self.turns_per_second,
            volume: PlanetCloudVolume {
                density: self.volume.density(self.clouds), air: inside, edge: edge_rule(self.clouds),
                sun_map: self.sun_map, local_length: self.local_length,
            },
            scatter: self.scatter,
            extinction: self.extinction,
            light_tint: self.light_tint,
            sun_color: self.sun_color,
            phases: CloudPhases {
                forward: scattering.forward.into(),
                backward: scattering.backward.into(),
                preferred: scattering.preferred.into(),
                octaves: scattering.drawn_octaves(),
                attenuation: scattering.drawn_attenuation().into(),
                contribution: scattering.octave_contribution.into(),
                eccentricity: scattering.octave_eccentricity.into(),
                air_octaves: scattering.air_octaves,
                forward_through: self.forward_through,
            },
        }
    }

    /// The record `clouds`. Lengths are in metres.
    pub(super) fn record(&self, p4k: &MappedP4k, planet: &Planet) -> Json {
        let source = |path: &str| normalize_source_path(p4k, path);
        let optional = |path: &Option<String>| path.as_deref().map(source);
        let (clouds, radius) = (self.clouds, f64::from(planet.radius));
        let [rayleigh, mie, light] = &self.air;
        let [bottom, top] = clouds.heights.map(|height| f64::from(height) * 1000.0);
        json!({
            "sources": {
                "property_map": source(&clouds.property_map),
                "type_map": source(&clouds.type_map),
                "tint_gradient": optional(&clouds.tint_gradient),
                "stencil_map": optional(&clouds.stencil),
                "type_offset_map": optional(&clouds.type_offset),
                "shape_noise": source(&clouds.shape_noise.path),
                "erosion_noise": source(&clouds.erosion_noise.path),
            },
            "changes_in_game": clouds.dynamic,
            "drift": 0.0,
            "wind": clouds.moves().then(|| json!({
                "speed": clouds.wind.speed,
                "turns_per_second": clouds.turns_per_second(planet.air_radius()),
                "noise_ratio": clouds.wind.noise_ratio,
            })),
            "layer": self.layer,
            "tint": self.tint,
            "bottom_height": bottom,
            "top_height": top,
            "radius": self.radius * radius,
            "light_radius": self.seen_radius * radius,
            "cover": self.cover,
            "scatter": self.scatter,
            "extinction": self.extinction,
            "forward_through": self.forward_through,
            "light_tint": self.light_tint,
            "octaves": { "game_data": clouds.scattering.octaves, "drawn": clouds.scattering.drawn_octaves(), "attenuation": clouds.scattering.drawn_attenuation() },
            "air": { "rayleigh": rayleigh, "mie": mie, "light": light },
            "volume": self.volume.record(planet, self.extinction),
        })
    }
}

/// The rule with its images, for a map with the texels of the property map that the game reads. `radius` is that of the ground of the air in metres,
/// `time` the cloud time in seconds.
fn rule<'a>(p4k: &MappedP4k, clouds: &'a VolumeClouds, radius: f64, time: f64) -> Result<CloudRule<'a>, Error> {
    let changed = |path: &Option<String>| path.as_deref().map(|path| read_map(p4k, path, true)).transpose();
    let file = read_map(p4k, &clouds.property_map, true)?;
    let property = if clouds.dynamic { file.game_copy() } else { file };
    let [shape_noise, erosion_noise] = [Volume::load(p4k, &clouds.shape_noise.path)?, Volume::load(p4k, &clouds.erosion_noise.path)?];
    let levels = CloudRule::levels(clouds, &shape_noise, &erosion_noise, texel_length(property.size, GAME_RADIUS));
    let types: Map = read_map(p4k, &clouds.type_map, false)?;
    Ok(CloudRule {
        clouds, property, types, stencil: changed(&clouds.stencil)?, type_offset: changed(&clouds.type_offset)?, shape_noise, erosion_noise,
        layer: CloudRule::layer(clouds, radius), levels, local_length: CloudRule::game_length(clouds.scattering.local_length, radius),
        drift: clouds.turns_per_second(radius) * time,
        lean: clouds.lean(radius),
    })
}
