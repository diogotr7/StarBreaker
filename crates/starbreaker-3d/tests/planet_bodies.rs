//! LIVE test of the planet reader (`starbreaker_3d::planet`) over every body in
//! the game data. The ids are test subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips
//! when it is absent.

use starbreaker_3d::planet::{Body, BodyKind, ColorTable, Planet, PlanetTech, all_planets, far_colors, find_planet, find_player, middle_colors, planet_tree};
use starbreaker_datacore::database::Database;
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

fn ids(planets: &[Planet], wanted: impl Fn(&Planet) -> bool) -> Vec<&str> {
    planets.iter().filter(|planet| wanted(planet)).map(|planet| planet.id.as_str()).collect()
}

#[test]
fn every_body_reads() {
    let Some(p4k) = p4k() else { return };
    let (planets, broken): (Vec<_>, Vec<_>) = all_planets(&p4k).into_iter().map(|entry| entry.planet).partition(Result::is_ok);
    assert!(broken.is_empty(), "{broken:#?}");
    let planets: Vec<Planet> = planets.into_iter().map(Result::unwrap).collect();

    assert_eq!(ids(&planets, |_| true), [
        "ellis3", "nyx1",
        "pyro1", "pyro2", "pyro3", "pyro4", "pyro5", "pyro5a", "pyro5b", "pyro5c", "pyro5d", "pyro5e", "pyro5f", "pyro6",
        "stanton1", "stanton1a", "stanton1b", "stanton1c", "stanton1d", "stanton2", "stanton2a", "stanton2b", "stanton2c",
        "stanton3", "stanton3a", "stanton3b", "stanton4", "stanton4a", "stanton4b", "stanton4c",
    ]);
    assert_eq!(ids(&planets, |planet| planet.tech == PlanetTech::V5), ["nyx1"]);
    assert_eq!(ids(&planets, |planet| planet.gas_giant), ["pyro5", "stanton2"]);
    assert_eq!(ids(&planets, |planet| planet.ocean.is_some()).len(), 13);
    assert_eq!(
        ids(&planets, |planet| planet.atmosphere.solar_irradiance),
        ["pyro1", "pyro4", "pyro5", "pyro5d", "pyro5e", "pyro5f", "stanton2", "stanton3"],
    );
    assert_eq!(
        ids(&planets, |planet| planet.atmosphere.new_multiscatter),
        ["nyx1", "pyro1", "pyro2", "pyro3", "pyro4", "pyro5e", "stanton1", "stanton1b", "stanton3", "stanton4"],
    );
    // The soft edge of the day on a surface (WOR-5082).
    let sun_radius = |wanted: f32| ids(&planets, |planet| planet.atmosphere.shading.sun_radius == wanted);
    assert_eq!(sun_radius(1.0), ["ellis3", "pyro3", "stanton2a", "stanton3b", "stanton4"]);
    assert_eq!([sun_radius(0.15), sun_radius(0.1)], [["stanton1b"], ["pyro2"]]);
    assert_eq!(sun_radius(0.05).len(), planets.len() - 7);
    // The ground that you see is over the ground of the air, or as good as at it.
    assert_eq!(ids(&planets, |planet| planet.ocean_offset > 0.0), ["pyro5d"]);
    assert!(planets.iter().all(|planet| planet.ocean_offset <= 0.25));
    // `ViewScale` of GPU frames of the game: 6360 km divided by the radius of the ground of the air (WOR-4743).
    for (id, view_scale) in [("stanton2b", 21_586.103_5), ("stanton4", 6360.0)] {
        let planet = planets.iter().find(|planet| planet.id == id).unwrap();
        assert!((6360e6 / planet.air_radius() - view_scale).abs() < 1e-3, "{id}");
    }
    // The glow around the sun: the first number of `SunDiscPhaseConstants` in GPU frames, with the height of the camera in the game's
    // planet of 6360 km (WOR-4743, WOR-4761, WOR-4968, WOR-4973, WOR-5036).
    for (id, height, constant) in [
        ("stanton4", 0.876, 4.301_029_91e-5), ("stanton4", 3.171, 3.229_619_69e-5), ("stanton4", 11.127, 1.196_801_26e-5), ("stanton4", 31.809, 9.059_652_94e-7),
        ("stanton2b", 41.007, 2.828_296_6e-6), ("nyx1", 11.080, 3.341_102_91e-6),
    ] {
        let planet = planets.iter().find(|planet| planet.id == id).unwrap();
        let halo = &planet.atmosphere.sun_halo;
        let [amount, g, scale] = [halo.intensity, halo.g, halo.height_scale].map(f64::from);
        let phase = 3.0 / (8.0 * std::f64::consts::PI) * (1.0 - g * g) / (2.0 + g * g);
        let found = amount * (-height / (scale * 6360e3 / planet.air_radius())).exp() * phase;
        assert!((found / constant - 1.0).abs() < 1e-3, "{id} at {height}: {found}, in the game {constant}, {halo:?}");
    }
    assert!(planets.iter().all(|planet| planet.atmosphere.sun_halo.intensity > 0.0));
    assert_eq!(
        ids(&planets, |planet| planet.ocean.as_ref().is_some_and(|ocean| ocean.frozen)),
        ["pyro6", "stanton2c", "stanton4", "stanton4c"],
    );
    assert_eq!(ids(&planets, |planet| planet.cloud_layer.is_none() && planet.volume_clouds.is_none()).len(), 18);
    let clouds = |rule: fn(&starbreaker_3d::planet::VolumeClouds) -> bool| ids(&planets, |planet| planet.volume_clouds.as_ref().is_some_and(rule));
    assert_eq!(clouds(|_| true).len(), 12);
    assert_eq!(clouds(|clouds| !clouds.dynamic), ["ellis3", "pyro2", "pyro5", "stanton2"]);
    assert_eq!(clouds(|clouds| clouds.moves()), clouds(|clouds| clouds.dynamic), "the wind moves the clouds that change");
    let in_fog = ["nyx1", "pyro1", "pyro3", "pyro4", "pyro5a", "pyro5b", "pyro5d", "pyro5e", "pyro5f", "pyro6", "stanton1", "stanton1b", "stanton2b", "stanton3", "stanton4"];
    assert_eq!(ids(&planets, |planet| planet.ground_fog.is_some()), in_fog);
    assert_eq!(ids(&planets, |planet| planet.atmosphere.extended_light_pass), ["nyx1"]);
    assert_eq!(ids(&planets, |planet| planet.ground_fog.as_ref().is_some_and(|fog| fog.dissipation.scale != 0.0)), ["nyx1"]);
    for planet in &planets {
        // The far pass of a gas giant reads both images.
        let clouds = planet.volume_clouds.as_ref();
        assert!(!planet.gas_giant || clouds.is_some_and(|clouds| clouds.tint_gradient.is_some()), "{}", planet.id);
        for table in [&planet.near_colors, &planet.bedrock_colors] {
            let sizes: Vec<usize> = table.mips.iter().map(|mip| mip.size).collect();
            assert_eq!(sizes, [128, 64, 32, 16, 8, 4, 2], "{}", planet.id);
        }
    }

    // One body by id equals its entry in the list.
    let daymar = find_planet(&p4k, "Stanton2B").unwrap();
    assert_eq!(daymar.radius, 295_000.0);
    assert!(daymar.surface.climate_map.ends_with("stanton2b_global_clim.dds"), "{}", daymar.surface.climate_map);
    assert_eq!(planets.iter().find(|planet| planet.id == "stanton2b"), Some(&daymar));
}

