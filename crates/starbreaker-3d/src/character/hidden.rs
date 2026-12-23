//! Which worn item hides a wear port (WOR-1509): an item's
//! `SCItemClothingParams.HiddenParts` names the ports it hides (some
//! undersuits the body's `Clothing_*` ports, a helmet `Hat_ItemPort`, a full helmet
//! `Head_ItemPort`). The loadout does not wear an item on a hidden port, or on
//! a port below one ([`super::loadout::resolve_garments`]); the builder's slot
//! rows of such ports cannot be used ([`super::wear::WearSlot::hidden_by`]).
//!
//! An item on a hidden port is not worn, so its own `HiddenParts` hide
//! nothing (WOR-1634: an undersuit hides a hooded jacket, which then does
//! not hide the hat port).
//!
//! - [`Hider`] / [`hiders`]: each worn item of a loadout tree with the ports it hides.
//! - [`worn_hiders`]: of items with their port paths, those not hidden themselves.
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

/// Each named item of `entries` (any depth) that hides a port and is not on
/// a hidden port itself ([`worn_hiders`]), in tree order.
pub fn hiders(db: &Database, entries: &[LoadoutEntry]) -> Vec<Hider> {
    let index = EntityIndex::new(db);
    let mut out = Vec::new();
    fn walk(db: &Database, index: &EntityIndex, entries: &[LoadoutEntry], path: &[String], out: &mut Vec<(Vec<String>, Hider)>) {
        for entry in entries {
            let mut here = path.to_vec();
            here.push(entry.port.clone());
            if let Some(record) = (!entry.item.is_empty()).then(|| index.find_record(&entry.item)).flatten() {
                let ports = clothing_params(db, record).hidden_ports;
                if !ports.is_empty() {
                    out.push((here.clone(), Hider { class: entry.item.clone(), ports }));
                }
            }
            walk(db, index, &entry.children, &here, out);
        }
    }
    walk(db, &index, entries, &[], &mut out);
    worn_hiders(out)
}

/// Of `items` (each with its port path), the hiders that are worn: an item
/// is not worn when a worn item hides its port path, and then hides nothing.
/// Decided until nothing changes: an item no other item can hide is worn; an
/// item a worn item hides is not; an item whose every possible hider is not
/// worn is worn. Items left undecided (they hide each other) count as worn,
/// so they keep hiding. Tree order is kept.
pub fn worn_hiders(items: Vec<(Vec<String>, Hider)>) -> Vec<Hider> {
    let hides = |h: &Hider, path: &[String]| path.iter().any(|p| h.ports.iter().any(|hidden| hidden.eq_ignore_ascii_case(p)));
    // For each item, the items that can hide it.
    let by: Vec<Vec<usize>> =
        items.iter().map(|(path, _)| items.iter().enumerate().filter(|(_, (_, h))| hides(h, path)).map(|(j, _)| j).collect()).collect();
    let mut worn: Vec<Option<bool>> = vec![None; items.len()];
    loop {
        let mut changed = false;
        for i in 0..items.len() {
            if worn[i].is_some() {
                continue;
            }
            if by[i].iter().any(|&j| worn[j] == Some(true)) {
                worn[i] = Some(false);
            } else if by[i].iter().all(|&j| worn[j] == Some(false)) {
                worn[i] = Some(true);
            } else {
                continue;
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
    items.into_iter().zip(worn).filter(|(_, w)| *w != Some(false)).map(|((_, h), _)| h).collect()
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

    fn item(path_: &[&str], class: &str, hides: &[&str]) -> (Vec<String>, Hider) {
        (path(path_), Hider { class: class.into(), ports: path(hides) })
    }

    #[test]
    fn an_item_on_a_hidden_port_hides_nothing() {
        let items = vec![
            item(&["body", "Suit_Port"], "suit_x", &["Coat_Port"]),
            item(&["body", "Coat_Port"], "hooded_coat_x", &["Hat_Port"]),
        ];
        let worn = worn_hiders(items);
        assert_eq!(worn.iter().map(|h| h.class.as_str()).collect::<Vec<_>>(), ["suit_x"]);
        assert_eq!(hider_of(&path(&["body", "Hat_Port"]), &worn), None);
        assert_eq!(hider_of(&path(&["body", "Coat_Port"]), &worn), Some("suit_x"));
    }

    #[test]
    fn hiding_is_decided_down_a_chain() {
        // a hides b, b hides c: c is worn again, so it hides port D.
        let items = vec![
            item(&["body", "C"], "c", &["D"]),
            item(&["body", "B"], "b", &["C"]),
            item(&["body", "A"], "a", &["B"]),
        ];
        let worn = worn_hiders(items);
        assert_eq!(worn.iter().map(|h| h.class.as_str()).collect::<Vec<_>>(), ["c", "a"]);
        assert_eq!(hider_of(&path(&["body", "D"]), &worn), Some("c"));
    }

    #[test]
    fn items_that_hide_each_other_keep_hiding() {
        let items = vec![item(&["body", "A"], "a", &["B"]), item(&["body", "B"], "b", &["A"])];
        assert_eq!(worn_hiders(items).len(), 2);
    }

    #[test]
    fn a_port_no_item_lists_is_not_hidden() {
        assert_eq!(hider_of(&path(&["body", "Head", "Hat_Port"]), &suit_and_helmet()[..1]), None);
        assert_eq!(hider_of(&path(&["body", "Armor_Arms"]), &suit_and_helmet()), None);
    }
}
