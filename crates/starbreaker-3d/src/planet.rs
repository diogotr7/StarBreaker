//! Reads the planets and moons of the game data.
//!
//! A body is a `<body>.socpak` directly in the directory of a star system
//! (`system\<system>\`) whose `<body>.ale` holds a planet chunk
//! (`crch::PLANET`): one JSON text. Planet chunks in other directories are test
//! copies and bodies of an older layout. [`all_planets`] finds every body by that
//! rule, [`find_planet`] reads one by its id, `tree` puts them under their star
//! ([`planet_tree`]). [`Planet`] keeps the fields that the planet export uses,
//! with the P4k path of every file they came from.
//! `ale` reads the chunk and its JSON, `material` follows the terrain `.mtl`
//! to the global maps, `color_table` checks the colour tables.
//! [`far_colors`] makes the colour table that the game uses from far away, and [`middle_colors`] the one for nearer ground.
//!
//! [`export_planet`] writes the package of a body: `sun` finds the star and the place of the
//! body, `shot` the camera, `images` makes the images and `export` puts the files together.
//! `air` works out the light of the air, and `air_images` puts it into images.
//! `ground_fog` has the low fog in that air.
//! `sea` reads the sea, of ice or water, and `sea_snow` works out the snow on its ice.
//! `chart` finds the colour chart of the game at the camera.
//! `clouds` has the rule of the clouds, `cloud_volume` their noise, `cloud_map` makes them flat, `cloud_images` has the images
//! and values to draw them as a volume, and `cloud_export` writes them.
//!
//! [`BodyGround`] answers the height and the colour of the ground near the surface, with the ground tiles
//! of the game: [`Ground`] for a tech v4 body and [`GroundV5`] for a tech v5 body. [`named_places`] lists the places on it and [`find_place`] finds one.
//! [`find_player`] finds the place of a player from the position that the game shows. [`plan_area`] makes an [`Area`] around a place
//! and says what it costs, and [`export_planet_area`] writes the package with it: `area_export` puts the ground into the scene.
//! [`GroundView`] draws the body and an area from above, to choose on. `light_meter` works out the light that the exposure of the game reads there.
//!
//! [`ObjectRules`] places the rocks, trees and plants of an area where the game has them, and in a layer of its own the
//! grass and the small stones. [`PlacedObjects`] is the list of them for the scene, with what their materials take from
//! the ground ([`SoilLook`]). [`plan_objects`] counts the ones that a package would get and has the limit, and
//! [`export_planet_area`] writes them: `object_export` adds them and their models to the package.
//!
//! A star is no [`Planet`]: its container has no planet chunk. `star` reads it ([`find_star`]) and writes its
//! package ([`export_star`]).
//!
//! Every value is as the game wrote it: nothing is converted, and a missing
//! field, file or image is an [`Error::Planet`] that names the file. A layer
//! that the game switches off (ocean, clouds) is `None`, because its other
//! fields are leftovers that can name files that do not exist.

mod air;
mod air_images;
mod ale;
mod area_export;
mod chart;
mod cloud_export;
mod cloud_images;
mod cloud_map;
mod cloud_volume;
mod clouds;
mod color_table;
mod detail;
mod export;
mod far_colors;
mod ground;
mod ground_fog;
mod ground_view;
mod images;
mod light_meter;
mod material;
mod object_export;
mod objects;
mod placed;
mod places;
mod player;
mod sea;
mod sea_snow;
mod shot;
mod star;
#[cfg(test)]
mod star_tests;
mod sun;
#[cfg(test)]
mod tests;
mod tree;
#[cfg(test)]
mod tree_tests;

