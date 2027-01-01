//! The planet chunk of a `.ale` and the part of its JSON that we read.
//!
//! [`planet_json`] finds the one planet chunk, [`parse`] reads its text into
//! [`Source`]. The structs have the game's own nesting. Each field is
//! required: serde names the field that is missing and its place in the text.

use std::collections::BTreeMap;

use serde::Deserialize;
use starbreaker_chunks::{ChunkFile, known_types::crch};

use super::{Absorption, CloudScattering, CloudShape, CloudsInAir, GroundBounce, Mie, NightSky, PlanetTech, Rayleigh, Shading, SunByAltitude, SunHalo, SunMap};

/// One level of a colour table: rows of RGB and gloss.
pub(super) type Level = Vec<Vec<[u8; 4]>>;

/// The JSON text of the planet chunk, or `None` when the file has none.
pub(super) fn planet_json(ale: &[u8]) -> Result<Option<&[u8]>, String> {
    let ChunkFile::CrCh(chunks) = ChunkFile::from_bytes(ale).map_err(|error| error.to_string())? else {
        return Err("expected a CrCh file".into());
    };
    let mut planets = chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::PLANET);
    let Some(chunk) = planets.next() else {
        return Ok(None);
    };
    if planets.next().is_some() {
        return Err("more than one planet chunk".into());
    }
    // `chunk_data` panics on a chunk that runs past the end of a cut-off file.
    let start = chunk.offset as usize;
    ale.get(start..start.saturating_add(chunk.size as usize))
        .map(Some)
        .ok_or_else(|| format!("the planet chunk ends after the file ({} bytes)", ale.len()))
}

pub(super) fn parse(json: &[u8]) -> Result<Source, serde_json::Error> {
    serde_json::from_slice(json)
}

#[derive(Deserialize)]
pub(super) struct Source {
    pub version: u32,
    #[serde(rename = "GUID")]
    pub guid: String,
    pub data: Data,
}

#[derive(Deserialize)]
pub(super) struct Data {
    #[serde(rename = "General")]
    pub general: General,
    #[serde(rename = "atmoParams")]
    pub atmosphere: Atmosphere,
    #[serde(rename = "cloudParams")]
    pub clouds: Clouds,
    #[serde(rename = "volCloudParams")]
    pub volume_clouds: serde_json::Value,
    #[serde(rename = "groundFogParams")]
    pub ground_fog: serde_json::Value,
    #[serde(rename = "oceanParams")]
    pub ocean: Ocean,
    #[serde(rename = "nearColorGlossLUT")]
    pub near_colors: BTreeMap<String, Level>,
    #[serde(rename = "bedrockColorGlossLUT")]
    pub bedrock_colors: BTreeMap<String, Level>,
    #[serde(rename = "globalSplatXY")]
    pub splat_size: [u32; 2],
    #[serde(rename = "objectPresetLUT")]
    pub object_presets: Vec<Vec<u8>>,
    #[serde(rename = "groundTexIDLUT")]
    pub ground_textures: Vec<Vec<u8>>,
}

#[derive(Deserialize)]
pub(super) struct General {
    #[serde(rename = "bV5Planet")]
    pub tech: PlanetTech,
    #[serde(rename = "fRotationSpeed")]
    pub rotation_speed: f32,
    #[serde(rename = "uniqueEcoSystemsGUIDs")]
    pub ground_tiles: Vec<String>,
    #[serde(rename = "textureLayers")]
    pub layers: Layers,
    #[serde(rename = "uniqueObjectPresetsGUIDs")]
    pub object_presets: Vec<String>,
    #[serde(rename = "tSphere")]
    pub sphere: Sphere,
}

#[derive(Deserialize)]
pub(super) struct Layers {
    #[serde(rename = "localHumidityInfluence")]
    pub humidity_influence: f32,
    #[serde(rename = "localTemperatureInfluence")]
    pub temperature_influence: f32,
    #[serde(rename = "groundLayers")]
    pub ground: Vec<GroundLayer>,
}

#[derive(Deserialize)]
pub(super) struct GroundLayer {
    #[serde(rename = "textureName")]
    pub texture: String,
}

#[derive(Deserialize)]
pub(super) struct Sphere {
    #[serde(rename = "sMaterialTerrainPlanet")]
    pub material: String,
    #[serde(rename = "fPlanetTerrainRadius")]
    pub radius: f32,
    #[serde(rename = "fScaleH")]
    pub height_scale: f32,
    #[serde(rename = "fNegativeOffsetWorld")]
    pub negative_offset: f32,
    #[serde(rename = "bHemisphereMapping")]
    pub hemisphere_mapping: bool,
    #[serde(rename = "bGasGiant")]
    pub gas_giant: bool,
    #[serde(rename = "fFractalScale")]
    pub fractal_scale: f32,
    #[serde(rename = "fGScale")]
    pub tile_height_scale: f32,
    #[serde(rename = "bRandomOffsetsIn2D")]
    pub offsets_in_2d: bool,
    #[serde(rename = "fBedrockSlopeCutoff")]
    pub bedrock_slope: f32,
}

#[derive(Deserialize)]
pub(super) struct Atmosphere {
    #[serde(rename = "General")]
    pub general: AtmosphereGeneral,
    #[serde(rename = "Rayleigh")]
    pub rayleigh: Rayleigh,
    #[serde(rename = "Mie")]
    pub mie: Mie,
    #[serde(rename = "Absorption")]
    pub absorption: Absorption,
    #[serde(rename = "Shading")]
    pub shading: Shading,
    #[serde(rename = "NightSky")]
    pub night_sky: NightSky,
    #[serde(rename = "Radiometry")]
    pub radiometry: Radiometry,
    #[serde(rename = "UnifiedRaymarching")]
    pub raymarching: Raymarching,
    /// Most files do not have it.
    #[serde(rename = "ExtendedLightPass", default)]
    pub extended_light_pass: Option<Enabled>,
    #[serde(rename = "SunIntensityByAltitude")]
    pub sun_by_altitude: SunSwitch,
    #[serde(rename = "SunDisc")]
    pub sun_halo: SunHalo,
}

