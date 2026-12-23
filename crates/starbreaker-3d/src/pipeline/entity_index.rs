//! The entity index for exports from a game archive: [`archive_entity_index`]
//! holds the built-in loadout repairs that this archive still needs. The CLI,
//! the app and the MCP server all build their index here.
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::{Database, loadout_repairs};
use starbreaker_p4k::MappedP4k;

/// Index the database and add the built-in loadout repairs.
pub fn archive_entity_index<'a>(db: &'a Database<'a>, p4k: &MappedP4k) -> EntityIndex<'a> {
    let mut index = EntityIndex::new(db);
    add_built_in_loadout_repairs(&mut index, p4k);
    index
}

/// Add the built-in loadout repairs; entries already in `index` win. Returns
/// why each unused entry was skipped.
pub fn add_built_in_loadout_repairs(index: &mut EntityIndex, p4k: &MappedP4k) -> Vec<String> {
    loadout_repairs::add_built_in(index, &|path| find_archive_mesh(p4k, path))
}

/// Archive spelling of the entry at a full archive path, if it exists.
pub fn find_archive_mesh(p4k: &MappedP4k, path: &str) -> Option<String> {
    p4k.entry_case_insensitive(&path.replace('/', "\\")).map(|entry| entry.name.clone())
}
