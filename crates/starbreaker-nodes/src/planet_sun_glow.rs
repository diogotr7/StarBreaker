//! The glow around the disc of the sun in the sky of an area: [`Builder::sun_glow`]. The air pass of the game adds it to each pixel
//! with nothing but sky in it (`UnifiedRaymarchPassCS`): a second Mie phase, narrow and weak, times the sun and what the air lets through.
//!
//! It gets weaker with the height of the camera and not along the way. The inner side of the shell of the air has it ([`Library::air_tree`]),
//! so the clouds in front dim it and the ground hides it with no rule here. The disc itself is no sky for the game, so it has no glow on it.
//!
//! [`Library::air_tree`]: crate::Library::air_tree

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand};
use crate::planet_air::{AirSeen, SightLine};

/// `SunDisc` of the game data, for a camera in the air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunGlow {
    /// The part of the phase that a camera at the ground of the air sees.
    pub amount: f64,
    /// The height, in radii of the ground of the air, over which it gets weaker by the factor e.
    pub scale: f64,
    pub g: f64,
    /// The angle between the centre of the disc and its edge, in radians.
    pub disc: f64,
    /// The light of the sun lamp, without the tint of the air.
    pub sun: [f64; 3],
    /// The tint of the air.
    pub tint: [f64; 3],
}

#[cfg(test)]
mod tests;
