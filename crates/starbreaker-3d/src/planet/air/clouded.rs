//! The light that the air scatters many times on a body with clouds: [`Air::many_under_clouds`].
//!
//! Where a body has `UseNewMultiscatterLut`, the game makes the table `many` of the air with a cloud layer in it
//! (`PrecomputeMultiScatteringNew` of the `PlanetAtmospherics` shaders, WOR-4803). It is not the clouds that you see: it is one
//! mean layer for the whole body, [`CloudsInAir`]. Clouds dim the light below them, most of all the blue and the
//! green, and make the air above them brighter. The rule is that of the clear table, `first / (1 - part)`, with this in it:
//!
//! - A ray goes in and out of clouds by chance. How far it stays in one depends on the cover and on the size of a cloud.
//!   Each step has a density of its own, by chance too.
//! - The clouds on the way to the sun dim its light, also for the ground.
//! - A cloud gives light like a flat slab: the part of the sun that the slab sends back or lets through after at least one
//!   scatter, divided by the part of an even light that the slab stops.
//!
//! The chance is `pcg2d` with fixed seeds, as in the game, so the table is the same each time. The sums differ in two points
//! that do not change the mean: the night light and the sun are both added at each step, and there are fewer rays.
//! Against a copy of the shader for `stanton4`, half of the table is within 0.1 % and 95 % of it within 0.6 %.

use std::f64::consts::PI;

use glam::DVec3;

use super::{Air, GAME_RADIUS, MapWith, Ray, Table, mie_phase, rayleigh_phase, side_of, turn};
use crate::planet::clouds::{CloudScattering, CloudsInAir};

/// The shader has 2048. On the bodies that were measured, 95 % of the table with this many is within 0.4 to 2.4 % of one with 8192.
const RAYS: usize = 1024;
/// `NumInscatterIntegralSamples` of the shader.
const CELLS: u32 = 50;
/// `MaxSubStepsPerCell`, and the steps for a way up through the whole layer.
const MOST_STEPS: u32 = 32;
const LAYER_STEPS: f64 = 8.0;
/// The walks of light through a slab. With a quarter of them the table is 1.5 % off.
const WALKS: usize = 16384;
/// `CloudSlabMaxSteps`.
const WALK_STEPS: usize = 256;
/// The samples of the slab: the height of the sun, and the depth of the cloud from the first to the last of [`DEPTHS`].
const SLAB_TABLE: [usize; 2] = [32, 32];
const DEPTHS: [f64; 2] = [0.03, 30.0];

/// The mean cloud layer of a body. Lengths are in radii of the ground of the air.
pub(super) struct CloudedLayer {
    bottom: f64,
    top: f64,
    cover: f64,
    /// The mean of the density and its spread.
    density: [f64; 2],
    /// How sudden the edges at the bottom and the top are.
    edge: f64,
    /// The mean lengths of a cloud and of a gap.
    lengths: [f64; 2],
    extinction: DVec3,
    /// The depth of the whole layer for a density of 1.
    depth: DVec3,
    /// By the height of the sun and the depth: the parts that the slab sends back and lets through.
    slab: Table,
    /// By the depth, in the first axis: the part of an even light that the slab stops, for a cover of 1.
    stops: Table,
}

/// `pcg2d`: two numbers from 0 to 1 each time.
#[derive(Clone, Copy)]
struct Chance([u32; 2]);

impl Chance {
    fn next(&mut self) -> [f64; 2] {
        const FACTOR: u32 = 1_664_525;
        let [mut x, mut y] = self.0.map(|value| value.wrapping_mul(FACTOR).wrapping_add(1_013_904_223));
        for _ in 0..2 {
            x = x.wrapping_add(y.wrapping_mul(FACTOR));
            y = y.wrapping_add(x.wrapping_mul(FACTOR));
            x ^= x >> 16;
            y ^= y >> 16;
        }
        self.0 = [x, y];
        self.0.map(|value| f64::from(value >> 8) / f64::from(1u32 << 24))
    }
}

