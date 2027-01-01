//! The plants and the rocks that the game paints on the ground of a tech v5 body far away: [`FarCover::paint`].
//!
//! Far away the objects are too small to draw, and the colour of the ground has them in it
//! (`GetVegetationColorForTerrainParameters`, tile A, WOR-4996): plants, rocks and loose stones, each as much as it covers, and the bare ground
//! in the rest. They lie in four layers by their width ([`LAYERS`]), and a higher layer hides the lower ones.
//!
//! The game walks through some levels of the points near the size of a pixel one point at a time, with the random numbers of the points, and takes
//! the mean for the others. A point of our ground is a mean itself, so here all levels have the mean. Only the rocks differ between the two
//! ways in the game, so for them the levels of the walk ([`Walk`]) matter.
//!
//! Checked against the game on Nyx I (`tests`): the plants on tiles of 488 m, 0.8 to 2 km from the camera, and the whole colour from 6 to 30 km. Nearer than 800 m
//! and from 2 to 6 km there was no picture of the game to compare with.
//!
//! Not in it: the season that each plant has by chance, which changes the mean colours on those tiles by less than 3 of 255, and the picture that the game has
//! for 50 to 160 m from the camera (tile B), with only the plants that it does not draw so far away. Areas that keep objects away keep nothing away here.

use std::collections::HashMap;
use std::f64::consts::FRAC_PI_4;

use glam::DVec3;
use starbreaker_p4k::MappedP4k;

use super::choice::{Suits, can_grow, far_health, in_16_bits, suits, sure, within};
use super::far_plants::FarPlant;
use super::points::{DEPTHS, cell_size, kept_part, on_cube};
use super::site::Site;
use super::{COVER_DEPTHS, ObjectRulesV5, SUN_PART};
use crate::Error;
use crate::planet::ground::ScatterSite;
use crate::planet::images::{colors, read_dds};
use crate::planet::material::image_path;
use crate::planet::{GroundV5, Planet, planet_error};

/// The least width in metres of each layer, from the top (`DISTANT_BIN_EDGE_*`). The last one has the rest.
const LAYERS: [f64; 3] = [8.0, 2.0, 0.5];
/// The layers of the rocks that are too small for the walk, and of the loose stones, whatever their size.
const SMALL_ROCKS: usize = 1;
const LOOSE_STONES: usize = 2;
/// The most plants that a level can choose from (`DISTANT_RECON_MAX_VIABLE`).
const MOST_PLANTS: usize = 10;
/// The most levels of a walk (`DISTANT_RECON_MAX_LEVELS`).
const WALK_LEVELS: u32 = 5;
/// The mean part of its square that a rock covers in the walk: the game fades it out from a quarter to a half of the square
/// away from its point (`GetSpawnPointEdgeFade`), here the mean over all places of the point and of the pixel.
const ROCK_PART: f64 = 0.3129;
/// The colours of a plant over a year (the width of `VegDistantColourPalette`).
const SEASONS: usize = 32;
/// The image of a species has two years, one behind the other, each row by row: that of a healthy plant, then that of an ill one.
const YEARS: usize = 2;

type Palette = [[DVec3; SEASONS]; YEARS];

/// How far the season in the direction `up` is from that of the calendar, in years: none at the north pole and half a year at the south pole
/// (`PlanetVT_GetSeasonForUpDir`). The season at the camera has it too. What the place adds (`ObjectRulesV5::season`) comes on top.
pub(in crate::planet) fn season_of_latitude(up: DVec3) -> f64 {
    0.25 * (1.0 - up.z)
}

/// The plants and the rocks of a body for the colour of its ground.
pub struct FarCover {
    rules: ObjectRulesV5,
    /// The season of the calendar for which it paints, 0 to 1 over a year.
    season: f64,
    /// For each entry of `rules.rows.far`, linear RGB.
    palettes: Vec<Palette>,
}

