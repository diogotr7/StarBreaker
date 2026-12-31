//! The light that the air scatters many times by the older rule of the game: [`Air::add_orders`].
//!
//! Where a body has `UseNewMultiscatterLut` off, the game does not use `first / (1 - part)`. It adds the light order by order
//! (`PrecomputeInscatterS`, `PrecomputeInscatterN`, `PrecomputeIrradianceN` and `PrecomputeMultiScattering` of the
//! `PlanetAtmospherics` shaders, WOR-4878), and stops after [`ORDERS`]:
//!
//! - The first order is the light that the air scatters one time, with its phase.
//! - To make the next order, the air scatters the light of the last one, and the light that the ground gives back, with the phase of
//!   each part ([`Sent`]). That light then goes through the air to each point.
//! - The ground gives back the sun for the second order, and for each later one the light of the sky of the order before the last. So with a
//!   ground that gives back more than it gets, each order adds more than the one before, and the number of orders counts.
//! - `many` is the mean light from all sides, summed over the orders. The ground that is seen directly is not in it, only its light
//!   after a scatter in the air. The clouds of the body are not in it either.
//! - The light of the sky on the ground is the sum of the same orders (`IrradianceTex`), and not made from `many`.
//!
//! The sums are finer than those of the game. A slice of the directions has the mean of the phase over it, as the Mie phase can be
//! narrower than a slice.

use std::f64::consts::PI;

use glam::DVec3;
use rayon::prelude::*;

use super::{Air, MANY_TABLE, Ray, Table, mie_phase, rayleigh_phase, side_of};

/// How many orders the game adds. It is not in the data of a body and not in the shaders. It was found from the table in a GPU frame of
/// `stanton2` (WOR-4878): 4 orders are within 1 % of it, 3 are 32 % off and 5 are 45 % off.
const ORDERS: usize = 4;

/// The directions that light comes from: heights below the horizon and over it, and slices of half a turn from the sun. The
/// other half is the same.
const HEIGHTS: usize = 32;
const SLICES: usize = 8;
const CELLS: usize = HEIGHTS * SLICES;
/// The samples of the phase in a slice.
const SAMPLES: usize = 4;
/// The directions that [`Sent`] has: the height, from down to up, and the turn from the sun, from 0 to half a turn.
const UPS: usize = 33;
const TURNS: usize = 13;

/// The light that the air sends on in each direction, for a density of 1: that of the Rayleigh and that of the Mie part.
/// For each point of the table `many` it has [`UPS`] lines of [`TURNS`].
pub(super) struct Sent(Vec<[DVec3; 2]>);

/// The directions at one height in the air.
struct Directions {
    radius: f64,
    ups: [f64; HEIGHTS],
    /// The solid angle of a cell with its other half.
    sizes: [f64; HEIGHTS],
    /// What the ground gives back of a light of 1, as it comes to this point: 0 over the horizon.
    ground: [DVec3; HEIGHTS],
    /// For each direction of [`Sent`] and each cell: the two phases times the solid angle.
    phases: Vec<[f64; 2]>,
}

impl Air {
    /// The table `many`, and what the air sends on in all orders but the last.
    pub(super) fn add_orders(&self) -> (Table, Sent) {
        let [suns, levels] = MANY_TABLE;
        let directions: Vec<_> = (0..levels).into_par_iter().map(|level| self.directions(level as f64 / (levels - 1) as f64)).collect();
        // Each vector has all suns of the first height, then those of the next one.
        let at = |point: usize| (&directions[point / suns], sun_at(point % suns));
        let points = || (0..suns * levels).into_par_iter();

        let mut light: Vec<DVec3> = points()
            .flat_map_iter(|point| {
                let (directions, sun_height) = at(point);
                (0..CELLS).map(move |cell| self.first_order(directions, cell, sun_height))
            })
            .collect();
        let mean = |light: &[DVec3]| -> Vec<DVec3> {
            points().map(|point| at(point).0.sum(cells_of(light, point), |_| 1.0) / (4.0 * PI)).collect()
        };
        let mut on_ground = by_sun(|sun| {
            let height = sun_at(sun);
            height.max(0.0) * self.sun_light(1.0, height)
        });
        let mut many = mean(&light);
        let mut all = vec![[DVec3::ZERO; 2]; suns * levels * UPS * TURNS];
        for _ in 1..ORDERS {
            let sent = Sent(points().flat_map_iter(|point| {
                let (directions, sun_height) = at(point);
                directions.send(cells_of(&light, point), sun_height, &on_ground)
            }).collect());
            // At the first height, the ground, all directions over the horizon go up.
            on_ground = by_sun(|sun| directions[0].sum(cells_of(&light, sun), |up| up.max(0.0)));
            light = points()
                .flat_map_iter(|point| {
                    let (directions, sun_height) = at(point);
                    let sent = &sent;
                    (0..CELLS).map(move |cell| self.arriving(sent, &directions.ray(self, cell, sun_height, middle(cell % SLICES))))
                })
                .collect();
            many.iter_mut().zip(mean(&light)).for_each(|(many, order)| *many += order);
            all.iter_mut().zip(sent.0).for_each(|(all, sent)| [0, 1].into_iter().for_each(|part| all[part] += sent[part]));
        }
        (Table { size: MANY_TABLE, values: many }, Sent(all))
    }

