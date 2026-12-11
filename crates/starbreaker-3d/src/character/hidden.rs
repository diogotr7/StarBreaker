//! Which worn item hides a wear port (WOR-1509): an item's
//! `SCItemClothingParams.HiddenParts` names the ports it hides (an undersuit
//! the body's `Clothing_*` ports, a helmet `Hat_ItemPort`, a full helmet
//! `Head_ItemPort`). The loadout does not wear an item on a hidden port, or on
//! a port below one ([`super::loadout::resolve_garments`]); the builder's slot
//! rows of such ports cannot be used ([`super::wear::WearSlot::hidden_by`]).
//!
//! - [`Hider`] / [`hiders`]: each named item of a loadout tree with the ports it hides.
//! - [`hider_of`]: the item that hides a port path, if any.

use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;

use super::clothing::clothing_params;
use super::loadout::LoadoutEntry;

/// A worn item and the port names its `HiddenParts` lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hider {
    pub class: String,
    pub ports: Vec<String>,
}

/// Each named item of `entries` (any depth) that hides a port, in tree order.
pub fn hiders(db: &Database, entries: &[LoadoutEntry]) -> Vec<Hider> {
    let index = EntityIndex::new(db);
    let mut out = Vec::new();
    fn walk(db: &Database, index: &EntityIndex, entries: &[LoadoutEntry], out: &mut Vec<Hider>) {
        for entry in entries {
            if let Some(record) = (!entry.item.is_empty()).then(|| index.find_record(&entry.item)).flatten() {
                let ports = clothing_params(db, record).hidden_ports;
                if !ports.is_empty() {
                    out.push(Hider { class: entry.item.clone(), ports });
                }
            }
            walk(db, index, &entry.children, out);
        }
    }
    walk(db, &index, entries, &mut out);
    out
}

/// The class of the first of `hiders` that hides a port of `port_path` (the
/// port or one above it; names in any case), as the loadout skips items.
pub fn hider_of<'h>(port_path: &[String], hiders: &'h [Hider]) -> Option<&'h str> {
    hiders
        .iter()
        .find(|h| port_path.iter().any(|p| h.ports.iter().any(|hidden| hidden.eq_ignore_ascii_case(p))))
        .map(|h| h.class.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(ports: &[&str]) -> Vec<String> {
        ports.iter().map(|p| (*p).to_owned()).collect()
    }

    // Invented class and port names, in the form of the game's.
    fn suit_and_helmet() -> Vec<Hider> {
        vec![
            Hider { class: "suit_x".into(), ports: path(&["Clothing_A", "Clothing_B"]) },
            Hider { class: "helmet_x".into(), ports: path(&["Hat_Port"]) },
        ]
    }

    #[test]
    fn a_port_listed_in_hidden_parts_is_hidden_by_its_item() {
        let hiders = suit_and_helmet();
        assert_eq!(hider_of(&path(&["body", "clothing_a"]), &hiders), Some("suit_x"));
        assert_eq!(hider_of(&path(&["body", "Head", "Hat_Port"]), &hiders), Some("helmet_x"));
    }

    #[test]
    fn a_port_below_a_hidden_port_is_hidden_too() {
        let hiders = vec![Hider { class: "full_helmet".into(), ports: path(&["Head"]) }];
        assert_eq!(hider_of(&path(&["body", "Head", "Hat_Port"]), &hiders), Some("full_helmet"));
    }

    #[test]
    fn a_port_no_item_lists_is_not_hidden() {
        assert_eq!(hider_of(&path(&["body", "Head", "Hat_Port"]), &suit_and_helmet()[..1]), None);
        assert_eq!(hider_of(&path(&["body", "Armor_Arms"]), &suit_and_helmet()), None);
    }
}
