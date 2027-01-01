//! What the planet data says about the ground of a tech v5 body: [`GroundV5Settings::load`].
//!
//! The numbers are in the `.ale` of the body. It names its soils and its kinds of rock by the GUID of a `.soil` and a
//! `.geology` file, and each of those names a set of images with their numbers (`.soiltextureset`, `.geotextureset`).
//! The global maps are in the slots of the terrain material.

use serde::{Deserialize, Serialize};
use starbreaker_p4k::MappedP4k;

use super::super::guid_files::files_by_guid;
use super::super::textures::TEXTURES;
use crate::Error;
use crate::mtl::SubMaterial;
use crate::planet::material::{image_path, terrain_material};
use crate::planet::planet_error;

const SOILS: &str = r"data\libs\planets\soil_sets\";
const ROCKS: &str = r"data\libs\planets\geology_sets\";
/// What the names of the images in the sets are relative to.
const MIDDLE_IMAGES: &str = "textures/planets/surface/medium";
const ROCK_IMAGES: &str = "textures/planets/surface/bedrock";
const SNOW_FIELD: &str = "snowTextures";

/// Slots of the `Planetterrainv5` shader.
const TYPES_SLOT: &str = "TexSlot9";
const SOIL_AMOUNT_SLOT: &str = "TexSlot10";
const GRADIENT_SLOT: &str = "TexSlot11";
const SOIL_COLOR_SLOT: &str = "TexSlot13";
const ROCK_COLOR_SLOT: &str = "TexSlot14";
const FLOW_SLOT: &str = "TexSlot16";
const NOISE_SLOT: &str = "TexSlot17";

/// Images of the middle layer in a soil set: four for flat ground, two for slopes and two for steep ground.
pub const MIDDLE_LAYERS: usize = 8;
/// Ground images of a set, from the least rock to the most.
pub const VARIANTS: usize = 5;
/// Ground images of a rock set: the [`VARIANTS`] with loose rock, then two of rock that shows (`iGeologySurfaceVariations`).
pub const ROCK_VARIANTS: usize = VARIANTS + 2;

/// The numbers and images of the ground of a tech v5 body.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroundV5Settings {
    pub sphere: SphereV5,
    /// `vTemperatureRange` in degrees Celsius: the ends of the climate map.
    pub temperature_range: [f32; 2],
    /// `vExposedSoilThresholdRange`: the soil below which rock shows, where the body has the most soil and the least.
    pub exposed_soil: [f32; 2],
    pub projection: Projection,
    /// `uniqueSoilSetGUIDs`. The number of a soil is its place in this list.
    pub soils: Vec<Soil>,
    pub soil_sets: Vec<SoilSet>,
    /// `uniqueGeologySetGUIDs`: the place in `rock_sets` of each kind of rock.
    pub rocks: Vec<usize>,
    pub rock_sets: Vec<RockSet>,
    /// The surface group of the first image of snow. Without such images the game has no snow.
    pub snow_group: Option<String>,
    /// P4k paths of the colours of the images of snow: for less soil and for more.
    pub snow: Vec<String>,
    pub maps: GlobalMaps,
    pub colors: ColorSettings,
}

/// The part of `tSphere` that only a v5 body uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SphereV5 {
    #[serde(rename(deserialize = "bMediumLayerEnabled"))]
    pub middle_layer: bool,
    #[serde(rename(deserialize = "fMediumLayerScale"))]
    pub middle_scale: f32,
    /// How much the middle layer changes the size of the rocks and the soil.
    #[serde(rename(deserialize = "fMediumLayerBedrockDepositEffectScale"))]
    pub middle_rock_size: f32,
    #[serde(rename(deserialize = "fMediumLayerLocalSoilOffsetScale"))]
    pub middle_local_soil: f32,
    #[serde(rename(deserialize = "fLargeTileSoilTemperatureEffectScale"))]
    pub tile_temperature: f32,
    #[serde(rename(deserialize = "fBeachAdditive"))]
    pub beach_additive: f32,
    #[serde(rename(deserialize = "fBeachMultiplicative"))]
    pub beach_multiplicative: f32,
    #[serde(rename(deserialize = "fBeachBlendWidth"))]
    pub beach_blend: f32,
}

