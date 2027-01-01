//! The plants and rocks of a tech v5 body as the rows that its rule goes through: [`Rows::load`].
//!
//! The planet data names its species (`.climasset`) and its kinds of rock (`.geology`, whose rocks are `.geoasset` files) by
//! GUID. A species has many models. Those of one size, one range of growth and one layer make a row, and the rule picks a
//! model of the row by its weight. The order of the rows and of the models goes into the random numbers, so it is that of
//! the game: all columns and both orders are equal to the tables of a captured frame (WOR-4844, `tests`).

use std::collections::BTreeMap;

use glam::DVec3;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use super::super::presets::kind;
use super::far_plants::FarPlant;
use crate::Error;
use crate::planet::ground::guid_files::files_by_guid;
use crate::planet::placed::{DetailRule, MeasuredTo, ObjectKind, ObjectModel};
use crate::planet::planet_error;

const SPECIES: &str = r"data\libs\planets\climate_assets\";
const ROCK_KINDS: &str = r"data\libs\planets\geology_sets\";
const ROCKS: &str = r"data\libs\planets\geology_assets\";

/// The most stages of growth that have a shade.
pub(super) const STAGES: usize = 8;

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Rows {
    /// The rows of the large plants, then those of the ground cover.
    pub plants: Vec<PlantRow>,
    pub cover_start: usize,
    /// The rocks of the first kind of rock, then those of the next.
    pub rocks: Vec<RockRow>,
    /// For each kind of rock how likely one of eight sizes is.
    pub size_chances: Vec<[f64; 8]>,
    pub models: Vec<ObjectModel>,
    /// The plants again, as the ground far away shows them.
    pub far: Vec<FarPlant>,
}

/// How well a plant does by one number of its place: best at `best`, and not at all `range` away from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Taste {
    pub best: f64,
    pub range: f64,
    pub power: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PlantRow {
    /// The place of the species in the planet data.
    pub species: usize,
    /// The mean size of its models, in metres of free space.
    pub size: f64,
    /// The part that stands on the level of its size. The others stand on the next finer one.
    pub share: f64,
    pub models: Vec<PlantModel>,
    /// The sum of the weights of the models.
    pub weight: f64,
    /// The mean width of the tops of the models.
    pub top_width: f64,
    /// The first and the last stage of growth.
    pub stages: [f64; 2],
    /// It covers all of the ground where it can stand.
    pub covers_all: bool,
    pub climate: Climate,
}