/// What lies on the ground at a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::planet) struct Painted {
    /// The colour of the plants and the rocks, linear RGB, times what they cover.
    pub color: DVec3,
    /// The part of the ground that one sees between them.
    pub rest: f64,
}

/// A layer, or what a level adds to it. What covers the ground with its own colour (loose stones) is in `cover` and in `ground`.
#[derive(Debug, Clone, Copy, Default)]
struct Layer {
    color: DVec3,
    ground: f64,
    cover: f64,
}

type Layers = [Layer; LAYERS.len() + 1];

/// A plant that can stand at a place, for all levels.
struct Guest<'a> {
    plant: &'a FarPlant,
    suits: Suits,
    color: DVec3,
}

/// The levels that the game goes through point by point for pixels of a size.
struct Walk {
    first: u32,
    last: u32,
}

impl Walk {
    /// `pixel` and `base` in metres.
    fn of(pixel: f64, base: f64) -> Self {
        let nearest = (base / pixel).log2().round().clamp(1.0, 10.0) as u32;
        let last = (nearest + 1).min(*DEPTHS.end());
        Self { first: last.saturating_sub(WALK_LEVELS - 1).max(1), last }
    }
}

fn layer_of(width: f64) -> usize {
    LAYERS.iter().position(|least| width >= *least).unwrap_or(LAYERS.len())
}

impl Layer {
    /// The two lie over each other by chance (`DistantMergeBin`).
    fn join(&mut self, other: Layer) {
        if other.cover <= 0.0 {
            return;
        }
        let seen = 1.0 - self.cover.min(1.0);
        let part = other.cover.min(1.0);
        self.color += other.color / other.cover * part * seen;
        self.ground += other.ground / other.cover * part * seen;
        self.cover = 1.0 - seen * (1.0 - part);
    }

    fn add(&mut self, color: DVec3, cover: f64) {
        self.color += color * cover;
        self.cover += cover;
    }
}

fn join(layers: &mut Layers, others: &Layers) {
    layers.iter_mut().zip(others).for_each(|(layer, other)| layer.join(*other));
}

/// The layers from above (`DistantCompositeBins`).
fn painted(layers: &Layers) -> Painted {
    let (mut color, mut ground, mut rest) = (DVec3::ZERO, 0.0, 1.0);
    for layer in layers.iter().filter(|layer| layer.cover > 0.0) {
        let part = layer.cover.min(1.0) * rest / layer.cover;
        color += layer.color * part;
        ground += layer.ground * part;
        rest *= 1.0 - layer.cover.min(1.0);
    }
    Painted { color, rest: rest + ground }
}

/// `seasonPhase`: where in its image a plant is at a part of the year. An ill one is past its best days sooner or later.
fn phase(season: f64, health: f64) -> f64 {
    let ill = 1.0 - health;
    let (start, best) = if season >= 0.5 { (0.5, 0.75 - 0.08 * ill) } else { (0.0, 0.25 + 0.03 * ill) };
    if season < best {
        start + 0.25 * (season - start) / (best - start)
    } else {
        start + 0.25 + 0.25 * (season - best) / (start + 0.5 - best)
    }
}

/// The colour in the image of a species, which repeats from year to year.
fn read([healthy, ill]: &Palette, phase: f64, health: f64) -> DVec3 {
    let at = phase * SEASONS as f64 - 0.5;
    let first = at.floor();
    let column = |next: f64| (first + next).rem_euclid(SEASONS as f64) as usize;
    let along = |row: &[DVec3; SEASONS]| row[column(0.0)].lerp(row[column(1.0)], at - first);
    along(ill).lerp(along(healthy), health)
}