/// `Surface Intensity` is not here: the light of the game does not depend on it (WOR-5001).
#[derive(Deserialize)]
pub(super) struct SunSwitch {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(flatten)]
    pub rule: SunByAltitude,
}

#[derive(Deserialize)]
pub(super) struct Radiometry {
    #[serde(rename = "UseSolarIrradiance")]
    pub solar_irradiance: bool,
}

#[derive(Deserialize)]
pub(super) struct Raymarching {
    #[serde(rename = "UseNewMultiscatterLut")]
    pub new_multiscatter: bool,
}

#[derive(Deserialize)]
pub(super) struct AtmosphereGeneral {
    #[serde(rename = "AtmoHeight")]
    pub height: f32,
    #[serde(flatten)]
    pub ground: GroundBounce,
}

#[derive(Deserialize)]
pub(super) struct Clouds {
    #[serde(rename = "General")]
    pub general: CloudsGeneral,
    #[serde(rename = "Animation")]
    pub animation: CloudsAnimation,
    #[serde(rename = "Textures")]
    pub textures: CloudsTextures,
}

#[derive(Deserialize)]
pub(super) struct CloudsGeneral {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "LayerHeight")]
    pub height: f32,
    #[serde(rename = "Tint")]
    pub tint: [f32; 3],
}

#[derive(Deserialize)]
pub(super) struct CloudsAnimation {
    #[serde(rename = "UOffset")]
    pub u_offset: f32,
    #[serde(rename = "USlideSpeed")]
    pub u_slide_speed: f32,
}

#[derive(Deserialize)]
pub(super) struct CloudsTextures {
    #[serde(rename = "globalCloudsMap")]
    pub map: String,
}

/// The clouds in the part `volCloudParams`, or `None` where they are off: then the other fields are not read.
pub(super) fn volume_clouds(part: serde_json::Value) -> Result<Option<VolumeClouds>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Switch {
        #[serde(rename = "General")]
        general: Enabled,
    }
    if !Switch::deserialize(&part)?.general.enabled {
        return Ok(None);
    }
    serde_json::from_value(part).map(Some)
}

#[derive(Deserialize)]
pub(super) struct Enabled {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
}

#[derive(Deserialize)]
pub(super) struct VolumeClouds {
    #[serde(rename = "General")]
    pub general: VolumeGeneral,
    #[serde(rename = "Scattering")]
    pub scattering: CloudScattering,
    #[serde(rename = "Shape")]
    pub shape: CloudShape,
    #[serde(rename = "Animation")]
    pub animation: VolumeAnimation,
    #[serde(rename = "Textures")]
    pub textures: VolumeTextures,
    #[serde(rename = "AtmosphereLuts")]
    pub in_air: CloudsInAir,
    #[serde(rename = "Shadows")]
    pub sun_map: SunMap,
}

#[derive(Deserialize)]
pub(super) struct VolumeGeneral {
    #[serde(rename = "MinCloudHeight")]
    pub bottom: f32,
    #[serde(rename = "MaxCloudHeight")]
    pub top: f32,
}

#[derive(Deserialize)]
pub(super) struct VolumeAnimation {
    #[serde(rename = "EnableDynamicGlobalPropertyMap")]
    pub dynamic: bool,
    #[serde(rename = "WindSpeed")]
    pub wind_speed: f32,
    #[serde(rename = "ShapeNoiseWindSpeedRatio")]
    pub noise_ratio: f32,
}

/// The two maps with a default are only in the files with a newer layout.
#[derive(Deserialize)]
pub(super) struct VolumeTextures {
    #[serde(rename = "GlobalPropertyMap")]
    pub property_map: String,
    #[serde(rename = "GlobalPropertyMapUOffset")]
    pub u_offset: f32,
    #[serde(rename = "CloudTypeMap")]
    pub type_map: String,
    #[serde(rename = "TintGradientMap")]
    pub tint_gradient: String,
    #[serde(rename = "StencilMap", default)]
    pub stencil: String,
    #[serde(rename = "TypeOffsetMap", default)]
    pub type_offset: String,
    #[serde(rename = "ShapeNoiseMap")]
    pub shape_noise: String,
    #[serde(rename = "ShapeNoiseMin")]
    pub shape_noise_min: f32,
    #[serde(rename = "ShapeNoiseMax")]
    pub shape_noise_max: f32,
    #[serde(rename = "ErosionNoiseMap")]
    pub erosion_noise: String,
    #[serde(rename = "MipBias")]
    pub mip_bias: NoiseBias,
}

#[derive(Deserialize)]
pub(super) struct NoiseBias {
    #[serde(rename = "ShapeNoise")]
    pub shape: f32,
    #[serde(rename = "ErosionNoise")]
    pub erosion: f32,
}

#[derive(Deserialize)]
pub(super) struct Ocean {
    #[serde(rename = "General")]
    pub general: OceanGeneral,
    #[serde(rename = "Geometry")]
    pub geometry: OceanGeometry,
}

#[derive(Deserialize)]
pub(super) struct OceanGeneral {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "Frozen")]
    pub frozen: bool,
}

#[derive(Deserialize)]
pub(super) struct OceanGeometry {
    #[serde(rename = "MaterialOceanPlanet")]
    pub material: String,
    #[serde(rename = "OceanRadius")]
    pub radius: f32,
}
