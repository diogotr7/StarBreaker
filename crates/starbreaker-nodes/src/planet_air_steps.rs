//! How long the steps of the air are on a body with low fog (WOR-5070): [`Library::end_of_step`].
//!
//! Without fog the steps of [`crate::planet_air_inside`] are fixed parts of the way, which are short near its lowest point. In thick fog, or in a thick layer that absorbs,
//! the first of them is many optical depths long. All the light comes from its start then, and not from its middle, where the nodes look. So on a body with low fog a step
//! also ends where the air and the fog in it have an optical depth of [`FIRST_DEPTH`], and [`GROWTH`] times more in each step after that: what is far away counts less. The last
//! step goes to the end of the way. Where the limit is never reached, the steps are those of a body with no fog.
//!
//! The nodes do not know the depth of a step before they take it. They work it out from its start: the air is as dense as there, and the fog gets denser on the way
//! down as fast as there. The middle of a step must not be over the fog if a part of the step is in it. So a step that starts over the fog goes to its top, or as far as the
//! limit would let it go in the fog, if that is further. And a step that leaves the fog ends at the top.
//!
//! That top is the one over its start. Where the top gets higher along the way, the next step starts in the fog again, and the one after it too. So that end cuts off only a part
//! of a step: it keeps at least [`LEAST_SHARE`] of its length with no limit, and more in the last steps: a half in the one before the last, and all of it in the last.
//!
//! The steps are the same for all colours, by the extinction of green.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand};
use crate::library::Library;
use crate::planet_air_fog::GroundFog;
use crate::planet_air_inside::{AirInside, STEPS};

/// Chosen, not game data, as [`GROWTH`]: of 56 pairs the one with the smallest mean error and the fewest views that are more than 5 % off, over all 15 bodies with low fog (WOR-5092).
const FIRST_DEPTH: f64 = 0.15;
const GROWTH: f64 = 1.4;
/// Chosen, not game data. With a twelfth the steps near the top are so short that the ones after it are too long, where the top slopes up. With 0.3 more views of Nyx I are more than
/// 5 % off (WOR-5092).
const LEAST_SHARE: f64 = 0.2;
/// The depth of the last step: more than any way has.
const NO_LIMIT: f64 = 1e12;
const GREEN: usize = 1;
/// A number that is as good as 0 and can be divided by: Blender gives 0 for a division by 0.
const NEARLY_ZERO: f64 = 1e-9;
/// So far over the top a step ends that leaves the fog, in radii: 1 m on a body of 1000 km. A 32-bit number has room for it, so the next step starts over the fog.
const OVER_TOP: f64 = 1e-6;

/// The first inputs of a step with a limit, in place of the ones of a fixed part of the way: [`limits`], its start, the square root of the way from the lowest point to the end, and the
/// way to the lowest point.
pub(crate) const LIMITED_INPUTS: [&str; 5] = ["Part Of Rest", "Most Depth", "Start", "Root Of Way Up", "Lowest"];

/// For a step: its part of the rest of the way without the limit, and the limit.
pub(crate) fn limits(index: usize) -> [f64; 2] {
    let depth = if index + 1 == STEPS { NO_LIMIT } else { FIRST_DEPTH * GROWTH.powi(index as i32) };
    [1.0 / (STEPS - index) as f64, depth]
}

/// What a step knows of the way: the sockets of [`LIMITED_INPUTS`], and those of the whole way.
pub(crate) struct LimitedStep {
    pub(crate) own: [SocketRef; LIMITED_INPUTS.len()],
    pub(crate) radius_squared: SocketRef,
    pub(crate) along: SocketRef,
    pub(crate) camera: SocketRef,
    pub(crate) sight: SocketRef,
    pub(crate) loss_sun: SocketRef,
}