fn palette(p4k: &MappedP4k, path: &str) -> Result<Palette, Error> {
    let image = read_dds(p4k, path)?;
    let texels = image.decode_rgba(0).map_err(|error| planet_error(path, error))?;
    let texels = colors(texels.as_chunks::<4>().0, image.is_srgb());
    let colors: Vec<_> = texels.as_chunks::<3>().0.iter().map(|color| DVec3::from(color.map(f64::from))).collect();
    let years: &[[DVec3; SEASONS]; YEARS] = colors.as_chunks::<SEASONS>().0.try_into()
        .map_err(|_| planet_error(path, format!("a plant has {} colours and not {YEARS} years of {SEASONS}", colors.len())))?;
    Ok(*years)
}

impl FarCover {
    /// `season` is that of the calendar for which the ground gets its colour, 0 to 1 over a year.
    pub(in crate::planet) fn load(p4k: &MappedP4k, planet: &Planet, season: f64) -> Result<Self, Error> {
        let rules = ObjectRulesV5::read(p4k, planet)?;
        let mut known = HashMap::new();
        let palettes = rules.rows.far.iter()
            .map(|plant| match known.get(&plant.colors) {
                Some(palette) => Ok(*palette),
                None => palette(p4k, &image_path(p4k, &planet.container, "farLUTPath", &plant.colors)?).inspect(|palette| { known.insert(&plant.colors, *palette); }),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { rules, season, palettes })
    }

    /// What lies on the ground in the direction `up`, for pixels of `pixel` metres. `rock` is the colour of a rock there, linear RGB. Where the layer of bare rock
    /// shows or snow lies the game paints nothing: the caller has to know.
    pub(in crate::planet) fn paint(&self, ground: &GroundV5, up: DVec3, place: ScatterSite, rock: DVec3, pixel: f64) -> Painted {
        let rules = &self.rules;
        if !rules.has_objects {
            return Painted { color: DVec3::ZERO, rest: 1.0 };
        }
        let at = on_cube(rules.radius, up);
        let site = rules.site_in(place, ground.global_climate(up), up, at);
        let base = cell_size(rules.radius);
        let kept = kept_part(rules.radius, at);
        let walk = Walk::of(pixel, base);
        let mut layers = Layers::default();
        let guests = self.guests(&site);

        // `free` is the part of the squares of a level that no object of the level above takes.
        let mut above = 0.0;
        let free = |above: f64| 1.0 - 0.25 * above;
        self.still_rocks(&site, &walk, base, kept, rock, &mut layers);
        let (mut walked, mut by_level) = (Vec::new(), Vec::new());
        for depth in 1..=*DEPTHS.end() {
            let size = base / f64::from(1_u32 << depth);
            let on_walk = (walk.first..=walk.last).contains(&depth);
            let [rocks, stones] = if on_walk { [false, true].map(|cover| self.rock_chance(&site, 2.0 * size, depth == *DEPTHS.end(), cover)) } else { [0.0; 2] };
            let (mut level, chance) = plants_of(&guests, false, depth == *DEPTHS.end(), size, kept * free(above));
            by_level.push(chance);
            if on_walk {
                // No plant stands at the point of a rock.
                let rocks = rocks * free(above);
                level.iter_mut().for_each(|layer| *layer = Layer { color: layer.color * (1.0 - rocks), ground: 0.0, cover: layer.cover * (1.0 - rocks) });
                let covers = (size * size / (pixel * pixel)).min(1.0);
                let part = if size >= pixel { ROCK_PART } else { covers };
                let mut rocky = Layers::default();
                rocky[layer_of(2.0 * size)].add(rock, rocks * kept * part);
                join(&mut level, &rocky);
                walked.push((level, stones * kept * covers));
                above = rocks + (1.0 - rocks) * chance;
            } else {
                join(&mut layers, &level);
                above = chance;
            }
        }
        if rules.has_cover {
            for depth in COVER_DEPTHS {
                let size = base / f64::from(1_u32 << depth);
                let (level, _) = plants_of(&guests, true, depth == *DEPTHS.end(), size, kept * free(by_level[depth as usize - 2]));
                join(&mut layers, &level);
            }
        }
        for (level, stones) in walked {
            join(&mut layers, &level);
            layers[LOOSE_STONES].join(Layer { color: DVec3::ZERO, ground: stones, cover: stones });
        }
        painted(&layers)
    }

    /// The plants that can stand at a place, with their colours.
    fn guests(&self, site: &Site) -> Vec<Guest<'_>> {
        let light = 100.0 * (1.0 + (site.aspect - 1.0) * SUN_PART);
        let (base, moved) = (self.season + season_of_latitude(site.up), self.rules.season(site));
        self.rules.rows.far.iter().zip(&self.palettes)
            .filter(|(plant, _)| can_grow(&plant.climate, site))
            .filter_map(|(plant, palette)| {
                let suits = suits(&plant.climate, site, light)?;
                let health = 0.5 + (far_health(&plant.climate, site) - 0.5) * plant.climate.health_part;
                let season = (base + plant.season_range * moved).rem_euclid(1.0);
                Some(Guest { plant, suits, color: read(palette, phase(season, health), health) })
            })
            .collect()
    }

