//! The view of a body that its package opens with: [`Shot::of`]. All lengths are in metres, from
//! the centre of the body, in the axes of the star system.
//!
//! The numbers of the shot are chosen, not game data: a camera with the lens of a new Blender
//! camera, far enough for the whole disc, beside the direction of the sun so that day and night
//! both show. [`Shot::of_star`] is the same for a star, and [`Shot::of_area`] looks at an area from the south.
//! The lengths of that one are from the origin of its scene, with +Y north and +Z up.

use glam::{DMat3, DVec3};

/// The focal length and the sensor width in millimetres, and the picture in pixels.
pub(crate) const LENS_MM: f64 = 50.0;
pub(crate) const SENSOR_WIDTH_MM: f64 = 36.0;
pub(crate) const PICTURE: [u32; 2] = [1920, 1080];
/// The part of the picture's height that the disc fills.
const DISC_HEIGHT: f64 = 0.8;
/// How far the camera stands east of the sun, in degrees around the north axis.
const EAST_OF_SUN: f64 = 45.0;
/// The side of a star that the camera sees: the one that the game was compared at (WOR-4670).
const STAR_SIDE: DVec3 = DVec3::NEG_Y;
/// The nearest thing that the camera shows, as a part of its height above the ground. The camera
/// can go down to that height and still see the body.
const CLIP_START_PART: f64 = 0.01;
/// The farthest thing, as a multiple of the distance to the far side of the body.
const CLIP_END_TIMES: f64 = 2.0;
/// How steep the camera looks down at an area, in degrees, from the first choice on. It takes the first that has no
/// hill in front of the centre.
const AREA_PITCHES: [f64; 6] = [25.0, 35.0, 45.0, 55.0, 65.0, 80.0];
/// Places on the way to the centre where a hill can be.
const HILL_PLACES: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shot {
    pub position: DVec3,
    pub clip_start: f64,
    pub clip_end: f64,
}

impl Shot {
    /// The camera for a body of `radius` whose sun is in the direction `sun`.
    pub(crate) fn of(radius: f64, sun: DVec3) -> Self {
        Self::from(radius, DMat3::from_rotation_z(EAST_OF_SUN.to_radians()) * sun)
    }

    /// The camera for a star of `radius`. A star looks the same from each side, so the side is a choice.
    pub(crate) fn of_star(radius: f64) -> Self {
        Self::from(radius, STAR_SIDE)
    }

    /// The camera for an area `width` metres wide on a body of `radius`: the area fills the width of the picture. `ground`
    /// gives the height of the ground so many metres south of the centre.
    pub(crate) fn of_area(radius: f64, width: f64, ground: impl Fn(f64) -> f64) -> Self {
        let distance = width * LENS_MM / SENSOR_WIDTH_MM;
        let at = |pitch: f64| DVec3::new(0.0, -pitch.to_radians().cos(), pitch.to_radians().sin()) * distance;
        let is_free = |camera: DVec3| {
            (1..=HILL_PLACES).map(|place| camera * f64::from(place) / f64::from(HILL_PLACES)).all(|sight| ground(-sight.y) < sight.z)
        };
        let pitch = AREA_PITCHES.into_iter().find(|pitch| is_free(at(*pitch))).unwrap_or(AREA_PITCHES[AREA_PITCHES.len() - 1]);
        Self { position: at(pitch), clip_start: distance * CLIP_START_PART, clip_end: (distance + 2.0 * radius) * CLIP_END_TIMES }
    }

    /// The camera in the direction `side` from the centre.
    fn from(radius: f64, side: DVec3) -> Self {
        // The disc of a sphere touches the rays with sin(angle) = radius / distance.
        let picture_height = SENSOR_WIDTH_MM * f64::from(PICTURE[1]) / f64::from(PICTURE[0]);
        let disc_angle = (DISC_HEIGHT * picture_height / 2.0 / LENS_MM).atan();
        let distance = radius / disc_angle.sin();
        Self {
            position: side * distance,
            clip_start: (distance - radius) * CLIP_START_PART,
            clip_end: (distance + radius) * CLIP_END_TIMES,
        }
    }
}