#[test]
fn the_far_colors_are_those_of_the_game() {
    let Some(p4k) = p4k() else { return };
    let checksums = |table: &ColorTable| table.mips.iter().map(|mip| crc32fast::hash(mip.texels.as_flattened())).collect::<Vec<_>>();
    let colors = |table: &ColorTable| table.mips.iter().flat_map(|mip| &mip.texels).map(|[red, green, blue, _]| [*red, *green, *blue]).collect::<Vec<_>>();
    let mut changed = Vec::new();
    for planet in all_planets(&p4k).into_iter().map(|entry| entry.planet.unwrap()) {
        let far = far_colors(&p4k, &planet).unwrap();
        let middle = middle_colors(&p4k, &planet).unwrap();
        // The CRC-32 of each mip of the table in a GPU frame of the game (WOR-4645), all four channels.
        match planet.id.as_str() {
            "stanton4" => {
                // Snow: 248, 254, 254 in the near table.
                assert_eq!(far.mips[0].texels[10 * 128 + 39], [175, 175, 175, 165]);
                assert_eq!(checksums(&far), [0x5dac_2e42, 0x4ca9_d644, 0xbcb3_f500, 0x3a97_912b, 0x02dd_5e99, 0x3193_3ca2, 0x791e_17a0]);
                // The frame of WOR-4743.
                assert_eq!(checksums(&middle), [0xe7d6_3c52, 0x8f7a_5783, 0x86dd_b3aa, 0xb81c_505d, 0x3af3_1f60, 0x61bd_a4bc, 0x49aa_ebd4]);
            }
            "stanton2b" => {
                assert_eq!(checksums(&far), [0xcc83_d3ab, 0x866e_3c44, 0xba9a_0ccc, 0xa257_fdd4, 0x61a7_fbf8, 0xd559_bc99, 0xc689_c1c2]);
                assert_eq!(checksums(&middle), checksums(&far));
            }
            _ => {}
        }
        // A body whose object presets have no colour keeps its near table with the mips of the file.
        let covered = far.mips[0].texels.iter().any(|[.., cover]| *cover > 0);
        assert_eq!(colors(&far) != colors(&planet.near_colors), covered, "{}", planet.id);
        if covered {
            changed.push(planet.id);
        }
    }
    assert_eq!(changed, ["ellis3", "pyro5c", "pyro6", "stanton1", "stanton3b", "stanton4"]);
}