    /// The rocks and the loose stones whose size is not on the walk.
    fn still_rocks(&self, site: &Site, walk: &Walk, base: f64, kept: f64, rock: DVec3, layers: &mut Layers) {
        let space = |depth: u32| 2.0 * base / f64::from(1_u32 << depth);
        let (least, most) = (0.5 * space(walk.last), 2.0 * space(walk.first));
        let (mut small, mut large, mut stones) = (1.0, 1.0, 1.0);
        let (mut size, mut weight) = (0.0, 0.0);
        for row in self.rules.rows.rocks.iter().filter(|row| row.kind == site.ground.rock && !(least..=most).contains(&row.size) && within(row.slope, site.ground.slope)) {
            let chance = in_16_bits(self.rules.rock_fits(row, site, false));
            if row.cover {
                stones *= 1.0 - sure(chance) * kept;
            } else if row.size > most {
                large *= 1.0 - chance * kept;
                size += chance * row.size;
                weight += chance;
            } else {
                small *= 1.0 - chance * kept;
            }
        }
        layers[SMALL_ROCKS].join(Layer { color: rock * (1.0 - small), ground: 0.0, cover: 1.0 - small });
        if weight > 0.0 {
            layers[layer_of(size / weight)].join(Layer { color: rock * (1.0 - large), ground: 0.0, cover: 1.0 - large });
        }
        layers[LOOSE_STONES].join(Layer { color: DVec3::ZERO, ground: 1.0 - stones, cover: 1.0 - stones });
    }

    /// How likely the point of a level on the walk has a rock, or loose stones (`ReconstructGeoSpawn`): each rock is as likely as its chance to
    /// be the one, and then stands with that chance.
    fn rock_chance(&self, site: &Site, space: f64, finest: bool, cover: bool) -> f64 {
        let (mut total, mut sum) = (0.0, 0.0);
        for row in self.rules.rows.rocks.iter().filter(|row| row.kind == site.ground.rock && row.cover == cover && within(row.slope, site.ground.slope)) {
            if row.size > 2.0 * space || (row.size < 0.5 * space && !finest) {
                continue;
            }
            let chance = in_16_bits(self.rules.rock_fits(row, site, false));
            total += chance;
            sum += chance * if cover { sure(chance) } else { chance };
        }
        if total > 0.0 { sum / total } else { 0.0 }
    }
}

