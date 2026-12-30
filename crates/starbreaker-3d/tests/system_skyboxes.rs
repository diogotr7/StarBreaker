//! LIVE regression for the system sky rule (`skybox::systems`): the system
//! list comes from the P4k, and the index `Data/skyboxes.json` records each
//! sky's `world` or its bake `error`, and the system `star`. System names are test subjects, never
//! production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips
//! when it is absent.

use starbreaker_3d::skybox::{SKYBOX_INDEX, brightness_at, export_system_skyboxes, system_name, system_skyboxes};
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

/// Every system sky bakes to a world: Nyx and Pyro (one closed box) and
/// Stanton (69 placed nebula cards, composited back to front).
#[test]
fn index_records_a_world_per_system() {
    let Some(p4k) = p4k() else { return };
    let root = std::env::temp_dir().join(format!("starbreaker-system-skyboxes-{}", std::process::id()));
    let dcb = ["Data\\Game2.dcb", "Data\\Game.dcb"].iter()
        .find_map(|name| p4k.entry_case_insensitive(name))
        .map(|entry| p4k.read(entry).unwrap())
        .expect("no Game2.dcb or Game.dcb in the P4k");
    let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
    let mut progress = Vec::new();
    let index = export_system_skyboxes(&p4k, &db, &root, &mut |done, count, system| {
        progress.push((done, count, system.to_string()));
    })
    .unwrap();
    // One progress call before each sky, in index order (the add-on's progress bar).
    let expected: Vec<(usize, usize, String)> =
        ["nyx", "pyro", "stanton"].iter().enumerate().map(|(i, s)| (i, 3, s.to_string())).collect();
    assert_eq!(progress, expected);
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(SKYBOX_INDEX)).unwrap()).unwrap();
    assert_eq!(written, index);
    let skies = written["skyboxes"].as_array().unwrap();
    let systems: Vec<&str> = skies.iter().map(|sky| sky["system"].as_str().unwrap()).collect();
    assert_eq!(systems, ["nyx", "pyro", "stanton"]);
    for sky in skies {
        let environment = sky["world"]["environment"].as_str().unwrap();
        assert!(root.join(environment).is_file(), "{environment}");
        assert!(sky.get("error").is_none(), "{sky}");
    }
    for sky in skies {
        let star = &sky["star"];
        assert_eq!(star["params"]["_Type_"], serde_json::Value::Null, "{star}");
        assert!(star["params"]["radius"].as_f64().unwrap() > 0.0, "{star}");
        assert!(star["container"].as_str().unwrap().to_ascii_lowercase().ends_with(".socpak"), "{star}");
        assert_eq!(star["position"].as_array().unwrap().len(), 3, "{star}");
    }
    // Pyro capture (reference/in-game/<ship>/space/star_light.txt, LIVE 4.10.201):
    // at goto (-2e10, -2.5e10, -1.2e10) m, SunDir 0.5849554 0.7311943 0.3509732
    // and SunColor 1.185346 0.8396706 0.6468725 (colour times the distance curve).
    let pyro = &skies[1]["star"];
    let position: Vec<f64> = serde_json::from_value(pyro["position"].clone()).unwrap();
    let viewer = [-2.0e10, -2.5e10, -1.2e10];
    let toward: Vec<f64> = position.iter().zip(viewer).map(|(star, eye)| star - eye).collect();
    let length = toward.iter().map(|v| v * v).sum::<f64>().sqrt();
    for (got, want) in toward.iter().map(|v| v / length).zip([0.5849554, 0.7311943, 0.3509732]) {
        assert!((got - want).abs() < 1e-6, "direction {toward:?}");
    }
    let color: Vec<f64> = serde_json::from_value(pyro["color"].clone()).unwrap();
    let brightness = brightness_at(&pyro["params"], length).unwrap();
    for (got, want) in color.iter().zip([1.185346, 0.8396706, 0.6468725]) {
        assert!((got / color[0] - want / 1.185346).abs() < 1e-4, "colour {color:?}");
        assert!((got * brightness - want).abs() < 1e-3, "colour {color:?} with the brightness {brightness}");
    }
    // Stanton places six card meshes; each is named once.
    assert_eq!(skies[2]["world"]["source"]["meshes"].as_array().unwrap().len(), 6, "{}", skies[2]);
    std::fs::remove_dir_all(&root).unwrap();
}
