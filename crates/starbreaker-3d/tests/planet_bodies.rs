//! LIVE test of the planet reader (`starbreaker_3d::planet`) over every body in
//! the game data. The ids are test subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips
//! when it is absent.

use starbreaker_3d::planet::{Body, BodyKind, Planet, PlanetTech, all_planets, find_planet, planet_tree};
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
        ids(&planets, |planet| planet.ocean.as_ref().is_some_and(|ocean| ocean.frozen)),
        ["pyro6", "stanton2c", "stanton4", "stanton4c"],
    );
    assert_eq!(ids(&planets, |planet| planet.cloud_layer.is_none() && planet.volume_clouds.is_none()).len(), 18);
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
