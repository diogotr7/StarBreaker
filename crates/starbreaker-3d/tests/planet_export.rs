//! LIVE test of the planet and star packages (`starbreaker_3d::planet::{export_planet, export_star}`). The ids are test
//! subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use std::sync::atomic::AtomicBool;

use starbreaker_3d::planet::{
    Area, Ground, ObjectChoice, Planet, Sky, all_planets, area_scene_path, export_planet, export_planet_area, export_star, find_place, find_planet, find_star,
    plan_area, plan_objects,
};
use starbreaker_blend::blender_bmesh::Layer;
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{BlendFile, i32_at, ptr_at};
use starbreaker_datacore::database::Database;
use starbreaker_dds::DdsFile;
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

/// The images and the objects that the clouds of a body add. The flat layer: itself, its colour, the three images of the air over it; the shell and
/// three empties. The volume: the property map, the types, two noises, the light inside the air, the maps that the wind does not turn; five meshes.
fn of_clouds(planet: &Planet) -> [usize; 2] {
    planet.volume_clouds.as_ref().map_or([0, 0], |clouds| {
        let is_still = clouds.stencil.is_some() || clouds.type_offset.is_some();
        let noises = 1 + usize::from(clouds.shape_noise.path != clouds.erosion_noise.path);
        [4 + usize::from(clouds.tint_gradient.is_some()) + 3 + noises + usize::from(is_still), 4 + 5]
    })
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
    // The air of this body is 5 km high, over a ground 366 m under the radius.
    assert_eq!(["ground_radius", "top_radius"].map(|key| air[key].as_f64().unwrap().round()), [294_634.0, 299_634.0]);
    assert_eq!([&air["inside"], &air["sky"]], [&serde_json::Value::Null; 2], "only for an area, and the first for clouds too");
    let images = [
        &scene["world"]["environment"], &surface["climate_map"]["image"], &surface["near_colors"][0], &surface["near_colors"][1], &air["rayleigh"], &air["mie"],
        &air["light"], &planet["display"]["chart"]["image"],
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
        // The sky, the two above, the three of the air and the colour chart.
        assert_eq!(blend.ids(b"IM").count(), 7 + of_clouds(&planet)[0], "{}", planet.id);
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
        // The sky, the climate, two tables, three of the air, the two above and the colour chart.
        assert_eq!(blend.ids(b"IM").count(), 10 + of_clouds(&planet)[0], "{}", planet.id);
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
        // The sky, the climate, two tables, three of the air, the height map and the colour chart.
        let [cloud_images, cloud_objects] = of_clouds(&planet);
        assert_eq!(blend.ids(b"IM").count(), 9 + cloud_images, "{}", planet.id);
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
    for image in [&scene["planet"]["air"]["inside"], &clouds["layer"], &clouds["air"]["rayleigh"], &clouds["air"]["mie"], &clouds["air"]["light"]] {
        assert!(!file(image.as_str().unwrap()).is_empty());
    }
    assert!(clouds["tint"].is_null() && clouds["changes_in_game"] == true && clouds["sources"]["stencil_map"].is_string(), "{clouds}");
    let wind = &clouds["wind"];
    let turns = wind["turns_per_second"].as_f64().unwrap();
    // The shift of a GPU frame at 573.732483 s (WOR-4645).
    assert!((turns * 573.732_483 + 0.000_751_913_292).abs() < 1e-8 && wind["speed"] == 180.0 && clouds["drift"] == 0.0, "{clouds}");
    // The game binds the same numbers for this body (WOR-4761).
    assert_eq!(clouds["octaves"], serde_json::json!({ "game_data": 4, "drawn": 4, "attenuation": 1.0 }));
    // The values of GPU frames of this body (WOR-4761, WOR-4772).
    let volume = &clouds["volume"];
    let number = |value: &serde_json::Value| value.as_f64().unwrap();
    assert!((number(&volume["lean"]["turns"]) * std::f64::consts::TAU + 0.009_881_42).abs() < 1e-7, "{volume}");
    assert_eq!((number(&volume["lean"]["scale"]), number(&volume["lean"]["bias"]), number(&volume["game_kilometres"])), (-5.0, 1.0, 0.00636));
    for (name, tiles, side, levels) in [("shape_noise", 0.0125, 128.0, 6), ("erosion_noise", 0.15, 32.0, 4)] {
        let noise = &volume[name];
        assert!((number(&noise["tiles"]) - tiles).abs() < 1e-7 && number(&noise["level_bias"]) == -0.5, "{noise}");
        assert!(noise["levels"][0]["side"] == side && noise["levels"].as_array().unwrap().len() >= levels, "{noise}");
        let image = image::load_from_memory(file(noise["image"].as_str().unwrap())).unwrap();
        assert_eq!(serde_json::json!([image.width(), image.height()]), noise["size"]);
    }
    for name in ["property_map", "still_map", "type_map"] {
        assert!(image::load_from_memory(file(volume[name].as_str().unwrap())).is_ok(), "{name}");
    }
    // The size of the map that the game binds for this body (WOR-4973). The file has 2048 rows.
    let property = image::load_from_memory(file(volume["property_map"].as_str().unwrap())).unwrap();
    assert_eq!((property.width(), property.height()), (2048, 1024));
    assert!(volume["tint_gradient"].is_null() && volume["improved_shaping"] == true, "{volume}");
    // From a second copy of the rule in numpy, which gives the clouds of a GPU frame (WOR-4738). It takes a part of the texels.
    let height = |name: &str| (clouds[name].as_f64().unwrap() - 1_000_000.0) / 1000.0;
    let (place, seen) = (height("radius"), height("light_radius"));
    let near = clouds["forward_through"][0].as_f64().unwrap();
    assert!((near - 0.942).abs() < 0.01, "{near}");
    assert!((place - 4.77).abs() < 0.05 && (seen - 5.45).abs() < 0.05, "{place} {seen}");
}

/// The charts that the GPU frames of `nyx1` and `stanton4` near the ground have (WOR-4992), one of each kind, and the ones from space: the camera of a
/// whole body is farther away than the charts of `stanton4` reach, and that system has none.
#[test]
fn a_package_has_the_display_of_the_game_at_its_camera() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    for (id, at, in_area, in_space, factor) in [
        ("nyx1", "31.113020,135.527004", "1_nyx1_hcc.dds", "nyx_system_hcc.dds", 12.6664), ("stanton4", "New Babbage", "4_microtech_cch.dds", "default_hcc.dds", 1.0),
    ] {
        let planet = find_planet(&p4k, id).unwrap();
        let (area, _) = plan_area(&p4k, &planet, find_place(&p4k, &db, &planet, at).unwrap(), 2000.0, Some(50.0)).unwrap();
        let near = (export_planet_area(&p4k, &db, &planet, &area, 0.0, None).unwrap(), area_scene_path(&planet, &area), in_area, factor);
        let far = (export_planet(&p4k, &db, &planet).unwrap(), format!("Packages/{id}/scene.json"), in_space, 1.0);
        for (export, path, chart, factor) in [near, far] {
            let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
            let scene: serde_json::Value = serde_json::from_slice(file(&path)).unwrap();
            let (display, sun) = (&scene["planet"]["display"], &scene["planet"]["sun"]);
            let source = display["chart"]["source"].as_str().unwrap();
            assert!(source.to_lowercase().ends_with(chart), "{id}: {source}");
            assert!(!file(display["chart"]["image"].as_str().unwrap()).is_empty() && display["light_on_ground"].as_f64().unwrap() > 0.1, "{display}");
            assert!((sun["altitude_factor"].as_f64().unwrap() - factor).abs() < 1e-3, "{id}: {sun}");
        }
    }
}

