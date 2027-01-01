//! The light on the ground that the light meter of the game reads: [`Surroundings`] and [`share`] (WOR-5032).
//!
//! The shader `ExposureIncident` takes a small ball at each of 128 places in view and the mean light on its surface. The side to the camera
//! counts more: the weight of a direction `n` on the ball is `1 + n.c`, where `c` is the way to the camera. So of a light from the direction `l` the
//! meter gets the part `1/4 + c.l / 6`, from 1/12 for a sun behind the scene to 5/12 for one behind the camera. The 64 directions of the game are
//! within 0.013 of that.
//!
//! The ball gets the sun at the height of the camera and the light probe of the planet, which is a picture of the ground and the sky around the
//! camera. The probe replaces the light of the sky. We have no such picture, so [`Surroundings`] looks at our own ground, with its hills.
//!
//! The sun lamp of a scene can turn, so [`by_sun`] gives the number for each place of the sun as curves that Blender can follow.
//!
//! Not in it: the air between the camera and the ground, the objects, and the shadow of the hills and the clouds.

use std::f64::consts::{PI, TAU};

use glam::DVec3;
use rayon::prelude::*;
use starbreaker_nodes::SunStep;

use super::air::Air;
use super::ground_view::GroundView;

/// The directions that [`Surroundings`] looks in. Chosen, like the two numbers below.
const SIGHTS: usize = 1024;
/// The finest ground that counts, in metres.
const FINEST: f64 = 1.0;
/// The steps to the ground are at least this part of the way so far.
const STRIDE: f64 = 0.02;
/// The heights and the sides of the sun in [`by_sun`], and the distances from the centre in [`Surroundings::skies`]. Chosen.
const SUN_HEIGHTS: usize = 129;
const SUN_SIDES: usize = 8;
const SKY_LEVELS: usize = 4;
/// The sine of the last height, 2.6 degrees from straight up, where the sides of the sun still have a direction. Chosen.
const HIGHEST_SUN: f64 = 0.999;

/// The part of a light from the direction `light` that the meter gets. `to_camera` is the way from the scene to the camera.
pub(super) fn share(to_camera: DVec3, light: DVec3) -> f64 {
    0.25 + to_camera.dot(light) / 6.0
}

/// The ground around a camera, in the axes of the body.
pub(super) struct Surroundings {
    /// From the centre of the body, in metres.
    camera: DVec3,
    sights: Vec<Sight>,
}

struct Sight {
    direction: DVec3,
    /// `None`: the sky.
    ground: Option<Spot>,
}

struct Spot {
    /// From the centre of the body, in metres.
    place: DVec3,
    normal: DVec3,
    /// Linear RGB.
    albedo: DVec3,
}

impl Surroundings {
    pub(super) fn of(ground: &GroundView, camera: DVec3) -> Self {
        let sights = (0..SIGHTS).into_par_iter()
            .map(|index| {
                let direction = even_direction(index);
                let spot = way_to_ground(camera, direction, ground.ceiling(), |up, step| ground.surface(up, step)).map(|way| {
                    let up = (camera + direction * way).normalize();
                    // The width of a sight where it meets the ground.
                    let step = (way * (4.0 * PI / SIGHTS as f64).sqrt()).max(FINEST);
                    let place = up * ground.surface(up, step);
                    let side = |axis: DVec3| {
                        let [there, back] = [step, -step].map(|step| (place + axis * step).normalize());
                        there * ground.surface(there, step) - back * ground.surface(back, step)
                    };
                    let (east, north) = up.any_orthonormal_pair();
                    let normal = side(east).cross(side(north)).normalize();
                    Spot { place, normal: normal * normal.dot(up).signum(), albedo: DVec3::from_array(ground.color_at(up, step).map(f64::from)) }
                });
                Sight { direction, ground: spot }
            })
            .collect();
        Self { camera, sights }
    }

    /// What the meter reads for a sun of 1 W/m2 in front of the air: the sun, and the light of the ground and the sky. `air_radius` is the ground of
    /// the air in metres.
    pub(super) fn light(&self, air: &Air, air_radius: f64, to_camera: DVec3, sun: DVec3) -> [DVec3; 2] {
        self.light_under(air, air_radius, |radius, height| air.sky_light(radius, height), to_camera, sun)
    }

