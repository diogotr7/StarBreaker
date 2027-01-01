//! The light of the air of a body, by the rule of the game: [`Air`].
//!
//! The game has a table of the light that is scattered many times and adds the light that is
//! scattered one time along each view ray (the `PlanetAtmospherics` shaders, WOR-4664):
//!
//! - Each body is a planet with a ground radius of [`GAME_RADIUS`]. That ground is the one of the air
//!   ([`Planet::air_radius`](super::Planet::air_radius)), which can be under the ground that you see. The
//!   heights in the data start there and are scaled with its radius, the coefficients are not. So the air
//!   of a body does not change when all its lengths change by one factor.
//! - The density of the Rayleigh and the Mie part is `exp(-height / scale)`. The absorption is a soft
//!   layer, `exp(-6 |x|^2.5)` with `x` = -1 to 1 through its thickness.
//! - The light to the viewer is the sum over the ray of
//!   `through * (rayleigh * phase * (sun + night) + mie * phase * sun + (rayleigh + mie) * many)`.
//!   The night light is a second, weak light from the side opposite to the sun.
//! - On some bodies the sunlight has a colour, [`SOLAR_IRRADIANCE`], in each place of the rule: in the first scatter, on the ground and
//!   on the clouds, and so in `many` too. The night light does not have it.
//! - `many`, the light after all further scatters, is taken as equal from all sides:
//!   `first / (1 - part)`. `first` is the mean light of one scatter and of the ground at that point,
//!   and `part` is how much of a light that is 1 everywhere the air scatters to that point.
//! - On a body with `UseNewMultiscatterLut` off, `many` and the light of the sky on the ground come from the older rule of the game, which adds
//!   the light order by order (`orders`, [`Air::add_orders`]).
//! - The ground has the light of the sun through the air and the light of the sky. That sun has a soft edge of the day ([`Air::sun_on_surface`]), the one in the air does not.
//! - Some bodies have a second table of `many`, with clouds in the air (`clouded`, [`Air::under`]). The light that the air
//!   sends to a viewer or to a cloud comes from that one. The light of the sky on the ground does not (WOR-4803).
//!
//! [`Air::eye`], [`Air::sun_light`] and [`Air::sky_light`] are for a sun of 1 W/m2 in front of the
//! air. [`Air::inside`] and [`Air::light_inside`] are what the nodes need to do the sum from a camera inside it.
//! Lengths in this file are in radii of the ground of the air, and a light is linear RGB.

use std::f64::consts::PI;

use glam::DVec3;
use rayon::prelude::*;
use starbreaker_nodes::{AirInside, AirLayer, AirPart, LightInside, SunGlow};

use super::{Atmosphere, SunHalo, VolumeClouds};
use clouded::CloudedLayer;
use orders::Sent;

mod clouded;
mod orders;

/// The ground radius of the game's air, in kilometres. A constant of the engine: it is in the
/// buffers of each frame that was captured on `stanton1` and `stanton4`, and not in the data of a body.
pub(super) const GAME_RADIUS: f64 = 6360.0;
/// The part of the Mie extinction that is scatter. A constant of the engine, seen in the same buffers.
pub(super) const MIE_ALBEDO: f64 = 0.9;
/// The sunlight in the air of a body with `UseSolarIrradiance`: `SolarIrradiance` of the shaders, seen in a GPU frame of `stanton2`
/// (WOR-4878). It is the spectrum of the sun at 680, 550 and 440 nm divided by 1.5. That spectrum is a table in the program of the
/// game, the one of the public code of Bruneton (`precomputed_atmospheric_scattering`), and it is not in the data of a body.
const SOLAR_IRRADIANCE: DVec3 = DVec3::new(1.474 / 1.5, 1.8504 / 1.5, 1.91198 / 1.5);

/// How finely the sums are done. The tests compare them with sums of 1500 steps.
const STEPS: usize = 50;
const DIRECTIONS: usize = 1024;
/// The samples of the two tables: along the first coordinate and by height.
const DEPTH_TABLE: [usize; 2] = [256, 64];
const MANY_TABLE: [usize; 2] = [64, 32];