/// The XYZ Euler angles, in radians, that turn the +Z axis of an object to `direction` and keep its
/// X axis level. A camera there looks at the origin, and a sun lamp shines from there.
pub(crate) fn facing(direction: DVec3) -> [f64; 3] {
    let level = direction.truncate().length();
    [level.atan2(direction.z), 0.0, direction.y.atan2(direction.x) + std::f64::consts::FRAC_PI_2]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rotation of an object in Blender with these XYZ Euler angles.
    fn turned([x, y, z]: [f64; 3], axis: DVec3) -> DVec3 {
        DMat3::from_rotation_z(z) * DMat3::from_rotation_y(y) * DMat3::from_rotation_x(x) * axis
    }

    #[test]
    fn a_lamp_and_a_camera_face_their_direction() {
        for direction in [DVec3::X, DVec3::NEG_Y, DVec3::Z, DVec3::NEG_Z, DVec3::new(0.6, -0.48, 0.64)] {
            let angles = facing(direction);
            assert!((turned(angles, DVec3::Z) - direction).length() < 1e-12, "{direction}");
            assert!(turned(angles, DVec3::X).z.abs() < 1e-12, "the camera is level");
            assert!(turned(angles, DVec3::Y).z > -1e-12, "north is up");
        }
    }

    #[test]
    fn the_whole_disc_is_in_the_picture_and_in_the_clip_range() {
        for radius in [295_000.0, 1_000_000.0] {
            let sun = DVec3::new(0.8, 0.0, 0.6);
            let shot = Shot::of(radius, sun);
            let distance = shot.position.length();
            // The picture is 20.25 mm high behind a 50 mm lens; the disc fills 80 % of it.
            let half_disc = (radius / distance).asin().tan() * 50.0;
            assert!((half_disc - 0.8 * 20.25 / 2.0).abs() < 1e-9, "{half_disc}");
            assert!(shot.clip_start < distance - radius && shot.clip_end > distance + radius);
            // As far north as the sun, 45 degrees further around.
            let level = |v: DVec3| v.truncate().normalize();
            assert!((level(shot.position).dot(level(sun)) - 45f64.to_radians().cos()).abs() < 1e-12);
            assert!((shot.position.z / distance - 0.6).abs() < 1e-12);
        }
    }

    #[test]
    fn the_camera_of_an_area_looks_over_the_hills() {
        let flat = Shot::of_area(1.0e6, 10_000.0, |_| -1.0);
        let distance = 10_000.0 * 50.0 / 36.0;
        assert!((flat.position.length() - distance).abs() < 1e-6 && flat.position.x == 0.0 && flat.position.y < 0.0);
        assert!((flat.position.z / distance - 25f64.to_radians().sin()).abs() < 1e-12);
        assert!(flat.clip_start < distance && flat.clip_end > 2.0e6);
        // A hill of 2 km, 3 km south of the centre: 33.7 degrees up.
        let hill = Shot::of_area(1.0e6, 10_000.0, |south| if (2900.0..3100.0).contains(&south) { 2000.0 } else { -1.0 });
        assert!((hill.position.z / distance - 35f64.to_radians().sin()).abs() < 1e-12);
    }

    #[test]
    fn a_star_fills_the_picture_as_a_planet_does() {
        let (star, planet) = (Shot::of_star(6.96e8), Shot::of(6.96e8, DVec3::X));
        assert!((star.position.length() / planet.position.length() - 1.0).abs() < 1e-12);
        assert_eq!((star.clip_start, star.clip_end), (planet.clip_start, planet.clip_end));
        assert!(star.position.y < 0.0 && star.position.x == 0.0 && star.position.z == 0.0);
    }
}