impl Library {
    /// The way from the camera to the end of this step.
    pub(crate) fn end_of_step(&mut self, builder: &mut Builder, air: &AirInside, fog: &GroundFog, step: &LimitedStep) -> SocketRef {
        let LimitedStep { own: [part, most, start, root_up, lowest], radius_squared, along, camera, sight, loss_sun } = *step;
        // With no limit: an even part of what is left, in the square root of the way from the lowest point. That root is under 0 before the point.
        let side = builder.number("SUBTRACT", &[start.into(), lowest.into()], "");
        let size = builder.number("ABSOLUTE", &[side.into()], "");
        let size = builder.number("SQRT", &[size.into()], "");
        let side = builder.number("DIVIDE", &[side.into(), size.into()], "");
        let rest = builder.number("SUBTRACT", &[root_up.into(), side.into()], "");
        let side = builder.number("MULTIPLY_ADD", &[rest.into(), part.into(), side.into()], "");
        let size = builder.number("ABSOLUTE", &[side.into()], "");
        let even = builder.number("MULTIPLY_ADD", &[side.into(), size.into(), lowest.into()], "End With No Limit");
        let least = builder.number("SUBTRACT", &[even.into(), start.into()], "");
        let share = builder.number("MAXIMUM", &[part.into(), LEAST_SHARE.into()], "");
        let least = builder.number("MULTIPLY", &[least.into(), share.into()], "Least Way Out Of Fog");

        let [_, radius, height] = builder.height_on_way(start, radius_squared, along);
        let place = builder.scaled(sight.into(), start.into(), "");
        let place = builder.vector("ADD", &[camera.into(), place.into()], "Start Of Step");
        let here = self.fog_at(builder, fog, place, height, loss_sun.into());
        let mut of_air = Operand::from(NEARLY_ZERO);
        for part in [air.rayleigh, air.mie] {
            let density = builder.number("MULTIPLY", &[height.into(), (-1.0 / part.scale).into()], "");
            let density = builder.number("EXPONENT", &[density.into()], "");
            of_air = builder.number("MULTIPLY_ADD", &[density.into(), part.extinction[GREEN].into(), of_air], "Extinction Of Air").into();
        }
        if let Some(layer) = air.layer {
            let density = builder.absorption(height, &layer);
            of_air = builder.number("MULTIPLY_ADD", &[density.into(), layer.extinction[GREEN].into(), of_air], "Extinction Of Air").into();
        }
        let (mut extinction, mut growth) = (of_air, Operand::from(0.0));
        for (index, part) in fog.parts().into_iter().enumerate() {
            let Some(part) = part else { continue };
            let green = Operand::from(part.extinction[GREEN]);
            extinction = builder.number("MULTIPLY_ADD", &[here.density[index].into(), green, extinction], "Extinction").into();
            growth = builder.number("MULTIPLY_ADD", &[here.growth[index].into(), green, growth], "Extinction More Each Length").into();
        }

        // The sine of the way down.
        let down = builder.number("ADD", &[along.into(), start.into()], "");
        let down = builder.number("DIVIDE", &[down.into(), radius.into()], "");
        let down = builder.number("MULTIPLY", &[down.into(), (-1.0).into()], "Way Down");
        // x with e x + g x^2 / 2 = depth, where the extinction is e and grows by g: x = 2 depth / (e + sqrt(e^2 + 2 g depth)). On the way up g is under 0, and there can be no
        // such x. The root is then 0.
        let twice = builder.number("MULTIPLY", &[most.into(), 2.0.into()], "");
        let more = builder.number("MULTIPLY", &[growth, down.into()], "");
        let more = builder.number("MULTIPLY", &[more.into(), twice.into()], "");
        let root = builder.number("MULTIPLY_ADD", &[extinction, extinction, more.into()], "");
        let root = builder.number("SQRT", &[root.into()], "");
        let both = builder.number("ADD", &[extinction, root.into()], "");
        let in_fog = builder.number("DIVIDE", &[twice.into(), both.into()], "Most Length In Fog");
        let over = builder.number("MULTIPLY", &[here.under_top.into(), (-1.0).into()], "");
        let over = builder.number("MAXIMUM", &[over.into(), 0.0.into()], "");
        let sinks = builder.number("MAXIMUM", &[down.into(), NEARLY_ZERO.into()], "");
        let into_fog = builder.number("DIVIDE", &[over.into(), sinks.into()], "Way Into Fog");
        let length = builder.number("MAXIMUM", &[in_fog.into(), into_fog.into()], "");
        // Over the fog there is no end to the way out of it.
        let is_over = builder.number("LESS_THAN", &[here.under_top.into(), 0.0.into()], "");
        let under = builder.number("ADD", &[here.under_top.into(), OVER_TOP.into()], "");
        let under = builder.number("MULTIPLY_ADD", &[is_over.into(), NO_LIMIT.into(), under.into()], "");
        let rises = builder.number("MULTIPLY", &[down.into(), (-1.0).into()], "");
        let rises = builder.number("MAXIMUM", &[rises.into(), NEARLY_ZERO.into()], "");
        let out_of_fog = builder.number("DIVIDE", &[under.into(), rises.into()], "Way Out Of Fog");
        let out_of_fog = builder.number("MAXIMUM", &[out_of_fog.into(), least.into()], "");
        let length = builder.number("MINIMUM", &[length.into(), out_of_fog.into()], "");
        let in_air = builder.number("DIVIDE", &[most.into(), of_air], "Most Length In Air");
        let length = builder.number("MINIMUM", &[length.into(), in_air.into()], "Most Length");
        let end = builder.number("ADD", &[start.into(), length.into()], "");
        builder.number("MINIMUM", &[even.into(), end.into()], "End Of Step")
    }
}

#[cfg(test)]
mod tests;