/// The air of one body.
pub(super) struct Air {
    /// The radius of the top of the air.
    pub top: f64,
    /// From the top of the air to the horizon.
    horizon: f64,
    rayleigh: Part,
    mie: Part,
    /// `G`: how far the Mie part scatters forward.
    pub mie_g: f64,
    mie_ramp: [f64; 2],
    absorption: Layer,
    /// The light that the ground gives back, for a light of 1 on it.
    ground: DVec3,
    /// The colour of the sunlight. [`Air::sun_through`] does not have it, all other light of the sun here does.
    pub sun_color: DVec3,
    night: DVec3,
    /// By day and by night.
    sky_boost: [f64; 2],
    tint: DVec3,
    /// `SunAngularRadius`.
    pub sun_disc: f64,
    /// The sum of the three densities up to the top, by length of the way and height.
    depths: Table,
    /// `None` while it is made.
    many: Option<Table>,
    /// `many` with clouds in the air, on the bodies where the game has that.
    clouded: Option<Table>,
    /// What the air sends on by the older rule, on the bodies that have it.
    sent: Option<Sent>,
}

/// A part of the air that gets thinner with the height.
struct Part {
    scale: f64,
    /// Per ground radius, as all coefficients here.
    scatter: DVec3,
}

struct Layer {
    height: f64,
    half_thickness: f64,
    absorb: DVec3,
}

/// A ray in the air, up to the ground or the top.
struct Ray {
    /// The distance of its start from the centre.
    radius: f64,
    /// The cosine between the ray and up, at its start.
    up: f64,
    /// The height of the sun at its start, as a cosine.
    sun_height: f64,
    /// The cosine between the ray and the way to the sun.
    to_sun: f64,
    length: f64,
    hits_ground: bool,
}

/// The sums over a ray. The first two have no phase.
#[derive(Default)]
struct Sums {
    rayleigh: DVec3,
    mie: DVec3,
    night: DVec3,
    many: DVec3,
    /// How much the air scatters of a light that is 1 everywhere.
    part: DVec3,
    through: DVec3,
}

/// A step along a ray: `at` is the way to its middle, and the other places are those of its middle.
struct Step {
    at: f64,
    radius: f64,
    sun_height: f64,
    /// How much this part of the air scatters to the start of the ray, for a light of 1.
    rayleigh: DVec3,
    mie: DVec3,
}

/// What a viewer outside the air sees along one ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Eye {
    /// The light of the air is `rayleigh * rayleigh_phase + mie * mie_phase`.
    pub rayleigh: DVec3,
    pub mie: DVec3,
}

