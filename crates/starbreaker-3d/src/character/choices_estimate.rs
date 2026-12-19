//! The count and the estimated size of a choice set before an export
//! (WOR-1671; `starbreaker character choices`).
//!
//! [`estimate`] counts, for each choice slot of a character, the options that
//! the set writes besides the file's own, and adds up their source bytes in
//! `Data.p4k`: each item option's meshes (`.skin` + `.skinm`, the head wear
//! cuts too) and the images of its `.mtl`, and each pattern's image. The
//! images are counted at full size, as DDS (the package writes PNG at the
//! export's mip): the number is an estimate of the order of size, not of the
//! files.

use std::collections::{BTreeSet, HashMap};

use serde::Serialize;
use starbreaker_chf::ItemPort;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use super::choices::{ChoiceSet, Choices};
use super::choices_package::plan_items;
use super::items::HeadItem;

/// The estimate of one slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlotEstimate {
    pub id: String,
    pub label: String,
    /// `item` or `pattern`.
    pub kind: &'static str,
    /// The options of the slot for the character's sex.
    pub options: usize,
    /// The options the set writes besides the file's.
    pub written: usize,
    /// Their source bytes.
    pub bytes: u64,
}

/// The estimate of a choice set for one character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChoiceEstimate {
    pub set: ChoiceSet,
    pub slots: Vec<SlotEstimate>,
    /// The options written besides the file's, in all slots.
    pub written: usize,
    pub bytes: u64,
}

/// The size of the P4k file at DataCore path `path`, with the split mip
/// files of a DDS (`.dds.1`, …); 0 when it is not in the archive.
fn file_bytes(p4k: &MappedP4k, path: &str) -> u64 {
    let base = format!(r"Data\{}", path.replace('/', r"\"));
    let size = |p: &str| p4k.entry_case_insensitive(p).map(|e| u64::from(e.uncompressed_size));
    let mut total = size(&base).unwrap_or(0);
    if base.to_ascii_lowercase().ends_with(".dds") {
        total += (1..).map_while(|n| size(&format!("{base}.{n}"))).sum::<u64>();
    }
    total
}

/// A texture path of a `.mtl` as the DDS the archive holds.
fn dds_path(texture: &str) -> String {
    let t = texture.replace('\\', "/");
    match t.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.dds"),
        None => t,
    }
}

/// The images of the `.mtl` at DataCore path `mtl` (empty when it cannot be read).
fn mtl_textures(p4k: &MappedP4k, mtl: &str) -> Vec<String> {
    let path = format!(r"Data\{}", mtl.replace('/', r"\"));
    let Ok(bytes) = p4k.read_file(&path) else { return Vec::new() };
    let Ok(file) = crate::mtl::parse_mtl(&bytes) else { return Vec::new() };
    file.materials.iter().flat_map(|m| m.texture_slots.iter()).filter(|t| !t.is_virtual && !t.path.is_empty()).map(|t| dds_path(&t.path)).collect()
}

/// The source files of a head item: its meshes, its `.mtl`'s images.
fn item_files(p4k: &MappedP4k, item: &HeadItem, out: &mut BTreeSet<String>) {
    let meshes = std::iter::once(item.geometry.as_str()).chain(item.choices.iter().map(|c| c.geometry.as_str()));
    for g in meshes.filter(|g| !g.is_empty()) {
        out.insert(g.to_owned());
        out.insert(format!("{g}m"));
    }
    let mtls = std::iter::once(item.material.as_str()).chain(item.choices.iter().map(|c| c.material.as_str()));
    for mtl in mtls.filter(|m| !m.is_empty()) {
        out.extend(mtl_textures(p4k, mtl));
    }
}

/// The estimate of `set` for the character file `chf`, with the game's
/// customizer choices (`character choices` and the app's "Export to Blender").
pub fn estimate_chf(p4k: &MappedP4k, db: &Database, chf: &starbreaker_chf::ChfData, set: &ChoiceSet) -> ChoiceEstimate {
    use super::customization;
    let localization = super::catalogue::localization(p4k);
    let exported = customization::with_linked_parameters(customization::exported_parameters(db), &customization::customizable_materials(db));
    let found = super::choices::customizer_choices(db, &customization::exported_texture_slots(db), &exported, &localization);
    let gender = super::gender_tag(chf.dna.gender_hash);
    estimate(p4k, db, &found, &chf.itemport, gender, set, &localization)
}

/// The estimate of `set` for the character `root` of `gender`.
pub fn estimate(
    p4k: &MappedP4k,
    db: &Database,
    choices: &Choices,
    root: &ItemPort,
    gender: &str,
    set: &ChoiceSet,
    localization: &HashMap<String, String>,
) -> ChoiceEstimate {
    let mut slots = Vec::new();
    for slot in plan_items(db, &choices.items, root, gender, set, localization) {
        let mut files = BTreeSet::new();
        for item in slot.extra_items() {
            item_files(p4k, item, &mut files);
        }
        slots.push(SlotEstimate {
            id: slot.feature.id.clone(),
            label: slot.feature.label.clone(),
            kind: "item",
            options: slot.options.len() + usize::from(slot.feature.empty),
            written: slot.extra_items().count(),
            bytes: files.iter().map(|f| file_bytes(p4k, f)).sum(),
        });
    }
    for feature in &choices.patterns {
        let written: Vec<&str> =
            feature.options.iter().filter(|o| !o.texture.is_empty() && set.wants(&o.id)).map(|o| o.texture.as_str()).collect();
        slots.push(SlotEstimate {
            id: feature.id.clone(),
            label: feature.label.clone(),
            kind: "pattern",
            options: feature.options.len(),
            written: written.len(),
            bytes: written.iter().map(|t| file_bytes(p4k, &dds_path(t))).sum(),
        });
    }
    ChoiceEstimate {
        set: set.clone(),
        written: slots.iter().map(|s| s.written).sum(),
        bytes: slots.iter().map(|s| s.bytes).sum(),
        slots,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_is_counted_as_its_dds() {
        assert_eq!(dds_path(r"Objects\Test\a_diff.tif"), "Objects/Test/a_diff.dds");
        assert_eq!(dds_path("Objects/Test/b"), "Objects/Test/b");
    }
}
