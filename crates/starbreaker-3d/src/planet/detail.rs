//! The simpler levels of the models of placed objects, and how far from the camera each starts: [`Detail::of`].
//!
//! A level is a file of its own beside the model, `<model>_lod<n>.cgf`, with a mesh only: the
//! rest is that of the model (`read_metadata`). The model has a distance for each in its `LODDistance` chunk.
//! The game multiplies it by the size of the object, by the percentage of the rule that places the object ([`DetailRule`]) and by
//! its settings for the graphics quality. These are those of the highest quality, read from the game's own setting files. The rule
//! gives the level that the game drew for 45,705 of 45,719 objects on microTech and 4,487 of 4,493 on Nyx I (WOR-4923).
//!
//! The rest of the rule needs the camera, so the modifier in the scene does it (`starbreaker_nodes`, `model_levels.rs`).

use std::collections::HashMap;

use serde_json::{Value as Json, json};
use starbreaker_chunks::ChunkFile;
use starbreaker_chunks::known_types::ivo::{IVO_SKIN2, LOD_DISTANCE};
use starbreaker_common::reader::SpanReader;
use starbreaker_nodes::{MOST_LEVELS, ModelLevels};
use starbreaker_p4k::MappedP4k;

use super::placed::{DetailRule, MeasuredTo, ObjectModel};
use super::planet_error;
use crate::Error;
use crate::glass::has_flag;
use crate::ivo::skin::{MeshInfo, SkinMesh};
use crate::pipeline::{datacore_path_to_p4k, model_materials};

const SETTINGS: &str = r"Engine\Config\CVarGroups\";
/// The least size of a face on the screen, in pixels.
const FACE_SIZE: [&str; 2] = ["sys_spec_ObjectDetail.cfg", "e_LodFaceAreaTargetSize"];
/// A factor on [`DetailRule::percent`].
const RATIO_SCALE: [&str; 2] = ["sys_spec_PlanetScatter.cfg", "w_Scattering_LODRatioScale"];
/// The height of the picture for which the game works out the levels, whatever the real one is. It is in the program, not in the
/// game data (5.0.205.33738, WOR-4923).
const PICTURE_HEIGHT: f64 = 1080.0;

/// The shader flag of a material with a picture for each direction (`VegetationOctImposterPS`).
const PICTURES: &str = "OCTAHEDRAL_HEMI";

/// The models of a package with their simpler levels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Detail {
    /// The full models as the caller has them, then the simpler levels.
    pub models: Vec<ObjectModel>,
    /// For each full model.
    pub levels: Vec<ModelLevels>,
}

impl Detail {
    pub fn of(p4k: &MappedP4k, full: &[ObjectModel]) -> Result<Self, Error> {
        let scale = distance_scale(setting(p4k, FACE_SIZE)?, setting(p4k, RATIO_SCALE)?);
        let (mut models, mut places) = (full.to_vec(), HashMap::new());
        let levels = full.iter().map(|model| {
            let path = datacore_path_to_p4k(&model.geometry);
            let mut distances = level_distances(p4k, &path)?;
            distances.truncate(drawn_levels(p4k, model, distances.len())?);
            if model.detail.percent == 0 || distances.is_empty() {
                return Ok(ModelLevels::default());
            }
            // Two rules can place a model: the levels are the same, only their distances are not.
            let plain = ObjectModel { detail: DetailRule::FULL, ..model.clone() };
            let first = *places.entry(plain.clone()).or_insert_with(|| {
                let first = models.len();
                models.extend((1..=distances.len()).map(|level| ObjectModel { geometry: level_file(&model.geometry, level), ..plain.clone() }));
                first
            });
            Ok(measured(model.detail, first, &distances, scale, model_box(p4k, &path)?))
        }).collect::<Result<_, Error>>()?;
        Ok(Self { models, levels })
    }

    /// The levels of the full model `number` for the record of the package.
    pub fn record(&self, number: usize) -> Vec<Json> {
        let levels = &self.levels[number];
        levels.from.iter().zip(&self.models[levels.first as usize..])
            .map(|(from, model)| json!({ "geometry": model.geometry, "from": from }))
            .collect()
    }
}

/// The factor from a distance in the file of a model to metres, for 100 percent, an object of size 1 and a vertical angle of view of
/// 90 degrees.
fn distance_scale(face_size: f64, ratio_scale: f64) -> f64 {
    ratio_scale * PICTURE_HEIGHT / (2.0 * face_size)
}