impl Air {
    /// The air whose ground has this radius in metres. The error says which value has no meaning.
    pub(super) fn new(atmosphere: &Atmosphere, radius: f64) -> Result<Self, String> {
        let Atmosphere { rayleigh, mie, absorption, .. } = atmosphere;
        for (name, value) in [("AtmoHeight", atmosphere.height), ("Rayleigh.HeightScale", rayleigh.height_scale), ("Mie.HeightScale", mie.height_scale)] {
            if !(value.is_finite() && value > 0.0) {
                return Err(format!("{name} of the air is {value}"));
            }
        }
        let height = |kilometres: f32| f64::from(kilometres) * 1000.0 / radius;
        let coefficient = |beta: [f32; 3]| rgb(beta) * GAME_RADIUS;
        let top = 1.0 + height(atmosphere.height);
        let mut air = Self {
            top,
            horizon: (top * top - 1.0).sqrt(),
            rayleigh: Part { scale: height(rayleigh.height_scale), scatter: coefficient(rayleigh.beta) },
            mie: Part { scale: height(mie.height_scale), scatter: coefficient(mie.beta) },
            mie_g: mie.g.into(),
            // The game measures the ray in the scaled world, and does not scale these two.
            mie_ramp: [mie.ramp_start, mie.ramp_distance].map(|kilometres| f64::from(kilometres) / GAME_RADIUS),
            absorption: Layer {
                height: height(absorption.layer_height),
                half_thickness: height(absorption.layer_thickness) / 2.0,
                absorb: coefficient(absorption.beta),
            },
            ground: rgb(atmosphere.ground.tint) * f64::from(atmosphere.ground.reflectance) / PI,
            sun_color: if atmosphere.solar_irradiance { SOLAR_IRRADIANCE } else { DVec3::ONE },
            night: rgb(atmosphere.night_sky.tint) * f64::from(atmosphere.night_sky.brightness),
            sky_boost: [atmosphere.shading.sky_boost, atmosphere.shading.night_sky_boost].map(f64::from),
            tint: rgb(atmosphere.shading.inscatter_tint),
            sun_disc: atmosphere.shading.sun_radius.into(),
            depths: Table { size: [0, 0], values: Vec::new() },
            many: None,
            clouded: None,
            sent: None,
        };
        air.depths = Table::fill(DEPTH_TABLE, |place| {
            let (radius, up) = air.way_at(place);
            air.depth(&air.ray(radius, up, 0.0, 0.0))
        });
        if atmosphere.new_multiscatter {
            air.many = Some(air.many_table(|radius, sun_height| air.many_scatters(radius, sun_height)));
        } else {
            let (many, sent) = air.add_orders();
            (air.many, air.sent) = (Some(many), Some(sent));
        }
        Ok(air)
    }

    /// The same air with these clouds in it. `radius` is that of [`Air::new`].
    pub(super) fn under(mut self, clouds: &VolumeClouds, radius: f64) -> Result<Self, String> {
        let layer = CloudedLayer::new(clouds.heights, &clouds.scattering, &clouds.in_air, radius)?;
        self.clouded = Some(self.many_table(|radius, sun_height| self.many_under_clouds(&layer, radius, sun_height)));
        Ok(self)
    }

    fn many_table(&self, many: impl Fn(f64, f64) -> DVec3 + Sync) -> Table {
        Table::fill(MANY_TABLE, |[sun, level]| many((1.0 + (level * self.horizon).powi(2)).sqrt(), 2.0 * sun - 1.0))
    }

    /// The light of the air to a viewer outside it, down to the distance `floor` from the centre: 1 is the ground of the air.
    /// `nearest`: the distance of the line of sight from the centre. The other two are at the floor that it hits, or
    /// else at the nearest point: `sun_height` is the cosine between up and the sun, and `to_sun` between the sight and the sun.
    pub(super) fn eye(&self, floor: f64, nearest: f64, hits_floor: bool, sun_height: f64, to_sun: f64) -> Eye {
        let ray = self.sight(floor, nearest, hits_floor, sun_height, to_sun);
        let sums = self.sums(&ray, self.ramp(ray.length), self.seen());
        Eye { rayleigh: self.tint * (sums.rayleigh + sums.night + sums.many / rayleigh_phase(to_sun)), mie: self.tint * sums.mie }
    }

    /// The part of the light from behind that air that a viewer outside it gets.
    pub(super) fn eye_through(&self, floor: f64, nearest: f64, hits_floor: bool) -> DVec3 {
        self.through(self.depth(&self.sight(floor, nearest, hits_floor, 0.0, 0.0)))
    }

    /// What lights a cloud at the distance `radius` from the centre: the part of the sun that comes through the air, and the light
    /// that the air scatters many times. The tint is not in them, and `sun_color` is not in the first: the rule of the clouds has
    /// powers of that part.
    pub(super) fn cloud_light(&self, radius: f64, sun_height: f64) -> [DVec3; 2] {
        [self.sun_through(radius, sun_height), self.many_at(self.seen(), radius, sun_height)]
    }

