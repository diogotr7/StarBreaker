//! The object presets of a body: the `.opr` files that say which models can stand at a point. [`load`] reads them.

use std::collections::{HashMap, HashSet};

use glam::DVec3;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use crate::Error;
use crate::nmc::parse_nmc_full;
use crate::planet::far_colors::{NO_PRESET, read_presets};
use crate::planet::placed::{DetailRule, MeasuredTo, ObjectKind, ObjectModel};
use crate::planet::{Planet, planet_error};

/// The groups of a preset. One of them wins a point.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Preset {
    pub groups: Vec<Group>,
}

/// Models that stand together.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Group {
    /// The chance in percent.
    pub chance: f32,
    /// The lowest and the highest height over the sea.
    pub elevation: [f32; 2],
    /// The lowest and the highest value of the spawn mask.
    pub mask: [i32; 2],
    /// It moves the limit of the slope where rock starts.
    pub bedrock_offset: f64,
    /// It stands on bare rock, and otherwise only elsewhere.
    pub on_bedrock: bool,
    /// The models, if the group belongs to the ground cover, which has its own points.
    pub ground_cover: Vec<Cover>,
    /// The lowest and the highest slope for the ground cover: 1 minus the upward part of the normal.
    pub cover_slope: [f32; 2],
    /// The ground cover floats on the sea, and is not there where the ground is higher.
    pub on_sea: bool,
    /// Where the models stand around the point, in place of the point itself. One after the other.
    pub offsets: Option<usize>,
    pub brushes: Vec<Brush>,
}

/// One model of a group.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Brush {
    /// Its place in [`Presets::models`].
    pub model: u32,
    pub kind: ObjectKind,
    pub source: BrushSource,
    pub mask: [i32; 2],
}

/// One model of a group of the ground cover.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cover {
    /// Its place in [`Presets::models`].
    pub model: u32,
    pub kind: ObjectKind,
    pub source: CoverSource,
}

/// The fields of `GroundCoverProperties` that decide where a model stands. `bAlignToRiver` needs a river.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct CoverSource {
    #[serde(rename = "sPath")]
    path: String,
    #[serde(rename = "sMaterialOverride")]
    material: String,
    #[serde(rename = "nInstances")]
    pub count: u32,
    #[serde(rename = "fMinScale")]
    pub smallest: f32,
    #[serde(rename = "fMaxScale")]
    pub largest: f32,
    /// The ground around may be this far from flat, in metres.
    #[serde(rename = "fPlaneMaxDistError")]
    pub most_bend: f32,
    /// Metres along the upward axis of the model.
    #[serde(rename = "fZOffset")]
    pub raise: f64,
    /// Metres to each side.
    #[serde(rename = "fXYOffset")]
    pub farthest: f64,
    #[serde(rename = "bAlignToSurface")]
    pub align_to_ground: bool,
    #[serde(rename = "nLodRatio")]
    detail: u32,
}

/// The fields of `BrushProperties` that decide where a model stands.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct BrushSource {
    #[serde(rename = "sPath")]
    path: String,
    #[serde(rename = "sMaterialOverride")]
    material: String,
    #[serde(rename = "nNumInstances")]
    pub count: u32,
    #[serde(rename = "bRandomRotationOnAllAxis")]
    pub turns_on_all_axes: bool,
    #[serde(rename = "fMinScale")]
    pub smallest: f32,
    #[serde(rename = "fMaxScale")]
    pub largest: f32,
    #[serde(rename = "fHumidScaleBias")]
    pub humidity_bias: f32,
    #[serde(rename = "fAlignToNormalCoefficient")]
    pub align_to_normal: f64,
    #[serde(rename = "fAlignToSlopeCoefficient")]
    pub align_to_slope: f64,
    /// Degrees.
    #[serde(rename = "fRandomRotationRange")]
    pub turn: f64,
    #[serde(rename = "fLODClusterRandomRotationRange")]
    pub group_turn: f64,
    #[serde(rename = "b90DegreesRandomRotation")]
    pub quarter_turns: bool,
    #[serde(rename = "bRandom180Flip")]
    pub flips: bool,
    /// Metres.
    #[serde(rename = "fRandomOffsetMin")]
    pub nearest: f64,
    #[serde(rename = "fRandomOffsetMax")]
    pub farthest: f64,
    #[serde(rename = "fRandomZOffsetMin")]
    pub lowest: f64,
    #[serde(rename = "fRandomZOffsetMax")]
    pub highest: f64,
    /// How far the upward axis leans.
    #[serde(rename = "fRandomZDirNoiseMin")]
    pub least_lean: f64,
    #[serde(rename = "fRandomZDirNoiseMax")]
    pub most_lean: f64,
    #[serde(rename = "fMinSpawnMask")]
    lowest_mask: f32,
    #[serde(rename = "fMaxSpawnMask")]
    highest_mask: f32,
    #[serde(rename = "fMinSlope")]
    pub least_slope: f32,
    #[serde(rename = "fMaxSlope")]
    pub most_slope: f32,
    /// The model is a whole group in one, for the far view: the game draws it in place of the other models of its group.
    #[serde(rename = "bOaCluster")]
    pub far_stand_in: bool,
    /// The model stands on the ground at its own place, not at the height of the point.
    #[serde(rename = "bRecomputeElevationOnOffset")]
    pub on_ground: bool,
    /// [`DetailRule::percent`].
    #[serde(rename = "nLodRatio")]
    detail: u32,
}

