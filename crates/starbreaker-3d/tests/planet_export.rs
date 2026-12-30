//! LIVE test of the planet and star packages (`starbreaker_3d::planet::{export_planet, export_star}`). The ids are test
//! subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use starbreaker_3d::planet::{Sky, all_planets, export_planet, export_star, find_planet, find_star};
use starbreaker_blend::reader::BlendFile;
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

/// The archive and its DataCore.
fn game_data() -> Option<(MappedP4k, Vec<u8>)> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else {
        eprintln!("Data.p4k not found, skipping");
        return None;
    };
    let p4k = MappedP4k::open(path).unwrap();
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    Some((p4k, dcb))
}

#[test]
fn every_rock_body_in_a_system_has_a_sun_and_a_sky() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let mut refused = Vec::new();
    for entry in all_planets(&p4k) {
        let planet = entry.planet.unwrap();
        match Sky::of(&p4k, &db, &planet) {
            Ok(sky) => assert!((sky.sun.direction.length() - 1.0).abs() < 1e-9 && sky.sun.brightness > 0.0, "{}: {sky:?}", planet.id),
            Err(error) => refused.push((planet.id, error.to_string())),
        }
    }
    // The folder of `ellis3` has no system file, so it has no sky, no star and no place.
    let [(id, error)] = refused.as_slice() else { panic!("{refused:?}") };
    assert!(id == "ellis3" && error.contains("needs one system sky"), "{id}: {error}");

    // Captures of the game (WOR-4645): the direction and the strength of the sun.
    for (id, direction, brightness) in [("stanton2b", Some([0.9688, 0.1984, 0.1485]), 1.504), ("stanton4", None, 1.0)] {
        let sun = Sky::of(&p4k, &db, &find_planet(&p4k, id).unwrap()).unwrap().sun;
        assert!((sun.brightness - brightness).abs() < 1e-3, "{id}: {}", sun.brightness);
        let near = |wanted: [f64; 3]| sun.direction.to_array().iter().zip(wanted).all(|(got, wanted)| (got - wanted).abs() < 1e-3);
        assert!(direction.is_none_or(near), "{id}: {}", sun.direction);
    }
}

#[test]
fn a_package_has_its_files_and_finds_its_images() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let export = export_planet(&p4k, &db, &find_planet(&p4k, "stanton2b").unwrap()).unwrap();
    assert!(export.streamed_paths.is_empty());
    let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
    let package = |name: &str| file(&format!("Packages/stanton2b/{name}"));
    for name in ["palettes.json", "liveries.json"] {
        let json: serde_json::Value = serde_json::from_slice(package(name)).unwrap();
        assert_eq!(json["version"], 1, "{name}");
    }

    let scene: serde_json::Value = serde_json::from_slice(package("scene.json")).unwrap();
    assert_eq!((&scene["version"], &scene["assembly_kind"]), (&2.into(), &"planet".into()));
    let planet = &scene["planet"];
    assert_eq!((&planet["radius"], &planet["blender_meters_per_unit"]), (&295_000.0.into(), &1000.0.into()));

    let blend = BlendFile::parse(package("scene.blend")).unwrap();
    assert_eq!(blend.ids(b"OB").map(|object| object.id_name().to_owned()).collect::<Vec<_>>(), ["stanton2b", "Sun", "stanton2b Air", "Camera"]);
    let (surface, air) = (&planet["surface"], &planet["air"]);
    // The air of this body is 5 km high.
    assert_eq!(air["top_radius"].as_f64().unwrap().round(), 300_000.0);
    let images = [
        &scene["world"]["environment"], &surface["climate_map"]["image"], &surface["near_colors"][0], &surface["near_colors"][1], &air["rayleigh"], &air["mie"],
        &air["light"],
    ];
    assert_eq!(blend.ids(b"IM").count(), images.len());
    for image in images {
        assert!(!file(image.as_str().unwrap()).is_empty());
    }
}

#[test]
fn each_gas_giant_has_its_clouds_and_its_tint() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let giants: Vec<_> = all_planets(&p4k).into_iter().map(|entry| entry.planet.unwrap()).filter(|planet| planet.gas_giant).collect();
    assert!(!giants.is_empty());
    for planet in giants {
        let export = export_planet(&p4k, &db, &planet).unwrap();
        let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
        let scene: serde_json::Value = serde_json::from_slice(file(&format!("Packages/{}/scene.json", planet.id))).unwrap();
        let surface = &scene["planet"]["surface"];
        assert!(surface.get("climate_map").is_none() && surface.get("near_colors").is_none(), "{surface}");
        for image in ["cloud_map", "tint_gradient"] {
            assert!(!file(surface[image]["image"].as_str().unwrap()).is_empty(), "{}", planet.id);
        }
        let blend = BlendFile::parse(file(&format!("Packages/{}/scene.blend", planet.id))).unwrap();
        // The sky, the two above and the three of the air.
        assert_eq!(blend.ids(b"IM").count(), 6, "{}", planet.id);
    }
}

#[test]
fn each_star_gives_the_light_of_its_disc_in_the_game() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    // The light of Stanton and the factor and the image of Nyx are those of GPU frames (WOR-4670). Pyro has the same rule.
    for (id, radius, light, has_image) in [
        ("stantonstar", 6.96e8, [18.0, 16.284, 14.525], false),
        ("PyroStar", 5.7072e8, [30.0, 14.908, 5.942], false),
        ("nyxstar", 3.656e8, [36.0, 36.0, 36.0], true),
    ] {
        let star = find_star(&p4k, &db, id).unwrap().unwrap();
        assert!(star.id.eq_ignore_ascii_case(id));
        let export = export_star(&p4k, &star).unwrap();
        let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
        let scene: serde_json::Value = serde_json::from_slice(file(&format!("Packages/{}/scene.json", star.id))).unwrap();
        assert!(scene["assembly_kind"] == "star" && scene.get("planet").is_none(), "{id}");
        let record = &scene["star"];
        assert_eq!(record["radius"], radius, "{id}");
        let shown: [f64; 3] = serde_json::from_value(record["surface"]["light"].clone()).unwrap();
        assert!(shown.iter().zip(light).all(|(got, wanted)| (got - wanted).abs() < 1e-3), "{id}: {shown:?}");

        let blend = BlendFile::parse(file(&format!("Packages/{}/scene.blend", star.id))).unwrap();
        assert_eq!(blend.ids(b"OB").map(|object| object.id_name().to_owned()).collect::<Vec<_>>(), [star.id.as_str(), "Camera"]);
        assert_eq!(blend.ids(b"IM").count(), 1 + usize::from(has_image), "{id}");
        assert!(!file(scene["world"]["environment"].as_str().unwrap()).is_empty());
        let image = &record["surface"]["image"];
        assert_eq!(!image.is_null(), has_image, "{id}");
        if has_image {
            assert!(!file(image["image"].as_str().unwrap()).is_empty());
            assert_eq!(image["matrix"], serde_json::json!([[6.0, 0.0], [0.0, 6.0], [0.0, 0.0]]));
            assert_eq!(image["moves_in_game"], true);
        }
    }
    assert!(find_star(&p4k, &db, "stanton2b").unwrap().is_none(), "a moon is no star");
}
