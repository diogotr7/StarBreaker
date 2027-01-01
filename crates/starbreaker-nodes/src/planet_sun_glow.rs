//! The glow around the disc of the sun in the sky of an area: [`Builder::sun_glow`]. The air pass of the game adds it to each pixel
//! with nothing but sky in it (`UnifiedRaymarchPassCS`): a second Mie phase, narrow and weak, times the sun and what the air lets through.
//!
//! It gets weaker with the height of the camera and not along the way. The inner side of the shell of the air has it ([`Library::air_tree`]),
//! so the clouds in front dim it and the ground hides it with no rule here. The disc itself is no sky for the game, so it has no glow on it.
//!
//! [`Library::air_tree`]: crate::Library::air_tree

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::Builder;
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

/// The most light that the glow has, before the tint: a constant of the shader.
const MOST_LIGHT: f64 = 128.0;

/// The glow before the sun and the air: one number for a line of sight.
#[derive(Clone, Copy)]
pub(crate) struct GlowInSight<'a> {
    glow: &'a SunGlow,
    part: SocketRef,
}

impl Builder<'_> {
    /// The glow in a line of sight of a shell with the sun at +Z. `radius` is the length that `line` is measured in, and `ground_radius`
    /// that of the ground of the air, both in units of the mesh.
    pub(crate) fn sun_glow<'a>(&mut self, glow: &'a SunGlow, line: &SightLine, radius: f64, ground_radius: f64) -> GlowInSight<'a> {
        let node = self.add("ShaderNodeCameraData");
        let distance = self.output(node, "View Distance");
        let back = self.number("MULTIPLY", &[distance.into(), (1.0 / radius).into()], "");
        let back = self.scaled(line.sight.into(), back.into(), "");
        let camera = self.vector("SUBTRACT", &[line.position.into(), back.into()], "Camera Of Glow");
        let height = self.measure("LENGTH", &[camera.into()], "");
        let height = self.number("MULTIPLY_ADD", &[height.into(), (radius / ground_radius).into(), (-1.0).into()], "");
        // As for the air itself, it is not stronger than at the ground of the air. No frame shows a camera under it.
        let height = self.number("MAXIMUM", &[height.into(), 0.0.into()], "Camera Height");
        let amount = self.number("MULTIPLY", &[height.into(), (-1.0 / glow.scale).into()], "");
        let amount = self.number("EXPONENT", &[amount.into()], "");
        let amount = self.number("MULTIPLY", &[amount.into(), glow.amount.into()], "Glow At Height");

        let to_sun = self.split("ShaderNodeSeparateXYZ", line.sight)[2];
        let [_, phase] = self.phases(to_sun, glow.g);
        let beside_disc = self.number("LESS_THAN", &[to_sun.into(), glow.disc.cos().into()], "Beside Disc");
        let node = self.add("ShaderNodeLightPath");
        let is_camera_ray = self.output(node, "Is Camera Ray");
        let shows = self.number("MULTIPLY", &[beside_disc.into(), is_camera_ray.into()], "");
        let part = self.number("MULTIPLY", &[phase.into(), amount.into()], "");
        GlowInSight { glow, part: self.number("MULTIPLY", &[part.into(), shows.into()], "Glow In Sight") }
    }

    /// The air with the glow behind it.
    pub(crate) fn with_glow(&mut self, seen: AirSeen, GlowInSight { glow, part }: GlowInSight) -> AirSeen {
        let light = self.scaled(glow.sun.into(), part.into(), "");
        let light = self.vector("MULTIPLY", &[light.into(), seen.through.into()], "");
        let light = self.vector("MINIMUM", &[light.into(), [MOST_LIGHT; 3].into()], "Sun Glow");
        let light = self.vector("MULTIPLY_ADD", &[light.into(), glow.tint.into(), seen.light.into()], "Sky With Glow");
        AirSeen { light, through: seen.through }
    }
}

#[cfg(test)]
mod tests;