pub(crate) use detail::Detail;
use detail::shadow_texel;
pub use clouds::{CloudEdge, CloudLean, CloudNoise, CloudOcclusion, CloudScattering, CloudShape, CloudWind, CloudsInAir, SunMap, SunMapNear, VolumeClouds};
pub use color_table::{ColorMip, ColorTable};
pub use export::{area_scene_path, export_planet, export_planet_area, planet_scene_path};
pub use far_colors::{ObjectPresets, far_colors, middle_colors};
pub use ground::{Area, AreaCost, BodyGround, Ground, GroundColors, GroundSettings, GroundV5, GroundV5Settings, plan_area};
pub use ground_fog::{FogDissipation, FogGradient, FogHeights, FogMie, FogRayleigh, FogTextures, GroundFog};
pub use ground_view::{GroundView, Picture};
pub use material::SurfaceMaterial;
pub use objects::{OBJECTS_NOTE, ObjectChoice, ObjectCount, ObjectPlan, ObjectRules, ObjectRulesV5, ScatteredObject, plan_objects};
pub(crate) use objects::kind_of_model;
pub use placed::{CoverLook, DetailRule, MeasuredTo, ObjectKind, ObjectModel, ObjectValues, PlacedObject, PlacedObjects, Season, SoilLook};
pub use places::{NamedPlace, direction, find_place, named_places};
pub use player::{PlayerPlace, find_player};
pub use star::{Star, StarImage, export_star, find_star, star_scene_path};
pub use sun::{Sky, Sun};
pub use tree::{Body, BodyKind, StarSystem, planet_tree};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use starbreaker_p4k::{MappedP4k, P4kArchive, P4kEntry};

use crate::Error;
use crate::skybox::system_name;
use material::{image_path, material_path};

/// One planet or moon.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Planet {
    /// Name of the container without its extension, such as `stanton2b`.
    pub id: String,
    /// Star system: the directory that holds the container.
    pub system: String,
    /// `GUID` as written. It does not identify a body: `ellis3` and 11 bodies of
    /// Stanton have the same one. Use `id`.
    pub guid: String,
    /// P4k path of the `.socpak`.
    pub container: String,
    /// Version of the planet JSON.
    pub format_version: u32,
    pub tech: PlanetTech,
    /// The surface pass draws the cloud property map and the tint gradient
    /// (`volume_clouds`) in place of the climate map.
    pub gas_giant: bool,
    pub hemisphere_mapping: bool,
    /// Terrain radius in metres.
    pub radius: f32,
    /// `fScaleH`. Taken as the range of the height map in metres; not checked
    /// against the shader.
    pub height_scale: f32,
    /// `fNegativeOffsetWorld`. Taken as the part of that range below `radius`;
    /// not checked against the shader.
    pub height_negative_offset: f32,
    /// `fRotationSpeed`: the length of a day in real hours, measured in the game
    /// on `stanton4`.
    pub rotation_speed: f32,
    pub surface: SurfaceMaterial,
    pub ground: GroundSettings,
    /// `nearColorGlossLUT`.
    pub near_colors: ColorTable,
    /// `bedrockColorGlossLUT`.
    pub bedrock_colors: ColorTable,
    /// Not in a report, for its size.
    #[serde(skip)]
    pub object_presets: ObjectPresets,
    pub atmosphere: Atmosphere,
    /// `OceanRadius`: the level of the sea in metres from `radius`, also for a body with the sea off. At most 0.25 over it
    /// in the game data, and down to 3000 under it.
    pub ocean_offset: f32,
    pub ocean: Option<Ocean>,
    pub cloud_layer: Option<CloudLayer>,
    pub volume_clouds: Option<VolumeClouds>,
    pub ground_fog: Option<GroundFog>,
}

impl Planet {
    /// The distance in metres from the centre to the ground of the air, which the heights of the air and of the clouds start
    /// from. The game puts it at the level of the sea, also with the sea off: a GPU frame of `stanton2b` has a `ViewScale` of
    /// 6360 km / 294 634 m (WOR-4743).
    pub fn air_radius(&self) -> f64 {
        f64::from(self.radius) + f64::from(self.ocean_offset)
    }
}

/// Generation of the game's planet technology.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanetTech {
    #[serde(rename(deserialize = "eV4"))]
    V4,
    #[serde(rename(deserialize = "eV5"))]
    V5,
}