    /// The air for the nodes of a camera inside it. `light` is the image of [`Air::light_inside`] and `sky` that of [`Air::sky_light`]. `ground_radius` is that of the
    /// ground of the air in the unit of the mesh, and `sun` is the light of the lamp.
    pub(super) fn inside<'a>(&self, [light, sky]: [&'a str; 2], ground_radius: f64, sun: DVec3) -> AirInside<'a> {
        let Self { rayleigh, mie, absorption, .. } = self;
        AirInside {
            light,
            sky,
            ground_radius,
            top: self.top,
            rayleigh: AirPart { scale: rayleigh.scale, scatter: rayleigh.scatter.into(), extinction: rayleigh.scatter.into() },
            mie: AirPart { scale: mie.scale, scatter: mie.scatter.into(), extinction: (mie.scatter / MIE_ALBEDO).into() },
            mie_g: self.mie_g,
            mie_ramp: self.mie_ramp,
            // A layer with no thickness absorbs nothing.
            layer: (absorption.half_thickness > 0.0).then(|| AirLayer {
                height: absorption.height, half_thickness: absorption.half_thickness, extinction: absorption.absorb.into(),
            }),
            fog: None,
            sun_disc: self.sun_disc,
            glow: None,
            sun: (self.tint * sun).into(),
        }
    }

    /// The glow around the disc of the sun for a camera inside the air: the game scales its height as those of the air. `disc` is the angle
    /// between the centre of the disc and its edge, `sun` the light of the lamp and `radius` that of [`Air::new`].
    pub(super) fn sun_glow(&self, halo: &SunHalo, radius: f64, disc: f64, sun: DVec3) -> Result<Option<SunGlow>, String> {
        let [amount, g, scale] = [halo.intensity, halo.g, halo.height_scale].map(f64::from);
        if amount == 0.0 {
            return Ok(None);
        }
        if !(amount.is_finite() && amount > 0.0 && scale.is_finite() && scale > 0.0 && g.abs() < 1.0) {
            return Err(format!("SunDisc of the air is {halo:?}"));
        }
        Ok(Some(SunGlow { amount, scale: scale * 1000.0 / radius, g, disc, sun: sun.into(), tint: self.tint.into() }))
    }

    /// The light at a point of the air that each part of it scatters.
    pub(super) fn light_inside(&self, light: LightInside, radius: f64, sun_height: f64) -> DVec3 {
        match light {
            LightInside::Rayleigh => self.sun_light(radius, sun_height) + self.night * self.sun_through(radius, -sun_height),
            LightInside::Mie => self.sun_light(radius, sun_height),
            LightInside::Many => self.many_at(self.seen(), radius, sun_height),
        }
    }

    /// The light of the sky on flat ground at the distance `radius` from the centre, in W/m2.
    pub(super) fn sky_light(&self, radius: f64, sun_height: f64) -> DVec3 {
        let side = side_of(sun_height);
        let light: DVec3 = (0..DIRECTIONS)
            .map(|index| {
                // More directions near the zenith: their number has the cosine in it.
                let up = (1.0 - (index as f64 + 0.5) / DIRECTIONS as f64).sqrt();
                let ray = self.ray(radius, up, sun_height, up * sun_height + side_of(up) * side * turn(index).cos());
                // The older rule has no ramp, and knows from where the light comes that is scattered many times.
                let (ramp, many) = if self.sent.is_some() { (1.0, None) } else { (self.ramp(ray.length), self.many.as_ref()) };
                let sums = self.sums(&ray, ramp, many);
                let many = self.sent.as_ref().map_or(sums.many, |sent| self.arriving(sent, &ray));
                (sums.rayleigh + sums.night) * rayleigh_phase(ray.to_sun) + sums.mie * mie_phase(self.mie_g, ray.to_sun) + many
            })
            .sum();
        let [day, night] = self.sky_boost;
        light * (PI / DIRECTIONS as f64) * self.tint * (day + (night - day) * (-sun_height).clamp(0.0, 1.0))
    }

    /// `many` of the newer rule, at a point of the air.
    fn many_scatters(&self, radius: f64, sun_height: f64) -> DVec3 {
        let side = side_of(sun_height);
        let (mut first, mut part) = (DVec3::ZERO, DVec3::ZERO);
        for index in 0..DIRECTIONS {
            let up = 1.0 - (2 * index + 1) as f64 / DIRECTIONS as f64;
            let ray = self.ray(radius, up, sun_height, up * sun_height + side_of(up) * side * turn(index).cos());
            let sums = self.sums(&ray, 1.0, None);
            first += sums.rayleigh * rayleigh_phase(ray.to_sun) + sums.mie * mie_phase(self.mie_g, ray.to_sun) + sums.night / (4.0 * PI);
            if ray.hits_ground {
                let sun_height = ray.sun_height_at(ray.length, 1.0);
                first += sums.through * self.ground * sun_height.max(0.0) * self.sun_light(1.0, sun_height);
            }
            part += sums.part;
        }
        let directions = DIRECTIONS as f64;
        (first / directions) / (1.0 - part / directions)
    }

    /// The ray from the top of the air for [`Air::eye`].
    fn sight(&self, floor: f64, nearest: f64, hits_floor: bool, sun_height: f64, to_sun: f64) -> Ray {
        let down = side_of(nearest / self.top);
        let (radius, below) = if hits_floor { (floor, floor * side_of(nearest / floor)) } else { (nearest, 0.0) };
        // From the top to the point that `sun_height` belongs to.
        let way = self.top * down - below;
        let length = if hits_floor { way } else { 2.0 * way };
        Ray { radius: self.top, up: -down, sun_height: (radius * sun_height - way * to_sun) / self.top, to_sun, length, hits_ground: hits_floor }
    }

    fn ray(&self, radius: f64, up: f64, sun_height: f64, to_sun: f64) -> Ray {
        let hits_ground = is_below_horizon(radius, up);
        let nearest = (radius * up).powi(2) - radius * radius;
        let length = if hits_ground { -radius * up - (nearest + 1.0).max(0.0).sqrt() } else { -radius * up + (nearest + self.top * self.top).max(0.0).sqrt() };
        Ray { radius, up, sun_height, to_sun, length: length.max(0.0), hits_ground }
    }

    /// `RampStart` and `RampDistance`: a short ray has no Mie light.
    fn ramp(&self, length: f64) -> f64 {
        let [start, distance] = self.mie_ramp;
        if distance == 0.0 { 1.0 } else { ((length - start) / distance).clamp(0.0, 1.0) }
    }

    /// The densities at this distance from the centre: Rayleigh, Mie and absorption.
    fn density(&self, radius: f64) -> DVec3 {
        let height = radius - 1.0;
        let Layer { height: center, half_thickness, .. } = self.absorption;
        // A layer with no thickness absorbs nothing.
        let layer = if half_thickness == 0.0 { 0.0 } else { (-6.0 * ((height - center) / half_thickness).abs().powf(2.5)).exp() };
        DVec3::new((-height / self.rayleigh.scale).exp(), (-height / self.mie.scale).exp(), layer)
    }

    /// The densities, or their sums over a way, times their coefficients.
    fn extinction(&self, density: DVec3) -> DVec3 {
        self.rayleigh.scatter * density.x + self.mie.scatter * (density.y / MIE_ALBEDO) + self.absorption.absorb * density.z
    }

    fn through(&self, depth: DVec3) -> DVec3 {
        (-self.extinction(depth)).exp()
    }

    fn depth(&self, ray: &Ray) -> DVec3 {
        ray.steps().map(|(at, length)| self.density(ray.radius_at(at)) * length).sum()
    }

    fn sums(&self, ray: &Ray, ramp: f64, many: Option<&Table>) -> Sums {
        let mut sums = Sums::default();
        sums.through = self.walk(ray, |Step { radius, sun_height, rayleigh, mie, .. }| {
            let sun = self.sun_light(radius, sun_height);
            sums.rayleigh += rayleigh * sun;
            sums.mie += mie * ramp * sun;
            sums.night += rayleigh * self.night * self.sun_through(radius, -sun_height);
            sums.many += (rayleigh + mie * ramp) * self.many_at(many, radius, sun_height);
            sums.part += rayleigh + mie;
        });
        sums
    }

    /// The steps along a ray. Gives back what the air lets through on the whole way.
    fn walk(&self, ray: &Ray, mut visit: impl FnMut(Step)) -> DVec3 {
        let mut through = DVec3::ONE;
        for (at, length) in ray.steps() {
            let radius = ray.radius_at(at);
            let sun_height = ray.sun_height_at(at, radius);
            let density = self.density(radius);
            let extinction = self.extinction(density);
            // The light of a step with a constant density.
            let loss = -(-extinction * length).map(f64::exp_m1);
            let weight = through * loss.map_with(extinction, |loss, extinction| if extinction > 0.0 { loss / extinction } else { length });
            visit(Step { at, radius, sun_height, rayleigh: self.rayleigh.scatter * density.x * weight, mie: self.mie.scatter * density.y * weight });
            through *= 1.0 - loss;
        }
        through
    }

    /// The table of `many` for the light that the air sends to a viewer.
    fn seen(&self) -> Option<&Table> {
        self.clouded.as_ref().or(self.many.as_ref())
    }

    /// `many` of the rule from a table, 0 while that is made.
    fn many_at(&self, many: Option<&Table>, radius: f64, sun_height: f64) -> DVec3 {
        many.map_or(DVec3::ZERO, |many| many.at([(sun_height + 1.0) / 2.0, self.level(radius)]))
    }

    /// The sunlight at a point, 0 behind the ground.
    pub(super) fn sun_light(&self, radius: f64, sun_height: f64) -> DVec3 {
        self.sun_color * self.sun_through(radius, sun_height)
    }

    /// The sunlight on a surface at a point: `LightPassPS` of the game takes the part of a disc that the horizon does not cover (`ComputeSunDiscFraction`).
    /// With `SunAngularRadius` 1 that is 0.5 at the horizon and 0.86 at 30 degrees. Seven GPU frames have it (WOR-5082, the contract has the numbers).
    pub(super) fn sun_on_surface(&self, radius: f64, sun_height: f64) -> DVec3 {
        let light = self.sun_light(radius, sun_height);
        if self.sun_disc == 0.0 {
            return light;
        }
        let edge = (1.0 / radius).min(1.0);
        let place = ((sun_height + side_of(edge)) / (2.0 * edge * self.sun_disc) + 0.5).clamp(0.0, 1.0);
        light * (place * place * (3.0 - 2.0 * place))
    }

    /// The part of the sun that comes to a point, 0 behind the ground.
    pub(super) fn sun_through(&self, radius: f64, sun_height: f64) -> DVec3 {
        if is_below_horizon(radius, sun_height) {
            return DVec3::ZERO;
        }
        self.through(self.depths.at([self.way_place(radius, sun_height), self.level(radius)]))
    }

    /// The second coordinate of the tables: the distance to the horizon, 0 on the ground.
    fn level(&self, radius: f64) -> f64 {
        (radius * radius - 1.0).max(0.0).sqrt() / self.horizon
    }

    /// The first coordinate of `depths`: the way to the top, from the shortest to the longest one.
    fn way_place(&self, radius: f64, up: f64) -> f64 {
        let way = -radius * up + ((radius * up).powi(2) - radius * radius + self.top * self.top).max(0.0).sqrt();
        let [shortest, longest] = [self.top - radius, (self.level(radius) + 1.0) * self.horizon];
        (way - shortest) / (longest - shortest)
    }

    /// The other way round: the radius and the cosine of a place in `depths`.
    fn way_at(&self, [way, level]: [f64; 2]) -> (f64, f64) {
        let to_horizon = level * self.horizon;
        let radius = (1.0 + to_horizon * to_horizon).sqrt();
        let [shortest, longest] = [self.top - radius, to_horizon + self.horizon];
        let way = shortest + way * (longest - shortest);
        // At the top a way of 0 has no direction.
        let up = if way > 0.0 { (self.horizon.powi(2) - to_horizon.powi(2) - way * way) / (2.0 * radius * way) } else { 1.0 };
        (radius, up.clamp(-side_of(1.0 / radius), 1.0))
    }
}

