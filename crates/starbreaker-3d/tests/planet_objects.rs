//! LIVE test of where the trees, the rocks and the ground cover of a planet stand (`starbreaker_3d::planet::ObjectRules`):
//! the objects of a frame of the game are there. The ids and the place are test subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use std::collections::HashMap;

use glam::{DVec3, Quat};
use starbreaker_3d::planet::{Area, Ground, ObjectKind, ObjectRules, PlacedObjects, find_planet};
use starbreaker_p4k::MappedP4k;

const TREES_AND_ROCKS: &str = include_str!("fixtures/planet_objects_microtech_forest.tsv");
const GROUND_COVER: &str = include_str!("fixtures/planet_ground_cover_microtech_forest.tsv");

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

struct Captured {
    geometry: &'static str,
    position: DVec3,
    rotation: Quat,
    size: f32,
}

fn captured(table: &'static str) -> Vec<Captured> {
    table.lines().filter(|line| !line.starts_with('#')).skip(1)
        .map(|line| {
            let mut columns = line.split('\t');
            let geometry = columns.next().unwrap();
            let numbers: Vec<f64> = columns.map(|number| number.parse().unwrap()).collect();
            let [x, y, z, qx, qy, qz, qw, size] = numbers[..] else { panic!("{line}") };
            Captured { geometry, position: DVec3::new(x, y, z), rotation: Quat::from_array([qx, qy, qz, qw].map(|part| part as f32)).normalize(), size: size as f32 }
        })
        .collect()
}

/// The frame was recorded in the middle of a cell on microTech, and the objects are up to 3 km away.
#[test]
fn the_trees_and_rocks_of_a_forest_are_where_the_game_has_them() {
    compare(TREES_AND_ROCKS, ObjectRules::place, ObjectRules::count);
}

/// The same frame. This layer is only near the camera.
#[test]
fn the_ground_cover_of_a_forest_is_where_the_game_has_it() {
    compare(GROUND_COVER, ObjectRules::place_ground_cover, ObjectRules::count_ground_cover);
}

fn compare(
    table: &'static str, place: fn(&ObjectRules, &Ground, &Area) -> PlacedObjects, count: fn(&ObjectRules, &Ground, &Area) -> HashMap<ObjectKind, u64>,
) {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
    let captured = captured(table);
    let centre = captured.iter().map(|object| object.position).sum::<DVec3>().normalize();
    let radius = f64::from(planet.radius);
    let farthest = captured.iter().map(|object| object.position.normalize().angle_between(centre) * radius).fold(0.0, f64::max);
    let area = Area::new(&planet, centre.to_array(), 2.0 * farthest + 20.0, 100.0).unwrap();
    let placed = place(&rules, &ground, &area);

    for object in &captured {
        let geometry = |model: u32| placed.models[model as usize].geometry.to_ascii_lowercase();
        let found = placed.objects.iter()
            .filter(|found| found.position.distance(object.position) < 0.5 && geometry(found.model).ends_with(object.geometry))
            .min_by(|a, b| a.position.distance(object.position).total_cmp(&b.position.distance(object.position)))
            .unwrap_or_else(|| panic!("no {} at {}", object.geometry, object.position));
        // The height has steps of 1/16 m, and the capture is up to 0.033 m from the numbers of the program.
        assert!(found.position.distance(object.position) < 0.04, "{} at {}: {}", object.geometry, object.position, found.position);
        let turn = found.rotation.angle_between(object.rotation).to_degrees();
        assert!(turn < 0.3 && (found.size - object.size).abs() < 1e-3, "{} at {}: {turn} degrees, size {} and {}", object.geometry, object.position, found.size, object.size);
    }

    let counts = count(&rules, &ground, &area);
    println!("{} models, {counts:?}", placed.models.len());
    for kind in ObjectKind::ALL {
        assert_eq!(counts.get(&kind).copied().unwrap_or(0), placed.objects.iter().filter(|object| object.kind == kind).count() as u64, "{kind:?}");
    }
    assert!(placed.objects.iter().all(|object| area_holds(&area, object.position)));
    assert!(placed.models.iter().enumerate().all(|(model, _)| placed.objects.iter().any(|object| object.model == model as u32)));
}

/// The corners of the grid are the farthest points of the area.
fn area_holds(area: &Area, position: DVec3) -> bool {
    let corner = DVec3::from(area.direction(0, 0));
    let centre = DVec3::from(area.direction(area.side() / 2, area.side() / 2));
    position.normalize().angle_between(centre) <= corner.angle_between(centre) * 1.05
}

/// Every body with ground of this kind has presets, lists and areas that the rule can read.
#[test]
#[ignore = "reads the tiles of 25 bodies; run it after a game patch"]
fn the_rules_of_every_body_with_ground_can_be_read() {
    let Some(p4k) = p4k() else { return };
    for id in [
        "pyro1", "pyro2", "pyro3", "pyro4", "pyro5a", "pyro5b", "pyro5c", "pyro5d", "pyro5e", "pyro5f", "pyro6", "stanton1", "stanton1a", "stanton1b",
        "stanton1c", "stanton1d", "stanton2a", "stanton2b", "stanton2c", "stanton3a", "stanton3b", "stanton4", "stanton4a", "stanton4b", "stanton4c",
    ] {
        let planet = find_planet(&p4k, id).unwrap();
        let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
        // A side of a face, the middle of one and a pole.
        let counts = [[1.0, 0.6, 0.3], [0.0, -1.0, 0.1], [0.0, 0.0, 1.0]].map(|centre| rules.count(&ground, &Area::new(&planet, centre, 3000.0, 100.0).unwrap()));
        let covers = [[1.0, 0.6, 0.3], [0.0, -1.0, 0.1], [0.0, 0.0, 1.0]]
            .map(|centre| rules.count_ground_cover(&ground, &Area::new(&planet, centre, 1000.0, 100.0).unwrap()));
        println!("{id}: {counts:?}, ground cover {covers:?}");
    }
}
