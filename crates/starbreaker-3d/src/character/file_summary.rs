//! What a saved character file holds, for the app's "Load .chf" (WOR-1674):
//! the sex, the item on each customizer item feature (hair, brows, beard),
//! the file's other items (head, eyes, …), the image in each pattern feature (makeup layers, tattoo), and
//! the colours of each material slot.
//!
//! [`summarize`] reads it with the same rules as the package export: the
//! features come from the game's customizer records ([`super::choices`]),
//! the file's item on a feature's port from [`super::choices_package::plan_items`],
//! the file's image from [`super::choices_package::file_texture`], and the
//! colours from [`super::customization::resolve_chf_materials`]. Names are
//! the localized names of the DataCore records; a record with no display
//! name shows its class name.

use std::collections::HashMap;

use serde::Serialize;
use starbreaker_chf::ChfData;
use starbreaker_datacore::Database;

use super::choices::{ChoiceSet, class_name, customizer_choices};
use super::items::chf_items;
use super::choices_package::{file_texture, plan_items};
use super::customization::{self, MaterialLookup};

/// One item feature of the customizer and the file's item on it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemRow {
    /// The feature's localized name (`Hair`); empty for an item of no feature.
    pub feature: String,
    /// The CHF port (`Hair_ItemPort`).
    pub port: String,
    /// The item's class name; empty: the port is empty.
    pub class: String,
    /// The item's display name, else its class name; empty with `class`.
    pub name: String,
}

/// One pattern feature and the file's image in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PatternRow {
    /// The feature's localized name.
    pub feature: String,
    /// The image's file stem (the choice option id); empty: no image.
    pub image: String,
}

/// One colour of a material slot of the file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColourRow {
    /// The material slot (`Head Material`, …).
    pub material: String,
    /// The colour's name (`BodyColor`, …), or `0x…` when unknown.
    pub name: String,
    /// sRGB RGBA in 0..1.
    pub rgba: [f32; 4],
}

/// What a character file holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileSummary {
    /// `Male` or `Female`.
    pub gender: String,
    /// The file's format version (7: no neck face part, 8: with it).
    pub version: u32,
    /// The customizer's item features (hair, beard, brows), in its order.
    pub items: Vec<ItemRow>,
    /// The file's other items (head, eyes, body, …), with no feature, in file order.
    pub other_items: Vec<ItemRow>,
    pub patterns: Vec<PatternRow>,
    pub colours: Vec<ColourRow>,
}

/// The summary of `chf` (`localization`: lower-case keys with no `@`).
pub fn summarize(db: &Database, chf: &ChfData, localization: &HashMap<String, String>) -> FileSummary {
    let gender = super::gender_tag(chf.dna.gender_hash);
    let exported = customization::with_linked_parameters(customization::exported_parameters(db), &customization::customizable_materials(db));
    let choices = customizer_choices(db, &customization::exported_texture_slots(db), &exported, localization);
    let items = plan_items(db, &choices.items, &chf.itemport, gender, &ChoiceSet::default(), localization)
        .into_iter()
        .map(|slot| {
            // The file's item is always one of the slot's options (`plan_items`).
            let name = slot
                .options
                .iter()
                .find(|o| !slot.current.is_empty() && o.option.id.eq_ignore_ascii_case(&slot.current))
                .map(|o| o.option.label.clone())
                .unwrap_or_default();
            ItemRow { feature: slot.feature.label, port: slot.feature.port, class: slot.current, name }
        })
        .collect();
    let materials = match MaterialLookup::load(db) {
        Ok(lookup) => customization::resolve_chf_materials(&lookup, &chf.materials),
        Err(e) => {
            log::warn!("character file summary: material lookup: {e}");
            Vec::new()
        }
    };
    let patterns = choices
        .patterns
        .iter()
        .map(|feature| PatternRow {
            feature: feature.label.clone(),
            image: file_texture(feature, &materials)
                .map(|path| path.replace('\\', "/").rsplit('/').next().unwrap_or_default().split('.').next().unwrap_or_default().to_ascii_lowercase())
                .unwrap_or_default(),
        })
        .collect();
    // The other CHF "colours" are integers (tile counts and offsets of the
    // patterns, `super::material_overrides::shader_colour`).
    let colours = materials
        .iter()
        .flat_map(|m| {
            m.submaterials.iter().flat_map(move |s| {
                s.colors
                    .iter()
                    .filter(|(name, _)| starbreaker_common::name_hash::colour_parameter(name).is_some())
                    .map(move |(name, rgba)| ColourRow { material: m.name.clone(), name: name.clone(), rgba: *rgba })
            })
        })
        .collect();
    let (ports, _) = chf_items(db, &chf.itemport, gender);
    let other_items = ports
        .iter()
        .map(|(port, record)| (port.name.to_string(), *record))
        .filter(|(port, _)| !choices.items.iter().any(|f| f.port.eq_ignore_ascii_case(port)))
        .map(|(port, record)| {
            let class = class_name(db, record).to_owned();
            let name = super::catalogue::display_name(db, record, localization).unwrap_or_else(|| class.clone());
            ItemRow { feature: String::new(), port, class, name }
        })
        .collect();
    FileSummary { gender: gender.to_owned(), version: chf.male_version, items, other_items, patterns, colours }
}