impl CloudedLayer {
    /// `heights` are the bottom and the top of the clouds in kilometres, and `radius` is that of the ground of the air in metres.
    pub(super) fn new(heights: [f32; 2], scattering: &CloudScattering, values: &CloudsInAir, radius: f64) -> Result<Self, String> {
        let height = |kilometres: f32, scale: f32| 1.0 + f64::from(kilometres) * f64::from(scale) * 1000.0 / radius;
        let (bottom, top) = (height(heights[0], values.bottom_scale), height(heights[1], values.top_scale));
        let cover = f64::from(values.cover);
        if !(bottom >= 1.0 && top > bottom && cover > 0.0 && cover <= 1.0) {
            return Err(format!("the clouds in the air are from {bottom} to {top} radii with a cover of {cover}"));
        }
        let (extinction, albedo) = values.coefficients(scattering)?;
        let length = (top - bottom) * f64::from(values.patch_size);
        let mut layer = Self {
            bottom,
            top,
            cover,
            density: [values.density, values.density_spread].map(f64::from),
            edge: values.edge.into(),
            lengths: [length, length * (1.0 - cover) / cover],
            extinction: extinction * GAME_RADIUS,
            depth: DVec3::ZERO,
            slab: Table::fill(SLAB_TABLE, |[sun_height, level]| walk_slab(scattering, albedo, depth_at(level), sun_height.max(0.02))),
            stops: Table { size: [0, 0], values: Vec::new() },
        };
        layer.depth = layer.extinction * layer.profile_mean(bottom, top) * (top - bottom);
        // The slab is one high here, so its clouds are as long as `patch_size`.
        let patch = f64::from(values.patch_size);
        let lengths = [patch, patch * (1.0 - cover) / cover];
        layer.stops = Table::fill([SLAB_TABLE[1], 2], |[level, _]| DVec3::splat(layer.stopped(lengths, depth_at(level)) / cover));
        Ok(layer)
    }

    /// How dense the layer is at a place in it: 1 in the middle, 0 at the edges and outside.
    fn profile(&self, radius: f64) -> f64 {
        (1.0 - self.place(radius).abs().powf(self.edge)).clamp(0.0, 1.0)
    }

    /// From -1 at the bottom to 1 at the top.
    fn place(&self, radius: f64) -> f64 {
        ((2.0 * radius - self.bottom - self.top) / (self.top - self.bottom)).clamp(-1.0, 1.0)
    }

    /// The mean of [`Self::profile`] between two distances from the centre.
    fn profile_mean(&self, from: f64, to: f64) -> f64 {
        let sum = |radius: f64| {
            let place = self.place(radius);
            place - place.signum() * place.abs().powf(self.edge + 1.0) / (self.edge + 1.0)
        };
        let length = self.place(to) - self.place(from);
        // The shader does the same: the quotient has no digits left.
        if length.abs() > 1e-4 { (sum(to) - sum(from)) / length } else { self.profile((from + to) / 2.0) }
    }

    /// The sum of [`Self::profile`] over a part of a straight way.
    fn profile_sum(&self, radius: f64, up: f64, [from, to]: [f64; 2]) -> f64 {
        if to <= from {
            return 0.0;
        }
        let at = |way: f64| (radius * radius + way * way + 2.0 * radius * up * way).sqrt();
        let lowest = -radius * up;
        if from < lowest && lowest < to {
            let low = radius * side_of(up);
            (lowest - from) * self.profile_mean(at(from), low) + (to - lowest) * self.profile_mean(low, at(to))
        } else {
            (to - from) * self.profile_mean(at(from), at(to))
        }
    }

    /// Two random numbers with the spread of the density.
    fn random_density(&self, [first, second]: [f64; 2]) -> f64 {
        let [mean, spread] = self.density;
        // The first can be 0. The least number of the shader is this one.
        let far = (-2.0 * first.max(2f64.powi(-32)).ln()).sqrt();
        (mean + spread * far * (2.0 * PI * second).sin()).clamp(0.0, 1.0)
    }