    /// The light that comes along a ray from air that sends this on.
    pub(super) fn arriving(&self, sent: &Sent, ray: &Ray) -> DVec3 {
        let mut light = DVec3::ZERO;
        self.walk(ray, |step| {
            let up = (ray.radius * ray.up + step.at) / step.radius;
            let [by_rayleigh, by_mie] = sent.at(self.level(step.radius), up.clamp(-1.0, 1.0), step.sun_height, ray.to_sun);
            light += step.rayleigh * by_rayleigh + step.mie * by_mie;
        });
        light
    }

    /// The light of one scatter in a cell.
    fn first_order(&self, directions: &Directions, cell: usize, sun_height: f64) -> DVec3 {
        let sums = self.sums(&directions.ray(self, cell, sun_height, middle(cell % SLICES)), 1.0, None);
        let [rayleigh, mie] = self.phases([directions.ups[cell / SLICES], sun_height], slice(cell % SLICES));
        (sums.rayleigh + sums.night) * rayleigh + sums.mie * mie
    }

    fn directions(&self, level: f64) -> Directions {
        let radius = (1.0 + (level * self.horizon).powi(2)).sqrt();
        let horizon = -side_of(1.0 / radius);
        // They are close together at the horizon, where the light changes fast, and straight up and down, where a sun has its haze.
        let half = HEIGHTS / 2;
        let (mut ups, mut sizes) = ([0.0; HEIGHTS], [0.0; HEIGHTS]);
        for (index, (place, weight)) in gauss(half).into_iter().enumerate() {
            for (index, [from, to]) in [(index, [-1.0, horizon]), (half + index, [horizon, 1.0])] {
                ups[index] = from + (to - from) * place;
                sizes[index] = (to - from) * weight * 2.0 * PI / SLICES as f64;
            }
        }
        let ground = std::array::from_fn(|index| {
            if index < half { self.ground * self.through(self.depth(&self.ray(radius, ups[index], 0.0, 0.0))) } else { DVec3::ZERO }
        });
        let phases = (0..UPS * TURNS)
            .flat_map(|to| {
                let (up, turn) = (2.0 * (to / TURNS) as f64 / (UPS - 1) as f64 - 1.0, (to % TURNS) as f64 / (TURNS - 1) as f64 * PI);
                (0..CELLS).map(move |cell| {
                    let height = cell / SLICES;
                    // The cell and its other half.
                    let turns = slice(cell % SLICES).flat_map(|from| [turn - from, turn + from]);
                    self.phases([up, ups[height]], turns).map(|phase| phase * sizes[height])
                })
            })
            .collect();
        Directions { radius, ups, sizes, ground, phases }
    }

    /// The mean of the two phases between two directions, given as their heights and the turns between them.
    fn phases(&self, [first, second]: [f64; 2], turns: impl Iterator<Item = f64>) -> [f64; 2] {
        let (straight, across) = (first * second, side_of(first) * side_of(second));
        let (mut count, mut sums) = (0.0, [0.0; 2]);
        for turn in turns {
            let cosine = straight + across * turn.cos();
            sums[0] += rayleigh_phase(cosine);
            sums[1] += mie_phase(self.mie_g, cosine);
            count += 1.0;
        }
        sums.map(|sum| sum / count)
    }
}

impl Directions {
    fn ray(&self, air: &Air, cell: usize, sun_height: f64, turn: f64) -> Ray {
        let up = self.ups[cell / SLICES];
        air.ray(self.radius, up, sun_height, up * sun_height + side_of(up) * side_of(sun_height) * turn.cos())
    }

    /// The sum of the light of all cells times a factor of their heights.
    fn sum(&self, light: &[DVec3], factor: impl Fn(f64) -> f64) -> DVec3 {
        light.chunks_exact(SLICES).enumerate().map(|(height, light)| light.iter().sum::<DVec3>() * self.sizes[height] * factor(self.ups[height])).sum()
    }