#[derive(Deserialize)]
struct PresetSource {
    #[serde(rename = "ObjectPresetGroups")]
    groups: Vec<GroupSource>,
}

#[derive(Deserialize)]
struct GroupSource {
    probability: f32,
    #[serde(rename = "Advanced Properties")]
    limits: Limits,
    #[serde(rename = "BrushProperties")]
    brushes: Vec<BrushSource>,
    #[serde(rename = "Procedural Distribution")]
    distribution: Distribution,
}

#[derive(Deserialize)]
struct Limits {
    #[serde(rename = "fMinElevation")]
    lowest: f32,
    #[serde(rename = "fMaxElevation")]
    highest: f32,
    #[serde(rename = "fMinSpawnMask")]
    lowest_mask: f32,
    #[serde(rename = "fMaxSpawnMask")]
    highest_mask: f32,
    #[serde(rename = "fGroundCoverMinSlope")]
    least_cover_slope: f32,
    #[serde(rename = "fGroundCoverMaxSlope")]
    most_cover_slope: f32,
    #[serde(rename = "bSpawnOceanLevel")]
    on_sea: bool,
    #[serde(rename = "iOffsetArray")]
    offsets: i32,
    #[serde(rename = "fBedrockOffset")]
    bedrock_offset: f64,
    #[serde(rename = "bBedrockOnly")]
    on_bedrock: bool,
}

#[derive(Deserialize)]
struct Distribution {
    #[serde(rename = "GroundCoverProperties")]
    ground_cover: Vec<CoverSource>,
}

/// The presets of a body, by their places in its list, and what they name.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Presets {
    pub presets: Vec<Preset>,
    pub models: Vec<ObjectModel>,
    /// The lists of places around a point that [`Group::offsets`] names.
    pub offsets: HashMap<usize, Vec<DVec3>>,
}

pub(super) fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Presets, Error> {
    let guids: Vec<String> = planet.object_presets.guids.iter().map(|guid| guid.to_ascii_lowercase()).collect();
    let sources: HashMap<String, PresetSource> = read_presets(p4k, &guids.iter().map(String::as_str).collect::<HashSet<_>>())?;
    let mut found = Presets::default();
    for group in sources.values().flat_map(|source| &source.groups) {
        if let Ok(number) = usize::try_from(group.limits.offsets) && !found.offsets.contains_key(&number) {
            found.offsets.insert(number, offsets(p4k, number)?);
        }
    }
    found.add(&guids, &sources).map_err(|reason| planet_error(&planet.container, reason))?;
    Ok(found)
}

impl Presets {
    /// Adds the preset of each GUID. A list can have a preset twice, and it has the empty entry many times.
    fn add(&mut self, guids: &[String], sources: &HashMap<String, PresetSource>) -> Result<(), String> {
        let mut numbers = HashMap::new();
        for guid in guids {
            let groups = match sources.get(guid) {
                Some(source) => source.groups.iter().map(|group| self.group(group, &mut numbers)).collect(),
                None if guid == NO_PRESET => Vec::new(),
                None => return Err(format!("no .opr file has the GUID {guid} of an object preset")),
            };
            self.presets.push(Preset { groups });
        }
        Ok(())
    }