    /// The part of a level way that is in cloud. `inside` is at its start, and then at its end.
    fn cloudy_part(&self, lengths: [f64; 2], way: f64, inside: &mut bool, chance: &mut Chance) -> f64 {
        if way <= 0.0 {
            return if *inside { 1.0 } else { 0.0 };
        }
        let (mut at, mut cloudy) = (0.0, 0.0);
        for _ in 0..8 {
            let mean = lengths[usize::from(!*inside)];
            let length = (-(1.0 - chance.next()[0]).ln() * mean).min(way - at);
            cloudy += if *inside { length } else { 0.0 };
            at += length;
            if at >= way {
                return cloudy / way;
            }
            *inside = !*inside;
        }
        *inside = chance.next()[0] < self.cover;
        (cloudy + (way - at) * self.cover) / way
    }

    /// Whether a ray is in cloud after a level way outside the layer.
    fn after(&self, inside: bool, way: f64, chance: f64) -> bool {
        // With no gaps the shader has this factor in place of 0.
        let stays = (-way / (self.lengths[0] * (1.0 - self.cover).max(1e-4))).exp();
        let start = if inside { 1.0 } else { 0.0 };
        chance < self.cover + (start - self.cover) * stays
    }

    /// The part of the light from `height`, a cosine, that comes through the clouds.
    fn shadow(&self, radius: f64, height: f64, density: f64, mut inside: bool, chance: &mut Chance) -> DVec3 {
        let near = radius.clamp(self.bottom, self.top);
        let mut climb = if height >= 0.0 { self.top - near } else { near - self.bottom };
        let cloudy = if climb <= 0.0 && height >= 0.0 {
            0.0
        } else {
            if climb <= 0.0 {
                inside = chance.next()[0] < self.cover;
                climb = self.top - self.bottom;
            }
            let slant = side_of(height) / height.abs().max(1e-3);
            inside = self.after(inside, (radius - near).abs() * slant, chance.next()[0]);
            self.cloudy_part(self.lengths, climb * slant, &mut inside, chance)
        };
        let (here, there) = (density * cloudy, self.cover * self.density[0]);
        let Some([top_in, top_out]) = ways(radius, height, self.top) else {
            return DVec3::ONE;
        };
        let depth = match ways(radius, height, self.bottom) {
            // The way goes through the layer two times, or one time from below.
            Some([bottom_in, bottom_out]) => {
                let (last, first) = if bottom_in > top_in { (there, here) } else { (here, there) };
                self.profile_sum(radius, height, [bottom_out, top_out]) * last + self.profile_sum(radius, height, [top_in, bottom_in]) * first
            }
            None => self.profile_sum(radius, height, [top_in, top_out]) * here,
        };
        (-self.extinction * depth).exp()
    }

    /// The steps for a part of a ray.
    fn steps(&self, ray: &Ray, from: f64, length: f64) -> u32 {
        let (start, end) = (ray.radius_at(from), ray.radius_at(from + length));
        let lowest = -ray.radius * ray.up;
        let low = if from < lowest && lowest < from + length { ray.radius * side_of(ray.up) } else { start.min(end) };
        let high = start.max(end);
        if low >= self.top || high <= self.bottom {
            return 1;
        }
        ((LAYER_STEPS * (high - low) / (self.top - self.bottom)).ceil() as u32).clamp(1, MOST_STEPS)
    }

    /// The light that cloud of this density sends down and up for a light of 1 from `sun_height`, per part of a ray that it stops.
    fn gives(&self, density: f64, sun_height: f64) -> [DVec3; 2] {
        let [mut back, mut through] = [DVec3::ZERO; 2];
        for channel in 0..3 {
            let depth = self.depth[channel] * density;
            if depth <= 0.0 {
                continue;
            }
            let [first, last] = DEPTHS;
            let level = (depth / first).ln() / (last / first).ln();
            let thin = (depth / first).min(1.0);
            let parts = self.slab.at([sun_height, level]) * thin;
            let stops = (self.stops.at([level, 0.0]).x * thin).max(1e-4);
            back[channel] = parts.x / stops;
            through[channel] = parts.y / stops;
        }
        [back / PI, through / PI]
    }

