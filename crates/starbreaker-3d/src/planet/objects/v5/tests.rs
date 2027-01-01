//! LIVE test of the rows and of the placed objects of a tech v5 body against two GPU frames of the game.
//!
//! Gated on `Data.p4k` (STARBREAKER_TEST_P4K, or normal discovery); skips when it is absent. Nyx I is the test subject, the
//! only v5 body, and never a production selector.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;

use glam::{DQuat, DVec2, DVec3};
use starbreaker_gfx::uimesh_look::linear_to_srgb;
use starbreaker_p4k::MappedP4k;

use super::points::{Cell, DEPTHS, cell_size, own_number};
use super::cover::BENDS;
use super::rows::HistoryMode;
use super::{ObjectRulesV5, ScatteredObject};
use crate::glass::has_flag;
use crate::mtl::SubMaterial;
use crate::pipeline::model_materials;
use crate::shader_graph::takes_cover;
use crate::planet::{Area, GroundV5, ObjectChoice, ObjectKind, PlacedObject, Planet, find_planet, plan_objects};

const ROWS: &str = include_str!("../../../../tests/fixtures/planet_objects_nyx1_rows.tsv");
const OBJECTS: &str = include_str!("../../../../tests/fixtures/planet_objects_nyx1.tsv");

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

/// The numbers of the lines of a kind.
fn table(kind: &str) -> Vec<Vec<f64>> {
    ROWS.lines().filter_map(|line| line.strip_prefix(kind)?.strip_prefix('\t'))
        .map(|line| line.split('\t').map(|value| value.parse().unwrap()).collect())
        .collect()
}

fn assert_same(what: &str, found: &[Vec<f64>], wanted: &[Vec<f64>]) {
    assert_eq!(found.len(), wanted.len(), "{what}");
    for (index, (found, wanted)) in found.iter().zip(wanted).enumerate() {
        let same = found.len() == wanted.len() && found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() <= 1e-4 * wanted.abs().max(1.0));
        assert!(same, "{what} {index}:\n{found:?}\n{wanted:?}");
    }
}

#[test]
fn the_rows_are_those_of_the_game() {
    let Some((p4k, planet)) = body() else { return };
    let rules = ObjectRulesV5::load(&p4k, &planet).unwrap();
    let rows = &rules.rows;
    let flag = |value: bool| f64::from(u8::from(value));
    let plants: Vec<Vec<f64>> = rows.plants.iter().enumerate().map(|(index, row)| {
        let needs = &row.climate;
        let mut line = vec![flag(index >= rows.cover_start), row.size, row.share];
        for taste in [needs.rain, needs.temperature, needs.stones, needs.light] {
            line.extend([taste.best, taste.range, taste.power]);
        }
        line.extend(needs.soil);
        line.extend(needs.elevation);
        line.extend(needs.slope);
        line.extend([needs.bad_soils.into(), needs.bad_seeds.into(), flag(needs.hates_snow), needs.sparsity, needs.dominance, needs.health_part]);
        line.extend(row.stages);
        line.extend([flag(row.covers_all), row.weight, row.top_width, needs.shade.len() as f64]);
        line.extend((0..8).map(|stage| needs.shade.get(stage).copied().unwrap_or(0.0)));
        // The game packs the bands in 8 bits each and the modes in 2.
        let pack = |bands: [f64; 3]| (0..3).map(|band| ((bands[band] * 255.0).round() as u32) << (8 * band)).sum::<u32>();
        line.extend(needs.history.map(|bands| f64::from(pack(bands))));
        let mode = |mode: HistoryMode| match mode { HistoryMode::MidGrey => 0, HistoryMode::Dependency => 1, HistoryMode::Exclude => 2 };
        line.push((0..3).map(|band| mode(needs.history_modes[band]) << (2 * band)).sum::<i32>().into());
        line
    }).collect();
    assert_eq!(plants.len(), 123);
    assert_same("plant row", &plants, &table("p"));

    let models: Vec<Vec<f64>> = rows.plants.iter().flat_map(|row| &row.models)
        .map(|model| [&[model.weight][..], &model.figure.scale, &model.figure.raise, &[flag(model.on_sea)]].concat())
        .collect();
    assert_same("model", &models, &table("m"));

    let rocks: Vec<Vec<f64>> = rows.rocks.iter()
        .map(|row| [&[flag(row.cover), row.size, row.share][..], &row.stones, &[row.most_soil], &row.slope, &[row.sink, row.growth, row.chance_part], &row.figure.scale].concat())
        .collect();
    assert_same("rock", &rocks, &table("r"));
    let chances: Vec<Vec<f64>> = table("c").iter().map(|line| line[1..9].to_vec()).collect();
    assert_same("chances", &rows.size_chances.iter().map(|chances| chances.to_vec()).collect::<Vec<_>>(), &chances);
}