/// `triplanarSettings`: how the images of the rock lie on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Projection {
    #[serde(rename(deserialize = "fBedrockSideProjectionBias"))]
    pub side_bias: f32,
    /// Metres of relief of the images on the sides and on the top.
    #[serde(rename(deserialize = "fBedrockTriplanarDisplacementScale"))]
    pub side_relief: f32,
    #[serde(rename(deserialize = "fBedrockTopProjectionDisplacementScale"))]
    pub top_relief: f32,
    #[serde(rename(deserialize = "fBedrockProjectionUVScale"))]
    pub scale: f32,
    /// The bends in the layers of the rock.
    #[serde(rename(deserialize = "fBedrockUVOffsetScale"))]
    pub bend: f32,
    #[serde(rename(deserialize = "fBedrockUVOffsetFrequency"))]
    pub bend_frequency: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Soil {
    /// The place in `soil_sets`.
    pub set: usize,
    /// `bBeach`: this soil makes a beach at the sea.
    pub beach: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SoilSet {
    pub middle: [MiddleLayer; MIDDLE_LAYERS],
    /// `fScreeContentPerLayer`: the part of rock in each ground image.
    pub rock_content: [f32; VARIANTS],
    /// The surface group of each ground image: what lies on the objects there.
    pub surface_groups: [String; VARIANTS],
    /// P4k paths of the colours of the ground images.
    pub ground: [String; VARIANTS],
    /// `bSand`: the game does not turn the images of sand.
    pub sand: bool,
    /// `fMinRoughness`.
    pub least_roughness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MiddleLayer {
    /// How often it is taken, against the others for the same slope.
    pub weight: f32,
    pub height_scale: f32,
    /// P4k paths of its height and of its two channels of data.
    pub height: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RockSet {
    /// `fGeologyAggregateBleed`, `fGeologyAggregateSubstrateSpread` and `fScreeSpread`.
    pub bleed: f32,
    pub spread: f32,
    pub scree_spread: f32,
    pub rock_content: [f32; VARIANTS],
    pub gradient_middle: f32,
    pub gradient_range: f32,
    /// The surface group of each ground image: those with loose rock, then those of rock that shows.
    pub surface_groups: [String; ROCK_VARIANTS],
    /// P4k paths of the colours of the same images.
    pub ground: [String; ROCK_VARIANTS],
    /// `fMinRoughness` and `fMaxRoughness` of the rock, and `fScreeMinRoughness` of the loose rock.
    pub roughness: [f32; 2],
    pub scree_roughness: f32,
    /// The image on the sides of the rock and the one on its top.
    pub images: [RockImage; 2],
}

/// P4k paths.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RockImage {
    pub height: String,
    /// Masks for the colour.
    pub color: String,
    /// The normals, with the smoothness in the files beside them.
    pub bumps: String,
}

/// P4k paths of the global maps.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GlobalMaps {
    /// The numbers of the rock and of the soil.
    pub types: String,
    pub soil_amount: String,
    /// The bands of colour in the rock.
    pub gradient: String,
    pub soil_color: String,
    pub rock_color: String,
    pub flow: String,
    pub noise: String,
}

/// Parameters of the terrain material.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColorSettings {
    pub cliff_mask_shift: f32,
    pub cliff_noise_shift: f32,
    pub soil_variance: f32,
    pub middle_strength: f32,
    pub tile_soil_strength: f32,
    /// How much the ground images change the hue and the saturation.
    pub image_hue: f32,
    pub image_saturation: f32,
}

#[derive(Deserialize)]
struct Source {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "General")]
    general: General,
}

#[derive(Deserialize)]
struct General {
    #[serde(rename = "tSphere")]
    sphere: SphereV5,
    #[serde(rename = "vTemperatureRange")]
    temperature_range: [f32; 2],
    #[serde(rename = "vExposedSoilThresholdRange")]
    exposed_soil: [f32; 2],
    #[serde(rename = "triplanarSettings")]
    projection: Projection,
    #[serde(rename = "uniqueSoilSetGUIDs")]
    soils: Vec<String>,
    #[serde(rename = "uniqueGeologySetGUIDs")]
    rocks: Vec<String>,
    #[serde(rename = "snowTextures")]
    snow: Vec<GroundImage>,
}

#[derive(Deserialize)]
struct SoilFile {
    #[serde(rename = "soilTextureSetGUID")]
    set: String,
    #[serde(rename = "bBeach")]
    beach: bool,
}

#[derive(Deserialize)]
struct RockFile {
    #[serde(rename = "geologyTextureSetGUID")]
    set: String,
}

#[derive(Deserialize)]
struct Image {
    #[serde(rename = "textureName")]
    name: String,
}

/// An image of the ground from close by.
#[derive(Deserialize)]
struct GroundImage {
    #[serde(rename = "textureName")]
    name: String,
    #[serde(rename = "surfaceGroupName")]
    surface_group: String,
}