    /// The part of an even light that a slab of this depth and height 1 stops.
    fn stopped(&self, lengths: [f64; 2], depth: f64) -> f64 {
        const DIRECTIONS: usize = 16;
        let mut chance = Chance([0, 0x2545_F491]);
        let sum: f64 = (0..WALKS)
            .map(|walk| {
                let up = ((walk % DIRECTIONS) as f64 + 0.5) / DIRECTIONS as f64;
                let way = side_of(up) / (LAYER_STEPS * up);
                let mut inside = chance.next()[0] < self.cover;
                let cloudy: f64 = (0..LAYER_STEPS as usize).map(|_| self.cloudy_part(lengths, way, &mut inside, &mut chance)).sum();
                2.0 * up * (1.0 - (-depth * cloudy / LAYER_STEPS / up).exp())
            })
            .sum();
        sum / WALKS as f64
    }
}

impl Air {
    /// `many` of the rule with clouds, at a point of the air.
    pub(super) fn many_under_clouds(&self, clouds: &CloudedLayer, radius: f64, sun_height: f64) -> DVec3 {
        let side = side_of(sun_height);
        let (mut first, mut part) = (DVec3::ZERO, DVec3::ZERO);
        for index in 0..RAYS {
            let up = 1.0 - (2 * index + 1) as f64 / RAYS as f64;
            let ray = self.ray(radius, up, sun_height, up * sun_height + side_of(up) * side * turn(index).cos());
            let [light, scattered] = self.sums_in_clouds(clouds, &ray, Chance([index as u32, 28_419_547]));
            first += light;
            part += scattered;
        }
        let rays = RAYS as f64;
        (first / rays) / (1.0 - part / rays)
    }

    /// The light of one scatter along a ray with the light of the ground, and how much the air scatters of a light that is 1 everywhere.
    fn sums_in_clouds(&self, clouds: &CloudedLayer, ray: &Ray, mut chance: Chance) -> [DVec3; 2] {
        let phases = [rayleigh_phase(ray.to_sun), mie_phase(self.mie_g, ray.to_sun)];
        let (mut light, mut part, mut through) = (DVec3::ZERO, DVec3::ZERO, DVec3::ONE);
        let mut inside = chance.next()[0] < clouds.cover;
        let shift = chance.next()[0];
        let cell = ray.length / f64::from(CELLS);
        for index in 0..CELLS {
            let from = f64::from(index) * cell;
            let steps = clouds.steps(ray, from, cell);
            let length = cell / f64::from(steps);
            for step in 0..steps {
                let at = from + (f64::from(step) + shift) * length;
                let mut here = Chance([chance.0[0], chance.0[1] ^ (index * MOST_STEPS + step + 1).wrapping_mul(0x9E37_79B9)]);
                let change = here.next()[0];
                let density = clouds.random_density(here.next());
                let mut to_light = Chance([here.0[0] ^ 0x7F4A_7C15, here.0[1]]);
                let radius = ray.radius_at(at).max(1.0);
                let sun_height = ray.sun_height_at(at, radius);

                let way = length * side_of(ray.up) * ray.radius / radius;
                let cloud = if clouds.bottom < radius && radius < clouds.top {
                    density * clouds.cloudy_part(clouds.lengths, way, &mut inside, &mut here) * clouds.profile(radius)
                } else {
                    inside = clouds.after(inside, way, change);
                    0.0
                };
                let air = self.density(radius);
                let extinction = self.extinction(air) + clouds.extinction * cloud;
                // The light of a step with a constant density.
                let loss = -(-extinction * length).map(f64::exp_m1);
                let weight = through * loss.map_with(extinction, |loss, extinction| if extinction > 0.0 { loss / extinction } else { length });
                let (rayleigh, mie) = (self.rayleigh.scatter * air.x * weight, self.mie.scatter * air.y * weight);

                let lights = [
                    (sun_height, self.sun_color, rayleigh * phases[0] + mie * phases[1]),
                    (-sun_height, self.night, rayleigh / (4.0 * PI)),
                ];
                for (height, color, scattered) in lights {
                    let clear = self.sun_through(radius, height);
                    if clear == DVec3::ZERO {
                        continue;
                    }
                    light += scattered * color * clear * clouds.shadow(radius, height, density, inside, &mut to_light);
                    if cloud > 0.0 && height > 0.0 {
                        let [back, on] = clouds.gives(density, height.max(0.01));
                        // A ray that looks up sees the lower side of the cloud.
                        let looks_up = ray.radius * ray.up + at > 0.0;
                        let over = color * self.sun_through(clouds.top, height) * height;
                        light += clouds.extinction * cloud * weight * over * if looks_up { on } else { back };
                    }
                }
                part += rayleigh + mie;
                through *= 1.0 - loss;
            }
        }
        if ray.hits_ground {
            let sun_height = ray.sun_height_at(ray.length, 1.0);
            if sun_height > 0.0 {
                let density = clouds.random_density(chance.next());
                let shadow = clouds.shadow(1.0, sun_height, density, inside, &mut chance);
                light += through * self.ground * sun_height * self.sun_light(1.0, sun_height) * shadow;
            }
        }
        [light, part]
    }
}