/// Atmosphere. Lengths are in kilometres and coefficients per kilometre:
/// `ellis3` has the Rayleigh coefficients of the Earth in that unit.
/// `air` has the rule that the game follows with these numbers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Atmosphere {
    pub height: f32,
    pub ground: GroundBounce,
    pub rayleigh: Rayleigh,
    pub mie: Mie,
    pub absorption: Absorption,
    pub shading: Shading,
    pub night_sky: NightSky,
    /// The sunlight in this air has the colour of the spectrum of the sun, else it is white.
    pub solar_irradiance: bool,
    /// The light that this air scatters many times is made by the newer rule of the game, with the clouds of the body in it where it has
    /// some. Else the older rule adds it order by order.
    pub new_multiscatter: bool,
    /// `ExtendedLightPass`: the low fog changes the light of the sky on the ground. `starbreaker-nodes`, `planet_air_fog_sky.rs`, has the rule.
    pub extended_light_pass: bool,
    /// `None`: the sun near the ground is the light of the star.
    pub sun_by_altitude: Option<SunByAltitude>,
    pub sun_halo: SunHalo,
}

/// `SunDisc`: the glow that the sky has around the sun, for a camera in the air. It is not the disc itself. `starbreaker_nodes::SunGlow`
/// has the rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SunHalo {
    #[serde(rename(deserialize = "IntensityScale"))]
    pub intensity: f32,
    #[serde(rename(deserialize = "G"))]
    pub g: f32,
    /// How fast it gets weaker with the height of the camera.
    #[serde(rename(deserialize = "HeightScale"))]
    pub height_scale: f32,
}

impl Atmosphere {
    /// The tint of the light that the low fog scatters down, or `None` where the fog leaves the light of the sky as it is.
    pub(crate) fn sky_tint_under_fog(&self) -> Option<[f64; 3]> {
        self.extended_light_pass.then(|| self.shading.inscatter_tint.map(f64::from))
    }
}

/// `SunIntensityByAltitude`: the sun of this body gets brighter on the way down. `sun` has the rule. Heights are in kilometres.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SunByAltitude {
    /// The luminance of the sun at `low` and under it.
    #[serde(rename(deserialize = "Intensity"))]
    pub intensity: f64,
    /// From here up the sun is the light of the star.
    #[serde(rename(deserialize = "HighAltitude"))]
    pub high: f64,
    #[serde(rename(deserialize = "LowAltitude"))]
    pub low: f64,
}

/// What the ground gives back to the air. It is not the colour of the terrain, and it can be over 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundBounce {
    #[serde(rename(deserialize = "AvgGroundReflectance"))]
    pub reflectance: f32,
    #[serde(rename(deserialize = "AvgGroundReflectanceTint"))]
    pub tint: [f32; 3],
}

/// Factors on the light of the air.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shading {
    /// On the light of the sky that falls on the ground, by day and by night.
    #[serde(rename(deserialize = "SkyIrradianceBoost"))]
    pub sky_boost: f32,
    #[serde(rename(deserialize = "NightSkyIrradianceBoost"))]
    pub night_sky_boost: f32,
    #[serde(rename(deserialize = "InscatterTint"))]
    pub inscatter_tint: [f32; 3],
    /// How far the horizon covers the sun, for the light on surfaces only. It is not the size of the sun that you see: 1 on `stanton4`, 0.05 on most bodies.
    #[serde(rename(deserialize = "SunAngularRadius"))]
    pub sun_radius: f32,
}