    /// [`Air::sky_light`] as a table over the places of the camera and the ground: quick enough for many suns.
    pub(super) fn skies(&self, air: &Air, air_radius: f64) -> impl Fn(f64, f64) -> DVec3 + Sync + use<> {
        let places = self.sights.iter().filter_map(|sight| sight.ground.as_ref()).map(|spot| spot.place.length()).chain([self.camera.length()]);
        let (low, high) = places.map(|radius| in_air(radius, air_radius)).fold((f64::MAX, 1.0f64), |(low, high), radius| (low.min(radius), high.max(radius)));
        let step = (high - low) / (SKY_LEVELS - 1) as f64;
        let table: Vec<[DVec3; SKY_LEVELS]> = (0..SUN_HEIGHTS).into_par_iter()
            .map(|index| std::array::from_fn(|level| air.sky_light(low + step * level as f64, sun_height(index))))
            .collect();
        move |radius, height| {
            let level = if step > 0.0 { ((radius - low) / step).clamp(0.0, (SKY_LEVELS - 1) as f64) } else { 0.0 };
            let (index, part) = sun_step(height);
            let at = |index: usize| {
                let below = (level as usize).min(SKY_LEVELS - 2);
                table[index][below].lerp(table[index][below + 1], level - below as f64)
            };
            at(index).lerp(at(index + 1), part)
        }
    }

    /// [`Self::light`] with the light of the sky from `sky`.
    pub(super) fn light_under(
        &self, air: &Air, air_radius: f64, sky_light: impl Fn(f64, f64) -> DVec3 + Sync, to_camera: DVec3, sun: DVec3,
    ) -> [DVec3; 2] {
        let in_air = |radius: f64| in_air(radius, air_radius);
        let camera = in_air(self.camera.length());
        let sun_height = self.camera.normalize().dot(sun);
        let sky = sky_light(camera, sun_height);
        let around: DVec3 = self.sights.par_iter()
            .map(|Sight { direction, ground }| {
                // Matt ground and an even sky send 1 / PI of their light to each side. A slope sees less of the sky.
                let light = ground.as_ref().map_or(sky, |Spot { place, normal, albedo }| {
                    let (up, radius) = (place.normalize(), in_air(place.length()));
                    let sky = sky_light(radius, up.dot(sun)) * (1.0 + normal.dot(up)) / 2.0;
                    *albedo * (air.sun_on_surface(radius, up.dot(sun)) * normal.dot(sun).max(0.0) + sky)
                });
                light * share(to_camera, *direction)
            })
            .sum();
        // Each sight is 4 PI / SIGHTS of the ball.
        [air.sun_light(camera, sun_height) * share(to_camera, sun), around * 4.0 / SIGHTS as f64]
    }
}

/// In radii of the ground of the air. The air starts at its own ground, which can be over the real one.
fn in_air(radius: f64, air_radius: f64) -> f64 {
    (radius / air_radius).max(1.0)
}

/// The sine of the height of the sun at a step: the steps are close together at the horizon.
fn sun_height(index: usize) -> f64 {
    let way = 2.0 * index as f64 / (SUN_HEIGHTS - 1) as f64 - 1.0;
    way * way.abs() * HIGHEST_SUN
}

/// The step of [`sun_height`] under this height, and the part of the way to the next one.
fn sun_step(height: f64) -> (usize, f64) {
    let way = (height.abs() / HIGHEST_SUN).sqrt().copysign(height);
    let index = (((way + 1.0) / 2.0 * (SUN_HEIGHTS - 1) as f64) as usize).min(SUN_HEIGHTS - 2);
    let (low, high) = (sun_height(index), sun_height(index + 1));
    (index, ((height - low) / (high - low)).clamp(0.0, 1.0))
}