    /// What the air at this height sends on of this light and of that of the ground. `on_ground` is the light on the ground.
    fn send(&self, light: &[DVec3], sun_height: f64, on_ground: &Table) -> Vec<[DVec3; 2]> {
        let light: Vec<_> = light
            .iter()
            .enumerate()
            .map(|(cell, light)| {
                let up = self.ups[cell / SLICES];
                if cell / SLICES >= HEIGHTS / 2 {
                    return *light;
                }
                let to_sun = up * sun_height + side_of(up) * side_of(sun_height) * middle(cell % SLICES).cos();
                let way = -self.radius * up - ((self.radius * up).powi(2) - self.radius * self.radius + 1.0).max(0.0).sqrt();
                let there = (self.radius * sun_height + to_sun * way).clamp(-1.0, 1.0);
                *light + self.ground[cell / SLICES] * on_ground.at([(there + 1.0) / 2.0, 0.0])
            })
            .collect();
        let sum = |phases: &[[f64; 2]]| {
            phases.iter().zip(&light).fold([DVec3::ZERO; 2], |[rayleigh, mie], (phases, light)| [rayleigh + *light * phases[0], mie + *light * phases[1]])
        };
        self.phases.chunks_exact(CELLS).map(sum).collect()
    }
}

impl Sent {
    /// `level` is the second coordinate of the tables, and the others are cosines: how far up the light goes on its way back to where it
    /// comes from, the height of the sun, and the cosine between that way and the sun.
    fn at(&self, level: f64, up: f64, sun_height: f64, to_sun: f64) -> [DVec3; 2] {
        let [suns, levels] = MANY_TABLE;
        let across = side_of(up) * side_of(sun_height);
        // Straight up and with the sun straight up, all turns are the same.
        let turn = if across > 0.0 { ((to_sun - up * sun_height) / across).clamp(-1.0, 1.0).acos() } else { 0.0 };
        let [level, sun, up, turn] = [(level, levels), ((sun_height + 1.0) / 2.0, suns), ((up + 1.0) / 2.0, UPS), (turn / PI, TURNS)].map(|(place, size)| {
            let at = place.clamp(0.0, 1.0) * (size - 1) as f64;
            let sample = (at as usize).min(size - 2);
            [(sample, 1.0 - (at - sample as f64)), (sample + 1, at - sample as f64)]
        });
        let mut light = [DVec3::ZERO; 2];
        for (level, by_level) in level {
            for (sun, by_sun) in sun {
                for (up, by_up) in up {
                    for (turn, by_turn) in turn {
                        let sent = &self.0[((level * suns + sun) * UPS + up) * TURNS + turn];
                        let weight = by_level * by_sun * by_up * by_turn;
                        light[0] += sent[0] * weight;
                        light[1] += sent[1] * weight;
                    }
                }
            }
        }
        light
    }
}

/// The height of the sun in a column of the table `many`.
fn sun_at(column: usize) -> f64 {
    2.0 * column as f64 / (MANY_TABLE[0] - 1) as f64 - 1.0
}

/// A light by the height of the sun, in the first axis.
fn by_sun(light: impl Fn(usize) -> DVec3) -> Table {
    let line: Vec<_> = (0..MANY_TABLE[0]).map(light).collect();
    Table { size: [line.len(), 2], values: line.repeat(2) }
}

fn cells_of(light: &[DVec3], point: usize) -> &[DVec3] {
    &light[point * CELLS..(point + 1) * CELLS]
}

/// The places and the weights of the sum of Gauss from 0 to 1.
fn gauss(count: usize) -> Vec<(f64, f64)> {
    let size = count as f64;
    (1..=count)
        .map(|index| {
            let mut root = -(PI * (index as f64 - 0.25) / (size + 0.5)).cos();
            // Newton: from this start, 8 steps reach all digits.
            let mut slope = 1.0;
            for _ in 0..8 {
                let (mut value, mut before) = (1.0, 0.0);
                for order in 1..=count {
                    let order = order as f64;
                    (value, before) = (((2.0 * order - 1.0) * root * value - (order - 1.0) * before) / order, value);
                }
                slope = size * (root * value - before) / (root * root - 1.0);
                root -= value / slope;
            }
            ((root + 1.0) / 2.0, 1.0 / ((1.0 - root * root) * slope * slope))
        })
        .collect()
}

/// The turn from the sun in the middle of a slice.
fn middle(slice: usize) -> f64 {
    (slice as f64 + 0.5) / SLICES as f64 * PI
}

fn slice(slice: usize) -> impl Iterator<Item = f64> {
    (0..SAMPLES).map(move |sample| (slice as f64 + (sample as f64 + 0.5) / SAMPLES as f64) / SLICES as f64 * PI)
}
