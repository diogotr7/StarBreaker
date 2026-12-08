//! The opt-in old `Hair` prototype table (`binding::hair_prototype_table`):
//! the shipped tables have no `Hair` table, the checked-in prototype file
//! holds no lab value, and only the prototype builder adds the supplied lab
//! state, each value with its provenance. No game data is read.

use starbreaker_shadergraph::binding::{LAB_PROVENANCE, Table, hair_prototype_table, lab_state, tables};

const CHECKED_IN: &str = include_str!("../data/Hair.prototype.json");

#[test]
fn the_shipped_tables_have_no_old_hair_table() {
    let tables = tables().unwrap();
    assert!(tables.iter().all(|t| t.family != "Hair"), "production routing must not see the prototype");
}

#[test]
fn the_checked_in_prototype_file_has_no_lab_value() {
    // The supplied lab state lives in code only: no binding table carries it.
    for leaf in ["inscatterPtoV", "outscatterPtoV", "forwardInstData", "view_constants", "instance_floats", "instance_words"] {
        assert!(!CHECKED_IN.contains(leaf), "the checked-in prototype table names {leaf}");
    }
    // No new empty-slot or absent-attribute default either.
    assert!(!CHECKED_IN.contains("\"absent\""), "the prototype table has an absent default");
    let table = Table::parse(CHECKED_IN).expect("the checked-in prototype table parses on its own");
    assert!(table.view_constants.is_empty() && table.instance_floats.is_empty() && table.instance_words.is_empty());
}

#[test]
fn the_prototype_table_carries_the_supplied_lab_state_with_its_provenance() {
    let table = hair_prototype_table().unwrap();
    assert_eq!(table.family, "Hair");
    assert!(table.lit.as_ref().and_then(|l| l.roles.hair.as_ref()).is_some(), "the prototype has hair roles");
    assert!(LAB_PROVENANCE.contains("supplied lab input") && LAB_PROVENANCE.contains("not game data"));
    let lab = lab_state();
    assert!(!lab.view_constants.is_empty() && !lab.instance_floats.is_empty());
    for (leaf, value, _) in &lab.view_constants {
        let rule = table.view_constants.get(*leaf).unwrap_or_else(|| panic!("{leaf} is not in the table"));
        assert_eq!(rule.value, *value, "{leaf}");
        assert!(rule.assumed.contains(LAB_PROVENANCE), "{leaf}: {}", rule.assumed);
    }
    for (leaf, value) in &lab.instance_floats {
        assert_eq!(table.instance_floats.get(*leaf), Some(value), "{leaf}");
    }
    for (leaf, word, _) in &lab.instance_words {
        let rule = table.instance_words.get(*leaf).unwrap_or_else(|| panic!("{leaf} is not in the table"));
        assert_eq!(rule.word, starbreaker_shadergraph::binding::InstanceValue::Word(*word), "{leaf}");
    }
    // Exactly the lab state, nothing else of that kind.
    assert_eq!(table.view_constants.len(), lab.view_constants.len());
    assert_eq!(table.instance_floats.len(), lab.instance_floats.len());
    assert_eq!(table.instance_words.len(), lab.instance_words.len());
}
