//! What stands at a point of a tech v5 body: [`ObjectRulesV5::pick_rock`] and [`ObjectRulesV5::pick_plants`].
//!
//! Each row of the rocks or of the plants gets a chance from the ground, the climate and the free space of the point. The chances are the
//! rule of `Planet_AssetVitality` and `Planet_AssetProbabilityCurves`, and the random numbers that of `Planet_SpawnPointPopulator`. The
//! health is not that of the decoded text: over 22,000 captured plants say rain twice, and not temperature and rain (WOR-4841).

use half::f16;

use super::points::{DEPTHS, Point, chance, first_number};
use super::rows::{Climate, HistoryMode, PlantRow, RockRow, Taste};
use super::site::Site;
use super::{Asset, ObjectRulesV5, Spot};

/// The most species that a point can choose from, and the most rows of the ground cover (`maxViableAssets`).
const SPECIES: usize = 9;
const COVER_ROWS: usize = 10;
/// A chance under this one is none.
const LEAST: f64 = 1e-6;
/// What covers all of its ground stands with a chance of 1 from this vitality on.
const FULL_COVER: f64 = 0.01;
/// The shade of a species counts from this chance on: `StatisticalShade_Threshold`, a default of the console, in no file.
const LEAST_SHADE: f64 = 0.2;

/// A point that waits for its objects.
pub(super) struct Seat<'a> {
    pub site: &'a Site,
    pub point: &'a Point,
    pub depth: u32,
    /// What stands at the point of the square around, which is one level up.
    pub parent: Spot,
    /// The large object of the parent stands in this square.
    pub blocked: bool,
}

/// The plants that can stand at a point, and the shade that they give.
#[derive(Default)]
pub(super) struct Plants {
    pub chosen: Option<Picked>,
    /// The light that comes through them, if any can stand here.
    pub light: Option<f64>,
}

#[derive(Clone, Copy)]
pub(super) struct Picked {
    pub row: usize,
    /// The place in the models of the row.
    pub model: usize,
    pub health: f64,
}

/// A species that can stand at a point.
#[derive(Clone, Copy)]
struct Candidate {
    species: usize,
    row: usize,
    chance: f64,
    /// The sum of the weights of its rows.
    weight: f64,
    shade_chance: f64,
    shade: f64,
    models: f64,
}

/// How well a row does at a point.
struct Growth {
    /// 0 to 1.
    vitality: f64,
    /// The same without the light.
    in_the_sun: f64,
    chance: f64,
}

/// The game keeps many chances in 16 bits.
pub(super) fn in_16_bits(value: f64) -> f64 {
    f16::from_f32(value as f32).to_f64()
}

/// The part of the way between two edges, smooth. The first edge can be the higher one. Two equal edges are a step.
pub(super) fn smooth(from: f64, to: f64, at: f64) -> f64 {
    if from == to {
        return f64::from(u8::from(at >= from));
    }
    let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

fn power(part: f64, power: f64) -> f64 {
    match power {
        _ if part <= 0.0 => 0.0,
        1.0 => part,
        _ => part.powf(power),
    }
}

impl Taste {
    /// 1 at the best value and 0 at the ends of the range.
    fn of(&self, value: f64) -> f64 {
        power(smooth(self.best - self.range, self.best, value) * smooth(self.best + self.range, self.best, value), self.power)
    }

    fn allows(&self, value: f64) -> bool {
        (value - self.best).abs() <= self.range
    }
}

pub(super) fn within([least, most]: [f64; 2], value: f64) -> bool {
    (least..=most).contains(&value)
}

/// The rocks like the size of the stones in the middle of their range.
fn stones(row: &RockRow, size: f64) -> f64 {
    let [least, most] = row.stones;
    let part = Taste { best: (least + most) / 2.0, range: (most - least) / 2.0, power: 0.5 }.of(size);
    if part > LEAST { part } else { 0.0 }
}

impl Seat<'_> {
    /// The free space, in metres.
    fn space(&self) -> f64 {
        2.0 * self.point.size
    }

    fn finest(&self) -> bool {
        self.depth == *DEPTHS.end()
    }

    /// The part of an asset that stands on this level (`GetRatioInfluence`). `parent` is what stands at the parent.
    fn share(&self, asset: Asset, size: f64, share: f64, parent: Option<Asset>) -> f64 {
        let space = self.space();
        if size > 2.0 * space || (size < 0.5 * space && !self.finest()) {
            return 0.0;
        }
        if size < space {
            // No finer level has the rest.
            return if self.finest() { 1.0 } else { 1.0 - share };
        }
        if parent == Some(asset) {
            return 0.0;
        }
        // Some of the four squares of the parent.
        let square = self.point.square;
        let parent = first_number(self.depth - 1) + (square >> 2);
        let order = ((square & 3) + (chance(41 + parent / 19) * 4.0) as u32) % 4;
        f64::from(u8::from(share * 4.0 > f64::from(order)))
    }

    fn draw(&self, factor: u32, shift: u32) -> f64 {
        chance(self.point.random.wrapping_mul(factor).wrapping_add(shift))
    }
}

