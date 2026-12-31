//! LIVE test of the ground near the surface (`starbreaker_3d::planet::Ground`). The system files give the place of
//! every outpost, wreck and cave. Those stand on the ground, so their distance from the centre of the body is the
//! height that the rule must give. The ids are test subjects, never production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use quick_xml::Reader;
use quick_xml::events::Event;
use starbreaker_3d::planet::{Area, Ground, Planet, find_planet, named_places, plan_area};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::{MappedP4k, P4kArchive};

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

/// Name and position of every object that the container of the body places.
fn objects(p4k: &MappedP4k, planet: &Planet) -> Vec<(String, [f64; 3])> {
    let container = p4k.read_file(&planet.container).unwrap();
    let archive = P4kArchive::from_bytes(&container).unwrap();
    let list = archive.read(archive.entry_case_insensitive(&format!("{}.xml", planet.id)).unwrap()).unwrap();
    let mut reader = Reader::from_str(std::str::from_utf8(&list).unwrap());
    let mut found = Vec::new();
    loop {
        let element = match reader.read_event().unwrap() {
            Event::Start(element) | Event::Empty(element) => element,
            Event::Eof => return found,
            _ => continue,
        };
        let text = |name: &str| element.try_get_attribute(name).unwrap().map(|value| String::from_utf8_lossy(value.value.as_ref().as_ref()).into_owned());
        if element.name().as_ref() != "Child" {
            continue;
        }
        let Some(position) = text("pos") else { continue };
        let position: Vec<f64> = position.split(',').map(|axis| axis.trim().parse().unwrap()).collect();
        found.push((text("entityName").unwrap_or_default(), position.try_into().unwrap()));
    }
}

fn length(position: [f64; 3]) -> f64 {
    position.iter().map(|axis| axis * axis).sum::<f64>().sqrt()
}

/// How far the objects of a body are from the ground of the rule, in metres, smallest first.
///
/// What is more than 6 km from the radius of the body is left out: no ground of these bodies gets there, so it is in
/// orbit or under the ground.
fn errors(p4k: &MappedP4k, id: &str) -> Vec<f64> {
    let planet = find_planet(p4k, id).unwrap();
    let ground = Ground::load(p4k, &planet).unwrap();
    let mut errors: Vec<f64> = objects(p4k, &planet).into_iter()
        .map(|(_, position)| (position, length(position) - f64::from(planet.radius)))
        .filter(|(_, above)| above.abs() < 6000.0)
        .map(|(position, above)| (above - ground.height(position, 0.0)).abs())
        .collect();
    errors.sort_by(f64::total_cmp);
    let within = |limit: f64| 100 * errors.iter().filter(|error| **error < limit).count() / errors.len();
    println!("{id}: {} objects, median {:.3} m, within 0.1 m {}%, within 2 m {}%", errors.len(), errors[errors.len() / 2], within(0.1), within(2.0));
    errors
}

/// Daymar moves its tiles in 2D and microTech does not.
#[test]
fn outposts_stand_on_the_ground_of_daymar_and_microtech() {
    let Some(p4k) = p4k() else { return };
    for (id, count) in [("stanton2b", 100), ("stanton4", 80)] {
        let errors = errors(&p4k, id);
        assert!(errors.len() > count, "{id}: only {} objects", errors.len());
        assert!(errors[errors.len() / 2] < 0.1, "{id}: median {} m", errors[errors.len() / 2]);
    }
}

/// The other bodies with the rule and with objects. Pyro I is not one of them: half of its objects are the pillars of a
/// transit line, which stand off the ground.
#[test]
#[ignore = "reads the tiles of 22 more bodies; run it after a game patch"]
fn outposts_stand_on_the_ground_of_every_other_body() {
    let Some(p4k) = p4k() else { return };
    for id in [
        "pyro2", "pyro3", "pyro4", "pyro5a", "pyro5b", "pyro5c", "pyro5d", "pyro5e", "pyro5f", "pyro6", "stanton1", "stanton1a",
        "stanton1b", "stanton1c", "stanton1d", "stanton2a", "stanton2c", "stanton3a", "stanton3b", "stanton4a", "stanton4b", "stanton4c",
    ] {
        let errors = errors(&p4k, id);
        assert!(errors[errors.len() / 2] < 0.1, "{id}: median {} m", errors[errors.len() / 2]);
    }
}

#[test]
fn the_named_places_of_daymar_are_on_the_ground() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let planet = find_planet(&p4k, "stanton2b").unwrap();
    let places = named_places(&p4k, &db, &planet).unwrap();
    for place in &places {
        println!("{} ({}): {:.0} m", place.name, place.entity, length(place.position) - f64::from(planet.radius));
    }
    assert!(places.iter().any(|place| place.name == "Shubin Mining Facility SCD-1"));
    // Two platforms 12 km over the ground have a star map record too.
    assert!(!places.iter().any(|place| place.entity.contains("orbital_001")));
    assert!(places.iter().all(|place| !place.name.is_empty() && (length(place.position) - f64::from(planet.radius)).abs() < 6000.0));
}

/// 3 km around a place, at the finest detail and at a coarse step.
#[test]
fn an_area_of_daymar_has_heights_colours_and_a_cost() {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton2b").unwrap();
    let ground = Ground::load(&p4k, &planet).unwrap();
    let centre = objects(&p4k, &planet).into_iter().map(|(_, position)| position)
        .find(|position| (length(*position) - f64::from(planet.radius)).abs() < 6000.0).unwrap();
    let (area, cost) = plan_area(&p4k, &planet, centre, 3000.0, None).unwrap();
    assert!((1.5..2.5).contains(&cost.finest_step) && area.step() <= cost.finest_step && cost.blocked.is_none(), "{cost:?}");

    let [fine, coarse] = [8.0, 128.0].map(|step| Area::new(&planet, centre, 3072.0, step).unwrap());
    let [fine_heights, coarse_heights] = [&fine, &coarse].map(|area| ground.heights(area));
    assert_eq!((fine_heights.len() as u64, coarse_heights.len() as u64), (fine.points(), coarse.points()));
    assert_eq!(f64::from(coarse_heights[7]), f64::from(ground.height(coarse.direction(7, 0), 128.0) as f32));

    // A coarse point is the average of the fine ones around it, so it is closer to that than a point that was picked.
    let side = fine.side() as usize;
    let (mut averaged, mut picked) = (0.0, 0.0);
    for row in 1..24_usize {
        for column in 1..24_usize {
            let around = (0..=16).flat_map(|down| (0..=16).map(move |right| (row * 16 + down - 8) * side + column * 16 + right - 8));
            let average = around.map(|point| f64::from(fine_heights[point])).sum::<f64>() / (17.0 * 17.0);
            averaged += (f64::from(coarse_heights[row * coarse.side() as usize + column]) - average).powi(2);
            picked += (f64::from(fine_heights[row * 16 * side + column * 16]) - average).powi(2);
        }
    }
    println!("rms to the average of the ground: coarse step {:.2} m, picked points {:.2} m", (averaged / 529.0).sqrt(), (picked / 529.0).sqrt());
    assert!(averaged < picked, "{averaged} {picked}");

    let colors = ground.colors(&coarse);
    assert_eq!(colors.len() as u64, coarse.points());
    assert!(colors.iter().flatten().all(|channel| (0.0..=1.0).contains(channel)) && colors.iter().any(|color| color != &colors[0]));
}
