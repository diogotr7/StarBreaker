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

/// Forced distance-fade fraction `f` of `lightRadius`: full light out to
/// `(1 - f) R`, 0 at `R`. The engine uploads it per light from the CPU; the
/// value is not in the data, so this is the stand-in the engine itself uses
/// where it computes the fade without the upload (`LightBeam`, `GasCloudGen`).
/// Rule: `docs/engine-light-ambient-exposure-rule.md` section 1, "The fade
/// fraction f" (WOR-1360).
pub(super) const FORCED_FADE_FRACTION: f32 = 0.2;

/// Cycles light window of an Omni / SoftOmni / Projector lamp (rule section 2,
/// "Cycles window"), or `None` for the lamps the rule does not cover: a sun, an
/// area (Planar) light, an Ambient light, and a light whose power is zero or
/// undefined because its bulb radius, tweak or light radius is not positive.
pub(super) fn cycles_window(
    lamp_type: i16,
    is_ambient: bool,
    bulb_radius_m: f32,
    attenuation_tweak: f32,
    radius_m: f32,
) -> Option<starbreaker_blend::LightWindow> {
    let covered = matches!(lamp_type, 0 | 2) && !is_ambient;
    (covered && bulb_radius_m > 0.0 && attenuation_tweak > 0.0 && radius_m > 0.0).then_some(
        starbreaker_blend::LightWindow {
            bulb_radius_m,
            attenuation_tweak,
            radius_m,
            fade_fraction: FORCED_FADE_FRACTION,
        },
    )
}