/// The number `light` of the way to the sun, in the axes of the scene, as curves over the height of the sun. In a turn of the sun around the up axis it
/// keeps the mean and the first two waves. The light of the sun itself needs only the first ([`share`]), and the ground and the sky are close to the two.
/// At the sun of the package, `own`, it is the number given there.
pub(super) fn by_sun(light: impl Fn(DVec3) -> f64 + Sync, (own, wanted): (DVec3, f64)) -> Vec<SunStep> {
    let mut steps: Vec<_> = (0..SUN_HEIGHTS).into_par_iter()
        .map(|index| {
            let height = sun_height(index);
            let side = (1.0 - height * height).sqrt();
            let mut parts = [0.0; 5];
            for turn in 0..SUN_SIDES {
                let (y, x) = (TAU * turn as f64 / SUN_SIDES as f64).sin_cos();
                let light = light(DVec3::new(side * x, side * y, height)) / SUN_SIDES as f64;
                // The waves of `SunStep`. All but the first have a mean square of 1/2, and they get smaller with the sides of the sun.
                let waves = [1.0, 2.0 * x / side, 2.0 * y / side, 2.0 * (x * x - y * y) / (side * side), 4.0 * x * y / (side * side)];
                parts.iter_mut().zip(waves).for_each(|(part, wave)| *part += light * wave);
            }
            SunStep { height, parts }
        })
        .collect();
    let close = wanted / at_sun(&steps, own);
    steps.iter_mut().for_each(|step| step.parts = step.parts.map(|part| part * close));
    steps
}

/// What Blender makes of the steps for this sun.
pub(super) fn at_sun(steps: &[SunStep], sun: DVec3) -> f64 {
    let (index, way) = sun_step(sun.z);
    let waves = [1.0, sun.x, sun.y, sun.x * sun.x - sun.y * sun.y, 2.0 * sun.x * sun.y];
    let [low, high] = [index, index + 1].map(|index| steps[index].parts.iter().zip(waves).map(|(part, wave)| part * wave).sum::<f64>());
    low + (high - low) * way
}

/// How far the ground is in this direction. `None`: it is the sky. `surface` is the distance of the ground from the centre, and `ceiling` the
/// largest one.
fn way_to_ground(camera: DVec3, direction: DVec3, ceiling: f64, surface: impl Fn(DVec3, f64) -> f64) -> Option<f64> {
    let mut way = 0.0;
    loop {
        let place = camera + direction * way;
        let radius = place.length();
        if radius > ceiling && place.dot(direction) >= 0.0 {
            return None;
        }
        let stride = (way * STRIDE).max(FINEST);
        let gap = radius - surface(place / radius, stride);
        if gap <= 0.0 {
            return Some(way);
        }
        way += stride.max(gap / 2.0);
    }
}

/// Directions that lie evenly on a ball.
fn even_direction(index: usize) -> DVec3 {
    let up = 1.0 - (2 * index + 1) as f64 / SIGHTS as f64;
    let (sine, cosine) = (PI * (1.0 + 5f64.sqrt()) * (index as f64 + 0.5)).sin_cos();
    let side = (1.0 - up * up).sqrt();
    DVec3::new(side * cosine, side * sine, up)
}

#[cfg(test)]
mod tests {
    use starbreaker_p4k::MappedP4k;

    use super::*;
    use crate::planet::export::METER;
    use crate::planet::find_planet;

    #[test]
    fn the_sun_behind_the_camera_counts_five_times_the_sun_behind_the_scene() {
        // By the rule itself: the mean of max(n.l, 0) over the ball, with the weight 1 + n.c.
        for (light, wanted) in [(DVec3::Z, 5.0 / 12.0), (DVec3::NEG_Z, 1.0 / 12.0), (DVec3::X, 0.25), (DVec3::new(0.6, 0.0, 0.8), 0.25 + 0.8 / 6.0)] {
            let mean = (0..SIGHTS).map(even_direction).map(|n| n.dot(light).max(0.0) * (1.0 + n.dot(DVec3::Z))).sum::<f64>() / SIGHTS as f64;
            assert!((mean - wanted).abs() < 1e-3 && (share(DVec3::Z, light) - wanted).abs() < 1e-12, "{light}: {mean}");
        }
    }

    #[test]
    fn the_curves_have_the_light_of_the_sun_itself() {
        for index in 0..SUN_HEIGHTS {
            let (step, part) = sun_step(sun_height(index) + 1e-9);
            assert!(step == index.min(SUN_HEIGHTS - 2) && (part < 1e-3 || index > step), "{index}: {step} {part}");
        }
        let camera = DVec3::new(0.3, -0.8, 0.5).normalize();
        let light = |sun: DVec3| share(camera, sun) * sun.z.max(0.0) + 0.01 * sun.x * sun.y;
        let own = DVec3::new(0.6, 0.0, 0.8);
        let steps = by_sun(light, (own, light(own)));
        for sun in [[0.0, 0.1, 0.1], [0.5, 0.2, 0.3], [-0.5, 0.2, 0.9], [0.2, -0.9, 0.02], [0.6, 0.3, -0.2]].map(|way| DVec3::from_array(way).normalize()) {
            assert!((at_sun(&steps, sun) - light(sun)).abs() < 2e-4, "{sun}: {} {}", at_sun(&steps, sun), light(sun));
        }
    }

