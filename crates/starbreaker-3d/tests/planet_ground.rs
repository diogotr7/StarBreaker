//! LIVE test of the ground near the surface (`starbreaker_3d::planet::Ground`). The system files give the place of
//! every outpost, wreck and cave. Those stand on the ground, so their distance from the centre of the body is the
//! height that the rule must give. The trees of a captured frame do the same more exactly. The ids are test subjects, never
//! production selectors.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent.

use quick_xml::Reader;
use quick_xml::events::Event;
use starbreaker_3d::planet::{Area, Ground, GroundColors, GroundView, Picture, Planet, direction, find_planet, named_places, plan_area};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::{MappedP4k, P4kArchive};

/// Trees of a frame of the game on microTech.
const TREES: &str = include_str!("fixtures/planet_ground_microtech.tsv");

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

/// The game puts the trees on the ground in steps of 1/16 m. Tiles that are 0.3 m to the side, as with the exact arctangent
/// for the longitude, are off by 0.16 m for 99 % (WOR-4869).
#[test]
fn the_trees_of_the_game_stand_on_the_ground_of_microtech() {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let ground = Ground::load(&p4k, &planet).unwrap();
    let mut errors: Vec<f64> = TREES.lines().filter(|line| !line.starts_with(['#', 'x']))
        .map(|line| {
            let place: Vec<f64> = line.split('\t').map(|axis| axis.parse().unwrap()).collect();
            let place: [f64; 3] = place.try_into().unwrap();
            (length(place) - f64::from(planet.radius) - ground.height(place, 0.0)).abs()
        })
        .collect();
    errors.sort_by(f64::total_cmp);
    let found = [0.5, 0.9, 0.99].map(|part| errors[((errors.len() - 1) as f64 * part) as usize]);
    println!("{} trees, off by {found:.4?} m for 50, 90 and 99 %", errors.len());
    assert_eq!(errors.len(), 800);
    assert!(found[0] < 0.02 && found[2] < 0.1, "{found:?}");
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

    let colors: Vec<[f32; 3]> = ground.colors(&coarse).into_iter().map(|colors| colors.far).collect();
    assert_eq!(colors.len() as u64, coarse.points());
    assert!(colors.iter().flatten().all(|channel| (0.0..=1.0).contains(channel)) && colors.iter().any(|color| color != &colors[0]));
}

/// Linear to sRGB, of 255.
fn srgb(linear: [f64; 3]) -> [f64; 3] {
    linear.map(|channel| 255.0 * if channel <= 0.003_130_8 { channel * 12.92 } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 })
}

/// The mean difference of the channels.
fn apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f64>() / 3.0
}

/// The colour that the material of an area shows at a distance from the camera: microTech has `MidLUTDist` 55.
fn shown(colors: GroundColors, distance: f64) -> [f64; 3] {
    let part = |from: f64, to: f64| ((distance - from) / (to - from)).clamp(0.0, 1.0);
    let mix = |a: [f64; 3], b: [f64; 3], part: f64| -> [f64; 3] { std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * part) };
    let [close, middle, far] = [colors.close, colors.middle, colors.far].map(|color| color.map(f64::from));
    mix(mix(close, middle, part(55.0, 82.5)), far, part(50.0, 300.0))
}

/// The unlit ground of two GPU frames: sand, where the middle colour table and the textures count, and snow, where they do not.
#[test]
fn the_ground_of_microtech_has_the_colour_of_the_game_near_and_far() {
    let Some(p4k) = p4k() else { return };
    let ground = Ground::load(&p4k, &find_planet(&p4k, "stanton4").unwrap()).unwrap();
    let cells: Vec<(&str, Vec<f64>)> = include_str!("fixtures/planet_ground_colors_microtech.tsv").lines()
        .filter(|line| !line.starts_with('#')).skip(1)
        .map(|line| line.split_once('\t').map(|(place, rest)| (place, rest.split('\t').map(|value| value.parse().unwrap()).collect())).unwrap())
        .collect();
    // The snow nearer than 20 m is wet in places, which makes it darker. The last number is the limit.
    for (place, from, to, limit) in [("sand", 0.0, 50.0, 3.0), ("sand", 50.0, 90.0, 4.0), ("sand", 90.0, 300.0, 3.0), ("sand", 300.0, 1500.0, 3.0), ("snow", 20.0, 50.0, 2.0), ("snow", 50.0, 1500.0, 2.0)] {
        let (mut game, mut ours, mut pixels) = ([0.0; 3], [0.0; 3], 0.0);
        for (_, cell) in cells.iter().filter(|(name, cell)| *name == place && (from..to).contains(&cell[3])) {
            let color = shown(ground.color([cell[0], cell[1], cell[2]], 0.0), cell[3]);
            for channel in 0..3 {
                game[channel] += cell[5 + channel] * cell[4];
                ours[channel] += color[channel] * cell[4];
            }
            pixels += cell[4];
        }
        let [game, ours] = [game, ours].map(|sum| srgb(sum.map(|sum| sum / pixels)));
        println!("{place} {from} to {to} m: game {game:.1?}, ours {ours:.1?}, {:.1} apart", apart(game, ours));
        assert!(apart(game, ours) < limit, "{place} {from} to {to} m: {ours:?}, in the game {game:?}");
    }
}