/// Where a way goes into a ball around the centre and out of it, 0 for what lies behind.
fn ways(radius: f64, up: f64, ball: f64) -> Option<[f64; 2]> {
    let half = ball * ball - (radius * side_of(up)).powi(2);
    (half >= 0.0).then(|| [-half.sqrt(), half.sqrt()].map(|half| (half - radius * up).max(0.0)))
}

/// The depth of a cloud at a place from 0 to 1 in the tables of the slab.
fn depth_at(level: f64) -> f64 {
    let [first, last] = DEPTHS;
    first * (last / first).powf(level)
}

/// Follows light through a slab: the parts that come out at the top and at the bottom after at least one scatter.
fn walk_slab(scattering: &CloudScattering, albedo: f64, depth: f64, sun_height: f64) -> DVec3 {
    let [forward, backward, preferred] = [scattering.forward, scattering.backward, scattering.preferred].map(f64::from);
    // Light that is still inside at the end comes out at the nearer side. This is the shader's estimate of it.
    let edge = 0.71 / (1.0 - (forward + (backward - forward) * preferred));
    let mut chance = Chance([0, 0x5BD1_E995]);
    let (mut back, mut on) = (0.0, 0.0);
    'walks: for _ in 0..WALKS {
        let (mut height, mut up, mut scattered) = (depth, -sun_height, false);
        for _ in 0..WALK_STEPS {
            let [way, stays] = chance.next();
            height += up * -(1.0 - way).max(1e-7).ln();
            if height >= depth || height <= 0.0 {
                if scattered {
                    *(if height >= depth { &mut back } else { &mut on }) += 1.0;
                }
                continue 'walks;
            }
            scattered = true;
            if stays >= albedo {
                continue 'walks;
            }
            let [side, angle] = chance.next();
            let bend = henyey_greenstein(if side < preferred { backward } else { forward }, angle);
            let turn = (2.0 * PI * chance.next()[0]).cos();
            up = (up * bend + side_of(up) * side_of(bend) * turn).clamp(-1.0, 1.0);
        }
        let up = ((height + edge) / (depth + 2.0 * edge)).clamp(0.0, 1.0);
        back += up;
        on += 1.0 - up;
    }
    DVec3::new(back, on, 0.0) / WALKS as f64
}

/// The cosine of a scatter for a random number from 0 to 1.
fn henyey_greenstein(g: f64, chance: f64) -> f64 {
    if g.abs() < 1e-3 {
        return 2.0 * chance - 1.0;
    }
    let part = (1.0 - g * g) / (1.0 - g + 2.0 * g * chance);
    (1.0 + g * g - part * part) / (2.0 * g)
}
