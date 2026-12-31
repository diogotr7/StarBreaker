//! The ground of a body of either planet tech: [`BodyGround::load`].

use glam::DVec3;
use starbreaker_p4k::MappedP4k;

use super::{Area, Ground, GroundColors, GroundV5};
use crate::Error;
use crate::planet::{Planet, PlanetTech};

/// The height and the colour of the ground. The objects of a body need its [`Ground`].
pub enum BodyGround {
    V4(Box<Ground>),
    V5(Box<GroundV5>),
}

impl BodyGround {
    /// It fails for a body whose ground is not known ([`Planet::ground_block`]).
    pub fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        Ok(match planet.tech {
            PlanetTech::V4 => Self::V4(Box::new(Ground::load(p4k, planet)?)),
            PlanetTech::V5 => Self::V5(Box::new(GroundV5::load(p4k, planet)?)),
        })
    }

    /// [`Ground::height`].
    pub fn height(&self, direction: [f64; 3], step: f64) -> f64 {
        match self {
            Self::V4(ground) => ground.height(direction, step),
            Self::V5(ground) => ground.height(direction, step),
        }
    }

    /// [`Ground::heights`].
    pub fn heights(&self, area: &Area) -> Vec<f32> {
        match self {
            Self::V4(ground) => ground.heights(area),
            Self::V5(ground) => ground.heights(area),
        }
    }

    /// The mean colour of the ground around a point, for points that are `step` metres apart, as it is far from the camera.
    pub(in crate::planet) fn far_color(&self, up: DVec3, step: f64) -> [f32; 3] {
        match self {
            Self::V4(ground) => ground.mean_color(up, step).far,
            Self::V5(ground) => ground.mean_color(up, step),
        }
    }

    /// The height and the mean colours of a point. The rule of a v5 body works out both at once, and has one colour for all
    /// distances from the camera.
    pub(in crate::planet) fn point(&self, up: DVec3, step: f64) -> (f64, GroundColors) {
        match self {
            Self::V4(ground) => (ground.height(up.to_array(), step), ground.mean_color(up, step)),
            Self::V5(ground) => {
                let (height, color) = ground.point(up, step);
                (height, GroundColors { close: color, middle: color, far: color })
            }
        }
    }
}
