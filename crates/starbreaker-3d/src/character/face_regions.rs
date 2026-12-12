//! The face parts and selectable heads of the game's character customizer,
//! for the live face shape ([`super::face_shape`]).
//!
//! [`customizer_regions`] reads, from the customizer component
//! (`EntityComponentCharacterCustomizerParams`), `customizerDNARegions`: one
//! entry for each value of `ECharacterCustomizerDNARegion` (in enum order,
//! which is the column order of the head file's face parts), with its
//! display name, whether the customizer shows it, and the region it mirrors
//! (`symmetryRegion`). [`selectable_heads`] reads the head ids of the
//! `dnaBlendingPools` pool whose actor tag is the character's sex.

use std::collections::HashMap;

use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;

use super::face_controls::{field, flag, items, name_key};

const COMPONENT: &str = "Components[EntityComponentCharacterCustomizerParams]";

/// One face part of the customizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    /// The `ECharacterCustomizerDNARegion` value (`LeftBrow`).
    pub name: String,
    /// The localized display name; empty when the region has none.
    pub label: String,
    /// The customizer shows the region (a mirrored region is edited through
    /// the region it mirrors).
    pub visible: bool,
    /// The `ECharacterCustomizerDNARegion` value this region mirrors, if any.
    pub symmetry: Option<String>,
}

/// The values of `path` on each entity class that has the customizer
/// component, whatever its name: one list for each entity class.
fn component_values<'a>(db: &'a Database<'a>, path: &str) -> Vec<Value<'a>> {
    let Some(sid) = db.struct_id("EntityClassDefinition") else { return Vec::new() };
    let Ok(path) = db.compile_path::<Value>(sid, &format!("{COMPONENT}.{path}")) else {
        log::warn!("character customizer: no path {path}");
        return Vec::new();
    };
    let mut out = Vec::new();
    for record in db.records_of_type(sid) {
        // One list for each record: the query gives an array's items one by one.
        let mut list = Vec::new();
        for v in db.query::<Value>(&path, record).unwrap_or_default() {
            match v {
                Value::Array(items) => list.extend(items),
                other => list.push(other),
            }
        }
        if !list.is_empty() {
            out.push(Value::Array(list));
        }
    }
    out
}

/// The customizer's face parts, in `ECharacterCustomizerDNARegion` order.
/// Empty when no customizer component has them.
pub fn customizer_regions(db: &Database, localization: &HashMap<String, String>) -> Vec<Region> {
    let lists = component_values(db, "customizerDNARegions");
    let Some(Value::Array(list)) = lists.into_iter().find(|l| matches!(l, Value::Array(v) if !v.is_empty())) else {
        return Vec::new();
    };
    let names = enum_values(db, "ECharacterCustomizerDNARegion");
    list.iter()
        .enumerate()
        .map(|(i, r)| {
            let symmetry = match field(r, "symmetryRegion") {
                Some(Value::Enum(s)) => Some((*s).to_owned()),
                _ => None,
            };
            Region {
                name: names.get(i).cloned().unwrap_or_default(),
                label: name_key(r).and_then(|k| super::catalogue::localized(&k, localization)).unwrap_or_default(),
                visible: flag(r, "visible"),
                // A region that mirrors no region names an enum value that is no region.
                symmetry: symmetry.filter(|s| names.iter().position(|n| n == s).is_some_and(|k| k < list.len() && k != i)),
            }
        })
        .collect()
}

/// The values of the DataCore enum `name`, in declaration order.
fn enum_values(db: &Database, name: &str) -> Vec<String> {
    let Some(index) = db.enum_defs().iter().position(|e| db.resolve_string2(e.name_offset) == name) else {
        log::warn!("DataCore has no enum {name}");
        return Vec::new();
    };
    db.enum_options(index as i32).iter().map(|s| db.resolve_string2(*s).to_owned()).collect()
}

/// The tag name of a `SGeometryActorModelTag`'s `tag` reference.
fn tag_name(db: &Database, tag: &Value) -> Option<String> {
    match field(tag, "tag")? {
        Value::Object { .. } => match field(field(tag, "tag")?, "tagName")? {
            Value::String(s) => Some((*s).to_owned()),
            _ => None,
        },
        Value::Guid(id) => {
            let record = db.record_by_id(id)?;
            let path = db.compile_path::<Value>(db.struct_id("Tag")?, "tagName").ok()?;
            match db.query::<Value>(&path, record).ok()?.into_iter().next()? {
                Value::String(s) => Some(s.to_owned()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The head ids the customizer offers for a character of sex `gender_tag`
/// (`Male`, `Female`): the `dnaBlendingPools` pool with that actor tag.
pub fn selectable_heads(db: &Database, gender_tag: &str) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for pools in component_values(db, "dnaBlendingPools") {
        let Value::Array(pools) = pools else { continue };
        for pool in &pools {
            if flag(pool, "exclusionPool") {
                continue;
            }
            if !field(pool, "tag").and_then(|t| tag_name(db, t)).is_some_and(|t| t.eq_ignore_ascii_case(gender_tag)) {
                continue;
            }
            for head in items(pool, "heads") {
                if let Some(Value::Int32(id)) = field(head, "headId")
                    && let Ok(id) = u32::try_from(*id)
                    && !out.contains(&id)
                {
                    out.push(id);
                }
            }
        }
    }
    out
}