/// What the plants of a level cover, and how likely one stands at a point of it. The side of its squares is `size` metres, and `part` of them can have a plant.
fn plants_of(guests: &[Guest], cover: bool, finest: bool, size: f64, part: f64) -> (Layers, f64) {
    let space = 2.0 * size;
    let found: Vec<_> = guests.iter()
        .filter(|guest| guest.plant.cover == cover && guest.plant.fits(space))
        .filter_map(|guest| {
            let plant = guest.plant;
            let width = plant.size.clamp(0.5 * space, 2.0 * space);
            let share = match (width < space, finest) {
                (true, true) => 1.0,
                (true, false) => 1.0 - plant.share,
                (false, _) => (plant.share * 4.0).ceil() * 0.25,
            };
            let vitality = guest.suits.in_light(guest.suits.vitality);
            let chance = in_16_bits(plant.climate.chance(plant.covers_all, vitality) * share) * share;
            (chance > 0.0).then_some((guest, vitality, width * plant.width, chance))
        })
        .take(MOST_PLANTS)
        .collect();
    let total: f64 = found.iter().map(|(guest, .., chance)| chance * guest.plant.climate.dominance).sum();
    let most = found.iter().map(|(.., chance)| *chance).fold(0.0, f64::max).min(1.0);
    let mut layers = Layers::default();
    if total > 0.0 {
        for (guest, vitality, width, chance) in found {
            let wins = chance * guest.plant.climate.dominance / total * most * part;
            let covers = (wins * FRAC_PI_4 * (width / size).powi(2)).min(1.0);
            layers[layer_of(width.min(2.0 * space))].add(guest.color, covers * guest.plant.opacity_at(vitality));
        }
    }
    (layers, most)
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::*;
    use crate::planet::find_planet;
    use crate::planet::GroundColors;

    /// Places with the colours of the game in two sessions, only on tiles whose border fits that of their neighbours: the others show the ground of another place.
    const PLACES: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1_far.tsv");
    /// The season of the calendar in each session. The season at the camera was 0.3000 and 0.5483: it has the latitude in it.
    const CALENDAR: [f64; 2] = [0.1791, 0.4274];
    /// Metres from the camera. Nearer than 6 km no tile of these sessions has a border that fits, so this test says nothing about that ground.
    const BANDS: [[f64; 2]; 2] = [[6000.0, 12_000.0], [12_000.0, 30_000.0]];

    /// What the game paints for the plants on four of its tiles, 0.8 to 2 km from the camera.
    const TILES: &str = include_str!("../../../../tests/fixtures/planet_ground_nyx1_plants.tsv");
    /// Metres.
    const TILE_PIXEL: f64 = 488.28125 / 128.0;

    fn numbers(line: &str) -> Vec<f64> {
        line.split('\t').map(|value| value.parse().unwrap()).collect()
    }

    /// The ground and the plants of Nyx I. `None` without the game data.
    fn nyx1() -> Option<(GroundV5, FarCover)> {
        let path = std::env::var_os("STARBREAKER_TEST_P4K").map(std::path::PathBuf::from).or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
        let Some(path) = path else {
            eprintln!("Data.p4k not found, skipping");
            return None;
        };
        let p4k = MappedP4k::open(path).unwrap();
        let planet = find_planet(&p4k, "nyx1").unwrap();
        Some((GroundV5::load(&p4k, &planet).unwrap(), FarCover::load(&p4k, &planet, 0.0).unwrap()))
    }

    #[test]
    fn a_higher_layer_hides_the_lower_ones() {
        let layer = |color: f64, cover: f64| Layer { color: DVec3::splat(color * cover), ground: 0.0, cover };
        let stones = Layer { color: DVec3::ZERO, ground: 0.5, cover: 0.5 };
        let seen = painted(&[layer(0.8, 0.5), Layer::default(), stones, layer(0.4, 0.5)]);
        // Half the trees, then half of the rest stones, which have the colour of the ground, then half of the rest grass.
        assert!((seen.color - DVec3::splat(0.4 + 0.05)).length() < 1e-12 && (seen.rest - (0.25 + 0.125)).abs() < 1e-12, "{seen:?}");
        let mut both = layer(0.8, 0.5);
        both.join(layer(0.4, 0.5));
        assert!((both.cover - 0.75).abs() < 1e-12 && (both.color - DVec3::splat(0.5)).length() < 1e-12, "{both:?}");
    }

    #[test]
    fn a_healthy_plant_is_at_its_best_after_a_quarter_of_the_year() {
        for (season, health, wanted) in [(0.0, 1.0, 0.0), (0.25, 1.0, 0.25), (0.5, 1.0, 0.5), (0.75, 1.0, 0.75), (0.28, 0.0, 0.25), (0.14, 0.0, 0.125), (0.67, 0.0, 0.75)] {
            assert!((phase(season, health) - wanted).abs() < 1e-12, "{season} {health}: {}", phase(season, health));
        }
    }

    /// The mean colour of the plants and the mean part of the ground that they leave, at each place. The colour is the square root in 255 steps.
    #[test]
    fn the_plants_on_the_tiles_of_nyx1_are_those_of_the_game() {
        let Some((ground, mut cover)) = nyx1() else { return };
        for (place, nodes) in TILES.lines().filter(|line| !line.starts_with('#')).map(numbers).collect::<Vec<_>>().chunk_by(|a, b| a[3] == b[3]).enumerate() {
            cover.season = nodes[0][3];
            let ours: Vec<_> = nodes.par_iter().map(|node| ground.point(&cover, DVec3::from_slice(node).normalize(), TILE_PIXEL).1).collect();
            let ours: Vec<[f64; 4]> = ours.iter().map(|colors| {
                let free = f64::from(colors.uncovered);
                let [red, green, blue] = [0, 1, 2].map(|axis| f64::from(colors.far[axis]) - f64::from(colors.close[axis]) * free);
                [red, green, blue, free]
            }).collect();
            let game: Vec<[f64; 4]> = nodes.iter().map(|node| node[4..].try_into().unwrap()).collect();
            let [(color, free), (wanted, wanted_free)] = [&ours, &game].map(|nodes| {
                let [red, green, blue, free] = [0, 1, 2, 3].map(|part| nodes.iter().map(|node| node[part]).sum::<f64>() / nodes.len() as f64);
                ([red, green, blue].map(|color| (color / (1.0 - free)).sqrt() * 255.0), free)
            });
            println!("place {place}: game {wanted:5.1?} and {wanted_free:.3} free, ours {color:5.1?} and {free:.3} free");
            assert!(color.iter().zip(wanted).all(|(color, wanted)| (color - wanted).abs() < 5.0), "{place}: {color:?} and not {wanted:?}");
            assert!((free - wanted_free).abs() < 0.03, "{place}: {free} and not {wanted_free}");
        }
    }

    /// The mean colours of the ground in each band and season, as the square root in 255 steps.
    #[test]
    fn the_far_ground_of_nyx1_has_the_colours_of_the_game() {
        let Some((ground, mut cover)) = nyx1() else { return };
        let places: Vec<Vec<f64>> = PLACES.lines().filter(|line| !line.starts_with('#')).map(numbers).collect();
        let mut wrong = Vec::new();
        for (session, season) in CALENDAR.into_iter().enumerate() {
            cover.season = season;
            let colors: Vec<_> = places.par_iter().map(|row| ground.point(&cover, DVec3::new(row[0], row[1], row[2]).normalize(), row[3] / 128.0).1).collect();
            for [low, high] in BANDS {
                let band: Vec<_> = places.iter().zip(&colors).filter(|(row, _)| (low..high).contains(&row[3])).collect();
                let mean = |value: &dyn Fn(&[f64], &GroundColors, usize) -> f64| -> [f64; 3] {
                    std::array::from_fn(|axis| (band.iter().map(|(row, colors)| value(row, colors, axis)).sum::<f64>() / band.len() as f64).sqrt() * 255.0)
                };
                let game = mean(&|row, _, axis| row[4 + 3 * session + axis]);
                let far = mean(&|_, colors, axis| colors.far[axis].into());
                let bare = mean(&|_, colors, axis| colors.close[axis].into());
                println!("session {session} season {season:.4}, {low} to {high} m: game {game:5.1?}, far {far:5.1?}, bare {bare:5.1?}");
                if (0..3).any(|axis| (far[axis] - game[axis]).abs() >= 5.0) {
                    wrong.push((season, low, game, far));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