/// The plants that the ground shows far away. The game keeps what a stage covers in 8 bits.
#[test]
fn the_far_plants_are_those_of_the_game() {
    let Some((p4k, planet)) = body() else { return };
    let rules = ObjectRulesV5::load(&p4k, &planet).unwrap();
    let flag = |value: bool| f64::from(u8::from(value));
    let found: Vec<Vec<f64>> = rules.rows.far.iter().map(|plant| {
        let levels: u32 = DEPTHS.filter(|depth| plant.fits(2.0 * cell_size(rules.radius) / f64::from(1_u32 << depth))).map(|depth| 1 << depth).sum();
        vec![flag(plant.cover), plant.size, plant.share, plant.width, levels.into(), flag(plant.covers_all), plant.climate.health_part, plant.season_range]
    }).collect();
    let wanted = table("f");
    assert_eq!(wanted.len(), 49);
    assert_same("far plant", &found, &wanted.iter().map(|line| line[..8].to_vec()).collect::<Vec<_>>());
    for (index, (plant, line)) in rules.rows.far.iter().zip(&wanted).enumerate() {
        let opacity = (0..8).map(|stage| plant.opacity.get(stage).copied().unwrap_or(0.0) * 255.0);
        assert!(opacity.zip(&line[8..]).all(|(found, wanted)| (found - wanted).abs() < 1.0), "far plant {index}: {:?} is not {:?}", plant.opacity, &line[8..]);
    }
}

/// A group counts for the whole model, so its materials that show a cover must all bend to the ground, or none. With a
/// `BiomeAccumulationAmount` of 0 a cover stays below the surface, so the group of such a material does not matter.
#[test]
fn the_materials_of_a_model_that_show_a_cover_all_bend_or_none_does() {
    let Some((p4k, planet)) = body() else { return };
    let rules = ObjectRulesV5::load(&p4k, &planet).unwrap();
    let (mut kinds, mut mixed) = ([0; 2], Vec::new());
    for model in &rules.rows.models {
        let materials = model_materials(&p4k, model).unwrap_or_else(|| panic!("{} has no material", model.geometry)).materials;
        let shows = |sub: &&SubMaterial| takes_cover(sub) && sub.public_param_f32(&["BiomeAccumulationAmount"]) != Some(0.0);
        let bends: Vec<bool> = materials.iter().filter(shows).map(|sub| has_flag(sub, BENDS)).collect();
        match bends.first() {
            Some(first) if bends.iter().all(|bend| bend == first) => kinds[usize::from(*first)] += 1,
            Some(_) => mixed.push(&model.geometry),
            None => {}
        }
    }
    println!("{} models: with a cover {} stand and {} bend", rules.rows.models.len(), kinds[0], kinds[1]);
    assert!(mixed.is_empty(), "{mixed:?}");
    assert!(kinds[0] > 0 && kinds[1] > 0);
}

/// An object of the frame.
struct Captured {
    model: &'static str,
    at: DVec3,
    turn: DQuat,
    size: i32,
    health: Option<i32>,
    season: i32,
    /// sRGB, 8 bits a channel.
    tint: [i32; 3],
    /// `None`: it bends to the ground.
    surface: Option<u32>,
    number: f64,
}

/// The objects of each square of 61 m, by its column and row.
fn captured() -> BTreeMap<[i32; 2], Vec<Captured>> {
    let mut squares: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for line in OBJECTS.lines().filter(|line| !line.starts_with(['#', 's'])) {
        let [square, model, x, y, z, a, b, c, w, size, health, season, tint, surface, word] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let number = |text: &str| text.parse::<f64>().unwrap();
        let (column, row) = square.split_once(',').unwrap();
        squares.entry([column, row].map(|at| at.parse().unwrap())).or_default().push(Captured {
            model,
            at: DVec3::new(number(x), number(y), number(z)),
            turn: DQuat::from_xyzw(number(a), number(b), number(c), number(w)).normalize(),
            size: size.parse().unwrap(),
            health: health.parse().ok(),
            season: season.parse().unwrap(),
            tint: [0, 2, 4].map(|at| i32::from_str_radix(&tint[at..at + 2], 16).unwrap()),
            surface: surface.parse().ok(),
            number: {
                let word: u32 = word.parse().unwrap();
                own_number(word & 0x1_FFFF, word >> 17)
            },
        });
    }
    squares
}

