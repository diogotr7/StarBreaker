//! The armour catalogue of the character builder (plan C.2 point 9): each
//! armour piece of the game build that a character can wear, with the data
//! the add-on's menus need. `character build` writes it into the export root
//! ([`CATALOGUE_FILE`], contract `docs/decomposed-export-contract.md`,
//! "Character catalogue").
//!
//! - [`Catalogue::load`]: every main `EntityClassDefinition` whose
//!   `AttachDef.Type` is an armour type ([`ARMOUR_TYPE_PREFIX`]), with a
//!   localized display name (not a reserved `@LOC_*` key such as
//!   `@LOC_PLACEHOLDER`) and a mesh for one sex or more: a `.skin` for the
//!   sex, or (a piece with no `.skin` at all, most backpacks) a rigid
//!   geometry, which fits both sexes ([`super::rigid::rigid_geometry`]).
//!   Each sex's `mesh_assets` entry is the file a build writes for the piece
//!   ([`super::outfit_assets::piece_mesh_asset`]), so the add-on can mark a
//!   piece that is not in the export root yet (version 2).
//! - [`slot_words`]: the slot word of each type ("Arms", "Core"), from the
//!   display names alone: the word in most names of the type and in the
//!   fewest names of the other types. No word list is in the code.
//! - [`set_key`] / [`assign_sets`]: a piece's set is its display name less
//!   its slot word ("FBL-8a Arms Righteous" -> "FBL-8a Righteous"), when two
//!   pieces or more share it (the C0 spike's rule, WOR-1436 section 3).
//! - [`Catalogue::contains`]: a class name is in the catalogue (any case);
//!   `character build` wears only those. [`Catalogue::slot_test`]: a port takes armour.
//! - [`display_name`] / [`localized`]: English text of an item or a key.
//! - [`ensure_catalogue`]: the catalogue file of an export root, made when
//!   it is missing or of another game build.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::build::{BuildError, ExportRootLock, WriteReport, write_atomic};

use super::Gender;
use super::loadout::worn_geometry;
use super::outfit_assets::piece_mesh_asset;
use super::wear::first_text;

/// File name of the catalogue in the export root.
pub const CATALOGUE_FILE: &str = "character_catalogue.json";
/// Version of the catalogue form.
pub const CATALOGUE_VERSION: u32 = 2;
/// The `AttachDef.Type` values of armour share this prefix in the game's
/// item type enum (`Char_Armor_Undersuit`, `Char_Armor_Torso`, ...). The
/// clothing types (`Char_Clothing_*`) are not armour.
pub const ARMOUR_TYPE_PREFIX: &str = "Char_Armor_";

/// Lower-case prefix of the localization keys that the engine reserves for
/// "no text" (`@LOC_EMPTY` and others), not item names.
const RESERVED_LOC_PREFIX: &str = "loc_";

/// One armour piece.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogueEntry {
    /// Entity class name: the name `--wear` takes.
    pub class: String,
    /// Record GUID.
    pub record: String,
    /// English display name (`AttachDef.Localization.Name`).
    pub display_name: String,
    /// `AttachDef.Type`.
    #[serde(rename = "type")]
    pub item_type: String,
    /// `AttachDef.SubType` (empty when none).
    pub sub_type: String,
    /// `Male`, `Female`: the sexes the piece has a mesh for.
    pub sexes: Vec<String>,
    /// Sex (as in `sexes`) to the export-root path of the mesh asset a
    /// `character build` writes for the piece.
    pub mesh_assets: BTreeMap<String, String>,
    /// No `.skin`: the piece hangs on a bone ([`super::rigid`]).
    pub rigid: bool,
    /// The set key ([`set_key`]); `None` when no other piece shares it.
    pub set: Option<String>,
}

/// The catalogue of one game build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalogue {
    pub schema: String,
    pub version: u32,
    /// The game build of `Data.p4k` (as in the character build record).
    pub archive_build_id: String,
    /// The slot word of each type ([`slot_words`]).
    pub slot_words: BTreeMap<String, String>,
    /// Sorted by type, then class name.
    pub pieces: Vec<CatalogueEntry>,
}

