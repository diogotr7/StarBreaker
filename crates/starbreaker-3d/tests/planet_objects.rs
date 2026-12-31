//! LIVE test of where the trees, the rocks and the ground cover of a planet stand (`starbreaker_3d::planet::ObjectRules`):
//! the objects of a frame of the game are there with their own numbers, and rocks have the climate and the cover that they have in the game.
//! The ids and the place are test subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use glam::{DVec3, Quat};
use starbreaker_3d::planet::{
    Area, Ground, ObjectChoice, ObjectCount, ObjectKind, ObjectRules, PlacedObjects, find_planet, plan_objects,
};
use starbreaker_3d::resolve_material;
use starbreaker_common::archive_path::datacore_path_to_p4k;
use starbreaker_p4k::MappedP4k;

const TREES_AND_ROCKS: &str = include_str!("fixtures/planet_objects_microtech_forest.tsv");
const GROUND_COVER: &str = include_str!("fixtures/planet_ground_cover_microtech_forest.tsv");
const GROUND_COVER_ON_SNOW: &str = include_str!("fixtures/planet_ground_cover_microtech_snow.tsv");
const CLIMATE: &str = include_str!("fixtures/planet_object_climate_microtech.tsv");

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
    number: u8,
}

fn captured(table: &'static str) -> Vec<Captured> {
    table.lines().filter(|line| !line.starts_with('#')).skip(1)
        .map(|line| {
            let mut columns = line.split('\t');
            let geometry = columns.next().unwrap();
            let numbers: Vec<f64> = columns.map(|number| number.parse().unwrap()).collect();
            let [x, y, z, qx, qy, qz, qw, size, number] = numbers[..] else { panic!("{line}") };
            Captured {
                geometry,
                position: DVec3::new(x, y, z),
                rotation: Quat::from_array([qx, qy, qz, qw].map(|part| part as f32)).normalize(),
                size: size as f32,
                number: number as u8,
            }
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

/// Another frame, on a steep slope on another face of the cube. In many cells the bend of the ground is close to its limit.
#[test]
fn the_ground_cover_of_a_steep_slope_is_where_the_game_has_it() {
    compare(GROUND_COVER_ON_SNOW, ObjectRules::place_ground_cover, ObjectRules::count_ground_cover);
}

/// The climate of a rock is that of the point that spawned it, bit for bit. It decides the colours and the cover.
#[test]
fn a_rock_has_the_climate_and_the_cover_of_the_game() {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
    let rows: Vec<Vec<&str>> = CLIMATE.lines().filter(|line| !line.starts_with('#')).skip(1).map(|line| line.split('\t').collect()).collect();
    let number = |text: &str| text.parse::<f64>().unwrap();
    let position = |row: &[&str]| DVec3::new(number(row[2]), number(row[3]), number(row[4]));
    // Slope limit and falloff of the groups in the buffer of the frames: sand and soil, then snow.
    let covers: [&[(f32, f32)]; 2] = [&[(0.9, 0.1), (0.75, 0.2)], &[(0.2, 0.001)]];
    for (place, covers) in ["0", "1"].into_iter().zip(covers) {
        let rows: Vec<_> = rows.iter().filter(|row| row[0] == place).collect();
        let centre = rows.iter().map(|row| position(row)).sum::<DVec3>().normalize();
        let farthest = rows.iter().map(|row| position(row).normalize().angle_between(centre) * f64::from(planet.radius)).fold(0.0, f64::max);
        let area = Area::new(&planet, centre.to_array(), 2.0 * farthest + 20.0, 100.0).unwrap();
        let layers = [rules.place(&ground, &area), rules.place_ground_cover(&ground, &area)];
        let mut seen = Vec::new();
        for row in &rows {
            let found = layers.iter().flat_map(|placed| placed.objects.iter().map(move |object| (placed, object)))
                .filter(|(placed, object)| placed.models[object.model as usize].geometry.to_ascii_lowercase().ends_with(row[1]))
                .min_by(|(_, a), (_, b)| a.position.distance(position(row)).total_cmp(&b.position.distance(position(row))));
            let (placed, object) = found.unwrap_or_else(|| panic!("no {row:?}"));
            assert!(object.position.distance(position(row)) < 0.3, "{row:?}: {}", object.position);
            assert_eq!(object.climate().unwrap().map(f64::from), [number(row[5]), number(row[6])], "{row:?}");

            let look = placed.soils[&object.climate().unwrap()];
            let cover = look.cover.unwrap();
            let model = &placed.models[object.model as usize];
            let material = model.cover.as_deref().unwrap();
            assert!(covers.contains(&(cover.slope_limit, cover.falloff)), "{row:?}: {cover:?}");
            // Snow has a colour of its own.
            let color = if place == "0" { [look.ground[0], look.ground[1], look.ground[2]] } else { [0.8; 3] };
            assert_eq!((cover.color, cover.smoothness, cover.faces_up), (color, 0.2, true), "{row:?}");
            assert!(p4k.entry_case_insensitive(material).is_some(), "{material}");
            // Some of these files name their material from the root (`/Objects/...`).
            let path = datacore_path_to_p4k(&model.geometry);
            let file = p4k.read_file(&p4k.entry_case_insensitive(&path).unwrap().name).unwrap();
            assert!(resolve_material(&p4k, model.material.as_deref().unwrap_or_default(), &path, Some(&file)).is_some(), "{} has no material", model.geometry);
            seen.push((cover.slope_limit, cover.falloff));
        }
        assert!(covers.iter().all(|cover| seen.contains(cover)), "{place}: {seen:?}");
    }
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
        assert_eq!(found.number(), Some(object.number), "{} at {}", object.geometry, object.position);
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

/// The limit counts both layers. The widths that it gives fit, and 10 m more do not.
#[test]
fn a_plan_has_both_layers_and_says_what_fits() {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let centre = captured(TREES_AND_ROCKS).iter().map(|object| object.position).sum::<DVec3>().normalize().to_array();
    let area = |width: f64| Area::new(&planet, centre, width, 100.0).unwrap();
    let all = ObjectChoice { rocks: true, trees: true, plants: true, ground_cover_width: None };
    let plan = |width: f64, choice: ObjectChoice| -> ObjectCount { plan_objects(&p4k, &planet, &area(width), choice, &AtomicBool::new(false)).unwrap().count().clone() };

    let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
    let (large, cover) = (rules.count(&ground, &area(2000.0)), rules.count_ground_cover(&ground, &area(500.0)));
    let small = plan(2000.0, ObjectChoice { ground_cover_width: Some(500.0), ..all });
    assert_eq!((small.objects, &small.blocked), (large.values().chain(cover.values()).sum::<u64>(), &None));
    let trees = plan(2000.0, ObjectChoice { trees: true, ground_cover_width: Some(0.0), ..Default::default() });
    assert_eq!((trees.objects, trees.kinds.len()), (large[&ObjectKind::Tree], 1));
    let rocks = plan(2000.0, ObjectChoice { rocks: true, ground_cover_width: Some(0.0), ..Default::default() });
    let each = |count: &ObjectCount| count.memory as f64 / count.objects as f64;
    assert!(each(&trees) < each(&small) && each(&small) < each(&rocks), "a rock needs more memory than a tree");

    let stopped = plan_objects(&p4k, &planet, &area(12_000.0), all, &AtomicBool::new(true)).err().unwrap().to_string();
    assert!(stopped.contains("was stopped"), "{stopped}");

    let start = std::time::Instant::now();
    let many = plan(12_000.0, all);
    println!("{many:?} in {:.1?}", start.elapsed());
    let (width, cover_width) = (many.largest_width.unwrap(), many.largest_ground_cover_width.unwrap());
    assert!(many.blocked.is_some() && width < 12_000.0 && cover_width < 12_000.0);
    let blocked = |width: f64, cover: Option<f64>| plan(width, ObjectChoice { ground_cover_width: cover, ..all }).blocked.is_some();
    assert_eq!([blocked(width, None), blocked(width + 10.0, None)], [false, true]);
    assert_eq!([blocked(12_000.0, Some(cover_width)), blocked(12_000.0, Some(cover_width + 10.0))], [false, true]);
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
