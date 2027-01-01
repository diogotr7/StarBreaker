//! The plants of a tech v5 body as the ground far away shows them: [`FarPlant::table`].
//!
//! The rows of [`super::rows`] are for single models. From far away the game has one entry for the large plants of a species and up to two
//! for its ground cover: those that cover all of their ground, and the others. An entry has the means of its models. The columns are
//! equal to the table of a captured frame (WOR-4996, `tests`), but for the draw distance and the random part of the season, which
//! [`super::far_cover`] does not read.

use std::collections::BTreeMap;

use super::rows::{Climate, ModelSource, STAGES, SpeciesSource, level};

/// An entry of the plants that the ground shows far away.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FarPlant {
    pub cover: bool,
    pub covers_all: bool,
    /// The size of its models, in metres of free space: [`size`].
    pub size: f64,
    /// The part that stands on the level of its size. The others stand on the next finer one.
    pub share: f64,
    /// The width of its top, in parts of its size.
    pub width: f64,
    /// The free space of each of its models: it stands only on the levels that one of them fits.
    pub spaces: Vec<f64>,
    /// For each stage of growth, how much of the ground below it cannot be seen.
    pub opacity: Vec<f64>,
    pub climate: Climate,
    /// How much the place moves its season, in years.
    pub season_range: f64,
    /// The image with its colours, as the species names it.
    pub colors: String,
}

fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len() as f64;
    values.sum::<f64>() / count
}

/// The mean size of the models, in the middle between the least scale of any of them and the most.
fn size(models: &[&ModelSource]) -> f64 {
    let scales = || models.iter().map(|model| model.figure.scale);
    let (least, most) = (scales().map(|scale| scale[0]).fold(f64::INFINITY, f64::min), scales().map(|scale| scale[1]).fold(f64::NEG_INFINITY, f64::max));
    mean(models.iter().map(|model| model.size)) * (least + most) / 2.0
}

impl FarPlant {
    /// The entries: the large plants, then the ground cover, each from the smallest size to the largest. `unit` is that of [`super::rows::Rows::load`].
    pub(super) fn table(species: &[&SpeciesSource], unit: f64) -> Vec<Self> {
        let mut groups: BTreeMap<_, Vec<&ModelSource>> = BTreeMap::new();
        for (index, source) in species.iter().enumerate() {
            for model in &source.models {
                groups.entry((model.figure.cover, index, model.covers_all)).or_default().push(model);
            }
        }
        let mut table: Vec<Self> = groups.into_iter()
            .map(|((cover, index, covers_all), models)| {
                let source = species[index];
                let size = size(&models);
                Self {
                    cover,
                    covers_all,
                    size,
                    share: level(size, unit).1,
                    width: mean(models.iter().map(|model| model.widths[1])),
                    spaces: models.iter().map(|model| model.free_space()).collect(),
                    opacity: (0..source.stages.len().clamp(1, STAGES) as i32).map(|stage| opacity(source, stage)).collect(),
                    climate: source.climate(),
                    season_range: source.season_range,
                    colors: if cover && !source.far_cover_colors.is_empty() { &source.far_cover_colors } else { &source.far_colors }.clone(),
                }
            })
            .collect();
        // A stable sort: entries of one level keep the order of the planet data.
        table.sort_by_key(|entry| (entry.cover, level(entry.size, unit).0));
        table
    }

    /// Whether one of its models fits where `space` metres are free.
    pub(super) fn fits(&self, space: f64) -> bool {
        self.spaces.iter().any(|size| (0.5 * space..=2.0 * space).contains(size))
    }

    /// How much of the ground below it cannot be seen at a vitality from 0 to 1 (`GetSpeciesGrowthCoverage`).
    pub(super) fn opacity_at(&self, vitality: f64) -> f64 {
        let stages = &self.opacity;
        let stage = (stages.len() as f64 * vitality).clamp(0.0, (stages.len() - 1) as f64);
        let [below, above] = [stage.floor(), stage.ceil()].map(|stage| stages[stage as usize]);
        below + (above - below) * stage.fract()
    }
}

/// The mean of all models of a species that have the stage of growth, 0 if none has it.
fn opacity(source: &SpeciesSource, stage: i32) -> f64 {
    let values: Vec<f64> = source.models.iter().filter(|model| (model.stages[0]..=model.stages[1]).contains(&stage)).map(|model| model.opacity).collect();
    if values.is_empty() { 0.0 } else { mean(values.into_iter()) }
}