impl Ray {
    fn radius_at(&self, way: f64) -> f64 {
        (self.radius * self.radius + way * way + 2.0 * self.radius * self.up * way).sqrt()
    }

    fn sun_height_at(&self, way: f64, radius: f64) -> f64 {
        ((self.radius * self.sun_height + self.to_sun * way) / radius).clamp(-1.0, 1.0)
    }

    /// The middle and the length of each step. They are short near the lowest point, where the air is
    /// dense, and there are [`STEPS`] on each side of it.
    fn steps(&self) -> impl Iterator<Item = (f64, f64)> {
        let (length, lowest) = (self.length, (-self.radius * self.up).clamp(0.0, self.length));
        let edge = move |index: usize| {
            let place = index as f64 / STEPS as f64 - 1.0;
            let side = if place < 0.0 { -lowest } else { length - lowest };
            lowest + side * place * place
        };
        (0..2 * STEPS).map(move |index| (edge(index), edge(index + 1))).filter(|(from, to)| to > from).map(|(from, to)| ((from + to) / 2.0, to - from))
    }
}

/// A table of evenly spaced samples, the first at 0 and the last at 1 on each axis.
struct Table {
    size: [usize; 2],
    values: Vec<DVec3>,
}

impl Table {
    fn fill(size: [usize; 2], value: impl Fn([f64; 2]) -> DVec3 + Sync) -> Self {
        let [columns, rows] = size;
        let place = |index: usize| [(index % columns) as f64 / (columns - 1) as f64, (index / columns) as f64 / (rows - 1) as f64];
        Self { size, values: (0..columns * rows).into_par_iter().map(|index| value(place(index))).collect() }
    }