/// The places of the close captures of the game (WOR-4743).
#[test]
fn an_area_stands_on_the_real_ground_and_joins_the_body() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    for (id, at, game_height, has_sea) in [("stanton2b", "-5.18,-5.67", Some(532.03), false), ("stanton4", "New Babbage", None, true), ("stanton4", "36.21,-146.98", Some(1460.19), true)] {
        let planet = find_planet(&p4k, id).unwrap();
        let radius = f64::from(planet.radius);
        let (area, cost) = plan_area(&p4k, &planet, find_place(&p4k, &db, &planet, at).unwrap(), 2000.0, Some(50.0)).unwrap();
        let export = export_planet_area(&p4k, &db, &planet, &area, 0.0, None).unwrap();
        let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
        let path = area_scene_path(&planet, &area);
        let scene: serde_json::Value = serde_json::from_slice(file(&path)).unwrap();
        let record = &scene["planet"]["area"];
        let three = |value: &serde_json::Value| -> [f64; 3] { serde_json::from_value(value.clone()).unwrap() };
        let length = |[x, y, z]: [f64; 3]| (x * x + y * y + z * z).sqrt();
        // The light that a camera inside the air needs, and that of the sky at each height.
        for image in ["inside", "sky"] {
            assert!(!file(scene["planet"]["air"][image].as_str().unwrap()).is_empty(), "{image}");
        }
        // Both bodies have low fog. Only microTech has clouds, and so a shadow of the fog.
        let fog = &scene["planet"]["air"]["ground_fog"];
        assert!(!file(fog["image"].as_str().unwrap()).is_empty() && fog["highest_top"].as_f64().unwrap() > fog["lowest_top"].as_f64().unwrap(), "{fog}");
        assert_eq!((&fog["dims_sun"], &fog["dims_sky"]), (&(id == "stanton4").into(), &false.into()));
        let glow = &scene["planet"]["air"]["sun_glow"];
        let halo = &planet.atmosphere.sun_halo;
        assert_eq!([&glow["intensity"], &glow["g"]].map(|value| value.as_f64().unwrap() as f32), [halo.intensity, halo.g]);
        assert!((glow["height_scale"].as_f64().unwrap() / 1000.0 / f64::from(halo.height_scale) - 1.0).abs() < 1e-6, "{glow}");
        let height = record["height"].as_f64().unwrap();
        assert!((length(three(&record["origin"])) - radius - height).abs() < 1e-6);
        let sun = three(&record["sun_direction"]);
        assert!((length(sun) - 1.0).abs() < 1e-9 && sun[2] > 0.3, "{id}: it is day, {sun:?}");
        // The light of the disc is that of the package of the star.
        let disc = &scene["planet"]["sun"]["disc"];
        assert_eq!(*disc, serde_json::json!({ "object": "Sun Disc", "light": three(&disc["light"]), "image": null }));
        for (light, game) in three(&disc["light"]).into_iter().zip([18.0, 16.284, 14.525]) {
            assert!((light - game).abs() < 0.001, "{id}: {disc}");
        }

        let blend = BlendFile::parse(file(&path.replace("scene.json", "scene.blend"))).unwrap();
        let [body, ground] = [id.to_owned(), format!("{id} Area")].map(|name| StoredMesh::read(&blend, &name).unwrap().mesh);
        assert_eq!(ground.arrays.positions.len() as u64, cost.points);
        let colors = ["Ground Colour", "Ground Colour Close", "Ground Colour Middle"];
        assert_eq!(ground.vert_names, colors.into_iter().chain(["Ground Colour Bare", "Ground Gloss", "Ground Climate"]).chain(has_sea.then_some("Ground Height")).collect::<Vec<_>>());
        // `MidLUTDist` of the terrain material: 55 for microTech and 80 for Daymar.
        let fade = if id == "stanton4" { [55.0, 82.5] } else { [80.0, 120.0] };
        assert_eq!(record["colors"], serde_json::json!({
            "close": colors[1], "middle": colors[2], "far": colors[0], "close_to_middle": fade, "to_far": [50.0, 300.0],
        }));
        // The images of the textures: the types of the table that are there are those that the points have, and no others.
        let textures = &record["textures"];
        let image = |path: &serde_json::Value| image::load_from_memory(file(path.as_str().unwrap())).unwrap();
        let table = image(&textures["table"]["image"]).into_luma8();
        assert_eq!(table.dimensions(), (128, 128));
        let count = textures["types"].as_array().unwrap().len();
        let climates = ground.vert_names.iter().position(|name| name == "Ground Climate").map(|layer| &ground.arrays.vert_layers[layer]);
        let Some(Layer::Float3(climates)) = climates else { panic!("no climates") };
        let mut types: Vec<u64> = climates[..41 * 41].iter()
            .map(|[humidity, temperature, bedrock]| {
                let entry = |value: &f32| ((value * 128.0) as u32).min(127);
                if *bedrock >= 0.0 { textures["bedrock"].as_u64().unwrap() } else { table.get_pixel(entry(humidity), entry(temperature)).0[0].into() }
            })
            .collect();
        types.sort_unstable();
        types.dedup();
        assert_eq!(types, (0..count as u64).collect::<Vec<_>>(), "{id}");
        let picture = image(&textures["image"]);
        assert_eq!(picture.width() % 1024 + picture.height() % 1536, 0);
        assert!(textures["types"].as_array().unwrap().iter().all(|kind| kind["source"].as_str().unwrap().ends_with("_diff.dds")), "{textures}");
        assert!(textures["types"].as_array().unwrap().iter().all(|kind| kind["bumps"].as_str().unwrap().ends_with("_ddna.dds")), "{textures}");
        // The bumps are at the same places. A texture repeats, so its normals lean to no side in the mean, and its smallest level is that mean.
        let bumps = image(&textures["bumps"]).into_rgb8();
        assert_eq!(bumps.dimensions(), (picture.width(), picture.height()));
        for kind in textures["types"].as_array().unwrap() {
            let last = kind["places"].as_array().unwrap().last().unwrap();
            let [x, y] = [0, 1].map(|axis| last[axis].as_u64().unwrap() as u32);
            let [along_u, along_v, gloss] = bumps.get_pixel(x, y).0;
            assert!(along_u.abs_diff(128) < 13 && along_v.abs_diff(128) < 13 && gloss > 0, "{kind}: {along_u} {along_v} {gloss}");
        }
        // The smoothness of the points: the middle table takes some of it away and gives none.
        let gloss = ground.vert_names.iter().position(|name| name == "Ground Gloss").map(|layer| &ground.arrays.vert_layers[layer]);
        let Some(Layer::ByteColor(gloss)) = gloss else { panic!("no smoothness") };
        assert!(gloss[..41 * 41].iter().all(|[near, with_middle, ..]| *near > 0 && with_middle <= near), "{id}");

        // The middle of the grid of 41 x 41 points is the origin.
        assert!(ground.arrays.positions[20 * 41 + 20].iter().all(|axis| axis.abs() < 1e-6));

        // Each point is on the ground of the game, and the last ring is on the smooth sphere with the rest of the body.
        let origin = three(&record["origin"]);
        let from_centre = |point: [f32; 3]| -> [f64; 3] { std::array::from_fn(|axis| f64::from(point[axis]) * 1000.0 + origin[axis]) };
        let rule = Ground::load(&p4k, &planet).unwrap();
        if let Some(game) = game_height {
            let found = rule.height(origin, 0.0);
            assert!((found - game).abs() < 0.5, "{found}, in the game {game}");
        }
        for index in [0, 7, 40, 20 * 41 + 20, 41 * 20, 41 * 41 - 1] {
            let place = from_centre(ground.arrays.positions[index]);
            let shown = length(place) - radius;
            assert!((shown - rule.height(place, area.step())).abs() < 0.01 || has_sea && shown < 1.0, "{id} {index}: {shown}");
        }
        let last = from_centre(*ground.arrays.positions.last().unwrap());
        assert!((length(last) - radius).abs() < 0.5);
        let nearest = body.arrays.positions.iter().map(|point| length(std::array::from_fn(|axis| f64::from(point[axis]) * 1000.0 - last[axis]))).fold(f64::MAX, f64::min);
        assert!(nearest < 0.5, "{id}: a gap of {nearest} m");
    }
}