/// A second light in the air, from the side opposite to the sun.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NightSky {
    #[serde(rename(deserialize = "Brightness"))]
    pub brightness: f32,
    #[serde(rename(deserialize = "Tint"))]
    pub tint: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rayleigh {
    #[serde(rename(deserialize = "HeightScale"))]
    pub height_scale: f32,
    #[serde(rename(deserialize = "Beta"))]
    pub beta: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mie {
    #[serde(rename(deserialize = "HeightScale"))]
    pub height_scale: f32,
    #[serde(rename(deserialize = "Beta"))]
    pub beta: [f32; 3],
    #[serde(rename(deserialize = "G"))]
    pub g: f32,
    #[serde(rename(deserialize = "RampStart"))]
    pub ramp_start: f32,
    #[serde(rename(deserialize = "RampDistance"))]
    pub ramp_distance: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Absorption {
    #[serde(rename(deserialize = "LayerHeight"))]
    pub layer_height: f32,
    #[serde(rename(deserialize = "LayerThickness"))]
    pub layer_thickness: f32,
    #[serde(rename(deserialize = "Beta"))]
    pub beta: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ocean {
    /// P4k path of the ocean `.mtl`.
    pub material: String,
    pub frozen: bool,
}

/// The flat cloud shell.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloudLayer {
    /// `LayerHeight`, 4 to 80 where it is on. Taken as kilometres, as in [`Atmosphere`].
    pub height: f32,
    pub tint: [f32; 3],
    /// P4k path of the global cloud map, when the body names one. `stanton2`
    /// has the layer on without a map; what the game then draws is not known.
    pub map: Option<String>,
    pub u_offset: f32,
    pub u_slide_speed: f32,
}

/// A container with planet data: the body, or the reason it does not read.
#[derive(Debug)]
pub struct PlanetEntry {
    /// P4k path of the `.socpak`.
    pub container: String,
    pub planet: Result<Planet, Error>,
}

/// Every body in the archive, sorted by system and id. A container that does
/// not read is an entry too, so one broken file does not hide the others.
pub fn all_planets(p4k: &MappedP4k) -> Vec<PlanetEntry> {
    let mut found: Vec<PlanetEntry> = containers(p4k)
        .filter(|entry| in_system_directory(&entry.name))
        .collect::<Vec<_>>()
        .into_par_iter()
        .filter_map(|entry| {
            let planet = read_container(p4k, entry).transpose()?;
            Some(PlanetEntry { container: entry.name.clone(), planet })
        })
        .collect();
    // The system is the directory, so the path sorts by system, then by id.
    found.sort_by_cached_key(|entry| entry.container.to_ascii_lowercase());
    found
}

/// The body with this id, ignoring case.
pub fn find_planet(p4k: &MappedP4k, id: &str) -> Result<Planet, Error> {
    let named: Vec<&P4kEntry> = containers(p4k)
        .filter(|entry| stem(&entry.name).eq_ignore_ascii_case(id))
        .collect();
    let Some(first) = named.first() else {
        return Err(planet_error(format!("{id}.socpak"), "not in the game data"));
    };
    if !named.iter().any(|entry| in_system_directory(&entry.name)) {
        return Err(planet_error(&first.name, "not in the directory of a star system"));
    }
    let mut planets = Vec::new();
    for entry in named.iter().filter(|entry| in_system_directory(&entry.name)) {
        planets.extend(read_container(p4k, entry)?);
    }
    match planets.len() {
        0 => Err(planet_error(&first.name, "holds no planet data")),
        1 => Ok(planets.remove(0)),
        _ => {
            let others: Vec<&str> = planets[1..].iter().map(|planet| planet.container.as_str()).collect();
            Err(planet_error(&planets[0].container, format!("the id '{id}' is also the body of {}", others.join(", "))))
        }
    }
}

fn containers(p4k: &MappedP4k) -> impl Iterator<Item = &P4kEntry> {
    p4k.entries().iter().filter(|entry| entry.name.to_ascii_lowercase().ends_with(".socpak"))
}

/// Whether the path is `..\system\<system>\<file>`.
fn in_system_directory(path: &str) -> bool {
    path.rsplit(['/', '\\']).nth(2).is_some_and(|directory| directory.eq_ignore_ascii_case("system"))
}

/// The body in a `.socpak`, or `None` when the container is not a body.
fn read_container(p4k: &MappedP4k, entry: &P4kEntry) -> Result<Option<Planet>, Error> {
    let container = entry.name.as_str();
    let Some((file, json)) = read_text(p4k, entry)? else { return Ok(None) };
    let source = ale::parse(&json).map_err(|error| planet_error(&file, error))?;
    let v5 = (source.data.general.tech == PlanetTech::V5).then_some(json.as_slice());
    build(p4k, container, &file, source, v5).map(Some)
}

/// The planet data in the container at the P4k path `container`, as [`read_text`] gives it.
fn planet_text(p4k: &MappedP4k, container: &str) -> Result<Option<(String, Vec<u8>)>, Error> {
    read_text(p4k, p4k.entry_case_insensitive(container).ok_or_else(|| planet_error(container, "not in the game data"))?)
}

/// The file with the planet data in a `.socpak` and its JSON text, or `None` when the container is not a body.
fn read_text(p4k: &MappedP4k, entry: &P4kEntry) -> Result<Option<(String, Vec<u8>)>, Error> {
    let container = entry.name.as_str();
    let bytes = p4k.read(entry).map_err(|error| planet_error(container, error))?;
    let archive = P4kArchive::from_bytes(&bytes).map_err(|error| planet_error(container, error))?;
    let id = stem(container);
    let Some(member) = archive.entry_case_insensitive(&format!("{id}.ale")) else {
        return Ok(None);
    };
    let file = format!("{container}::{}", member.name);
    let ale = archive.read(member).map_err(|error| planet_error(&file, error))?;
    let json = ale::planet_json(&ale).map_err(|reason| planet_error(&file, reason))?;
    Ok(json.map(|json| (file, json.to_vec())))
}

/// `v5` is the text of `source` for a tech v5 body, which has more settings of its ground.
fn build(p4k: &MappedP4k, container: &str, file: &str, source: ale::Source, v5: Option<&[u8]>) -> Result<Planet, Error> {
    let ale::Data { general, atmosphere, clouds, volume_clouds, ground_fog, ocean, near_colors, bedrock_colors, splat_size, object_presets, ground_textures } =
        source.data;
    let sphere = general.sphere;
    if !(sphere.radius.is_finite() && sphere.radius > 0.0) {
        return Err(planet_error(file, format!("fPlanetTerrainRadius is {}", sphere.radius)));
    }
    let table = |name: &str, levels| {
        ColorTable::from_levels(levels).map_err(|reason| planet_error(file, format!("{name}: {reason}")))
    };
    // An empty name is "no image"; a name without a file is an error.
    let optional_image = |field: &str, authored: &str| {
        (!authored.is_empty()).then(|| image_path(p4k, file, field, authored)).transpose()
    };
    let ocean_offset = ocean.geometry.radius;
    if !(ocean_offset.is_finite() && sphere.radius + ocean_offset > 0.0) {
        return Err(planet_error(file, format!("OceanRadius is {ocean_offset}")));
    }
    let ocean = ocean.general.enabled.then(|| {
        Ok::<_, Error>(Ocean {
            material: material_path(p4k, file, "MaterialOceanPlanet", &ocean.geometry.material)?,
            frozen: ocean.general.frozen,
        })
    }).transpose()?;
    let cloud_layer = clouds.general.enabled.then(|| {
        Ok::<_, Error>(CloudLayer {
            height: clouds.general.height,
            tint: clouds.general.tint,
            map: optional_image("globalCloudsMap", &clouds.textures.map)?,
            u_offset: clouds.animation.u_offset,
            u_slide_speed: clouds.animation.u_slide_speed,
        })
    }).transpose()?;
    let volume_clouds = ale::volume_clouds(volume_clouds).map_err(|error| planet_error(file, format!("volCloudParams: {error}")))?
        .map(|clouds| {
            let ale::VolumeClouds { general, scattering, shape, animation, textures, in_air, sun_map } = clouds;
            // The game adds these two only where it changes the property map.
            let changed = |field: &str, authored: &str| if animation.dynamic { optional_image(field, authored) } else { Ok(None) };
            Ok::<_, Error>(VolumeClouds {
                heights: [general.bottom, general.top],
                property_map: image_path(p4k, file, "GlobalPropertyMap", &textures.property_map)?,
                u_offset: textures.u_offset,
                type_map: image_path(p4k, file, "CloudTypeMap", &textures.type_map)?,
                tint_gradient: optional_image("TintGradientMap", &textures.tint_gradient)?,
                dynamic: animation.dynamic,
                stencil: changed("StencilMap", &textures.stencil)?,
                type_offset: changed("TypeOffsetMap", &textures.type_offset)?,
                shape_noise: CloudNoise {
                    path: image_path(p4k, file, "ShapeNoiseMap", &textures.shape_noise)?,
                    range: [textures.shape_noise_min, textures.shape_noise_max],
                    level_bias: textures.mip_bias.shape,
                },
                erosion_noise: CloudNoise {
                    path: image_path(p4k, file, "ErosionNoiseMap", &textures.erosion_noise)?,
                    range: [0.0, 1.0],
                    level_bias: textures.mip_bias.erosion,
                },
                scattering,
                shape,
                in_air,
                sun_map,
                wind: CloudWind { speed: animation.wind_speed, noise_ratio: animation.noise_ratio },
            })
        })
        .transpose()?;
    let mut ground_fog = GroundFog::parse(ground_fog).map_err(|error| planet_error(file, format!("groundFogParams: {error}")))?;
    if let Some(FogTextures { map }) = ground_fog.as_mut().map(|fog| &mut fog.textures) {
        *map = image_path(p4k, file, "globalHeightMap", map)?;
    }
    let surface = SurfaceMaterial::load(p4k, file, &sphere.material)?;
    let v5 = v5.map(|json| GroundV5Settings::load(p4k, file, json, &surface.path)).transpose()?;
    Ok(Planet {
        id: stem(container).to_owned(),
        system: system_name(container)?,
        guid: source.guid,
        container: container.to_owned(),
        format_version: source.version,
        tech: general.tech,
        gas_giant: sphere.gas_giant,
        hemisphere_mapping: sphere.hemisphere_mapping,
        radius: sphere.radius,
        height_scale: sphere.height_scale,
        height_negative_offset: sphere.negative_offset,
        rotation_speed: general.rotation_speed,
        surface,
        ground: GroundSettings {
            tiles: general.ground_tiles,
            splat_size,
            fractal_scale: sphere.fractal_scale,
            tile_height_scale: sphere.tile_height_scale,
            offsets_in_2d: sphere.offsets_in_2d,
            humidity_influence: general.layers.humidity_influence,
            temperature_influence: general.layers.temperature_influence,
            bedrock_slope: sphere.bedrock_slope,
            textures: general.layers.ground.into_iter().map(|layer| layer.texture).collect(),
            texture_table: ground_textures,
            v5,
        },
        near_colors: table("nearColorGlossLUT", near_colors)?,
        bedrock_colors: table("bedrockColorGlossLUT", bedrock_colors)?,
        object_presets: ObjectPresets { guids: general.object_presets, table: object_presets },
        atmosphere: Atmosphere {
            height: atmosphere.general.height,
            ground: atmosphere.general.ground,
            rayleigh: atmosphere.rayleigh,
            mie: atmosphere.mie,
            absorption: atmosphere.absorption,
            shading: atmosphere.shading,
            night_sky: atmosphere.night_sky,
            solar_irradiance: atmosphere.radiometry.solar_irradiance,
            new_multiscatter: atmosphere.raymarching.new_multiscatter,
            extended_light_pass: atmosphere.extended_light_pass.is_some_and(|pass| pass.enabled),
            sun_by_altitude: atmosphere.sun_by_altitude.enabled.then_some(atmosphere.sun_by_altitude.rule),
            sun_halo: atmosphere.sun_halo,
        },
        ocean_offset,
        ocean,
        cloud_layer,
        volume_clouds,
        ground_fog,
    })
}

fn stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn planet_error(file: impl Into<String>, reason: impl std::fmt::Display) -> Error {
    Error::Planet { file: file.into(), reason: reason.to_string() }
}