/// The forest of WOR-4745, which has no unlit frame. The numbers are the rule of the shader in numpy (WOR-4839).
#[test]
fn the_moss_of_a_forest_is_green() {
    let Some(p4k) = p4k() else { return };
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let ground = Ground::load(&p4k, &planet).unwrap();
    for (width, distance, wanted) in [(30.0, 0.0, [71.0, 68.0, 20.0]), (1000.0, 1000.0, [65.0, 61.0, 31.0])] {
        let area = Area::new(&planet, direction(-4.4813, -120.7115), width, width / 20.0).unwrap();
        let colors = ground.colors(&area);
        let mut sum = [0.0; 3];
        for color in &colors {
            sum.iter_mut().zip(shown(*color, distance)).for_each(|(sum, channel)| *sum += channel / colors.len() as f64);
        }
        println!("{width} m of forest from {distance} m: {:.1?}", srgb(sum));
        assert!(apart(srgb(sum), wanted) < 3.0, "{:?}", srgb(sum));
    }
}

fn mean(picture: &Picture, pixels: impl Iterator<Item = (u32, u32)>) -> [f64; 3] {
    let (mut sum, mut count) = ([0.0; 3], 0.0);
    for (column, row) in pixels {
        let at = ((row * picture.width + column) * 3) as usize;
        sum.iter_mut().zip(&picture.rgb[at..at + 3]).for_each(|(sum, channel)| *sum += f64::from(*channel));
        count += 1.0;
    }
    sum.map(|sum| sum / count)
}

/// The globe and the picture of an area show the same place in the same colour, so neither is turned or mirrored.
#[test]
fn the_globe_and_an_area_from_above_show_the_same_ground() {
    let Some(p4k) = p4k() else { return };
    for id in ["stanton2b", "stanton4"] {
        let planet = find_planet(&p4k, id).unwrap();
        let view = GroundView::load(&p4k, &planet, 0.0).unwrap();
        let globe = view.globe();
        assert_eq!((globe.width, globe.height, globe.rgb.len()), (2048, 1024, 2048 * 1024 * 3));
        // A quarter of an area is a square around another place, so a turned or a mirrored picture does not fit.
        let (mut right, mut wrong) = (0.0, 0.0);
        for (latitude, longitude) in [(10.0, 20.0), (-15.0, 100.0), (18.0, -140.0), (-5.0, -60.0)] {
            let width = 20.0_f64.to_radians() * f64::from(planet.radius);
            let area = Area::new(&planet, direction(latitude, longitude), width, width / 199.0).unwrap();
            let relief = view.relief(&area);
            let quarter = |east: u32, south: u32| mean(&relief, (0..100).flat_map(move |row| (0..100).map(move |column| (column + east * 100, row + south * 100))));
            let on_globe = |latitude: f64, longitude: f64| {
                let [column, row] = [(longitude + 180.0) * 2048.0 / 360.0, (90.0 - latitude) * 2048.0 / 360.0].map(|at| at as u32);
                mean(&globe, (row - 28..row + 28).flat_map(move |row| (column - 28..column + 28).map(move |column| (column, row))))
            };
            let far = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f64>();
            for (east, south) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let wanted = on_globe(latitude + 5.0 - 10.0 * f64::from(south), longitude - 5.0 + 10.0 * f64::from(east));
                right += far(quarter(east, south), wanted);
                wrong += (far(quarter(1 - east, south), wanted) + far(quarter(east, 1 - south), wanted)) / 2.0;
            }
        }
        println!("{id}: {:.1} of 255 per channel, mirrored {:.1}", right / 48.0, wrong / 48.0);
        assert!(right < wrong / 2.0 && right / 48.0 < 6.0, "{id}: {right} {wrong}");
    }
}
