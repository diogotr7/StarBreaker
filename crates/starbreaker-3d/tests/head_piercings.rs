//! Piercings are wrap-deformed head items (plan step A3, A.2 item 5).
//!
//! The plan said the exporter drops piercings because it keeps only items
//! with a wrap deformer. The data says otherwise: each piercing record
//! (`AttachDef.Type` `Char_Head_Piercings`) that has a mesh has a `Male` and a
//! `Female` sub-geometry with a `WD_*` deformer, so [`resolve_head_items`]
//! takes it like a hair or a brow. This test is the census over the whole
//! game build: a piercing that is rigid (no wrap variant for a sex) fails it,
//! and would then need the rigid item rule of `character/rigid.rs`.
//!
//! Gated on `Data.p4k` being accessible; skips gracefully when absent.

use starbreaker_3d::character::items::{load_head_items, resolve_head_items};
use starbreaker_chf::ItemPort;
use starbreaker_common::NameHash;
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    starbreaker_p4k::open_p4k().map_err(|e| eprintln!("Data.p4k not found ({e}), skipping")).ok()
}

fn attach_type(db: &Database, record: &Record) -> Option<String> {
    let path = db.compile_path::<Value>(record.struct_id(), "Components[SAttachableComponentParams].AttachDef.Type").ok()?;
    db.query::<Value>(&path, record).ok()?.into_iter().find_map(|v| match v {
        Value::String(s) | Value::Enum(s) => Some(s.to_owned()),
        _ => None,
    })
}

/// A CHF tree with only `record` on one port under the root.
fn tree_with(record: &Record) -> ItemPort {
    let port = ItemPort { name: NameHash(1), id: record.id, tail_count: 0, children: Vec::new() };
    ItemPort { name: NameHash(0), id: starbreaker_common::CigGuid::EMPTY, tail_count: 0, children: vec![port] }
}

#[test]
fn every_piercing_with_a_mesh_is_a_wrap_item_for_both_sexes() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let index = EntityIndex::new(&db);
    let (mut checked, mut templates) = (0, 0);
    for record in db.records_by_type_name("EntityClassDefinition") {
        if attach_type(&db, record).as_deref() != Some("Char_Head_Piercings") {
            continue;
        }
        let name = db.resolve_string2(record.name_offset);
        let main = index.query_geometry_paths(record).0.filter(|p| !p.is_empty());
        let subs = index.query_sub_geometry(record);
        if main.is_none() && subs.iter().all(|v| v.geometry_path.is_empty()) {
            templates += 1; // a base record with no mesh (`Shared_Piercing`)
            continue;
        }
        for gender in ["Male", "Female"] {
            let items = resolve_head_items(&db, &tree_with(record), gender);
            assert_eq!(items.len(), 1, "{name} ({gender}): not a wrap item: main {main:?}, sub-geometry {subs:?}");
            let loaded = load_head_items(&p4k, &items);
            assert!(
                loaded.len() == 1 && !loaded[0].mesh.positions.is_empty(),
                "{name} ({gender}): {} does not load",
                items[0].geometry
            );
        }
        checked += 1;
    }
    eprintln!("{checked} piercings are wrap items for both sexes; {templates} records have no mesh");
    assert!(checked > 0, "no piercing record with a mesh");
}
