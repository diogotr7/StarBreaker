//! Validator of the checked-in CHF name table
//! (`starbreaker-common/data/chf_manual_names.tsv`; provenance in its
//! `.notes.md`). Without game data: each slot's hash is the CRC32 of its
//! attachment name, each colour has a parameter. With `Data.p4k`
//! (`SC_DATA_P4K`): the attachments and parameters are in the game's
//! serialization presets and customizer, and no DataCore string hashes to a
//! colour or label row (if one does, the data now holds the name: derive it
//! and delete the row).

use std::path::PathBuf;

use starbreaker_common::NameHash;
use starbreaker_common::name_hash::{ManualKind, manual_names};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

const DEFAULT_P4K_PATH: &str = r"C:\Program Files\Roberts Space Industries\StarCitizen\LIVE\Data.p4k";

fn p4k() -> Option<MappedP4k> {
    let path = std::env::var("SC_DATA_P4K").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(DEFAULT_P4K_PATH));
    if !path.exists() {
        eprintln!("Data.p4k not found at {}, skipping", path.display());
        return None;
    }
    Some(MappedP4k::open(&path).expect("open p4k"))
}

#[test]
fn slot_hashes_are_the_crc32_of_their_attachment() {
    let mut slots = 0;
    for m in manual_names() {
        match m.kind {
            ManualKind::Slot => {
                let attachment = m.target.unwrap_or_else(|| panic!("slot {} has no attachment", m.label));
                assert_eq!(crc32fast::hash(attachment.as_bytes()), m.hash, "{}: {attachment}", m.label);
                slots += 1;
            }
            ManualKind::Colour => assert!(m.target.is_some_and(|t| !t.is_empty()), "colour {} has no parameter", m.label),
            ManualKind::Label => assert!(m.target.is_none(), "label {} has a target", m.label),
        }
    }
    assert!(slots > 0);
}

#[test]
fn the_table_agrees_with_the_game_data() {
    use starbreaker_3d::character::customization::{customizable_materials, exported_parameters};
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let exported = exported_parameters(&db);
    let editable = customizable_materials(&db);
    let parameters: std::collections::BTreeSet<&String> = exported.values().flatten().collect();
    for m in manual_names() {
        match m.kind {
            ManualKind::Slot => assert!(
                exported.contains_key(&m.hash) || editable.contains_key(&m.hash),
                "slot {} ({}) is in no preset and no customizer",
                m.label,
                m.target.unwrap()
            ),
            ManualKind::Colour => {
                let p = m.target.unwrap();
                assert!(parameters.iter().any(|e| e.as_str() == p), "colour {}: no preset exports {p}", m.label);
            }
            ManualKind::Label => {}
        }
    }
    // The colour and label rows are still the hash of no DataCore string.
    let unknown: std::collections::HashMap<u32, &str> =
        manual_names().iter().filter(|m| m.kind != ManualKind::Slot).map(|m| (m.hash, m.label)).collect();
    let mut strings = 0;
    let mut found = std::collections::BTreeSet::new();
    for table in [db.string_table1(), db.string_table2()] {
        for s in table.split(|&b| b == 0).filter_map(|s| std::str::from_utf8(s).ok()).filter(|s| !s.is_empty()) {
            strings += 1;
            let lower = s.to_lowercase();
            for text in [s, lower.as_str()] {
                for (hash, kind) in [(NameHash::from_string(text).value(), "CRC32C"), (crc32fast::hash(text.as_bytes()), "CRC32")] {
                    if let Some(label) = unknown.get(&hash) {
                        found.insert(format!("{label} ({hash:#010x}) = {kind} of {text:?}"));
                    }
                }
            }
        }
    }
    eprintln!("{strings} DataCore strings searched");
    assert!(strings > 100_000);
    assert!(found.is_empty(), "rows that the game data names (derive them from the data): {found:#?}");
}
