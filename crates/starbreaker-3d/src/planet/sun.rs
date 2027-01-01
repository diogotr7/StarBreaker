//! The place of a body in its star system and the light that its star gives there: [`Sky::of`].
//!
//! On a body with [`SunByAltitude`] the sun is another one near the ground ([`Sun::seen_from`]): with `S` the luminance of the light of
//! the star, the luminance is `Intensity * (S / Intensity)^t`, and `t` goes from 0 at `LowAltitude` to 1 at `HighAltitude`. The
//! colour stays. 13 heights in the game agree with that to 0.01 % (WOR-5001).

use glam::{DQuat, DVec3};
use serde_json::Value as Json;
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::{Planet, SunByAltitude, planet_error};
use crate::Error;
use crate::skybox::{body_placement, brightness_at, curve_covers, system_sky, system_star};

/// The luminance of a linear RGB light, with the weights that the game has for this rule.
const LUMINANCE: DVec3 = DVec3::new(0.2126729, 0.7151522, 0.072175);

/// What the package of a body needs from its star system. Directions and rotations are in the axes
/// of the system.
#[derive(Debug, Clone, PartialEq)]
pub struct Sky {
    /// P4k path of the container of the system's sky.
    pub container: String,
    /// The centre of the body, in metres.
    pub position: DVec3,
    /// How the system file turns the body.
    pub rotation: DQuat,
    pub sun: Sun,
}

/// The light of the star at the centre of a body.
#[derive(Debug, Clone, PartialEq)]
pub struct Sun {
    pub entity: String,
    /// Export path of the container that holds the star.
    pub container: String,
    /// Unit vector from the body to the star.
    pub direction: DVec3,
    /// From the centre of the body to the centre of the star, in metres.
    pub distance: f64,
    /// In radians.
    pub angular_diameter: f64,
    /// Linear RGB.
    pub color: [f64; 3],
    /// The authored brightness curve at `distance`.
    pub brightness: f64,
    /// False: the body is nearer or farther than the ends of the curve, and `brightness` is the end.
    pub curve_covers: bool,
    /// The factor of the body on `brightness` for a viewer at one height. 1 in space.
    pub altitude_factor: f64,
}

impl Sky {
    pub fn of(p4k: &MappedP4k, db: &Database, planet: &Planet) -> Result<Self, Error> {
        let lacks = |error| planet_error(&planet.container, error);
        let container = system_sky(p4k, &planet.container).map_err(lacks)?;
        let star = system_star(p4k, db, &planet.container).map_err(lacks)?;
        let (scale, rotation, position) = body_placement(p4k, &planet.container).map_err(lacks)?.to_scale_rotation_translation();
        if (scale - DVec3::ONE).length() > 1e-5 {
            return Err(planet_error(&planet.container, format!("the star system scales it by {scale}")));
        }
        Ok(Self { sun: Sun::of(&star, position).map_err(lacks)?, container, position, rotation })
    }
}

impl Sun {
    /// `star` is an index entry of `system_star`, `body` the centre of the body in the system.
    fn of(star: &Json, body: DVec3) -> Result<Self, Error> {
        let lacks = |key: &str| Error::Other(format!("the star of the system has no {key}: {star}"));
        let vector = |key: &str| serde_json::from_value::<[f64; 3]>(star[key].clone()).map_err(|_| lacks(key));
        let text = |key: &str| star[key].as_str().map(str::to_owned).ok_or_else(|| lacks(key));
        let params = &star["params"];
        let radius = params["radius"].as_f64().ok_or_else(|| lacks("radius"))?;
        let way = DVec3::from_array(vector("position")?) - body;
        let distance = way.length();
        if distance <= radius {
            return Err(Error::Other(format!("the body is in its star, {distance} m from the centre")));
        }
        Ok(Self {
            entity: text("entity")?,
            container: text("container")?,
            direction: way / distance,
            distance,
            angular_diameter: 2.0 * (radius / distance).asin(),
            color: vector("color")?,
            brightness: brightness_at(params, distance)?,
            curve_covers: curve_covers(params, distance)?,
            altitude_factor: 1.0,
        })
    }