    fn at(&self, place: [f64; 2]) -> DVec3 {
        let [(column, across), (row, along)] = [0, 1].map(|axis| {
            let last = self.size[axis] - 1;
            let at = place[axis].clamp(0.0, 1.0) * last as f64;
            let sample = (at as usize).min(last - 1);
            (sample, at - sample as f64)
        });
        let line = |row: usize| {
            let first = row * self.size[0] + column;
            self.values[first].lerp(self.values[first + 1], across)
        };
        line(row).lerp(line(row + 1), along)
    }
}

trait MapWith {
    fn map_with(self, other: DVec3, value: impl Fn(f64, f64) -> f64) -> DVec3;
}

impl MapWith for DVec3 {
    fn map_with(self, other: DVec3, value: impl Fn(f64, f64) -> f64) -> DVec3 {
        DVec3::new(value(self.x, other.x), value(self.y, other.y), value(self.z, other.z))
    }
}

fn rgb(values: [f32; 3]) -> DVec3 {
    DVec3::from_array(values.map(f64::from))
}

/// The sine that belongs to a cosine.
fn side_of(cosine: f64) -> f64 {
    (1.0 - cosine * cosine).max(0.0).sqrt()
}

fn is_below_horizon(radius: f64, up: f64) -> bool {
    up < -side_of(1.0 / radius)
}

/// The longitude of a direction. With this turn from one to the next they are spread evenly.
fn turn(index: usize) -> f64 {
    PI * (1.0 + 5f64.sqrt()) * (index as f64 + 0.5)
}

pub(super) fn rayleigh_phase(cosine: f64) -> f64 {
    3.0 / (16.0 * PI) * (1.0 + cosine * cosine)
}

/// Cornette and Shanks.
pub(super) fn mie_phase(g: f64, cosine: f64) -> f64 {
    3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g) * (1.0 + cosine * cosine) / (1.0 + g * g - 2.0 * g * cosine).powf(1.5)
}

#[cfg(test)]
mod tests;
