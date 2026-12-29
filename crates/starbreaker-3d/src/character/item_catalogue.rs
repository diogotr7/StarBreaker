//! The item catalogue of the character builder (plan section 3.4): each item
//! that a carry port of the armour catalogue accepts, for the menus of
//! section 5. `character build` writes it into the export root next to the
//! armour catalogue ([`ITEM_CATALOGUE_FILE`], contract
//! `docs/decomposed-export-contract.md`, "Item catalogue").
//!
//! - [`ItemCatalogue::load`]: the carry types ([`super::carry::carry_types`]
//!   over the ports of the armour pieces: no type list in the code), then every
//!   main `EntityClassDefinition` whose `AttachDef` type and sub-type is one of
//!   them, with a display name and a geometry, and the hands it has a grip for
//!   ([`super::grip::grip_hands`]: a hand menu offers it only there).
//! - [`ensure_item_catalogue`]: the file of an export root, made when it is
//!   missing or of another game build or version.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use starbreaker_datacore::Database;
use starbreaker_datacore::types::Record;

use super::build::{BuildError, ExportRootLock, WriteReport, write_atomic};
use super::carry::{PortTypeOut, carry_types, port_infos};
use super::catalogue::{Catalogue, display_name};
use super::wear::first_text;

/// File name of the item catalogue in the export root.
pub const ITEM_CATALOGUE_FILE: &str = "character_items.json";
/// Version of the item catalogue form.
pub const ITEM_CATALOGUE_VERSION: u32 = 3;

/// One item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEntry {
    /// Entity class name: the class `--attach` takes.
    pub class: String,
    pub record: String,
    pub display_name: String,
    #[serde(rename = "type")]
    pub item_type: String,
    pub sub_type: String,
    /// `AttachDef.Size`.
    pub size: i64,
    /// `AttachDef.Tags` (a port's `RequiredPortTags` test them).
    pub tags: Vec<String>,
    /// The hands (`EHandMode`) the item has a grip for: the hand ports that
    /// can hold it.
    pub grips: Vec<String>,
}

/// The item catalogue of one game build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemCatalogue {
    pub schema: String,
    pub version: u32,
    pub archive_build_id: String,
    /// The carry types: each type with the sub-types the ports take (empty: any).
    pub types: Vec<PortTypeOut>,
    /// Sorted by type, then class name.
    pub items: Vec<ItemEntry>,
}

impl ItemCatalogue {
    /// The items of the game data that the carry ports of `armour` accept
    /// (see the module docs).
    pub fn load(db: &Database, localization: &HashMap<String, String>, armour: &Catalogue, archive_build_id: &str) -> Self {
        let pieces: Vec<_> = armour
            .pieces
            .iter()
            .filter_map(|p| p.record.parse().ok().and_then(|id| db.record_by_id(&id)))
            .filter_map(|r| port_infos(db, r).ok())
            .collect();
        let types = carry_types(pieces.iter().map(Vec::as_slice), armour.slot_test());
        let fits = |ty: &str, sub: &str| {
            types.iter().any(|t| {
                t.name.eq_ignore_ascii_case(ty) && (t.sub_types.is_empty() || t.sub_types.iter().any(|s| s.eq_ignore_ascii_case(sub)))
            })
        };
        let mut items: Vec<ItemEntry> = db
            .records_by_type_name("EntityClassDefinition")
            .filter(|r| db.is_main_record(r))
            .filter_map(|r| {
                let attach = |field: &str| first_text(db, r, &format!("Components[SAttachableComponentParams].AttachDef.{field}"));
                let item_type = attach("Type")?;
                let sub_type = attach("SubType").unwrap_or_default();
                if !fits(&item_type, &sub_type) {
                    return None;
                }
                entry(db, r, localization, item_type, sub_type)
            })
            .collect();
        items.sort_by(|a, b| (&a.item_type, &a.class).cmp(&(&b.item_type, &b.class)));
        Self {
            schema: "starbreaker.character_items".into(),
            version: ITEM_CATALOGUE_VERSION,
            archive_build_id: archive_build_id.into(),
            types: types.into_iter().map(|t| PortTypeOut { item_type: t.name, sub_types: t.sub_types }).collect(),
            items,
        }
    }
}

/// The entry of an item record of a carry type, or `None` with no display
/// name or no geometry (an item with no mesh cannot be shown).
fn entry(db: &Database, record: &Record, localization: &HashMap<String, String>, item_type: String, sub_type: String) -> Option<ItemEntry> {
    let display_name = display_name(db, record, localization)?;
    [super::Gender::Male, super::Gender::Female].iter().find_map(|g| super::rigid::rigid_geometry(db, record, g.tag()))?;
    let name = db.resolve_string2(record.name_offset);
    Some(ItemEntry {
        class: name.rsplit('.').next().unwrap_or(name).to_owned(),
        record: record.id.to_string(),
        display_name,
        item_type,
        sub_type,
        size: super::carry::attach_size(db, record),
        tags: first_text(db, record, "Components[SAttachableComponentParams].AttachDef.Tags")
            .map(|t| t.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        grips: super::grip::grip_hands(db, record),
    })
}

/// The item catalogue of the export root `root` for `archive_build_id`: the
/// file there when it has this build and version (kept), else one made from
/// the game data and written atomically under the export root lock.
pub fn ensure_item_catalogue(
    db: &Database,
    localization: &HashMap<String, String>,
    armour: &Catalogue,
    root: &Path,
    archive_build_id: &str,
) -> Result<(ItemCatalogue, WriteReport), BuildError> {
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let _lock = ExportRootLock::acquire(root).map_err(io)?;
    let path = root.join(ITEM_CATALOGUE_FILE);
    let existing = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<ItemCatalogue>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let mut report = WriteReport::default();
    if let Some(catalogue) = existing.filter(|c| c.version == ITEM_CATALOGUE_VERSION && c.archive_build_id == archive_build_id) {
        report.kept.push(ITEM_CATALOGUE_FILE.into());
        return Ok((catalogue, report));
    }
    let catalogue = ItemCatalogue::load(db, localization, armour, archive_build_id);
    write_atomic(root, ITEM_CATALOGUE_FILE, &serde_json::to_vec_pretty(&catalogue).expect("serialize item catalogue")).map_err(io)?;
    report.written.push(ITEM_CATALOGUE_FILE.into());
    Ok((catalogue, report))
}
