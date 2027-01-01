//! What the low fog does to the light on a surface under it: [`Library::light_under_fog`].
//!
//! The sun is dimmed on a body with clouds ([`Builder::fog_to_sun`]). The light of the sky is changed only where the game has its "extended light pass"
//! ([`GroundFog::sky_tint`], WOR-5070). By the shader of that pass, with what the fog straight over the place scatters (`s`), scatters without the part that goes on
//! forward (`d`) and absorbs (`a`), for each colour:
//!
//! - The sky gets through an even layer that scatters and absorbs: `att = 2 x / (1 + x^2 + (0.75 d + 1.75 a) (1 - x^2) / K)`, with `K = sqrt(3 a (a + d))` and `x = exp(-K)`.
//! - On a body with clouds the sun that the fog scatters down comes on top: `sun m clamp((T - beam) att (1 + 0.75 d))`, with `m` the sine of its height, `beam = exp(-s / m)` and
//!   `T = (2 + 3 m + (2 - 3 m) beam) / (4 + 3 d)`. `sun` is that over the fog.
//!
//! No frame of the game with a place under fog was captured, so this part is the shader and not proven by a picture.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand};
use crate::library::Library;
use crate::planet_air_fog::{FogAt, GroundFog, LOWEST_SUN};

/// `(1 - exp(-2 K)) / K` is 2 where K is 0, but Blender gives 0 for a division by 0. With this K it is 1.998, and a 32-bit number still has room for it.
const SMALLEST_DEPTH: f64 = 1e-3;

/// The light over the fog: the sun, the sky on flat ground, and the sine of the height of the sun.
#[derive(Clone, Copy)]
pub(crate) struct LightOverFog {
    pub(crate) sun: SocketRef,
    pub(crate) sky: SocketRef,
    pub(crate) sun_height: SocketRef,
}

impl Library {
    /// The light of the sun and of the sky at a `place` with this `height` over the ground of the air. The place is in the axes of the shell at the address `shell`.
    pub(crate) fn light_under_fog(&mut self, builder: &mut Builder, fog: &GroundFog, [place, height]: [SocketRef; 2], light: LightOverFog, shell: u64) -> [SocketRef; 2] {
        if !fog.dims_sun && fog.sky_tint.is_none() {
            return [light.sun, light.sky];
        }
        let axes = builder.axes_in_shell(shell, fog.sun_axes);
        let place = builder.from_shell(place, axes, "Place On Body");
        let to_sun = builder.way_to_sun(shell, fog.sun_axes);
        let loss_sun = builder.loss_sun(fog, to_sun);
        let here = self.fog_at(builder, fog, place, height, loss_sun);
        let sun = if fog.dims_sun { builder.sun_under_fog(fog, &here, light) } else { light.sun };
        let sky = match fog.sky_tint {
            Some(tint) => builder.sky_under_fog(fog, &here, light, tint),
            None => light.sky,
        };
        [sun, sky]
    }
}

impl Builder<'_> {
    fn sun_under_fog(&mut self, fog: &GroundFog, here: &FogAt, light: LightOverFog) -> SocketRef {
        let depth = self.fog_to_sun(fog, here, light.sun_height);
        let depth = self.number("MULTIPLY", &[depth.into(), (-1.0).into()], "");
        let through = self.number("EXPONENT", &[depth.into()], "Sun Through Fog");
        self.scaled(light.sun.into(), through.into(), "Sun Under Fog")
    }

    fn sky_under_fog(&mut self, fog: &GroundFog, here: &FogAt, light: LightOverFog, tint: [f64; 3]) -> SocketRef {
        let ones = Operand::from([1.0; 3]);
        let aside = self.scattered_over(fog, here, 1.0 - fog.mie_g, "Scattered Aside Over Place");
        let most = self.vector("MULTIPLY_ADD", &[aside.into(), [0.75; 3].into(), ones], "");
        let through = match self.absorbed_over(fog, here) {
            Some(absorbed) => {
                let depth = self.depth_of_even_light(absorbed, aside);
                let depth = self.vector("MAXIMUM", &[depth.into(), [SMALLEST_DEPTH; 3].into()], "");
                let lets = self.lets_through(depth, "");
                let square = self.vector("MULTIPLY", &[lets.into(), lets.into()], "");
                let back = self.vector("SUBTRACT", &[ones, square.into()], "");
                let back = self.vector("DIVIDE", &[back.into(), depth.into()], "");
                // 1 + x^2 + (0.75 d + 1.75 a) back
                let rate = self.vector("MULTIPLY_ADD", &[absorbed.into(), [1.75; 3].into(), most.into()], "");
                let rate = self.vector("SUBTRACT", &[rate.into(), ones], "");
                let under = self.vector("MULTIPLY_ADD", &[rate.into(), back.into(), square.into()], "");
                let under = self.vector("ADD", &[under.into(), ones], "");
                let twice = self.scaled(lets.into(), 2.0.into(), "");
                self.vector("DIVIDE", &[twice.into(), under.into()], "Sky Through Fog")
            }
            // K is 0.
            None => self.vector("DIVIDE", &[ones, most.into()], "Sky Through Fog"),
        };
        let sky = self.vector("MULTIPLY", &[light.sky.into(), through.into()], "Sky Under Fog");
        if !fog.dims_sun {
            return sky;
        }
        let sine = self.clamped("ADD", &[light.sun_height.into(), 0.0.into()], "Sun Over Horizon");
        let slant = self.number("MAXIMUM", &[sine.into(), LOWEST_SUN.into()], "");
        let slant = self.number("DIVIDE", &[1.0.into(), slant.into()], "");
        let scattered = self.scattered_over(fog, here, 1.0, "Scattered Over Place");
        let depth = self.scaled(scattered.into(), slant.into(), "");
        let beam = self.lets_through(depth, "Not Scattered");
        let [plus, minus] = [3.0, -3.0].map(|rate: f64| self.number("MULTIPLY_ADD", &[sine.into(), rate.into(), 2.0.into()], ""));
        let plus = self.scaled(ones, plus.into(), "");
        let down = self.scaled(beam.into(), minus.into(), "");
        let down = self.vector("ADD", &[down.into(), plus.into()], "");
        let under = self.vector("MULTIPLY_ADD", &[aside.into(), [3.0; 3].into(), [4.0; 3].into()], "");
        let down = self.vector("DIVIDE", &[down.into(), under.into()], "");
        let down = self.vector("SUBTRACT", &[down.into(), beam.into()], "");
        let down = self.vector("MULTIPLY", &[down.into(), through.into()], "");
        let down = self.vector("MULTIPLY", &[down.into(), most.into()], "");
        let down = self.vector("MAXIMUM", &[down.into(), [0.0; 3].into()], "");
        let down = self.vector("MINIMUM", &[down.into(), ones], "Sun Scattered Down");
        let down = self.scaled(down.into(), sine.into(), "");
        let down = self.vector("MULTIPLY", &[down.into(), light.sun.into()], "");
        // The light of the sky has the tint already.
        self.vector("MULTIPLY_ADD", &[down.into(), tint.into(), sky.into()], "Sky And Sun Under Fog")
    }
}

#[cfg(test)]
mod tests;
