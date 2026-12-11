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
//! when it switches light states. Ambient lights get no lamp at all (the caller
//! skips them, WOR-1448): they scale the engine's ambient term and add no light.
//! [`cycles_window`] is the lamp's Cycles distance window (punctual and, since
//! WOR-1517, Planar lights); [`lamp_clip_box`] turns the light's clip box into
//! the lamp object's frame for the lamp node tree (rule "Light clip box").

use std::f32::consts::PI;

use starbreaker_blend::{LampClipBox, LightDistance, LightWindow, PlanarWindow};

use crate::types::LightClipBox;

/// Blender power per unit of authored intensity, or `None` where the rule does
/// not apply: a sun, or a Planar light without a plane size.
pub(super) fn power_per_intensity(
    lamp_type: i16,
    bulb_radius_m: f32,
    attenuation_tweak: f32,
    plane_size_m: Option<(f32, f32)>,
) -> Option<f32> {
    match lamp_type {
        1 => None,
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

/// Cycles light window (rule section 2, "Cycles window"): the full window of an
/// Omni / SoftOmni / Projector lamp, the forced fade alone for an area (Planar)
/// lamp (rule section 1, "Planar lights"), or `None` for a sun and for a light
/// whose window is undefined because its light radius, or a punctual light's
/// bulb radius or tweak, is not positive.
pub(super) fn cycles_window(
    lamp_type: i16,
    bulb_radius_m: f32,
    attenuation_tweak: f32,
    radius_m: f32,
) -> Option<LightDistance> {
    if radius_m <= 0.0 {
        return None;
    }
    match lamp_type {
        0 | 2 if bulb_radius_m > 0.0 && attenuation_tweak > 0.0 => Some(LightDistance::Punctual(LightWindow {
            bulb_radius_m,
            attenuation_tweak,
            radius_m,
            fade_fraction: FORCED_FADE_FRACTION,
        })),
        4 => Some(LightDistance::Planar(PlanarWindow { radius_m, fade_fraction: FORCED_FADE_FRACTION })),
        _ => None,
    }
}

/// The light's clip box (light frame, CryEngine axes) in the frame of its
/// Blender lamp object. The lamp's rotation is `A R A^-1 C`
/// (`convert_quaternion_sc_to_blender`: `A` the scene axis change, `C` the lamp
/// basis correction), so a point `p` of the light's frame is `C^-1 A p` in the
/// lamp's frame. None when the box has no volume.
pub(super) fn lamp_clip_box(clip_box: &LightClipBox) -> Option<LampClipBox> {
    let c = glam::Quat::from_xyzw(0.0, -std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2);
    let to_lamp = |v: [f64; 3]| c.inverse() * glam::Vec3::new(v[0] as f32, -(v[2] as f32), v[1] as f32);
    let edges = glam::Mat3::from_cols(to_lamp(clip_box.axes[0]), to_lamp(clip_box.axes[1]), to_lamp(clip_box.axes[2]));
    if edges.determinant().abs() <= f32::EPSILON {
        return None;
    }
    let to_box = edges.inverse();
    Some(LampClipBox {
        origin: to_lamp(clip_box.origin).to_array(),
        to_box: [0, 1, 2].map(|k| to_box.row(k).to_array()),
        fade_min: clip_box.fade_min,
        fade_max: clip_box.fade_max,
    })
}