fn name(rules: &ObjectRulesV5, object: &ScatteredObject) -> String {
    let path = &rules.models()[object.model as usize].geometry;
    path.rsplit('/').next().unwrap().trim_end_matches(".cgf").to_owned()
}

#[test]
fn the_objects_of_nyx1_stand_where_the_game_has_them() {
    let Some((p4k, planet)) = body() else { return };
    let (rules, ground) = (ObjectRulesV5::load(&p4k, &planet).unwrap(), GroundV5::load(&p4k, &planet).unwrap());
    let half = cell_size(rules.radius) / 2.0;
    for (square, wanted) in captured() {
        let cell = Cell { side: 1, place: square.map(|at| at >> 1) };
        let mut found = Vec::new();
        rules.find(&ground, cell, true, &mut |object| {
            let object = object.stand();
            if (cell.on_side(rules.radius, object.position.normalize()) / half).floor() == DVec2::from(square.map(f64::from)) {
                found.push((name(&rules, &object), object));
            }
        });
        let (count, all) = (found.len(), wanted.len());
        let (mut missing, mut off, mut tints, mut numbers) = (HashMap::<_, u32>::new(), Vec::new(), Vec::new(), 0);
        for object in &wanted {
            // The frame keeps a place in steps of 16 cm along the ground. Two objects of a model can stand 36 cm apart, so the nearest counts.
            let near = found.iter().enumerate().filter(|(_, (name, _))| name == object.model)
                .map(|(place, (_, other))| (place, other.position.distance(object.at)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let Some((place, _)) = near.filter(|(_, distance)| *distance < 0.4) else {
                *missing.entry(object.model).or_default() += 1;
                continue;
            };
            let (_, other) = found.swap_remove(place);
            let up = object.at.normalize();
            let high = (other.position - object.at).dot(up).abs();
            let size = (((f64::from(other.size).log2() + 2.0) * 63.0 / 4.0 + 0.5).floor() as i32 - object.size).abs();
            let health = other.health.zip(object.health).map_or(0, |(health, wanted)| ((f64::from(health) * 15.0 + 0.5).floor() as i32 - wanted).abs());
            let season = ((f64::from(other.season) / 0.9 + 0.5) * 31.0).round() as i32 - object.season;
            assert_eq!(other.health.is_some(), object.health.is_some());
            let surface = other.model % rules.surfaces.count() as u32;
            assert_eq!(surface, object.surface.unwrap_or(if object.health.is_some() { surface } else { 0 }), "{} at {}", object.model, object.at);
            let [red, green, blue, _] = other.look.bedrock.map(|channel| (linear_to_srgb(channel) * 255.0).round() as i32);
            tints.push([red, green, blue].iter().zip(object.tint).map(|(channel, wanted)| (channel - wanted).abs()).max().unwrap());
            numbers += usize::from((f64::from(other.number) - object.number).abs() < 1e-3);
            off.push((high, other.rotation.as_dquat().angle_between(object.turn).to_degrees(), size, health, season.abs()));
        }
        let share = |good: usize| good as f64 / off.len() as f64;
        let good = [
            share(off.iter().filter(|off| off.0 < 0.06).count()), share(off.iter().filter(|off| off.1 < 3.0).count()), share(off.iter().filter(|off| off.2 == 0).count()),
            share(off.iter().filter(|off| off.3 == 0).count()), share(off.iter().filter(|off| off.4 == 0).count()),
        ];
        println!("{square:?}: the game has {all} and the rule {count}; {} are the same, {} only the rule has. Missing: {missing:?}", off.len(), found.len());
        println!("of the same: height {:.4}, turn {:.4}, size {:.4}, health {:.4}, season {:.4}", good[0], good[1], good[2], good[3], good[4]);
        let near = tints.iter().filter(|off| **off <= 1).count();
        println!("of the same: tint {:.4}, number {:.4}", share(near), share(numbers));
        // Two plants of a model that stand close together can take the place of each other.
        assert!(share(near) > 0.99 && share(numbers) > 0.97, "{} {}", share(near), share(numbers));
        // The frame has a few objects that this ground, which is off by some centimetres, just gives or does not give.
        assert!(off.len() * 100 >= all * 97 && found.len() * 100 <= all * 3, "{missing:?}");
        assert!(good.iter().all(|share| *share > 0.97), "{good:?}");
        let far: Vec<_> = off.iter().filter(|off| off.2 > 1 || off.3 > 1 || off.4 > 1).collect();
        assert!(far.is_empty(), "size, health and season are at most a step off: {far:?}");
    }
}

#[test]
fn an_area_has_its_objects_once_and_no_others() {
    let Some((p4k, planet)) = body() else { return };
    let (rules, ground) = (ObjectRulesV5::load(&p4k, &planet).unwrap(), GroundV5::load(&p4k, &planet).unwrap());
    let centre = captured().into_values().next().unwrap()[0].at;
    let area = Area::new(&planet, centre.to_array(), 60.0, 1.0).unwrap();
    let objects = rules.place(&ground, &area);
    assert!(objects.len() > 300, "{}", objects.len());
    assert!(objects.iter().all(|object| area.contains(object.position.normalize(), 0.0)));
    // A wider area has the same objects in the middle.
    let wide = rules.place(&ground, &Area::new(&planet, centre.to_array(), 90.0, 1.0).unwrap());
    let inside: Vec<_> = wide.into_iter().filter(|object| area.contains(object.position.normalize(), 0.0)).collect();
    assert_eq!(objects.len(), inside.len());
    assert!(objects.iter().all(|object| inside.contains(object)));
}

/// The plan has the objects of the rule, with the ground cover only in its own square.
#[test]
fn a_plan_has_the_objects_of_the_rule_in_their_squares() {
    let Some((p4k, planet)) = body() else { return };
    let (rules, ground) = (ObjectRulesV5::load(&p4k, &planet).unwrap(), GroundV5::load(&p4k, &planet).unwrap());
    let centre = captured().into_values().next().unwrap()[0].at;
    let area = Area::new(&planet, centre.to_array(), 150.0, 1.0).unwrap();
    let small = area.with_width(40.0);
    let all = rules.place(&ground, &area);
    let plan = |choice| plan_objects(&p4k, &planet, &area, choice, &AtomicBool::new(false)).unwrap();
    let every = ObjectChoice { rocks: true, trees: true, plants: true, ground_cover_width: None };
    let rocks = ObjectChoice { rocks: true, ground_cover_width: Some(0.0), ..Default::default() };
    for choice in [every, ObjectChoice { ground_cover_width: Some(40.0), ..every }, rocks] {
        let wanted: Vec<&ScatteredObject> = all.iter()
            .filter(|object| choice.has(object.kind))
            .filter(|object| !object.cover || match choice.ground_cover_width {
                None => true,
                Some(width) => width > 0.0 && small.contains(object.position.normalize(), 0.0),
            })
            .collect();
        let start = std::time::Instant::now();
        let plan = plan(choice);
        println!("{choice:?}: {:?} in {:.1?}", plan.count(), start.elapsed());
        let placed = plan.place().unwrap();
        assert!(wanted.len() > 10 && plan.count().blocked.is_none());
        assert_eq!((plan.count().objects, placed.objects.len()), (wanted.len() as u64, wanted.len()));
        assert_eq!(plan.count().kinds.contains_key(ObjectKind::Plant.plural()), choice.plants);
        for (found, object) in placed.objects.iter().zip(wanted) {
            assert_eq!(placed.models[found.model as usize], rules.models()[object.model as usize]);
            assert_eq!(PlacedObject { model: object.model, ..*found }, PlacedObject::from(*object));
        }
    }
    // With fewer objects allowed the area is refused, and the two widths in the answer are the largest that fit.
    let most = all.len() / 4 * 3;
    let refused = plan(every).counted(&area, most as u64, &AtomicBool::new(false));
    println!("{:?}", refused.blocked);
    assert!(refused.blocked.is_some() && refused.objects > most as u64);
    let fits = |large: f64, cover: f64| {
        let inside = |object: &&ScatteredObject| area.with_width(if object.cover { cover } else { large }).contains(object.position.normalize(), 0.0);
        all.iter().filter(inside).count() <= most
    };
    let (width, cover_width) = (refused.largest_width.unwrap(), refused.largest_ground_cover_width.unwrap());
    assert!(width > 0.0 && fits(width, width) && !fits(width + 10.0, width + 10.0), "{width}");
    assert!(cover_width > 0.0 && fits(area.width(), cover_width) && !fits(area.width(), cover_width + 10.0), "{cover_width}");
    // Both layers are there, and the cover is by far the denser one.
    let cover = all.iter().filter(|object| object.cover).count();
    assert!(cover > all.len() / 2 && cover < all.len(), "{cover} of {}", all.len());
}