/// How much loose rock lies at a place (`Planet_ScreeLevel`, without its dither).
fn loose_rock(site: &Site) -> f64 {
    let ground = &site.ground;
    let bare = (1.0 - ground.mask / ground.scree_spread).clamp(-0.25, 1.0);
    let flat = 1.0 - (3.0 * (ground.slope - 0.3)).clamp(0.0, 1.0);
    flat * (bare + (2.0 * (ground.stones - 0.1)).min(0.75)).clamp(0.0, 1.0)
}

impl ObjectRulesV5 {
    /// The rock of the point, as its row. `cover`: of the small rocks that cover the ground.
    pub(super) fn pick_rock(&self, seat: &Seat, cover: bool) -> Option<usize> {
        let (site, parent) = (seat.site, if cover { seat.parent.cover } else { seat.parent.large });
        let by_rock = matches!(seat.parent.large, Some(Asset::Rock(_)));
        let [factor, shift] = if cover { [919, 23] } else { [811, 19] };
        let (mut total, mut chosen) = (0.0, None);
        for (index, row) in self.rows.rocks.iter().enumerate() {
            if row.cover != cover || row.kind != site.ground.rock || (!cover && (seat.blocked || row.size < 0.5 * seat.space())) || !within(row.slope, site.ground.slope) {
                continue;
            }
            let share = seat.share(Asset::Rock(index), row.size, row.share, parent);
            if share == 0.0 {
                continue;
            }
            let weight = in_16_bits(self.rock_fits(row, site, by_rock) * share);
            if weight > 0.0 {
                total += weight;
                if seat.draw(factor, (index as u32).wrapping_mul(37) + shift) * total < weight {
                    chosen = Some((index, weight));
                }
            }
        }
        let (index, weight) = chosen?;
        let stands = if cover { seat.draw(4, 131) < sure(weight) } else { seat.draw(48, 2231) < weight };
        stands.then_some(index)
    }

    /// How well a rock fits the place, 0 to 1, without its slope and its size. Next to a rock (`by_rock`) there is always another one.
    pub(super) fn rock_fits(&self, row: &RockRow, site: &Site, by_rock: bool) -> f64 {
        if row.cover {
            return stones(row, loose_rock(site));
        }
        let size = if by_rock { 1.0 } else { self.rows.size_chances[row.kind][((row.stones[0] * 8.0) as usize).min(7)] };
        let soil = smooth(row.most_soil, row.most_soil * 0.5, site.soil_depth).sqrt();
        size * if soil > LEAST { soil } else { 0.0 } * stones(row, site.ground.stones)
    }

    /// The plant of the point. `free`: nothing else stands there, so one can. `light` is in percent.
    pub(super) fn pick_plants(&self, seat: &Seat, cover: bool, light: f64, free: bool) -> Plants {
        let candidates = self.candidates(seat, cover, light);
        if candidates.is_empty() {
            return Plants::default();
        }
        let light_below = (!cover).then(|| light_through(&candidates));
        let best = candidates.iter().map(|candidate| candidate.chance).fold(0.0, f64::max);
        let stands = free && seat.draw(5, 24 + seat.point.number / 27) < best;
        Plants { chosen: stands.then(|| self.pick_species(seat, cover, &candidates)), light: light_below }
    }