impl Catalogue {
    /// The armour of the game data (see the module docs). `localization`
    /// maps lower-case keys with no `@` to text
    /// (`crate::pipeline::load_localization_map`).
    pub fn load(p4k: &MappedP4k, db: &Database, localization: &HashMap<String, String>, archive_build_id: &str) -> Self {
        let mut pieces: Vec<CatalogueEntry> = db
            .records_by_type_name("EntityClassDefinition")
            .filter(|r| db.is_main_record(r))
            .filter_map(|r| entry(p4k, db, r, localization))
            .collect();
        pieces.sort_by(|a, b| (&a.item_type, &a.class).cmp(&(&b.item_type, &b.class)));
        let slot_words = slot_words(&pieces);
        assign_sets(&mut pieces, &slot_words);
        Self {
            schema: "starbreaker.character_catalogue".into(),
            version: CATALOGUE_VERSION,
            archive_build_id: archive_build_id.into(),
            slot_words,
            pieces,
        }
    }

    /// The test whether a port is an armour slot: it accepts the type of a
    /// piece (those are section 4's rows, not carry ports).
    pub fn slot_test(&self) -> impl Fn(&super::carry::PortInfo) -> bool + use<> {
        let types: BTreeSet<String> = self.pieces.iter().map(|p| p.item_type.to_ascii_lowercase()).collect();
        move |port| port.types.iter().any(|t| types.contains(&t.name.to_ascii_lowercase()))
    }

    /// Whether `class` is a piece of the catalogue (any case).
    pub fn contains(&self, class: &str) -> bool {
        self.pieces.iter().any(|p| p.class.eq_ignore_ascii_case(class))
    }
}

/// The catalogue entry of `record`, or `None` when it is not a wearable
/// armour piece with a display name.
fn entry(p4k: &MappedP4k, db: &Database, record: &Record, localization: &HashMap<String, String>) -> Option<CatalogueEntry> {
    let attach = |field: &str| first_text(db, record, &format!("Components[SAttachableComponentParams].AttachDef.{field}"));
    let item_type = attach("Type").filter(|t| t.starts_with(ARMOUR_TYPE_PREFIX))?;
    let display_name = display_name(db, record, localization)?;
    let genders = [Gender::Male, Gender::Female].map(|g| g.tag());
    let rigid = !genders.iter().any(|g| worn_geometry(db, record, g, &[]).is_some());
    // The geometry each sex wears, as the outfit picks it (`loadout`).
    let geometry = |g: &str| {
        if rigid {
            super::rigid::rigid_geometry(db, record, g)
        } else {
            worn_geometry(db, record, g, &[g.to_owned()]).filter(|w| !w.other_gender).map(|w| w.geometry)
        }
    };
    let mesh_assets: BTreeMap<String, String> = genders
        .iter()
        .filter_map(|g| Some(((*g).to_owned(), piece_mesh_asset(p4k, &geometry(g)?, rigid)?)))
        .collect();
    let sexes: Vec<String> = genders.iter().filter(|g| mesh_assets.contains_key(**g)).map(|g| (*g).to_owned()).collect();
    if sexes.is_empty() {
        return None;
    }
    let name = db.resolve_string2(record.name_offset);
    Some(CatalogueEntry {
        class: name.rsplit('.').next().unwrap_or(name).to_owned(),
        record: record.id.to_string(),
        display_name,
        item_type,
        sub_type: attach("SubType").unwrap_or_default(),
        sexes,
        mesh_assets,
        rigid,
        set: None,
    })
}

/// The English display name of an item record (`AttachDef.Localization.Name`
/// in `localization`), or `None`: no name, or one of the engine's reserved
/// keys (`LOC_EMPTY`, `LOC_UNINITIALIZED`, `LOC_PLACEHOLDER`: "<= PLACEHOLDER =>").
pub(crate) fn display_name(db: &Database, record: &Record, localization: &HashMap<String, String>) -> Option<String> {
    let key = locale_key(db, record, "Components[SAttachableComponentParams].AttachDef.Localization.Name")?;
    localized(&key, localization)
}

