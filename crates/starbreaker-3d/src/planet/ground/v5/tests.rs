//! LIVE test of the rule of a tech v5 body against the game and against the same rule in another program.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent. Nyx I is the test subject, the
//! only v5 body, and never a production selector.

use std::collections::BTreeMap;

use glam::DVec3;
use starbreaker_p4k::MappedP4k;

use super::cells::cell_number;
use super::relief::Page;
use super::rock::Rock;
use super::{GroundImage, GroundV5, whole_steps};
use crate::planet::{BodyGround, Ground, GroundColors, ObjectRules, Planet, find_planet, plan_area};

/// Places of objects of two GPU frames.
const OBJECTS: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1.tsv");
/// Colours that the game baked for its far patches in two GPU frames. They have no layer of bare rock.
const COLORS: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1_colour.tsv");
/// Points that spawned rocks in two GPU frames, with the colour that the game gave each rock.
const ROCK_TINTS: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1_rock_tint.tsv");
const RULE: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1_rule.tsv");

fn body() -> Option<(MappedP4k, Planet)> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else {
        eprintln!("Data.p4k not found, skipping");
        return None;
    };
    let p4k = MappedP4k::open(path).unwrap();
    let planet = find_planet(&p4k, "nyx1").unwrap();
    Some((p4k, planet))
}

/// The numbers of each row.
fn rows(fixture: &str) -> Vec<Vec<f64>> {
    fixture.lines().filter(|line| !line.starts_with(['#', 'x'])).map(|line| line.split('\t').map(|value| value.parse().unwrap()).collect()).collect()
}

fn percentile(sorted: &[f64], part: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * part) as usize]
}

/// The game puts an object on the ground without the rock that stands out, and on the soil over covered rock.
fn object_height(ground: &GroundV5, up: DVec3) -> f64 {
    let point = ground.at(up, 0.0);
    if point.rock == Rock::Covered { point.height } else { point.shape.height }
}

#[test]
fn the_objects_of_the_game_stand_on_the_ground_of_nyx1() {
    let Some((p4k, planet)) = body() else { return };
    let ground = GroundV5::load(&p4k, &planet).unwrap();
    let radius = f64::from(planet.radius);
    let mut errors: Vec<f64> = rows(OBJECTS).iter()
        .map(|row| DVec3::new(row[0], row[1], row[2]))
        .map(|place| (place.length() - radius - object_height(&ground, place.normalize())).abs())
        .collect();
    errors.sort_by(f64::total_cmp);
    let found = [0.5, 0.95, 0.99, 0.999].map(|part| percentile(&errors, part));
    println!("{} objects, off by {found:.4?} m for 50, 95, 99 and 99.9 %", errors.len());
    assert_eq!(errors.len(), 2400);
    assert!(found[0] < 0.01 && found[2] < 0.04, "{found:?}");
}

#[test]
fn the_ground_of_nyx1_has_the_colours_of_the_game() {
    let Some((p4k, planet)) = body() else { return };
    let ground = GroundV5::load(&p4k, &planet).unwrap();
    let to_srgb = |value: f32| 255.0 * f64::from(if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 });
    let [mut all, mut beaches] = [const { Vec::new() }; 2];
    for row in rows(COLORS) {
        let up = DVec3::new(row[0], row[1], row[2]).normalize();
        let point = ground.at(up, 0.0);
        let color = ground.baked_color(up, &point.shape, &point.soil, point.normal, ground.cell_number(up), 0.0).to_array().map(|channel| to_srgb(channel as f32));
        let off = (0..3).map(|channel| (color[channel] - row[4 + channel]).abs()).fold(0.0, f64::max);
        all.push(off);
        if point.shape.beach > 0.001 { beaches.push(off) }
    }
    // The game keeps 8 x 8 colours for a patch of 4 to 32 km, so single points can be off by more.
    for (name, off, count, limits) in [("all", &mut all, 480, [3.5, 10.0]), ("beaches", &mut beaches, 100, [3.0, 7.0])] {
        off.sort_by(f64::total_cmp);
        let found = [0.5, 0.9].map(|part| percentile(off, part));
        println!("{name}: {} colours, off by {found:.2?} of 255 for 50 and 90 %", off.len());
        assert!(off.len() >= count && found[0] < limits[0] && found[1] < limits[1], "{name}: {} {found:?}", off.len());
    }
}