fn measured(rule: DetailRule, first: usize, distances: &[f32], scale: f64, [least, most]: [[f32; 3]; 2]) -> ModelLevels {
    let middle = std::array::from_fn(|axis| (least[axis] + most[axis]) / 2.0);
    let half: [f32; 3] = std::array::from_fn(|axis| (most[axis] - least[axis]) / 2.0);
    let from = distances.iter().map(|distance| (f64::from(*distance) * f64::from(rule.percent) / 100.0 * scale) as f32).collect();
    let (center, half, radius) = match rule.measured_to {
        MeasuredTo::Place => ([0.0; 3], [0.0; 3], 0.0),
        MeasuredTo::Box => (middle, half, 0.0),
        MeasuredTo::Sphere => (middle, [0.0; 3], glam::Vec3::from(half).length()),
    };
    ModelLevels { first: first as i32, from, center, half, radius }
}

/// `a/b.cgf` -> `a/b_lod2.cgf`.
fn level_file(geometry: &str, level: usize) -> String {
    let (stem, extension) = geometry.rsplit_once('.').unwrap_or((geometry, "cgf"));
    format!("{stem}_lod{level}.{extension}")
}

/// The chunk `kind` of the file `path`. `None`: it has none.
fn chunk(p4k: &MappedP4k, path: &str, kind: u32) -> Result<Option<Vec<u8>>, Error> {
    let bytes = p4k.read_file(path).map_err(|error| planet_error(path, error))?;
    let ChunkFile::Ivo(file) = ChunkFile::from_bytes(&bytes).map_err(|error| planet_error(path, error))? else {
        return Err(planet_error(path, "it is an old kind of model file"));
    };
    Ok(file.chunks().iter().find(|entry| entry.chunk_type == kind).map(|entry| file.chunk_data(entry).to_vec()))
}

fn level_distances(p4k: &MappedP4k, path: &str) -> Result<Vec<f32>, Error> {
    let Some(chunk) = chunk(p4k, path, LOD_DISTANCE)? else { return Ok(Vec::new()) };
    read_distances(&chunk).map_err(|reason| planet_error(path, reason))
}

/// The chunk: the number of simpler levels, then a distance for each.
fn read_distances(chunk: &[u8]) -> Result<Vec<f32>, String> {
    let mut reader = SpanReader::new(chunk);
    let count = reader.read_u32().map_err(|error| error.to_string())? as usize;
    if count > MOST_LEVELS {
        return Err(format!("it has {count} simpler levels, and a scene has room for {MOST_LEVELS}"));
    }
    (0..count).map(|_| reader.read_f32().map_err(|error| error.to_string())).collect()
}

/// How many of the `count` levels of a model the exporter can draw. The last level of some trees is a picture of the tree for each
/// direction, on one face that turns to the camera. Its shader has no translation yet, so an object keeps the level before it.
fn drawn_levels(p4k: &MappedP4k, model: &ObjectModel, count: usize) -> Result<usize, Error> {
    let materials = model_materials(p4k, model).map(|set| set.materials).unwrap_or_default();
    if !materials.iter().any(|sub| has_flag(sub, PICTURES)) {
        return Ok(count);
    }
    for level in 1..=count {
        let path = format!("{}m", datacore_path_to_p4k(&level_file(&model.geometry, level)));
        let chunk = chunk(p4k, &path, IVO_SKIN2)?.ok_or_else(|| planet_error(&path, "it has no mesh"))?;
        let mesh = SkinMesh::read(&chunk).map_err(|error| planet_error(&path, error))?;
        if mesh.submeshes.iter().any(|part| materials.get(usize::from(part.mat_id)).is_some_and(|sub| has_flag(sub, PICTURES))) {
            return Ok(level - 1);
        }
    }
    Ok(count)
}

/// The least and the most corner of the box of a model. The file beside it with the mesh has it: that of the model itself is another
/// one for some models.
fn model_box(p4k: &MappedP4k, path: &str) -> Result<[[f32; 3]; 2], Error> {
    let path = format!("{path}m");
    let chunk = chunk(p4k, &path, IVO_SKIN2)?.ok_or_else(|| planet_error(&path, "it has no mesh"))?;
    let mut reader = SpanReader::new(&chunk);
    let info = reader.read_u32().and_then(|_flags| MeshInfo::read(&mut reader)).map_err(|error| planet_error(&path, error))?;
    Ok([info.model_min, info.model_max])
}

/// The value of a setting at the highest quality.
fn setting(p4k: &MappedP4k, [file, name]: [&str; 2]) -> Result<f64, Error> {
    let path = format!("{SETTINGS}{file}");
    let text = p4k.read_file(&path).map_err(|error| planet_error(&path, error))?;
    highest(&String::from_utf8_lossy(&text), name).ok_or_else(|| planet_error(&path, format!("it has no number for {name}")))
}