    fn candidates(&self, seat: &Seat, cover: bool, light: f64) -> Vec<Candidate> {
        let parent = if cover { seat.parent.cover } else { seat.parent.large };
        let rows = &self.plants_at[(seat.depth - DEPTHS.start()) as usize][usize::from(cover)];
        let [factor, shift] = if cover { [359, 13] } else { [277, 7] };
        let mut found: Vec<Candidate> = Vec::new();
        let mut viable = 0;
        // Rows of one species often follow each other, and the place is the same for all of them.
        let (mut species, mut possible, mut suited) = (None, false, None);
        for &index in rows {
            let row = &self.rows.plants[index];
            if species != Some(row.species) {
                (species, possible, suited) = (Some(row.species), can_grow(&row.climate, seat.site), None);
            }
            if !possible {
                continue;
            }
            let share = seat.share(Asset::Plant(index), row.size, row.share, parent);
            if share == 0.0 {
                continue;
            }
            let Some(suited) = suited.get_or_insert_with(|| suits(&row.climate, seat.site, light)) else { continue };
            let growth = grow(row, suited);
            let chance = in_16_bits(growth.chance * share);
            let useless = if cover { chance == 0.0 || viable == COVER_ROWS } else { growth.in_the_sun == 0.0 };
            if useless {
                continue;
            }
            viable += 1;
            let weight = row.weight * chance;
            let known = found.iter().position(|candidate| candidate.species == row.species);
            let place = match known {
                Some(place) => {
                    let candidate = &mut found[place];
                    let total = candidate.weight + weight;
                    if seat.draw(factor, (index as u32).wrapping_mul(31) + shift) * total < weight {
                        candidate.row = index;
                    }
                    candidate.weight = in_16_bits(total);
                    candidate.chance = candidate.chance.max(chance);
                    place
                }
                None if found.len() == SPECIES => continue,
                None => {
                    found.push(Candidate { species: row.species, row: index, chance, weight: in_16_bits(weight), shade_chance: 0.0, shade: 0.0, models: 0.0 });
                    found.len() - 1
                }
            };
            let (candidate, models) = (&mut found[place], row.models.len() as f64);
            candidate.models += models;
            candidate.shade = in_16_bits(candidate.shade + shade(row, growth.vitality) * models);
            candidate.shade_chance = in_16_bits(candidate.shade_chance + growth.in_the_sun * row.top_width);
        }
        found
    }

    /// A species by its chance and its weight, then a model of its row.
    fn pick_species(&self, seat: &Seat, cover: bool, candidates: &[Candidate]) -> Picked {
        let weights: Vec<f64> = candidates.iter().map(|candidate| candidate.chance * self.rows.plants[candidate.row].climate.dominance).collect();
        let limit = if cover { seat.draw(131, 2) } else { seat.draw(1, 0) } * weights.iter().sum::<f64>();
        let (mut sum, mut place) = (0.0, 0);
        for step in 0..candidates.len() {
            if sum >= limit {
                break;
            }
            let next = (step + seat.point.random as usize) % candidates.len();
            if cover || candidates[next].chance > 0.0 {
                sum += weights[next];
                place = next;
            }
        }
        let index = candidates[place].row;
        let row = &self.rows.plants[index];

        let limit = seat.draw(1, seat.point.number / 89);
        let first = (seat.point.random + seat.point.number / 117) as usize;
        let (mut sum, mut model) = (0.0, first % row.models.len());
        for step in 0..row.models.len() {
            if sum >= limit {
                break;
            }
            model = (first + step) % row.models.len();
            sum += row.models[model].weight / row.weight;
        }
        Picked { row: index, model, health: health(&row.climate, seat.site) }
    }
}

/// The light that comes through the plants that can stand at a point: each species may be there.
fn light_through(candidates: &[Candidate]) -> f64 {
    let (mut none, mut shade, mut models) = (1.0, 0.0, 0.0);
    for candidate in candidates.iter().filter(|candidate| candidate.shade_chance > LEAST_SHADE) {
        none *= 1.0 - candidate.shade_chance.clamp(0.0, 1.0);
        if candidate.shade > 0.0 {
            shade += candidate.shade;
            models += candidate.models;
        }
    }
    let mean = if models > 0.0 { (shade / models).clamp(0.0, 1.0) } else { 0.0 };
    1.0 - mean * (1.0 - none)
}

/// The shade under a plant, from that of its stages of growth.
fn shade(row: &PlantRow, vitality: f64) -> f64 {
    let stages = &row.climate.shade;
    if stages.is_empty() {
        return 0.0;
    }
    let stage = (stages.len() as f64 * vitality).clamp(0.0, (stages.len() - 1) as f64);
    let [below, above] = [stage.floor(), stage.ceil()].map(|stage| stages[stage as usize]);
    below + (above - below) * stage.fract()
}

/// The part of the ground around with a soil that the species takes.
fn good_soil(needs: &Climate, site: &Site) -> f64 {
    let bad: f64 = site.ground.soils.iter().enumerate().filter(|(soil, _)| needs.bad_soils >> soil & 1 == 1).map(|(_, part)| part).sum();
    (1.0 - bad).clamp(0.0, 1.0)
}