#[test]
fn an_area_of_a_tech_v5_body_has_the_images_of_its_cells() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let planet = find_planet(&p4k, "nyx1").unwrap();
    let (area, _) = plan_area(&p4k, &planet, find_place(&p4k, &db, &planet, "31.113,135.527").unwrap(), 200.0, Some(5.0)).unwrap();
    let export = export_planet_area(&p4k, &db, &planet, &area, 0.0, None).unwrap();
    let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
    let path = area_scene_path(&planet, &area);
    let scene: serde_json::Value = serde_json::from_slice(file(&path)).unwrap();
    // The only body where the game has its extended light pass.
    assert_eq!(scene["planet"]["air"]["ground_fog"]["dims_sky"], true);
    let textures = &scene["planet"]["area"]["textures"];
    let image = |path: &serde_json::Value| image::load_from_memory(file(path.as_str().unwrap())).unwrap().into_rgb8();
    let [picture, bumps, cells] = [&textures["image"], &textures["bumps"], &textures["cells"]["image"]].map(image);
    assert_eq!(picture.dimensions(), bumps.dimensions());
    assert_eq!(textures["cells"]["size"], serde_json::json!([cells.width(), cells.height()]));
    // The cells have the images of the package and no others, or none outside the area.
    let mut numbers: Vec<u8> = cells.pixels().flat_map(|texel| [texel[0], texel[2]]).filter(|image| *image != 255).collect();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), textures["types"].as_array().unwrap().len());
    assert_eq!(numbers.last().map(|last| usize::from(*last) + 1), Some(numbers.len()));

    let blend = BlendFile::parse(file(&path.replace("scene.json", "scene.blend"))).unwrap();
    let ground = StoredMesh::read(&blend, "nyx1 Area").unwrap().mesh;
    assert_eq!(ground.vert_names, ["Ground Colour", "Ground Colour Close", "Ground Colour Middle", "Ground Colour Bare", "Ground Colour Stone", "Ground Colour Rock", "Ground Height"]);
    let layer = |name: &str| {
        let Layer::ByteColor(colors) = &ground.arrays.vert_layers[ground.vert_names.iter().position(|other| other == name).unwrap()] else { panic!("{name} is no colour") };
        &colors[..41 * 41]
    };
    // Bare rock shows at some points and not at others. Where there is no other ground around a point, it is the colour that one sees from far away.
    let (rock, far) = (layer("Ground Colour Rock"), layer("Ground Colour"));
    let shows: Vec<_> = rock.iter().zip(far).filter(|(rock, _)| rock[3] == 255).collect();
    assert!(rock.iter().any(|rock| rock[3] == 0) && !shows.is_empty(), "{} of {}", shows.len(), rock.len());
    assert!(shows.iter().all(|(rock, far)| rock[..3] == far[..3]));
}

