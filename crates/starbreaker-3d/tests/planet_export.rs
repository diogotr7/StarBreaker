//! LIVE test of the planet and star packages (`starbreaker_3d::planet::{export_planet, export_star}`). The ids are test
//! subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use starbreaker_3d::planet::{Planet, Sky, all_planets, export_planet, export_star, find_planet, find_star};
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

/// The images and the objects that the clouds of a body add: their layer, their colour, the three images of the air over them;
/// the shell and three empties.
fn of_clouds(planet: &Planet) -> [usize; 2] {
    planet.volume_clouds.as_ref().map_or([0, 0], |clouds| [4 + usize::from(clouds.tint_gradient.is_some()), 4])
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
        assert_eq!(blend.ids(b"IM").count(), 6 + of_clouds(&planet)[0], "{}", planet.id);
    }
}

#[test]
fn each_frozen_sea_has_its_level_and_its_ice() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let mut seas = Vec::new();
    for planet in all_planets(&p4k).into_iter().map(|entry| entry.planet.unwrap()) {
        if !planet.ocean.as_ref().is_some_and(|ocean| ocean.frozen) {
            continue;
        }
        let export = export_planet(&p4k, &db, &planet).unwrap();
        let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
        let scene: serde_json::Value = serde_json::from_slice(file(&format!("Packages/{}/scene.json", planet.id))).unwrap();
        let sea = &scene["planet"]["surface"]["sea"];
        for image in ["height_map", "snow_share"] {
            assert!(!file(sea[image]["image"].as_str().unwrap()).is_empty(), "{}", planet.id);
        }
        let blend = BlendFile::parse(file(&format!("Packages/{}/scene.blend", planet.id))).unwrap();
        // The sky, the climate, two tables, three of the air and the two above.
        assert_eq!(blend.ids(b"IM").count(), 9 + of_clouds(&planet)[0], "{}", planet.id);
        let snow = image::load_from_memory(file(sea["snow_share"]["image"].as_str().unwrap())).unwrap().into_luma8();
        let share = snow.iter().map(|texel| f64::from(*texel) / 255.0).sum::<f64>() / f64::from(snow.width() * snow.height());
        if planet.id == "stanton4" {
            // From a second copy of the rule in numpy. That copy gives the dark ice of the GPU frame.
            assert!((share - 0.983).abs() < 2e-3, "snow on {share} of the ice");
        }
        seas.push((planet.id, sea.clone()));
    }
    let number = |value: &serde_json::Value| value.as_f64().unwrap();
    let mut levels: Vec<_> = seas.iter().map(|(id, sea)| (id.as_str(), (number(&sea["level"]) * 1e6).round() / 1e6)).collect();
    levels.sort_by_key(|(id, _)| *id);
    // `stanton4c`: 0.5 and 0.390625 m under it, of 1000 m.
    assert_eq!(levels, [("pyro6", 0.295), ("stanton2c", 0.5), ("stanton4", 0.25), ("stanton4c", 0.499609)]);

    // A GPU frame of the game (WOR-4665): the snow has 0.821 on microTech, the ice the colour of the material.
    let (_, sea) = seas.iter().find(|(id, _)| id == "stanton4").unwrap();
    for (value, wanted) in [
        (&sea["snow"]["albedo"][0], 0.821), (&sea["ice"]["albedo"][2], 0.024_16), (&sea["ice"]["smoothness"], 0.8), (&sea["snow"]["smoothness"], 0.4),
        (&sea["ice"]["specular"][0], 0.045_19), (&sea["snow"]["specular"][0], 0.031_90),
    ] {
        assert!((number(value) - wanted).abs() < 2e-3, "{value}, not {wanted}");
    }
}

#[test]
fn each_sea_of_water_has_its_level_and_its_colours() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let mut seas = Vec::new();
    for planet in all_planets(&p4k).into_iter().map(|entry| entry.planet.unwrap()) {
        // `ellis3` has no star, so it has no package.
        if planet.ocean.as_ref().is_none_or(|ocean| ocean.frozen) || Sky::of(&p4k, &db, &planet).is_err() {
            continue;
        }
        let export = export_planet(&p4k, &db, &planet).unwrap();
        let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
        let scene: serde_json::Value = serde_json::from_slice(file(&format!("Packages/{}/scene.json", planet.id))).unwrap();
        let sea = &scene["planet"]["surface"]["sea"];
        assert!(!file(sea["height_map"]["image"].as_str().unwrap()).is_empty(), "{}", planet.id);
        assert!(sea.get("ice").is_none() && sea.get("snow_share").is_none(), "{sea}");
        let blend = BlendFile::parse(file(&format!("Packages/{}/scene.blend", planet.id))).unwrap();
        // The sky, the climate, two tables, three of the air and the height map.
        let [cloud_images, cloud_objects] = of_clouds(&planet);
        assert_eq!(blend.ids(b"IM").count(), 8 + cloud_images, "{}", planet.id);
        // The body, the lamp, the air, the camera and the three empties of the water.
        assert_eq!(blend.ids(b"OB").count(), 7 + cloud_objects, "{}", planet.id);
        let water = &sea["water"];
        if planet.id == "stanton1" {
            // From the constants of a GPU frame of the game (WOR-4697).
            for (value, wanted) in [
                (&water["albedo"], [0.059_511, 0.039_546, 0.022_174]), (&water["shore_albedo"], [0.019_382, 0.033_105, 0.019_382]),
            ] {
                let value: [f64; 3] = serde_json::from_value(value.clone()).unwrap();
                assert!(value.iter().zip(wanted).all(|(got, wanted)| (got - wanted).abs() < 1e-5), "{value:?}, not {wanted:?}");
            }
            assert_eq!(sea["height_map"]["scale"], 4096.0);
            assert!((water["full_depth"].as_f64().unwrap() - 300.0).abs() < 1e-3, "{water}");
            assert!((sea["level"].as_f64().unwrap() - 0.249_954).abs() < 1e-6, "{sea}");
        }
        seas.push(planet.id);
    }
    assert_eq!(seas, ["nyx1", "pyro2", "pyro3", "pyro4", "pyro5d", "pyro5e", "stanton1", "stanton4b"]);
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

#[test]
fn the_clouds_are_in_the_package() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let export = export_planet(&p4k, &db, &find_planet(&p4k, "stanton4").unwrap()).unwrap();
    let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
    let scene: serde_json::Value = serde_json::from_slice(file("Packages/stanton4/scene.json")).unwrap();
    let clouds = &scene["planet"]["clouds"];
    for image in [&clouds["layer"], &clouds["air"]["rayleigh"], &clouds["air"]["mie"], &clouds["air"]["light"]] {
        assert!(!file(image.as_str().unwrap()).is_empty());
    }
    assert!(clouds["tint"].is_null() && clouds["changes_in_game"] == true && clouds["sources"]["stencil_map"].is_string(), "{clouds}");
    assert_eq!((&clouds["octaves"]["game_data"], &clouds["octaves"]["drawn"]), (&4.into(), &3.into()));
    // From a second copy of the rule in numpy, which gives the clouds of a GPU frame (WOR-4738). It takes a part of the texels.
    let height = |name: &str| (clouds[name].as_f64().unwrap() - 1_000_000.0) / 1000.0;
    let (place, seen) = (height("radius"), height("light_radius"));
    assert!((place - 4.77).abs() < 0.05 && (seen - 5.45).abs() < 0.05, "{place} {seen}");
}