/// How a place is for a species.
pub(super) struct Suits {
    /// 0 to 1, without the light.
    pub vitality: f64,
    pub light: f64,
}

/// Whether the place is in all ranges of the species.
pub(super) fn can_grow(needs: &Climate, site: &Site) -> bool {
    let ground = &site.ground;
    let ([least_soil, ..], [lowest, highest, ..]) = (needs.soil, needs.elevation);
    within(needs.slope, ground.slope) && site.soil_depth >= least_soil && within([lowest, highest], ground.stand)
        && needs.temperature.allows(site.temperature) && needs.rain.allows(site.rain) && needs.stones.allows(ground.stones)
        && needs.bad_seeds & site.seeds == 0 && !(needs.hates_snow && site.snow)
}

/// How the place is for a species that [`can_grow`]. `None` where it still cannot stand. The vitality is a product of one part for each
/// need, then of the history.
pub(super) fn suits(needs: &Climate, site: &Site, light: f64) -> Option<Suits> {
    let ground = &site.ground;
    let [least_soil, most_soil, soil_power] = needs.soil;
    let [lowest, highest, low_power, high_power] = needs.elevation;
    let half_way = (lowest + highest) / 2.0;
    let mut vitality = good_soil(needs, site)
        * needs.temperature.of(site.temperature)
        * needs.rain.of(site.rain)
        * power(smooth(least_soil, (least_soil + most_soil) / 2.0, site.soil_depth), soil_power)
        * power(smooth(lowest, half_way, ground.stand), low_power)
        * power(smooth(highest, half_way, ground.stand), high_power)
        * needs.stones.of(ground.stones);
    if vitality <= LEAST {
        return None;
    }
    for (bands, noise) in needs.history.iter().zip(site.history) {
        for ((mode, part), noise) in needs.history_modes.iter().zip(bands).zip(noise) {
            let factor = match mode {
                HistoryMode::Dependency => 1.0 + (noise - 1.0) * part,
                HistoryMode::Exclude => 1.0 - noise * part,
                HistoryMode::MidGrey => ((noise - 0.5) * part + 0.5) * 2.0,
            };
            vitality = (vitality * factor).clamp(0.0, 1.0);
        }
    }
    Some(Suits { vitality, light: needs.light.of(light) })
}

fn grow(row: &PlantRow, place: &Suits) -> Growth {
    let (needs, mut vitality) = (&row.climate, place.vitality);
    if !needs.shade.is_empty() {
        let (stage, [first, last]) = (needs.shade.len() as f64 * vitality, row.stages);
        vitality *= smooth(first - 1.0, first, stage) * smooth(last + 2.0, last + 1.0, stage);
    }
    let in_the_sun = if vitality > LEAST { vitality } else { 0.0 };
    let vitality = place.in_light(vitality);
    Growth { vitality, in_the_sun, chance: needs.chance(row.covers_all, vitality) }
}

impl Suits {
    pub(super) fn in_light(&self, vitality: f64) -> f64 {
        if self.light > LEAST { vitality * self.light } else { 0.0 }
    }
}

impl Climate {
    /// How likely a plant stands at its place.
    pub(super) fn chance(&self, covers_all: bool, vitality: f64) -> f64 {
        if covers_all { sure(vitality) } else { self.sparsity * vitality }
    }
}

/// The chance of what covers all of its ground (`GroundCoverViabilityToSpawnChance`).
pub(super) fn sure(chance: f64) -> f64 {
    smooth(0.0, FULL_COVER, chance)
}

/// How healthy a plant is by its place, 0 to 1.
pub(super) fn health(needs: &Climate, site: &Site) -> f64 {
    healthy(needs, site, needs.rain.of(site.rain))
}

/// The same for the plants in the colour of the ground far away: there the game takes the temperature, as its text says
/// (`AssessVegetationVitality_BaseImpl`, and the tiles of two places, WOR-4996).
pub(super) fn far_health(needs: &Climate, site: &Site) -> f64 {
    healthy(needs, site, needs.temperature.of(site.temperature))
}

fn healthy(needs: &Climate, site: &Site, part: f64) -> f64 {
    if good_soil(needs, site) <= 0.0 {
        return 0.0;
    }
    let dry = if site.rain >= needs.rain.best { 1.0 } else { needs.rain.of(site.rain) };
    (part * dry * site.aspect).clamp(0.0, 1.0)
}