    fn group(&mut self, source: &GroupSource, numbers: &mut HashMap<ObjectModel, u32>) -> Group {
        let limits = &source.limits;
        let brushes = source.brushes.iter().cloned().map(|source| {
            let detail = DetailRule { percent: source.detail, measured_to: MeasuredTo::Box };
            let (model, kind) = self.model(&source.path, &source.material, detail, numbers);
            Brush { model, kind, mask: [source.lowest_mask, source.highest_mask].map(mask_value), source }
        }).collect();
        let ground_cover = source.distribution.ground_cover.iter().cloned().map(|source| {
            let detail = DetailRule { percent: source.detail, measured_to: MeasuredTo::Place };
            let (model, kind) = self.model(&source.path, &source.material, detail, numbers);
            Cover { model, kind, source }
        }).collect();
        Group {
            chance: source.probability,
            elevation: [limits.lowest, limits.highest],
            mask: [limits.lowest_mask, limits.highest_mask].map(mask_value),
            bedrock_offset: limits.bedrock_offset,
            on_bedrock: limits.on_bedrock,
            ground_cover,
            cover_slope: [limits.least_cover_slope, limits.most_cover_slope],
            on_sea: limits.on_sea,
            offsets: usize::try_from(limits.offsets).ok(),
            brushes,
        }
    }

    /// The number and the kind of a model.
    fn model(&mut self, path: &str, material: &str, detail: DetailRule, numbers: &mut HashMap<ObjectModel, u32>) -> (u32, ObjectKind) {
        let model = ObjectModel { geometry: path.to_string(), material: (!material.is_empty()).then(|| material.to_string()), cover: None, detail };
        let number = *numbers.entry(model).or_insert_with_key(|model| {
            self.models.push(model.clone());
            self.models.len() as u32 - 1
        });
        (number, kind(path))
    }

    /// How far a model of the ground cover can stand from the middle of its cell, in metres.
    pub(super) fn cover_reach(&self) -> f64 {
        let covers = self.presets.iter().flat_map(|preset| &preset.groups).flat_map(|group| &group.ground_cover);
        covers.map(|cover| cover.source.farthest.abs() * std::f64::consts::SQRT_2 + cover.source.raise.abs()).fold(0.0, f64::max)
    }

    /// How far a model can stand from its point, in metres.
    pub(super) fn reach(&self) -> f64 {
        let brushes = self.presets.iter().flat_map(|preset| &preset.groups).flat_map(|group| &group.brushes);
        let thrown = brushes.map(|brush| brush.source.farthest.abs().max(brush.source.nearest.abs())).fold(0.0, f64::max);
        let placed = self.offsets.values().flatten().map(|offset| offset.length()).fold(0.0, f64::max);
        thrown * std::f64::consts::SQRT_2 + placed
    }
}

/// The game drops the fraction.
fn mask_value(part: f32) -> i32 {
    (255.0 * part) as i32
}

/// What a model is. The game has the models of its planets in a folder for each kind: `geology`, and `flora` with a
/// folder `tree`.
pub(super) fn kind(path: &str) -> ObjectKind {
    let path = path.to_ascii_lowercase();
    let mut folders = path.split(['/', '\\']);
    match folders.find(|folder| matches!(*folder, "geology" | "flora")) {
        Some("geology") => ObjectKind::Rock,
        Some(_) if folders.next() == Some("tree") => ObjectKind::Tree,
        Some(_) => ObjectKind::Plant,
        None => ObjectKind::Other,
    }
}