/// The value of `name` in the section with the highest number, or in `[default]` if that section does not have it.
fn highest(text: &str, name: &str) -> Option<f64> {
    let (mut section, mut top, mut found) = (None, None, HashMap::new());
    for line in text.lines().map(str::trim) {
        if let Some(title) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            section = title.parse::<u32>().ok();
            top = top.max(section);
        } else if let Some((key, value)) = line.split_once('=') && key.trim() == name {
            found.insert(section, value.trim());
        }
    }
    found.get(&top).or_else(|| found.get(&None))?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_that_of_the_highest_quality() {
        let text = "[default]\n; a comment\n= 3\n\nsize=2.0\nother = 0.9\n[1]\nsize=3.0\n[5]\nsize = 1.2\r\n;size=9\n[4]\nsize=1.5\nother=7";
        assert_eq!(["size", "other", "none"].map(|name| highest(text, name)), [Some(1.2), Some(0.9), None]);
    }

    #[test]
    fn the_chunk_has_a_distance_for_each_level() {
        let chunk = |count: u32| [&count.to_le_bytes()[..], &[1.0_f32, 2.0, 3.0, 4.0, 5.0, 5.0].map(f32::to_le_bytes).concat()].concat();
        assert_eq!(read_distances(&chunk(3)), Ok(vec![1.0, 2.0, 3.0]));
        assert_eq!(read_distances(&chunk(0)), Ok(Vec::new()));
        assert!(read_distances(&chunk(6)).unwrap_err().contains("6 simpler levels"));
        assert!(read_distances(&chunk(3)[..10]).is_err());
    }

    #[test]
    fn a_rule_says_from_where_the_distance_counts() {
        let of = |measured_to| measured(DetailRule { percent: 50, measured_to }, 7, &[1.0, 2.0], 450.0, [[-1.0, 0.0, 0.0], [3.0, 4.0, 4.0]]);
        let place = ModelLevels { first: 7, from: vec![225.0, 450.0], ..ModelLevels::default() };
        assert_eq!(of(MeasuredTo::Place), place);
        assert_eq!(of(MeasuredTo::Box), ModelLevels { center: [1.0, 2.0, 2.0], half: [2.0; 3], ..place.clone() });
        assert_eq!(of(MeasuredTo::Sphere), ModelLevels { center: [1.0, 2.0, 2.0], radius: 12.0_f32.sqrt(), ..place });
        assert_eq!(level_file("a.b/c.cgf", 2), "a.b/c_lod2.cgf");
    }

    /// The metres that the rule gave for the frames of the game, for 50 percent and a vertical angle of 55 degrees (WOR-4923).
    #[test]
    fn live_levels_start_where_the_game_starts_them() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let of = |file: &str, percent: u32| ObjectModel {
            geometry: format!("Objects/planets/{file}.cgf"), material: None, cover: None, detail: DetailRule { percent, measured_to: MeasuredTo::Box },
        };
        let [rock, tree] = ["geology/scree/angular_01/angular_01_clf_a", "flora/tree/betula_01/betula_01_mature_d"];
        let detail = Detail::of(p4k, &[of(rock, 50), of(tree, 50), of(rock, 100), of(rock, 0)]).unwrap();
        let zoom = 1.0 / 27.5_f32.to_radians().tan();
        let metres = |number: usize| detail.levels[number].from.iter().map(|from| (from * zoom).round()).collect::<Vec<_>>();
        assert_eq!([metres(0), metres(1)], [vec![172.0, 283.0, 441.0, 689.0], vec![107.0]]);
        // Each level is there one time, also for two rules.
        assert_eq!(detail.levels.iter().map(|model| (model.first, model.from.len())).collect::<Vec<_>>(), [(4, 4), (8, 1), (4, 4), (0, 0)]);
        assert!(detail.models.len() == 9 && detail.models[5].geometry.ends_with("clf_a_lod2.cgf"), "{:?}", detail.models[5]);
        assert_eq!(detail.record(1)[0]["geometry"], format!("Objects/planets/{tree}_lod1.cgf"));
        // Level 2 of the tree, from 177 m on, is one face with a picture for each direction.
        assert_eq!(level_distances(p4k, &datacore_path_to_p4k(&detail.models[1].geometry)).unwrap().len(), 2);
        // The file of a level names no material: a level has that of the full model.
        let material = |model: &ObjectModel| model_materials(p4k, model).and_then(|set| set.source_path);
        for (number, model) in detail.levels.iter().enumerate() {
            let full = material(&detail.models[number]);
            assert!(full.is_some());
            assert!((0..model.from.len()).all(|level| material(&detail.models[model.first as usize + level]) == full), "{:?}", detail.models[number]);
        }
    }
}