    #[test]
    fn a_sight_ends_on_the_ground_or_in_the_sky() {
        let camera = DVec3::Z * 5000.0;
        let way = |direction: DVec3, hill: f64| way_to_ground(camera, direction, 4000.0, |up, _| if up.x > 0.5 { 3000.0 + hill } else { 3000.0 });
        assert!((way(DVec3::NEG_Z, 0.0).unwrap() - 2000.0).abs() < 2000.0 * STRIDE);
        // The horizon is where the sight touches the sphere: 3 / 5 to the side.
        let sight = |side: f64| DVec3::new(side, 0.0, -(1.0 - side * side).sqrt());
        assert!(way(sight(0.59), 0.0).is_some() && way(sight(0.61), 0.0).is_none() && way(DVec3::Z, 0.0).is_none());
        assert!(way(sight(0.61), 1000.0).is_some(), "a hill is over the horizon");
    }

    /// The meter at the places in the sun in a GPU frame is `game`, the sun and the probe. The camera, the sun and the view of the frame are in the axes of
    /// the body, and `color` is the sun of the frame in front of the air.
    fn assert_meter(id: &str, [camera, sun, view, color]: [[f64; 3]; 4], game: [f64; 2]) {
        let path = std::env::var_os("STARBREAKER_TEST_P4K")
            .map(std::path::PathBuf::from)
            .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|found| found.path));
        let Some(path) = path else {
            eprintln!("Data.p4k not found, skipping");
            return;
        };
        let p4k = MappedP4k::open(path).unwrap();
        let planet = find_planet(&p4k, id).unwrap();
        let air = Air::new(&planet.atmosphere, planet.air_radius()).unwrap();
        let ground = GroundView::load(&p4k, &planet, 0.0).unwrap();
        let [to_camera, sun] = [-DVec3::from_array(view), DVec3::from_array(sun)].map(DVec3::normalize);
        let light = Surroundings::of(&ground, DVec3::from_array(camera)).light(&air, planet.air_radius(), to_camera, sun);
        let ours = light.map(|light| METER.dot(light * DVec3::from_array(color)));
        let off = (ours[0] + ours[1]) / (game[0] + game[1]) - 1.0;
        println!("{id}: sun {:.4} game {:.4}, around {:.4} game {:.4}, sum off by {off:.3}", ours[0], game[0], ours[1], game[1]);
        assert!(off.abs() < 0.06, "{id}: {ours:?}, game {game:?}: {off:.3}");
    }

    /// 2 m over the ground, with the probe that the game made after the ground had loaded (WOR-5048).
    #[test]
    fn our_ground_gives_the_light_that_the_game_measures_on_nyx1() {
        let sun = [27.592701, 30.547743, 31.665987];
        assert_meter("nyx1", [[-611996.3, 600840.5, 517628.0], [0.15767, 0.98749, -7e-5], [0.29766, -0.57895, 0.75909], sun], [5.1456, 2.0677]);
    }

    /// 1 km over snow and mountains. Flat ground gives 12 % too much here.
    #[test]
    fn our_ground_gives_the_light_that_the_game_measures_on_microtech() {
        assert_meter("stanton4", [[-678199.4, -440764.5, 592200.6], [-0.49922, -0.86372, 0.06898], [-0.09125, -0.06214, -0.99389], [1.0; 3]], [0.1999, 0.2269]);
    }

    /// 1 km over sand, with almost no sky.
    #[test]
    fn our_ground_gives_the_light_that_the_game_measures_on_daymar() {
        assert_meter("stanton2b", [[293877.8, -29177.5, -26772.4], [0.7941, 0.58935, 0.14854], [-0.41971, 0.03849, 0.90684], [1.504293; 3]], [0.4110, 0.1025]);
    }
}