/// The places in the helper file `number`: its nodes `helper_00`, `helper_01` and so on. The program has the names.
fn offsets(p4k: &MappedP4k, number: usize) -> Result<Vec<DVec3>, Error> {
    let path = format!(r"Data\Objects\planets\helper_01\opr_offset_{number:02}.cgf");
    let bytes = p4k.read_file(&path).map_err(|error| planet_error(&path, error))?;
    let (nodes, _) = parse_nmc_full(&bytes).ok_or_else(|| planet_error(&path, "it has no nodes"))?;
    let places: HashMap<&str, DVec3> = nodes.iter()
        .map(|node| (node.name.as_str(), DVec3::from_array(node.bone_to_world.map(|row| f64::from(row[3])))))
        .collect();
    let offsets: Vec<_> = (0..).map_while(|helper| places.get(format!("helper_{helper:02}").as_str()).copied()).collect();
    if offsets.is_empty() {
        return Err(planet_error(&path, "it has no node helper_00"));
    }
    Ok(offsets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_says_what_a_model_is() {
        let kinds = ["objects/planet/geology/x/tree/a.cgf", r"Objects\Planets\Flora\Tree\x\a.cgf", "objects/planets/flora/bush/tree/a.cgf", "objects/x/junk/a.cgf"].map(kind);
        assert_eq!(kinds, [ObjectKind::Rock, ObjectKind::Tree, ObjectKind::Plant, ObjectKind::Other]);
    }

    #[test]
    fn a_list_can_name_a_preset_twice() {
        let brush = |path: &str| serde_json::json!({
            "sPath": path, "sMaterialOverride": "", "nNumInstances": 1, "bRandomRotationOnAllAxis": false, "fMinScale": 1, "fMaxScale": 1,
            "fHumidScaleBias": 0, "fAlignToNormalCoefficient": 0, "fAlignToSlopeCoefficient": 0, "fRandomRotationRange": 0,
            "fLODClusterRandomRotationRange": 0, "b90DegreesRandomRotation": false, "bRandom180Flip": false, "fRandomOffsetMin": 0,
            "fRandomOffsetMax": 0, "fRandomZOffsetMin": 0, "fRandomZOffsetMax": 0, "fRandomZDirNoiseMin": 0, "fRandomZDirNoiseMax": 0,
            "fMinSpawnMask": 0, "fMaxSpawnMask": 1, "fMinSlope": 0, "fMaxSlope": 1, "bOaCluster": false, "bRecomputeElevationOnOffset": false,
            "nLodRatio": 50,
        });
        let source = serde_json::from_value(serde_json::json!({ "ObjectPresetGroups": [{
            "probability": 50,
            "Advanced Properties": {
                "fMinElevation": -10, "fMaxElevation": 20, "fMinSpawnMask": 0.5, "fMaxSpawnMask": 1, "iOffsetArray": -1, "fBedrockOffset": 0.1, "bBedrockOnly": true,
                "fGroundCoverMinSlope": 0.1, "fGroundCoverMaxSlope": 0.2, "bSpawnOceanLevel": true,
            },
            "BrushProperties": [brush("a.cgf"), brush("b.cgf"), brush("a.cgf")],
            "Procedural Distribution": { "GroundCoverProperties": [{
                "sPath": "b.cgf", "sMaterialOverride": "", "nInstances": 2, "fMinScale": 1, "fMaxScale": 2, "fPlaneMaxDistError": 0.3, "fZOffset": -3,
                "fXYOffset": -4, "bAlignToSurface": true, "nLodRatio": 15,
            }] },
        }]})).unwrap();
        let sources = HashMap::from([("one".to_string(), source)]);
        let mut found = Presets::default();
        found.add(&["one", NO_PRESET, "one"].map(String::from), &sources).unwrap();
        assert_eq!((&found.presets[0], &found.presets[1]), (&found.presets[2], &Preset::default()));
        let [group] = &found.presets[0].groups[..] else { panic!() };
        assert_eq!((group.chance, group.elevation, group.mask, group.offsets, group.on_bedrock), (50.0, [-10.0, 20.0], [127, 255], None, true));
        assert_eq!((group.cover_slope, group.on_sea), ([0.1, 0.2], true));
        let [cover] = &group.ground_cover[..] else { panic!() };
        assert_eq!((cover.source.count, cover.source.most_bend, cover.source.align_to_ground), (2, 0.3, true));
        assert!((found.cover_reach() - (3.0 + 32.0_f64.sqrt())).abs() < 1e-9);
        // Each model has one number in a layer. The layers measure another distance, so they do not share it.
        assert_eq!(cover.model, 2);
        assert_eq!((group.brushes.iter().map(|brush| brush.model).collect::<Vec<_>>(), found.models.len()), (vec![0, 1, 0], 3));
        assert_eq!([1, 2].map(|model| found.models[model].detail), [
            DetailRule { percent: 50, measured_to: MeasuredTo::Box }, DetailRule { percent: 15, measured_to: MeasuredTo::Place },
        ]);
        assert!(found.add(&["two".to_string()], &sources).unwrap_err().contains("GUID two"));
    }

    #[test]
    fn a_mask_value_has_no_fraction() {
        assert_eq!([0.0, 0.005, 0.5, 1.0].map(mask_value), [0, 1, 127, 255]);
    }
}