#[derive(Deserialize)]
struct SoilSetFile {
    #[serde(rename = "groundLayers")]
    ground: [GroundImage; VARIANTS],
    #[serde(rename = "mediumLayers")]
    middle: [Image; MIDDLE_LAYERS],
    #[serde(rename = "mediumLayerWeights")]
    weights: [f32; MIDDLE_LAYERS],
    #[serde(rename = "mediumLayerHeightScales")]
    height_scales: [f32; MIDDLE_LAYERS],
    #[serde(rename = "fScreeContentPerLayer")]
    rock_content: [f32; VARIANTS],
    #[serde(rename = "bSand")]
    sand: bool,
    #[serde(rename = "fMinRoughness")]
    least_roughness: f32,
}

#[derive(Deserialize)]
struct RockSetFile {
    #[serde(rename = "groundLayers")]
    ground: [GroundImage; ROCK_VARIANTS],
    #[serde(rename = "biplanarLayers")]
    images: [Image; 2],
    #[serde(rename = "fGeologyAggregateBleed")]
    bleed: f32,
    #[serde(rename = "fGeologyAggregateSubstrateSpread")]
    spread: f32,
    #[serde(rename = "fScreeSpread")]
    scree_spread: f32,
    #[serde(rename = "fScreeContentPerLayer")]
    rock_content: [f32; VARIANTS],
    #[serde(rename = "fGradientMidPoint")]
    gradient_middle: f32,
    #[serde(rename = "fGradientNoiseRange")]
    gradient_range: f32,
    #[serde(rename = "fMinRoughness")]
    least_roughness: f32,
    #[serde(rename = "fMaxRoughness")]
    most_roughness: f32,
    #[serde(rename = "fScreeMinRoughness")]
    scree_roughness: f32,
}

impl GroundV5Settings {
    /// `json` is the planet data of `file`, and `surface` the P4k path of its terrain material.
    pub(in crate::planet) fn load(p4k: &MappedP4k, file: &str, json: &[u8], surface: &str) -> Result<Self, Error> {
        let Source { data: Data { general } } = serde_json::from_slice(json).map_err(|error| planet_error(file, error))?;
        if general.soils.is_empty() || general.rocks.is_empty() {
            return Err(planet_error(file, "uniqueSoilSetGUIDs or uniqueGeologySetGUIDs names nothing"));
        }

        let (soil_files, soil_set_files) = (files_by_guid::<SoilFile>(p4k, SOILS, ".soil")?, files_by_guid::<SoilSetFile>(p4k, SOILS, ".soiltextureset")?);
        let (mut soils, mut soil_guids, mut soil_sets) = (Vec::new(), Vec::new(), Vec::new());
        for guid in &general.soils {
            let (path, soil) = soil_files.get(guid, file, "soil")?;
            let set = place_of(&mut soil_guids, &soil.set);
            if set == soil_sets.len() {
                let (path, content) = soil_set_files.get(&soil.set, path, "set of soil images")?;
                soil_sets.push(content.resolve(p4k, path)?);
            }
            soils.push(Soil { set, beach: soil.beach });
        }

        let (rock_files, rock_set_files) = (files_by_guid::<RockFile>(p4k, ROCKS, ".geology")?, files_by_guid::<RockSetFile>(p4k, ROCKS, ".geotextureset")?);
        let (mut rocks, mut rock_guids, mut rock_sets) = (Vec::new(), Vec::new(), Vec::new());
        for guid in &general.rocks {
            let (path, rock) = rock_files.get(guid, file, "kind of rock")?;
            let set = place_of(&mut rock_guids, &rock.set);
            if set == rock_sets.len() {
                let (path, content) = rock_set_files.get(&rock.set, path, "set of rock images")?;
                rock_sets.push(content.resolve(p4k, path)?);
            }
            rocks.push(set);
        }

        let material = terrain_material(p4k, file, surface)?;
        let map = |slot: &str| {
            let texture = material.texture_slots.iter()
                .find(|texture| texture.slot.eq_ignore_ascii_case(slot) && !texture.is_virtual)
                .ok_or_else(|| planet_error(surface, format!("no image in {slot}")))?;
            image_path(p4k, surface, slot, &texture.path)
        };
        Ok(Self {
            sphere: general.sphere,
            temperature_range: general.temperature_range,
            exposed_soil: general.exposed_soil,
            projection: general.projection,
            soils,
            soil_sets,
            rocks,
            rock_sets,
            snow_group: general.snow.first().map(|image| image.surface_group.clone()),
            snow: general.snow.iter().map(|image| image.colors(p4k, file, SNOW_FIELD)).collect::<Result<_, Error>>()?,
            maps: GlobalMaps {
                types: map(TYPES_SLOT)?,
                soil_amount: map(SOIL_AMOUNT_SLOT)?,
                gradient: map(GRADIENT_SLOT)?,
                soil_color: map(SOIL_COLOR_SLOT)?,
                rock_color: map(ROCK_COLOR_SLOT)?,
                flow: map(FLOW_SLOT)?,
                noise: map(NOISE_SLOT)?,
            },
            colors: ColorSettings::of(&material, surface)?,
        })
    }
}

