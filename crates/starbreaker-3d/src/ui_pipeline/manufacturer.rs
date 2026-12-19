//! Manufacturer facts for UI brand resolution (WOR-2198, WOR-2228).
//!
//! [`root_manufacturer_id`] follows the entity's
//! `SAttachableComponentParams.AttachDef.Manufacturer` reference to its
//! `SCItemManufacturer` record and returns that record's short name,
//! lowercased (`SCItemManufacturer.KRIG` -> `krig`). The short name, not the
//! record's `Code` field, is the id: it is the key the `BuildingBlocks_Style`
//! records and entity names use (`S_KRIG_HUD`), and `Code` differs from it for
//! some brands (KRIG has `Code` `KRI`).
//!
//! [`entity_brand_style`] reads the same manufacturer record's
//! `BuildingBlocksStyle`: the style the item's UI is branded with. It can
//! differ from the ship's: the RSI Apollo is `RSI` (`s_rsi_hud`) but its seat
//! dashboard is `RSI_2025` (`s_rsi_hud_2025`), and the dashboard's screens use
//! the dashboard's style (WOR-2228).

use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;

const ATTACH_DEF_PATH: &str = "Components[SAttachableComponentParams].AttachDef";

/// The manufacturer id of the entity named `root_entity_name`, or `None` when
/// the entity or its manufacturer reference is absent.
pub fn root_manufacturer_id(db: &Database<'_>, root_entity_name: &str) -> Option<String> {
    let stem = root_entity_name.rsplit('.').next().unwrap_or(root_entity_name);
    let idx = EntityIndex::new(db);
    let record = idx.find_record(stem)?;
    let manufacturer = manufacturer_record(db, record)?;
    manufacturer_id_from_record_name(db.resolve_string2(manufacturer.name_offset))
}

/// The `BuildingBlocks_Style` record name (lowercased file stem, e.g.
/// `s_rsi_hud_2025`) of `record`'s manufacturer `BuildingBlocksStyle`, or
/// `None` when the entity has no manufacturer or the manufacturer no style.
pub fn entity_brand_style(db: &Database<'_>, record: &Record) -> Option<String> {
    let manufacturer = manufacturer_record(db, record)?;
    // A reference serialises as the target record's file path in the JSON
    // export (as `landscapeCanvas` is read in `child_payload`).
    let json = starbreaker_datacore::export::to_json_compact(db, manufacturer).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&json).ok()?;
    let path = json.get("_RecordValue_")?.get("BuildingBlocksStyle")?.as_str()?;
    style_name_from_path(path)
}

/// The `SCItemManufacturer` record `record`'s `AttachDef.Manufacturer` names.
fn manufacturer_record<'a>(db: &'a Database<'_>, record: &Record) -> Option<&'a Record> {
    // A reference at the end of a path materialises as the target struct with
    // no record id, so read the enclosing AttachDef without following
    // references: its `Manufacturer` field is then the record's GUID.
    let path = db.compile_path::<Value>(record.struct_id(), ATTACH_DEF_PATH).ok()?;
    let manufacturer_guid = db
        .query_no_references(&path, record)
        .ok()?
        .into_iter()
        .find_map(|attach_def| match attach_def {
            Value::Object { fields, .. } => fields.into_iter().find_map(|(name, value)| match value {
                Value::Guid(guid) if name == "Manufacturer" => Some(guid),
                _ => None,
            }),
            _ => None,
        })?;
    db.record_by_id(&manufacturer_guid)
}

/// `file://./../styles/s_rsi_hud_2025.json` -> `s_rsi_hud_2025`; `None` for an
/// empty or null reference.
fn style_name_from_path(path: &str) -> Option<String> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.split('.').next().unwrap_or(file).trim();
    (!stem.is_empty() && stem != "null").then(|| stem.to_ascii_lowercase())
}

/// `SCItemManufacturer.KRIG` -> `krig`; `None` for an empty short name.
fn manufacturer_id_from_record_name(full_name: &str) -> Option<String> {
    let short = full_name.rsplit('.').next().unwrap_or(full_name).trim();
    (!short.is_empty()).then(|| short.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_p4k::MappedP4k;

    #[test]
    fn the_id_is_the_record_short_name() {
        assert_eq!(
            manufacturer_id_from_record_name("SCItemManufacturer.SCItemManufacturer.KRIG").as_deref(),
            Some("krig")
        );
        assert_eq!(manufacturer_id_from_record_name("SCItemManufacturer."), None);
    }

    #[test]
    fn the_style_name_is_the_referenced_file_stem() {
        assert_eq!(
            style_name_from_path("file://./../../ui/buildingblocks/styles/S_RSI_HUD_2025.json").as_deref(),
            Some("s_rsi_hud_2025")
        );
        assert_eq!(style_name_from_path(""), None);
        assert_eq!(style_name_from_path("null"), None);
    }

    /// Live data: the brand comes from the entity's manufacturer record, so a
    /// brand that no name list knew (KRIG) resolves like DRAK does.
    #[test]
    fn live_manufacturer_comes_from_the_entity_record() {
        let Ok(found) = starbreaker_common::discover::find_p4k() else {
            eprintln!("skipping: no Data.p4k installed");
            return;
        };
        let p4k = MappedP4k::open(found.path).unwrap();
        let bytes = p4k
            .read_file(r"Data\Game2.dcb")
            .or_else(|_| p4k.read_file(r"Data\Game.dcb"))
            .unwrap();
        let db = Database::from_bytes(&bytes).unwrap();
        assert_eq!(root_manufacturer_id(&db, "KRIG_P72_Archimedes").as_deref(), Some("krig"));
        assert_eq!(
            root_manufacturer_id(&db, "EntityClassDefinition.DRAK_Clipper").as_deref(),
            Some("drak")
        );
        assert_eq!(root_manufacturer_id(&db, "no_such_entity_wor2198"), None);

        // The style comes from each item's own manufacturer: the Apollo is
        // `RSI` but its seat dashboard is `RSI_2025` (WOR-2228).
        let idx = EntityIndex::new(&db);
        let style = |name: &str| entity_brand_style(&db, idx.find_record(name).unwrap());
        assert_eq!(style("RSI_Apollo_Medivac").as_deref(), Some("s_rsi_hud"));
        assert_eq!(style("rsi_apollo_scitem_seatdashboard_pilot").as_deref(), Some("s_rsi_hud_2025"));
        assert_eq!(style("DRAK_Clipper").as_deref(), Some("s_drak_hud"));
    }
}