#[test]
fn the_rocks_on_nyx1_have_the_tint_and_the_surface_group_of_the_game() {
    let Some((p4k, planet)) = body() else { return };
    let ground = GroundV5::load(&p4k, &planet).unwrap();
    let (mut off, mut groups, mut wrong) = (Vec::new(), BTreeMap::<_, u32>::new(), 0);
    for line in ROCK_TINTS.lines().filter(|line| !line.starts_with(['#', 'x'])) {
        let (numbers, group) = line.rsplit_once('\t').unwrap();
        let row: Vec<f64> = numbers.split('\t').map(|value| value.parse().unwrap()).collect();
        let site = ground.scatter_site(DVec3::new(row[0], row[1], row[2]).normalize());
        if !row[3].is_nan() {
            let tint = ground.rock_tint(&site, row[3]);
            off.push((0..3).map(|channel| (i32::from(tint[channel]) - row[4 + channel] as i32).abs()).max().unwrap());
        }
        let found = match site.image {
            GroundImage::Rock { set, image } => &ground.settings.rock_sets[set].surface_groups[image],
            GroundImage::Soil { set, image } => &ground.settings.soil_sets[set].surface_groups[image],
        };
        *groups.entry(group).or_default() += 1;
        wrong += u32::from(group != "-" && found != group);
    }
    println!("{} tints, {} with the same 24 bits, {wrong} with another group of {groups:?}", off.len(), off.iter().filter(|off| **off == 0).count());
    assert_eq!(off.len(), 400);
    // The graphics card and this program unpack the blocks of the images with other rounding. The tint of another rock is off by up to 15.
    assert!(off.iter().all(|off| *off <= 1), "off by {:?} of 255", off.iter().max());
    // Two rocks stand on the edge of bare rock.
    assert!(groups["rock"] > 30 && groups["gravel"] > 100 && wrong <= 2, "{wrong} of {groups:?}");
}

#[test]
fn the_rule_is_that_of_the_other_program() {
    let Some((p4k, planet)) = body() else { return };
    let ground = GroundV5::load(&p4k, &planet).unwrap();
    let names = ["height", "global", "tiles", "middle", "beach", "mask", "local", "size", "slope"];
    let limits = [2e-3, 1e-3, 1e-3, 1e-3, 2e-3, 1e-4, 1e-4, 1e-4, 1e-4];
    let mut off = [const { Vec::new() }; 9];
    let (mut colors, mut other_rock) = (Vec::new(), 0);
    let rows = rows(RULE);
    for row in &rows {
        let up = DVec3::new(row[0], row[1], row[2]).normalize();
        let point = ground.at(up, 0.0);
        let shape = &point.shape;
        // The other program has the metres of the middle layer before the sea makes it flat.
        let middle = if shape.beach > 0.0 || shape.base.kinds.beach > 0.0 { row[6] } else { shape.height - shape.base.global - shape.base.tiles };
        let found = [point.height, shape.base.global, shape.base.tiles, middle, shape.beach, point.soil.mask, point.soil.local, point.soil.size, 1.0 - point.normal.z];
        let wanted = [row[3], row[4], row[5], row[6], row[7], row[8], row[9], row[10], row[12]];
        for index in 0..9 {
            off[index].push((found[index] - wanted[index]).abs());
        }
        let rock = match point.rock { Rock::None => -1.0, Rock::Covered => 3.0, Rock::Shown { image: 1, .. } => 2.0, Rock::Shown { .. } => row[11].clamp(0.0, 1.0) };
        other_rock += usize::from(rock != row[11]);
        if row[13] == 0.0 {
            // The other program counts the small cells in one direction on all sides of the cube, which the game does not (WOR-4949).
            let cell = cell_number(Page::of(up, ground.mapping.radius).cells(ground.small_cell()));
            let color = ground.baked_color(up, shape, &point.soil, point.normal, cell, 0.0);
            colors.push((0..3).map(|channel| (color[channel] - row[14 + channel]).abs()).fold(0.0, f64::max));
        }
    }
    let mut wrong = Vec::new();
    for ((name, off), limit) in names.iter().zip(&mut off).zip(limits) {
        off.sort_by(f64::total_cmp);
        let [middle, most, worst] = [0.5, 0.98, 1.0].map(|part| percentile(off, part));
        println!("{name}: off by {middle:.6}, 98 % below {most:.6}, at most {worst:.6}");
        if most > limit { wrong.push(name) }
    }
    colors.sort_by(f64::total_cmp);
    println!("rock: {other_rock} of {} differ; colour of {}: off by {:.5}, 98 % below {:.5}, at most {:.5}", rows.len(), colors.len(), percentile(&colors, 0.5), percentile(&colors, 0.98), percentile(&colors, 1.0));
    assert!(wrong.is_empty() && other_rock * 100 <= rows.len(), "{wrong:?}, {other_rock} other rocks");
    assert!(colors.len() > 200 && percentile(&colors, 0.98) < 2e-3);
}

