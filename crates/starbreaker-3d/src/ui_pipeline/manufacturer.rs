//! The root entity's manufacturer id for UI brand resolution (WOR-2198).
//!
//! [`root_manufacturer_id`] follows the entity's
//! `SAttachableComponentParams.AttachDef.Manufacturer` reference to its
//! `SCItemManufacturer` record and returns that record's short name,
//! lowercased (`SCItemManufacturer.KRIG` -> `krig`). The short name, not the
//! record's `Code` field, is the id: it is the key the `BuildingBlocks_Style`
//! records and entity names use (`S_KRIG_HUD`), and `Code` differs from it for
//! some brands (KRIG has `Code` `KRI`).

use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::query::value::Value;

const ATTACH_DEF_PATH: &str = "Components[SAttachableComponentParams].AttachDef";

/// The manufacturer id of the entity named `root_entity_name`, or `None` when
/// the entity or its manufacturer reference is absent.
pub fn root_manufacturer_id(db: &Database<'_>, root_entity_name: &str) -> Option<String> {
    let stem = root_entity_name.rsplit('.').next().unwrap_or(root_entity_name);
    let idx = EntityIndex::new(db);
    let record = idx.find_record(stem)?;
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
    let manufacturer = db.record_by_id(&manufacturer_guid)?;
    manufacturer_id_from_record_name(db.resolve_string2(manufacturer.name_offset))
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
    }
}