    /// The same sun for a viewer `height` metres over the sphere of the body.
    pub(super) fn seen_from(self, height: f64, rule: Option<SunByAltitude>) -> Self {
        let Some(SunByAltitude { intensity, high, low }) = rule else { return self };
        let star = LUMINANCE.dot(DVec3::from_array(self.color)) * self.brightness;
        let way_up = ((height / 1000.0 - low) / (high - low)).clamp(0.0, 1.0);
        Self { altitude_factor: (intensity / star).powf(1.0 - way_up), ..self }
    }

    /// The light of the sun in the unit of the game, linear RGB: a white face to the sun in no air has it as its colour.
    pub(crate) fn light(&self) -> DVec3 {
        DVec3::from_array(self.color) * self.brightness * self.altitude_factor
    }

    /// The strength of a Blender sun lamp that lights as this star. The engine's diffuse light is
    /// `albedo * SunColor` with no division by pi; Blender divides by it.
    pub(crate) fn lamp_strength(&self) -> f64 {
        std::f64::consts::PI * self.brightness * self.altitude_factor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_is_where_the_star_is_seen_from_the_body() {
        let star = serde_json::json!({
            "entity": "star", "container": "Data/x/star.socpak", "position": [100.0, 0.0, 0.0], "color": [1.0, 0.5, 0.25],
            "params": {
                "radius": 5.0, "dist1": 0.0, "intensity1": 3.0, "dist2": 10.0, "intensity2": 2.0,
                "dist3": 20.0, "intensity3": 1.0, "dist4": 30.0, "intensity4": 0.5,
            },
        });
        let sun = Sun::of(&star, DVec3::new(100.0, -20.0, 0.0)).unwrap();
        assert_eq!((sun.direction, sun.distance, sun.brightness, sun.curve_covers), (DVec3::Y, 20.0, 1.5, true));
        assert!((sun.angular_diameter - 2.0 * 0.25f64.asin()).abs() < 1e-12);
        assert!((sun.lamp_strength() - 1.5 * std::f64::consts::PI).abs() < 1e-12);
        assert!(Sun::of(&star, DVec3::new(98.0, 0.0, 0.0)).is_err(), "in the star");
        let mut broken = star.clone();
        broken["params"]["radius"] = Json::Null;
        assert!(Sun::of(&broken, DVec3::ZERO).unwrap_err().to_string().contains("radius"));
    }

    #[test]
    fn the_sun_gets_brighter_on_the_way_down() {
        // `SunColor` in GPU frames of the game on `nyx1`, by the height in metres over its sphere (WOR-5001). The last is the star alone.
        let frames = [
            (26.0, [27.592701, 30.5477428, 31.665987]), (2175.5, [27.5927, 30.54774, 31.66599]), (5001.7, [25.83035, 28.59665, 29.64347]),
            (50_001.6, [5.85764, 6.484964, 6.722355]), (90_000.5, [2.178418, 2.411716, 2.5]),
        ];
        let sun = Sun {
            entity: String::new(), container: String::new(), direction: DVec3::X, distance: 7.5e9, angular_diameter: 0.1,
            color: [2.178418 / 2.5, 2.411716 / 2.5, 1.0], brightness: 2.5, curve_covers: true, altitude_factor: 1.0,
        };
        let rule = SunByAltitude { intensity: 30.0, high: 80.0, low: 3.0 };
        for (height, wanted) in frames {
            let light = sun.clone().seen_from(height, Some(rule)).light();
            assert!((light / DVec3::from_array(wanted) - 1.0).abs().max_element() < 2e-4, "{height} m: {light}");
        }
        assert_eq!(sun.clone().seen_from(26.0, None), sun, "a body with the rule off");
        assert!((sun.seen_from(0.0, Some(rule)).lamp_strength() / std::f64::consts::PI - 31.666).abs() < 1e-3);
    }
}