/// The two ways to a point give the same answer, and a wide step gives the mean of the ground.
#[test]
fn an_area_of_nyx1_has_heights_colours_and_a_cost() {
    let Some((p4k, planet)) = body() else { return };
    let ground = BodyGround::load(&p4k, &planet).unwrap();
    let first = &rows(OBJECTS)[0];
    let centre = [first[0], first[1], first[2]];
    let (area, cost) = plan_area(&p4k, &planet, centre, 200.0, None).unwrap();
    println!("{cost:?}");
    // The images of the rock have 2048 texels on 128 to 256 m.
    assert!((0.0625..=0.125).contains(&cost.finest_step) && cost.blocked.is_none());
    // A whole number of steps fits in the area, so a step can be a little shorter.
    assert!((0.999..=1.0).contains(&(area.step() / cost.finest_step)), "{}", area.step());

    let up = DVec3::from(centre).normalize();
    for step in [0.0, 0.5, 30.0, 5000.0] {
        let (height, GroundColors { close, middle, far: color, .. }) = ground.point(up, step);
        assert_eq!((height, color), (ground.height(centre, step), ground.far_color(up, step)), "{step}");
        assert_eq!([close, middle], [color; 2], "one colour for all distances from the camera");
        assert!(color.iter().all(|channel| (0.0..=1.0).contains(channel)), "{color:?}");
        assert!((height - ground.height(centre, 0.0)).abs() < 200.0, "{step}: {height}");
    }
}

#[test]
fn the_older_rules_refuse_a_v5_body() {
    let Some((p4k, planet)) = body() else { return };
    assert_eq!(planet.ground_block(), None);
    let errors = [Ground::load(&p4k, &planet).err(), ObjectRules::load(&p4k, &planet).err()].map(|error| error.unwrap().to_string());
    assert!(errors.iter().all(|error| error.contains("tech v5")), "{errors:?}");
}

#[test]
fn a_height_loses_what_is_under_a_whole_step() {
    // 100 and 107 of 255, and what lies between them in sevenths.
    let steps = |height: f32| whole_steps(height / 255.0) * 255.0;
    for (height, wanted) in [(100.0, 100.0), (103.0, 103.0), (102.0 + 6.0 / 7.0, 102.0), (255.0, 255.0), (0.0, 0.0), (0.2, 0.0)] {
        assert!((steps(height) - wanted).abs() < 1e-4, "{height}");
    }
}