/// Every line is `<depth> <id> <name> <kind>`.
fn lines(bodies: &[Body], depth: usize, out: &mut Vec<String>) {
    for body in bodies {
        let kind = body.kind.map_or_else(|| "-".to_owned(), |kind| kind.to_string());
        out.push(format!("{depth} {} {} {kind}", body.id, body.name));
        // A star has no planet data and everything else has.
        assert_eq!(body.planet.is_none(), body.kind == Some(BodyKind::Star), "{}", body.id);
        assert!(body.planet.as_ref().is_none_or(Result::is_ok), "{:?}", body.planet);
        lines(&body.children, depth + 1, out);
    }
}

#[test]
fn the_tree_has_every_sun_and_every_body_once() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    let systems = planet_tree(&p4k, &Database::from_bytes(&dcb).unwrap()).unwrap();
    let mut found = Vec::new();
    for system in &systems {
        found.push(system.id.clone());
        lines(&system.bodies, 1, &mut found);
    }
    assert_eq!(found, [
        // No system file places it and nothing leads from its container to a record.
        "ellis", "1 ellis3 ellis3 -",
        "nyx", "1 nyxstar Nyx star", "2 nyx1 Nyx I planet",
        "pyro", "1 pyrostar Pyro star",
        "2 pyro1 Pyro I planet", "2 pyro2 Monox planet", "2 pyro3 Bloom planet", "2 pyro5 Pyro V planet",
        // The game calls it a planet; it goes around Pyro V.
        "3 pyro4 Pyro IV planet",
        "3 pyro5a Ignis moon", "3 pyro5b Vatra moon", "3 pyro5c Adir moon",
        "3 pyro5d Fairo moon", "3 pyro5e Fuego moon", "3 pyro5f Vuur moon",
        "2 pyro6 Terminus planet",
        "stanton", "1 stantonstar Stanton star",
        "2 stanton1 Hurston planet",
        "3 stanton1a Arial moon", "3 stanton1b Aberdeen moon", "3 stanton1c Magda moon", "3 stanton1d Ita moon",
        "2 stanton2 Crusader planet", "3 stanton2a Cellin moon", "3 stanton2b Daymar moon", "3 stanton2c Yela moon",
        "2 stanton3 ArcCorp planet", "3 stanton3a Lyria moon", "3 stanton3b Wala moon",
        "2 stanton4 microTech planet", "3 stanton4a Calliope moon", "3 stanton4b Clio moon", "3 stanton4c Euterpe moon",
    ]);
    let unplaced: Vec<&str> = systems.iter().flat_map(|system| &system.bodies).filter(|body| !body.placed).map(|body| body.id.as_str()).collect();
    assert_eq!(unplaced, ["ellis3"]);
}

/// The positions are from the captures of the game that say the latitude and longitude too.
#[test]
fn a_position_of_the_game_is_its_place_on_the_body() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    let start = std::time::Instant::now();
    let systems = planet_tree(&p4k, &Database::from_bytes(&dcb).unwrap()).unwrap();
    eprintln!("tree: {:?}", start.elapsed());
    let check = |open: &str, text: &str, body: &str, latitude: f64, longitude: f64, off: f64| {
        let found = find_player(&systems, open, text).unwrap();
        assert_eq!(found.body, body);
        assert!((found.latitude - latitude).abs() < off && (found.longitude - longitude).abs() < off, "{found:?}");
    };
    // The game shows Nyx I while the user has microTech open.
    check("stanton4", "Zone: nyx1 Pos: -611.9963km 600.8405km 517.6280km", "nyx1", 31.113, 135.527, 0.0006);
    check("stanton4", "-509332.59 -857421.76 -78160.95 m", "stanton4", -4.4813, -120.7115, 0.00006);
    check("nyx1", "Zone: OOC_Stanton_4_Microtech Pos: -509332.59m -857421.76m -78160.95m", "stanton4", -4.4813, -120.7115, 0.00006);
    // In the system file, so not near the ground.
    assert!(find_player(&systems, "stanton4", "22462085.252km 37185744.964km 0km").is_err());
}