/// The text of the localization key `key` (`@item_Name`, any case), or
/// `None`: not in `localization`, empty, or a reserved key.
pub(crate) fn localized(key: &str, localization: &HashMap<String, String>) -> Option<String> {
    let key = key.trim_start_matches('@').to_lowercase();
    if key.starts_with(RESERVED_LOC_PREFIX) {
        return None;
    }
    let text = localization.get(key.as_str())?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The localization key of a `Locale` field (`@item_Name...`).
fn locale_key(db: &Database, record: &Record, path: &str) -> Option<String> {
    let compiled = db.compile_path::<Value>(record.struct_id(), path).ok()?;
    db.query::<Value>(&compiled, record).ok()?.iter().find_map(|v| match v {
        Value::Locale(s) | Value::String(s) if !s.is_empty() => Some((*s).to_owned()),
        _ => None,
    })
}

/// The words of a display name, each once, in lower case.
fn name_words(name: &str) -> BTreeSet<String> {
    name.split_whitespace().map(str::to_lowercase).collect()
}

/// The slot word of each type: of the words in more than half of the type's
/// names, the one whose share of the type's names less its share of the
/// other types' names is largest (ties: the first in text order). A type
/// with no such word has none, and its pieces have no set.
pub fn slot_words(pieces: &[CatalogueEntry]) -> BTreeMap<String, String> {
    let mut names: BTreeMap<&str, Vec<BTreeSet<String>>> = BTreeMap::new();
    for p in pieces {
        names.entry(&p.item_type).or_default().push(name_words(&p.display_name));
    }
    let mut out = BTreeMap::new();
    for (item_type, own) in &names {
        let others: Vec<&BTreeSet<String>> =
            names.iter().filter(|(t, _)| t != &item_type).flat_map(|(_, n)| n.iter()).collect();
        let share = |word: &str, set: &[&BTreeSet<String>]| {
            if set.is_empty() { 0.0 } else { set.iter().filter(|w| w.contains(word)).count() as f64 / set.len() as f64 }
        };
        let own_refs: Vec<&BTreeSet<String>> = own.iter().collect();
        let candidates: BTreeSet<&String> = own.iter().flatten().collect();
        let best = candidates
            .into_iter()
            .map(|w| (w, share(w, &own_refs), share(w, &others)))
            .filter(|(_, in_type, _)| *in_type * 2.0 > 1.0)
            .fold(None::<(&String, f64)>, |best, (w, in_type, in_others)| {
                let score = in_type - in_others;
                match best {
                    Some((_, s)) if s >= score => best,
                    _ => Some((w, score)),
                }
            });
        if let Some((word, _)) = best {
            out.insert((*item_type).to_owned(), word.clone());
        }
    }
    out
}

/// The set key of a display name: its words before and after the first
/// `slot_word` (any case), joined by one space. `None` when the name has no
/// slot word or nothing else.
pub fn set_key(display_name: &str, slot_word: &str) -> Option<String> {
    let words: Vec<&str> = display_name.split_whitespace().collect();
    let at = words.iter().position(|w| w.eq_ignore_ascii_case(slot_word))?;
    let rest: Vec<&str> = words[..at].iter().chain(&words[at + 1..]).copied().collect();
    (!rest.is_empty()).then(|| rest.join(" "))
}

/// Give each piece its set: its [`set_key`] when two pieces or more have it.
pub fn assign_sets(pieces: &mut [CatalogueEntry], slot_words: &BTreeMap<String, String>) {
    let keys: Vec<Option<String>> = pieces
        .iter()
        .map(|p| slot_words.get(&p.item_type).and_then(|w| set_key(&p.display_name, w)))
        .collect();
    let mut count: HashMap<&str, usize> = HashMap::new();
    for key in keys.iter().flatten() {
        *count.entry(key).or_default() += 1;
    }
    let sets: Vec<Option<String>> =
        keys.iter().map(|k| k.as_ref().filter(|k| count[k.as_str()] > 1).cloned()).collect();
    for (piece, set) in pieces.iter_mut().zip(sets) {
        piece.set = set;
    }
}

/// The English localization of `p4k` (`global.ini`): lower-case keys with
/// no `@`, as [`Catalogue::load`] takes it.
pub fn localization(p4k: &MappedP4k) -> HashMap<String, String> {
    crate::pipeline::load_localization_map(p4k)
}

/// The catalogue of the export root `root` for the game build
/// `archive_build_id`: the file there when it has this build and version
/// (kept), else one made from the game data and written atomically, under
/// the export root lock (written). A catalogue of another build or version
/// is replaced: it is an index of the game data, not an asset.
pub fn ensure_catalogue(
    p4k: &MappedP4k,
    db: &Database,
    root: &Path,
    archive_build_id: &str,
) -> Result<(Catalogue, WriteReport), BuildError> {
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let _lock = ExportRootLock::acquire(root).map_err(io)?;
    let path = root.join(CATALOGUE_FILE);
    let existing = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Catalogue>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let mut report = WriteReport::default();
    if let Some(catalogue) = existing.filter(|c| c.version == CATALOGUE_VERSION && c.archive_build_id == archive_build_id) {
        report.kept.push(CATALOGUE_FILE.into());
        return Ok((catalogue, report));
    }
    let catalogue = Catalogue::load(p4k, db, &localization(p4k), archive_build_id);
    let bytes = serde_json::to_vec_pretty(&catalogue).expect("serialize catalogue");
    write_atomic(&path, &bytes).map_err(io)?;
    report.written.push(CATALOGUE_FILE.into());
    Ok((catalogue, report))
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
