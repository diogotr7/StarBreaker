//! The summary of a saved character file (WOR-1674, the app's "Load .chf"):
//! the game's two default files and each saved character of the install
//! (`<install>/user/client/*/customcharacters/*.chf`), read against LIVE data.
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent. The saved characters are optional.

use std::collections::HashMap;

use starbreaker_3d::character::file_summary::summarize;
use starbreaker_3d::character::{Gender, default_wearer_chf};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("no Data.p4k found, skipping");
        return None;
    };
    Some(MappedP4k::open(found.path).expect("open p4k"))
}

fn localization(p4k: &MappedP4k) -> HashMap<String, String> {
    starbreaker_3d::character::catalogue::localization(p4k)
}

/// The saved characters beside the archive.
fn saved_characters(p4k: &MappedP4k) -> Vec<std::path::PathBuf> {
    let Some(install) = p4k.path().parent() else { return Vec::new() };
    let Ok(clients) = std::fs::read_dir(install.join("user").join("client")) else { return Vec::new() };
    let mut out: Vec<_> = clients
        .flatten()
        .filter_map(|c| std::fs::read_dir(c.path().join("customcharacters")).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("chf")))
        .collect();
    out.sort();
    out
}

#[test]
fn a_file_summary_names_each_item_and_colour() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let localization = localization(&p4k);
    let mut files: Vec<(String, Vec<u8>)> =
        [Gender::Male, Gender::Female].into_iter().map(|g| (format!("default {g:?}"), default_wearer_chf(&p4k, g).unwrap())).collect();
    files.extend(saved_characters(&p4k).into_iter().map(|p| (p.display().to_string(), std::fs::read(&p).unwrap())));
    for (name, bytes) in &files {
        let chf = starbreaker_chf::ChfFile::from_chf(bytes).unwrap().parse().unwrap();
        let summary = summarize(&db, &chf, &localization);
        eprintln!("{name}: {}", serde_json::to_string_pretty(&summary).unwrap());
        assert!(matches!(summary.gender.as_str(), "Male" | "Female"), "{name}");
        assert!(summary.items.iter().any(|i| i.port.eq_ignore_ascii_case("hair_itemport")), "{name}: a hair row");
        assert!(!summary.patterns.is_empty(), "{name}: makeup and tattoo rows");
        assert!(summary.other_items.iter().any(|i| i.port.eq_ignore_ascii_case("eyes_itemport")), "{name}: the eyes");
        for item in summary.items.iter().chain(&summary.other_items) {
            assert_eq!(item.feature.is_empty(), summary.other_items.contains(item), "{name}: {item:?}");
            assert_eq!(item.class.is_empty(), item.name.is_empty(), "{name}: an item has a name: {item:?}");
        }
        assert!(summary.items.iter().any(|i| !i.class.is_empty()), "{name}: the file has head items");
        assert!(!summary.colours.is_empty(), "{name}: the file has colours");
        assert!(summary.colours.iter().all(|c| !c.name.contains("NumTiles") && !c.name.contains("Offset")), "{name}: integers are not colours");
    }
    // The defaults are one of each sex.
    let genders: Vec<String> = files[..2]
        .iter()
        .map(|(_, b)| summarize(&db, &starbreaker_chf::ChfFile::from_chf(b).unwrap().parse().unwrap(), &localization).gender)
        .collect();
    assert_eq!(genders, ["Male", "Female"]);
}