#[test]
fn an_area_that_cannot_be_exported_says_why() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let moon = find_planet(&p4k, "stanton2b").unwrap();
    let centre = [1.0, 0.0, 0.0];
    let (large, cost) = plan_area(&p4k, &moon, centre, 100_000.0, Some(2.5)).unwrap();
    let error = export_planet_area(&p4k, &db, &moon, &large, 0.0, None).err().unwrap().to_string();
    assert!(error.contains(&cost.blocked.unwrap()) && error.contains("at most 16 million fit"), "{error}");
    let giant = find_planet(&p4k, "stanton2").unwrap();
    assert!(plan_area(&p4k, &giant, centre, 10_000.0, None).unwrap_err().to_string().contains("a gas giant has no ground"));
    let area = Area::new(&giant, centre, 10_000.0, 100.0).unwrap();
    assert!(export_planet_area(&p4k, &db, &giant, &area, 0.0, None).err().unwrap().to_string().contains("a gas giant has no ground"));
}

/// The middle of the captured forest of `planet_objects.rs`, on microTech. The area is small, so that it has few models.
#[test]
fn an_area_has_the_chosen_objects_and_their_models() {
    let Some((p4k, dcb)) = game_data() else { return };
    let db = Database::from_bytes(&dcb).unwrap();
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let (area, _) = plan_area(&p4k, &planet, find_place(&p4k, &db, &planet, "36.21,-146.98").unwrap(), 300.0, Some(5.0)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let plan = |choice| plan_objects(&p4k, &planet, &area, choice, &AtomicBool::new(false)).unwrap();
    let bare = export_planet_area(&p4k, &db, &planet, &area, 0.0, None).unwrap();

    let all = plan(ObjectChoice { rocks: true, trees: true, plants: true, ground_cover_width: Some(100.0) });
    let export = export_planet_area(&p4k, &db, &planet, &area, 0.0, Some((&all, root.path()))).unwrap();
    let file = |path: &str| &export.files.iter().find(|file| file.relative_path == path).unwrap_or_else(|| panic!("no {path}")).bytes;
    let mut paths: Vec<String> = export.files.iter().map(|file| file.relative_path.to_lowercase()).collect();
    paths.sort();
    assert!(paths.windows(2).all(|pair| pair[0] != pair[1]), "a file is there twice");

    let path = area_scene_path(&planet, &area);
    let folder = path.strip_suffix("scene.json").unwrap();
    let scene: serde_json::Value = serde_json::from_slice(file(&path)).unwrap();
    let record = &scene["planet"]["objects"];
    let models_file = record["models_file"].as_str().unwrap();
    assert!(models_file.starts_with(folder) && !file(models_file).is_empty(), "{models_file}");
    assert_eq!(record["ground_cover_width"], 100.0);
    let models = record["models"].as_array().unwrap();
    let placed: u64 = models.iter().map(|model| model["objects"].as_u64().unwrap()).sum();
    assert!(placed > 0 && placed == all.count().objects, "{placed}");

    // Each texture of the objects is as large as that of the game: the cut of the leaves is in them (WOR-5028).
    let mut compared = 0;
    for texture in &export.files {
        let Some((stem, _)) = texture.relative_path.strip_suffix(".png").and_then(|path| path.rsplit_once("_TEX")) else { continue };
        let Ok(source) = p4k.read_file(&format!("{}.dds", stem.replace('/', "\\"))) else { continue };
        let png = image::ImageReader::with_format(std::io::Cursor::new(&texture.bytes), image::ImageFormat::Png);
        let game = DdsFile::headers_only(&source).unwrap().dimensions(0);
        assert_eq!(png.into_dimensions().unwrap(), game, "{}", texture.relative_path);
        compared += 1;
    }
    assert!(compared > 0, "no texture of the objects was compared");

    // Each kind that is there is an object of the scene, with one point for each of its objects.
    let blend = BlendFile::parse(file(&format!("{folder}scene.blend"))).unwrap();
    for (kind, count) in record["kinds"].as_object().unwrap() {
        let name = format!("stanton4 {kind}");
        let object = blend.ids(b"OB").find(|object| object.id_name() == name);
        let points = object.map_or(0, |object| {
            let mesh = blend.block(ptr_at(object.data, layout("Object").offset("data"))).unwrap();
            i32_at(mesh.data, layout("Mesh").offset("totvert"))
        });
        assert_eq!(i64::from(points), count.as_i64().unwrap(), "{name}");
    }

    // With no switch the package has nothing of this, and the rest is the same.
    let bare_scene: serde_json::Value = serde_json::from_slice(&bare.files.iter().find(|file| file.relative_path == path).unwrap().bytes).unwrap();
    assert!(bare_scene["planet"].get("objects").is_none() && bare.files.iter().all(|file| !file.relative_path.contains("models_LOD")));
    let mut without = scene.clone();
    without["planet"].as_object_mut().unwrap().remove("objects");
    assert_eq!(without, bare_scene);

    let other = Area::new(&planet, [1.0, 0.0, 0.0], 300.0, 5.0).unwrap();
    let error = export_planet_area(&p4k, &db, &planet, &other, 0.0, Some((&all, root.path()))).err().unwrap().to_string();
    assert!(error.contains("another area"), "{error}");
}