impl GroundImage {
    /// The P4k path of its colours. `field` of `file` names it.
    fn colors(&self, p4k: &MappedP4k, file: &str, field: &str) -> Result<String, Error> {
        sibling(p4k, file, field, TEXTURES, &self.name, "_diff", "_diff")
    }
}

/// The P4k paths of the colours of the ground images of the set `file`.
fn ground_colors<const N: usize>(p4k: &MappedP4k, file: &str, images: &[GroundImage; N]) -> Result<[String; N], Error> {
    let paths = images.iter().map(|image| image.colors(p4k, file, "groundLayers")).collect::<Result<Vec<_>, Error>>()?;
    Ok(paths.try_into().expect("a path for each image"))
}

fn groups<const N: usize>(images: &[GroundImage; N]) -> [String; N] {
    images.each_ref().map(|image| image.surface_group.clone())
}

/// The place of `guid` in `known`. A new one goes to the end.
fn place_of(known: &mut Vec<String>, guid: &str) -> usize {
    known.iter().position(|other| other.eq_ignore_ascii_case(guid)).unwrap_or_else(|| {
        known.push(guid.to_owned());
        known.len() - 1
    })
}

impl SoilSetFile {
    fn resolve(&self, p4k: &MappedP4k, path: &str) -> Result<SoilSet, Error> {
        let middle = (0..MIDDLE_LAYERS)
            .map(|index| {
                let image = |suffix: &str| sibling(p4k, path, "mediumLayers", MIDDLE_IMAGES, &self.middle[index].name, "_ddn", suffix);
                Ok(MiddleLayer { weight: self.weights[index], height_scale: self.height_scales[index], height: image("_displ")?, data: image("_data")? })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(SoilSet {
            middle: middle.try_into().expect("a layer for each name"),
            rock_content: self.rock_content,
            surface_groups: groups(&self.ground),
            ground: ground_colors(p4k, path, &self.ground)?,
            sand: self.sand,
            least_roughness: self.least_roughness,
        })
    }
}

impl RockSetFile {
    fn resolve(&self, p4k: &MappedP4k, path: &str) -> Result<RockSet, Error> {
        let image = |name: &str| {
            let image = |suffix: &str| sibling(p4k, path, "biplanarLayers", ROCK_IMAGES, name, "_diff", suffix);
            Ok::<_, Error>(RockImage { height: image("_displ")?, color: image("_diff")?, bumps: image("_ddna")? })
        };
        let [side, top] = &self.images;
        Ok(RockSet {
            bleed: self.bleed,
            spread: self.spread,
            scree_spread: self.scree_spread,
            rock_content: self.rock_content,
            gradient_middle: self.gradient_middle,
            gradient_range: self.gradient_range,
            surface_groups: groups(&self.ground),
            ground: ground_colors(p4k, path, &self.ground)?,
            roughness: [self.least_roughness, self.most_roughness],
            scree_roughness: self.scree_roughness,
            images: [image(&side.name)?, image(&top.name)?],
        })
    }
}

/// A file names one image of a surface, and the others are beside it with another ending: the P4k path of the one with
/// `suffix` for the `name` that ends in `named`.
pub(super) fn sibling(p4k: &MappedP4k, file: &str, field: &str, directory: &str, name: &str, named: &str, suffix: &str) -> Result<String, Error> {
    let stem = name.rsplit_once('.').and_then(|(stem, _)| stem.strip_suffix(named))
        .ok_or_else(|| planet_error(file, format!("{field} names '{name}', which does not end in {named}")))?;
    image_path(p4k, file, field, &format!("{directory}/{stem}{suffix}.dds"))
}

impl ColorSettings {
    fn of(material: &SubMaterial, path: &str) -> Result<Self, Error> {
        let number = |name: &str| material.public_param_f32(&[name]).ok_or_else(|| planet_error(path, format!("no number {name}")));
        Ok(Self {
            cliff_mask_shift: number("CliffAlbedoMaskShiftScale")?,
            cliff_noise_shift: number("CliffAlbedoNoiseShiftScale")?,
            soil_variance: number("SoilColourVariance")?,
            middle_strength: number("SoilMedLayerOverlayStrength")?,
            tile_soil_strength: number("SoilLargeTileSoilAmountOverlayStrength")?,
            image_hue: number("GroundLayerHueShiftStrength")?,
            image_saturation: number("GroundLayerSaturationShiftStrength")?,
        })
    }
}