/// What a species needs, and how it grows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Climate {
    /// Millimetres in a year.
    pub rain: Taste,
    /// Degrees Celsius.
    pub temperature: Taste,
    /// The size of the loose rocks.
    pub stones: Taste,
    /// Percent.
    pub light: Taste,
    /// The least and the most soil in metres, and a power.
    pub soil: [f64; 3],
    /// The lowest and the highest place in metres, and a power for each.
    pub elevation: [f64; 4],
    /// The least and the most slope, as 1 minus the cosine.
    pub slope: [f64; 2],
    /// Bits of the soils and of the seeds that it does not take.
    pub bad_soils: u32,
    pub bad_seeds: u32,
    pub hates_snow: bool,
    /// The part of its places where it stands.
    pub sparsity: f64,
    /// Its weight against the other species.
    pub dominance: f64,
    /// How much of its health comes from the place. The rest is chance.
    pub health_part: f64,
    /// The shade under each stage of growth.
    pub shade: Vec<f64>,
    /// For each of three sizes and three bands of noise, how much it changes the growth.
    pub history: [[f64; 3]; 3],
    pub history_modes: [HistoryMode; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(super) enum HistoryMode {
    #[serde(rename = "eMidGrey")]
    MidGrey,
    #[serde(rename = "eDependency")]
    Dependency,
    #[serde(rename = "eExclude")]
    Exclude,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PlantModel {
    pub weight: f64,
    /// It floats where the ground is under the sea.
    pub on_sea: bool,
    pub figure: Figure,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct RockRow {
    /// Its kind of rock.
    pub kind: usize,
    pub cover: bool,
    pub size: f64,
    pub share: f64,
    /// The least and the most of the size of the stones on the ground.
    pub stones: [f64; 2],
    pub most_soil: f64,
    pub slope: [f64; 2],
    /// Metres that it sinks into the deepest soil.
    pub sink: f64,
    /// From the least stones up to this much more, the rock gets larger.
    pub growth: f64,
    /// How much of its size is chance.
    pub chance_part: f64,
    pub figure: Figure,
}

/// How a model stands at its point. Angles are in radians.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Figure {
    /// Its place in [`Rows::models`].
    pub model: u32,
    pub kind: ObjectKind,
    /// It stands up, and not at right angles to the ground.
    pub upright: bool,
    /// How much it turns down the slope.
    pub along_slope: f64,
    /// The least and the most turn, and its steps. 0: no steps.
    pub turn: [DVec3; 3],
    /// The least and the most size.
    pub scale: [f64; 2],
    /// Metres over the ground.
    pub raise: [f64; 2],
}

#[derive(Deserialize)]
pub(super) struct Names {
    #[serde(rename = "uniqueClimateAssetsGUIDs")]
    species: Vec<String>,
    #[serde(rename = "uniqueGeologySetGUIDs")]
    rocks: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct FigureSource {
    #[serde(rename = "geomPath")]
    geometry: String,
    #[serde(rename = "matPath")]
    material: String,
    #[serde(rename = "bGroundCover")]
    pub cover: bool,
    #[serde(rename = "bGravityAligned")]
    upright: bool,
    #[serde(rename = "fSlopeAlignmentAmount")]
    along_slope: f64,
    #[serde(rename = "vRandomRotationMin")]
    least_turn: [f64; 3],
    #[serde(rename = "vRandomRotationMax")]
    most_turn: [f64; 3],
    #[serde(rename = "vRandomRotationQuantization")]
    turn_steps: [f64; 3],
    #[serde(rename = "vRandomScale")]
    pub scale: [f64; 2],
    #[serde(rename = "fRandomZOffsetMin")]
    lowest: f64,
    #[serde(rename = "fRandomZOffsetMax")]
    highest: f64,
    /// [`DetailRule::percent`].
    #[serde(rename = "LODRatio")]
    detail: u32,
}

#[derive(Deserialize)]
pub(super) struct ModelSource {
    #[serde(flatten)]
    pub figure: FigureSource,
    #[serde(rename = "assetSize")]
    pub size: f64,
    #[serde(rename = "VariantProportion")]
    weight: f64,
    #[serde(rename = "bUseGroundCoverCoverage")]
    pub covers_all: bool,
    #[serde(rename = "bSpawnOceanSurface")]
    on_sea: bool,
    #[serde(rename = "vWidthFromBaseToTopMultiplier")]
    pub widths: [f64; 2],
    #[serde(rename = "nGrowthStageBucket")]
    pub stages: [i32; 2],
    /// How much of the ground below it cannot be seen, 0 to 1.
    pub opacity: f64,
}

#[derive(Deserialize)]
pub(super) struct Stage {
    #[serde(rename = "shadeDensity")]
    shade: f64,
}

#[derive(Deserialize)]
pub(super) struct SpeciesSource {
    #[serde(rename = "subAssets")]
    pub models: Vec<ModelSource>,
    #[serde(rename = "minAnnualRainfall")]
    least_rain: f64,
    #[serde(rename = "maxAnnualRainfall")]
    most_rain: f64,
    #[serde(rename = "humidityCurveImpact")]
    rain_power: f64,
    #[serde(rename = "minTemperature")]
    coldest: f64,
    #[serde(rename = "maxTemperature")]
    warmest: f64,
    #[serde(rename = "temperatureCurveImpact")]
    temperature_power: f64,
    #[serde(rename = "optimalAggregateSize")]
    best_stones: f64,
    #[serde(rename = "aggregateSizeRange")]
    stones_range: f64,
    #[serde(rename = "bedrockCurveImpact")]
    stones_power: f64,
    #[serde(rename = "optimalLuminosity")]
    best_light: f64,
    #[serde(rename = "luminosityRange")]
    light_range: f64,
    #[serde(rename = "luminosityCurveImpact")]
    light_power: f64,
    #[serde(rename = "soilDepthMin")]
    least_soil: f64,
    #[serde(rename = "soilDepthMax")]
    most_soil: f64,
    #[serde(rename = "soilDepthCurve")]
    soil_power: f64,
    #[serde(rename = "minElevation")]
    lowest: f64,
    #[serde(rename = "maxElevation")]
    highest: f64,
    #[serde(rename = "elevationCurveImpact")]
    low_power: f64,
    #[serde(rename = "elevationHighCurveImpact")]
    high_power: f64,
    #[serde(rename = "vSlopeRangeDeg")]
    slope: [f64; 2],
    #[serde(rename = "soilExclusionMask")]
    bad_soils: u32,
    #[serde(rename = "seedExclusionMask")]
    bad_seeds: u32,
    #[serde(rename = "bExcludeFromSnow")]
    hates_snow: bool,
    sparsity: f64,
    /// Percent.
    dominance: f64,
    #[serde(rename = "fVitalityFactor")]
    health_part: f64,
    #[serde(rename = "growthStageBuckets")]
    pub stages: Vec<Stage>,
    /// The image with its colours from far away.
    #[serde(rename = "farLUTPath")]
    pub far_colors: String,
    /// That of its ground cover, if it is another one.
    #[serde(rename = "farLUTPathGroundCover", default)]
    pub far_cover_colors: String,
    /// How much the place moves its season, in years.
    #[serde(rename = "fSeasonOffsetRange")]
    pub season_range: f64,
    // A species that no history changes has none of the three. The game keeps 0 for it.
    #[serde(rename = "historicGrowthFactorsSize0", default)]
    large_history: [f64; 3],
    #[serde(rename = "historicGrowthFactorsSize1", default)]
    middle_history: [f64; 3],
    #[serde(rename = "historicGrowthFactorsSize2", default)]
    small_history: [f64; 3],
    #[serde(rename = "historicGrowthModeA")]
    first_mode: HistoryMode,
    #[serde(rename = "historicGrowthModeB")]
    second_mode: HistoryMode,
    #[serde(rename = "historicGrowthModeC")]
    third_mode: HistoryMode,
}

#[derive(Deserialize)]
struct RockKindSource {
    #[serde(rename = "scatteredAssets")]
    rocks: Vec<String>,
    #[serde(rename = "sizeProbabilities")]
    size_chances: [f64; 8],
}

#[derive(Deserialize)]
struct RockSource {
    #[serde(flatten)]
    figure: FigureSource,
    /// Its size in metres of free space, and how far it sinks.
    size: [f64; 2],
    #[serde(rename = "vSlopeRangeDeg")]
    slope: [f64; 2],
    #[serde(rename = "fAggregateSize")]
    least_stones: f64,
    #[serde(rename = "fAggregateSizeMax")]
    most_stones: f64,
    #[serde(rename = "fMaxSoilDepth")]
    most_soil: f64,
    #[serde(rename = "fBedrockPointOfMaxInfluence")]
    growth: f64,
    #[serde(rename = "fBedrockScaleRatio")]
    chance_part: f64,
    #[serde(rename = "bAlignToProjectionDirection")]
    along_rock_images: bool,
    // Most rocks do not have the next two fields.
    #[serde(rename = "bImmuneToBurying", default)]
    never_buried: bool,
    /// It can stand in the place of a larger object.
    #[serde(rename = "bIgnoresParentBlocking", default)]
    beside_larger: bool,
}

impl RockSource {
    /// Metres that it sinks in the deepest soil. The snow takes every rock down.
    fn sink(&self) -> f64 {
        if self.never_buried { 0.0 } else { self.size[1] }
    }
}

/// The slope as the rule has it: 1 minus the upward part of the normal.
fn slopes(degrees: [f64; 2]) -> [f64; 2] {
    degrees.map(|degrees| 1.0 - degrees.to_radians().cos())
}

/// The level of a size, counted up from `unit`, and the part of the objects that stands on it.
pub(super) fn level(size: f64, unit: f64) -> (i32, f64) {
    let level = (size / unit).log2().floor();
    (level as i32, 2.0 - size / (unit * level.exp2()))
}

impl Rows {
    /// `unit` is the smallest free space that the rule knows, in metres. `file` has the `names`.
    pub(super) fn load(p4k: &MappedP4k, file: &str, names: &Names, unit: f64) -> Result<Self, Error> {
        let mut rows = Self::default();
        let species = files_by_guid::<SpeciesSource>(p4k, SPECIES, ".climasset")?;
        let (mut sorted, mut sources) = (BTreeMap::new(), Vec::new());
        for (index, guid) in names.species.iter().enumerate() {
            let (path, source) = species.get(guid, file, "species")?;
            if source.stages.len() > STAGES {
                return Err(planet_error(path, format!("it has {} stages of growth, more than {STAGES}", source.stages.len())));
            }
            sources.push(source);
            for model in &source.models {
                let key = (model.figure.cover, level(model.free_space(), unit).0, index, model.stages, model.covers_all);
                sorted.entry(key).or_insert_with(|| (source, Vec::new())).1.push(model);
            }
        }
        for ((cover, _, species, stages, covers_all), (source, mut models)) in sorted {
            // Models of the same weight keep the order of the file.
            models.sort_by(|one, other| one.weight.total_cmp(&other.weight));
            let mean = |value: &dyn Fn(&ModelSource) -> f64| models.iter().map(|model| value(model)).sum::<f64>() / models.len() as f64;
            let row = PlantRow {
                species,
                size: mean(&|model| model.free_space()),
                share: mean(&|model| level(model.free_space(), unit).1),
                weight: models.iter().map(|model| model.weight).sum(),
                top_width: mean(&|model| model.widths[1]),
                stages: stages.map(f64::from),
                covers_all,
                climate: source.climate(),
                models: models.iter().map(|model| PlantModel { weight: model.weight, on_sea: model.on_sea, figure: rows.figure(&model.figure) }).collect(),
            };
            rows.plants.push(row);
            rows.cover_start += usize::from(!cover);
        }

        rows.far = FarPlant::table(&sources, unit);

        let (kinds, rocks) = (files_by_guid::<RockKindSource>(p4k, ROCK_KINDS, ".geology")?, files_by_guid::<RockSource>(p4k, ROCKS, ".geoasset")?);
        for (index, guid) in names.rocks.iter().enumerate() {
            let (path, kind) = kinds.get(guid, file, "kind of rock")?;
            rows.size_chances.push(kind.size_chances);
            for guid in &kind.rocks {
                let (path, rock) = rocks.get(guid, path, "rock")?;
                if rock.along_rock_images {
                    return Err(planet_error(path, "bAlignToProjectionDirection is not supported: no rock of a known body has it"));
                }
                // The rule takes the flag of the ground cover for it: the two are the same in the tables of the game on Nyx I.
                if rock.beside_larger && !rock.figure.cover {
                    return Err(planet_error(path, "bIgnoresParentBlocking is not supported for a large rock: no rock of a known body has it"));
                }
                let size = rock.size[0];
                let row = RockRow {
                    kind: index,
                    cover: rock.figure.cover,
                    size,
                    share: level(size, unit).1,
                    stones: [rock.least_stones, rock.most_stones],
                    most_soil: rock.most_soil,
                    slope: slopes(rock.slope),
                    sink: rock.sink(),
                    growth: rock.growth,
                    chance_part: rock.chance_part,
                    figure: rows.figure(&rock.figure),
                };
                rows.rocks.push(row);
            }
        }
        Ok(rows)
    }

    /// The places of the plants that can stand where `space` metres are free: the large ones, and those of the ground cover.
    pub(super) fn plants_with_space(&self, space: f64) -> [Vec<usize>; 2] {
        [0..self.cover_start, self.cover_start..self.plants.len()]
            .map(|rows| rows.filter(|row| (0.5 * space..=2.0 * space).contains(&self.plants[*row].size)).collect())
    }

    fn figure(&mut self, source: &FigureSource) -> Figure {
        let model = ObjectModel {
            geometry: source.geometry.clone(),
            material: (!source.material.is_empty()).then(|| source.material.clone()),
            cover: None,
            detail: DetailRule { percent: source.detail, measured_to: MeasuredTo::Sphere },
        };
        let place = self.models.iter().position(|known| *known == model).unwrap_or_else(|| {
            self.models.push(model);
            self.models.len() - 1
        });
        Figure {
            model: place as u32,
            kind: kind(&source.geometry),
            upright: source.upright,
            along_slope: source.along_slope,
            turn: [source.least_turn, source.most_turn, source.turn_steps].map(|degrees| DVec3::from(degrees.map(f64::to_radians))),
            scale: source.scale,
            raise: [source.lowest, source.highest],
        }
    }
}

impl ModelSource {
    /// Metres of free space that the model needs at its mean scale.
    pub(super) fn free_space(&self) -> f64 {
        self.size * (self.figure.scale[0] + self.figure.scale[1]) / 2.0
    }
}

impl SpeciesSource {
    pub(super) fn climate(&self) -> Climate {
        let between = |least: f64, most: f64, power: f64| Taste { best: (least + most) / 2.0, range: (most - least) / 2.0, power };
        Climate {
            rain: between(self.least_rain, self.most_rain, self.rain_power),
            temperature: between(self.coldest, self.warmest, self.temperature_power),
            stones: Taste { best: self.best_stones, range: self.stones_range, power: self.stones_power },
            light: Taste { best: self.best_light, range: self.light_range, power: self.light_power },
            soil: [self.least_soil, self.most_soil, self.soil_power],
            // The game keeps at least 1 m between the two.
            elevation: [self.lowest, self.highest.max(self.lowest + 1.0), self.low_power, self.high_power],
            slope: slopes(self.slope),
            bad_soils: self.bad_soils,
            bad_seeds: self.bad_seeds,
            hates_snow: self.hates_snow,
            sparsity: self.sparsity,
            dominance: self.dominance / 100.0,
            health_part: self.health_part,
            shade: self.stages.iter().map(|stage| stage.shade).collect(),
            // The game keeps 8 bits of each.
            history: [self.large_history, self.middle_history, self.small_history].map(|bands| bands.map(|part| (part * 255.0).trunc() / 255.0)),
            history_modes: [self.first_mode, self.second_mode, self.third_mode],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rock_that_no_soil_buries_does_not_sink() {
        let sink = |flags: &str| {
            let json = format!(
                r#"{{"geomPath": "a.cgf", "matPath": "", "bGroundCover": false, "bGravityAligned": true, "fSlopeAlignmentAmount": 0,
                "vRandomRotationMin": [0, 0, 0], "vRandomRotationMax": [0, 0, 0], "vRandomRotationQuantization": [0, 0, 0], "vRandomScale": [1, 1],
                "fRandomZOffsetMin": 0, "fRandomZOffsetMax": 0, "size": [4, 1.5], "vSlopeRangeDeg": [0, 90], "fAggregateSize": 0, "fAggregateSizeMax": 1,
                "fMaxSoilDepth": 1, "fBedrockPointOfMaxInfluence": 1, "fBedrockScaleRatio": 0, "bAlignToProjectionDirection": false, "LODRatio": 100{flags}}}"#
            );
            serde_json::from_str::<RockSource>(&json).unwrap().sink()
        };
        assert_eq!([sink(""), sink(r#", "bImmuneToBurying": false"#), sink(r#", "bImmuneToBurying": true"#)], [1.5, 1.5, 0.0]);
    }
}
