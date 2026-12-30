//! The place of a body in its star system and the light that its star gives there: [`Sky::of`].

use glam::{DQuat, DVec3};
use serde_json::Value as Json;
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::{Planet, planet_error};
use crate::Error;
use crate::skybox::{body_placement, brightness_at, curve_covers, system_sky, system_star};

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
        })
    }

    /// The strength of a Blender sun lamp that lights as this star. The engine's diffuse light is
    /// `albedo * SunColor` with no division by pi; Blender divides by it.
    pub(crate) fn lamp_strength(&self) -> f64 {
        std::f64::consts::PI * self.brightness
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
}
