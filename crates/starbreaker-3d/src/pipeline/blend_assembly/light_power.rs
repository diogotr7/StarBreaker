//! Engine light rule for `scene.blend` lamp power (WOR-1331).
//!
//! Star Engine lights a surface at distance `d` with `I * rb^2 / (t^2 d^2)`
//! (`I` = authored intensity, `rb` = bulb radius, `t` = attenuationTweak, far
//! field) and a Planar light with `I` times the solid angle of its rectangle.
//! Blender's point light of power `P` gives `P / (4 pi^2 d^2)` (measured in
//! Blender 5.3.1). [`power_per_intensity`] is the Blender power for intensity 1
//! that keeps the render in engine scene units. Rule and measurement:
//! `docs/engine-light-ambient-exposure-rule.md` sections 1-2. The Blender
//! add-on reads the same factor from the lamp (`starbreaker_light_power_per_intensity`)
//! when it switches light states.

use std::f32::consts::PI;

/// Blender power per unit of authored intensity, or `None` where the rule does
/// not apply: a sun, an Ambient light (its own engine rule, no inverse square;
/// TODO: port it when a package needs it), or a Planar light without a plane size.
pub(super) fn power_per_intensity(
    lamp_type: i16,
    is_ambient: bool,
    bulb_radius_m: f32,
    attenuation_tweak: f32,
    plane_size_m: Option<(f32, f32)>,
) -> Option<f32> {
    match lamp_type {
        1 => None,
        _ if is_ambient => None,
        4 => plane_size_m.map(|(width, height)| PI * PI * width * height),
        _ => Some(4.0 * PI * PI * bulb_radius_m * bulb_radius_m / (attenuation_tweak * attenuation_tweak)),
    }
}
