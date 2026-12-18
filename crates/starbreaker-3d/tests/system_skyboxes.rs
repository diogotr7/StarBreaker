//! LIVE regression for the system sky rule (`skybox::systems`): the system
//! list comes from the P4k, and the index `Data/skyboxes.json` records each
//! sky's `world` or its bake `error`. System names are test subjects, never
//! production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips
//! when it is absent.

use starbreaker_3d::skybox::{SKYBOX_INDEX, export_system_skyboxes, system_name, system_skyboxes};
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else {
        eprintln!("Data.p4k not found, skipping");
        return None;
    };
    Some(MappedP4k::open(path).unwrap())
}

/// The star and the ring/belt `_bg` backdrops are Skybox OCs too; only the
/// three system skies pass the rule, in system order.
#[test]
fn system_skies_are_found_from_the_archive() {
    let Some(p4k) = p4k() else { return };
    let skies = system_skyboxes(&p4k).unwrap();
    let systems: Vec<String> = skies.iter().map(|path| system_name(path).unwrap().to_ascii_lowercase()).collect();
    assert_eq!(systems, ["nyx", "pyro", "stanton"], "{skies:#?}");
}

/// Nyx and Pyro bake to a world; Stanton (nebula cards) records its error.
#[test]
fn index_records_world_or_error_per_system() {
    let Some(p4k) = p4k() else { return };
    let root = std::env::temp_dir().join(format!("starbreaker-system-skyboxes-{}", std::process::id()));
    let index = export_system_skyboxes(&p4k, &root).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(SKYBOX_INDEX)).unwrap()).unwrap();
    assert_eq!(written, index);
    let skies = written["skyboxes"].as_array().unwrap();
    let systems: Vec<&str> = skies.iter().map(|sky| sky["system"].as_str().unwrap()).collect();
    assert_eq!(systems, ["nyx", "pyro", "stanton"]);
    for sky in &skies[..2] {
        let environment = sky["world"]["environment"].as_str().unwrap();
        assert!(root.join(environment).is_file(), "{environment}");
        assert!(sky.get("error").is_none(), "{sky}");
    }
    let stanton = &skies[2];
    assert!(stanton.get("world").is_none(), "{stanton}");
    assert!(stanton["container"].as_str().unwrap().to_ascii_lowercase().ends_with(".socpak"), "{stanton}");
    assert!(!stanton["error"].as_str().unwrap().is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}
