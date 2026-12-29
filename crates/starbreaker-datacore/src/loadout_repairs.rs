//! Repairs for loadouts that ask for a missing class or leave a hull port out.
//!
//! [`add_built_in`] adds the checked-in entries (`data/loadout_repairs.json`,
//! provenance in `data/loadout_repairs.notes.md`) that the open game data still
//! needs. It skips the others, so no entry is tied to one archive build.
//! [`insert_alias`], [`insert_addition`] and [`insert_replacement`] add one entry;
//! the CLI uses them for an override file. An entry added first wins over a later
//! one. No built-in entry replaces an item that the game data puts on a port.
use crate::loadout::{EntityIndex, LoadoutClassAlias};
use crate::types::Record;
use serde::Deserialize;

/// Finds a mesh by its full archive path (`Data/…`), ignoring case, and returns
/// the archive's own spelling.
pub type FindMesh<'f> = &'f dyn Fn(&str) -> Option<String>;

/// A surviving class that stands in for a class the game data no longer has.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadoutAliasEntry {
    pub missing_class: String,
    pub surviving_class: String,
    /// Mesh to use instead of the surviving class's own.
    pub geometry_path: Option<String>,
    pub evidence: Option<String>,
}

/// An item for hull ports that the loadout of `entities` does not name.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadoutAdditionEntry {
    pub entities: Vec<String>,
    pub ports: Vec<String>,
    pub class: String,
    /// Turn of the item on each port, about the port's own axes: Euler degrees,
    /// as `LoadoutNode::offset_rotation`. Left out when the port is right as it is.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Why the item belongs there, and turned so: the game data does not say it.
    pub evidence: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadoutRepairs {
    pub aliases: Vec<LoadoutAliasEntry>,
    pub additions: Vec<LoadoutAdditionEntry>,
}

impl LoadoutRepairs {
    /// The checked-in entries.
    pub fn built_in() -> Self {
        serde_json::from_str(include_str!("../data/loadout_repairs.json"))
            .expect("the checked-in loadout_repairs.json is valid")
    }

    /// Add each entry that the game data still needs. Returns why each other
    /// entry was skipped.
    pub fn apply(&self, index: &mut EntityIndex, find_mesh: FindMesh) -> Vec<String> {
        let mut skipped = Vec::new();
        for entry in &self.aliases {
            let outcome = insert_alias(index, entry, find_mesh);
            note(outcome, &format!("alias '{}'", entry.missing_class), &mut skipped);
        }
        for entry in &self.additions {
            for entity in &entry.entities {
                let Some(record) = index.find_record(entity) else {
                    note(Err(format!("unknown entity '{entity}'")), "addition", &mut skipped);
                    continue;
                };
                for port in &entry.ports {
                    let outcome = insert_addition(index, record, port, &entry.class, entry.rotation);
                    note(outcome, &format!("addition on '{port}' of '{entity}'"), &mut skipped);
                }
            }
        }
        skipped
    }
}

/// Log a skipped entry and keep its reason.
fn note(outcome: Result<bool, String>, what: &str, skipped: &mut Vec<String>) {
    match outcome {
        Ok(true) => {}
        Ok(false) => {
            log::info!("loadout repair {what} is not needed");
            skipped.push(format!("{what} is not needed"));
        }
        Err(reason) => {
            log::warn!("loadout repair {what} skipped: {reason}");
            skipped.push(format!("{what}: {reason}"));
        }
    }
}

/// Add the checked-in repairs. See [`LoadoutRepairs::apply`].
pub fn add_built_in(index: &mut EntityIndex, find_mesh: FindMesh) -> Vec<String> {
    LoadoutRepairs::built_in().apply(index, find_mesh)
}

/// Add one alias. `Ok(false)` when the class exists or already has an alias;
/// an error when the replacement class or mesh does not exist.
pub fn insert_alias(
    index: &mut EntityIndex,
    entry: &LoadoutAliasEntry,
    find_mesh: FindMesh,
) -> Result<bool, String> {
    let class = &entry.missing_class;
    if class.trim().is_empty() {
        return Err("missing_class must be nonempty".into());
    }
    let record = index
        .find_record(&entry.surviving_class)
        .ok_or_else(|| format!("unknown surviving loadout class '{}' for '{class}'", entry.surviving_class))?;
    let geometry_path = entry
        .geometry_path
        .as_deref()
        .map(|path| {
            let is_mesh = std::path::Path::new(path)
                .extension()
                .is_some_and(|ext| ["cga", "cgf", "skin"].iter().any(|mesh| ext.eq_ignore_ascii_case(mesh)));
            if !is_mesh {
                return Err(format!("loadout geometry for '{class}' must be a .cga, .cgf or .skin mesh: {path}"));
            }
            find_mesh(path)
                .ok_or_else(|| format!("loadout geometry for '{class}' is absent from the archive: {path}"))
        })
        .transpose()?;
    Ok(index.insert_loadout_alias(class, LoadoutClassAlias { record, geometry_path }))
}

/// Attach `class` to a hull port, turned by `rotation`. `Ok(false)` when the port already has an
/// addition; an error when the class does not exist, or when it is `entity` or its
/// additions lead back to `entity`. The resolver ignores the addition if the
/// loadout of `entity` fills the port.
pub fn insert_addition(
    index: &mut EntityIndex,
    entity: &Record,
    port: &str,
    class: &str,
    rotation: [f32; 3],
) -> Result<bool, String> {
    check_addition(index, entity, port, class)?;
    Ok(index.insert_loadout_addition(entity, port, class, rotation))
}

/// As [`insert_addition`], unturned, but `class` takes the port also when the
/// loadout of `entity` fills it.
pub fn insert_replacement(index: &mut EntityIndex, entity: &Record, port: &str, class: &str) -> Result<bool, String> {
    check_addition(index, entity, port, class)?;
    Ok(index.insert_loadout_replacement(entity, port, class))
}

fn check_addition(index: &EntityIndex, entity: &Record, port: &str, class: &str) -> Result<(), String> {
    let Some(record) = index.find_record(class) else {
        return Err(format!("loadout addition on '{port}' names the unknown class '{class}'"));
    };
    if index.addition_loops(entity, record) {
        return Err(format!("loadout addition of '{class}' on '{port}' would attach the entity to itself"));
    }
    Ok(())
}
