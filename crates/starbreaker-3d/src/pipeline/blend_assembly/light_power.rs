//! Engine light rule for `scene.blend` lamp power (WOR-1331, WOR-1733).
//!
//! Star Engine uploads a light's colour as `C = I * colour / rb_gpu^2` (`I` =
//! authored intensity, `rb_gpu` = the bulb radius its shader uses,
//! [`engine_bulb_radius`]; read from the GPU constants of a game capture,
//! WOR-1733) and lights a surface at distance `d` with `C * phys(d)`, far field
//! `I / (t d)^2` (`t` = attenuationTweak): the bulb size does not change the
//! light at a distance. A Planar light gives `C` times the solid angle of its
//! rectangle. Blender's point light of power `P` gives `P / (4 pi^2 d^2)`
//! (measured in Blender 5.3.1). [`power_per_intensity`] is the Blender power for
//! intensity 1 that keeps the render in engine scene units, matched at the light
//! radius because a light with `t = 0` has no far field (WOR-4183). Not reproduced: the
//! engine dims lamps within ~3-4 m of the camera (rule, "The lamp upload, read
//! from the capture"). Rule and measurement:
//! `docs/engine-light-ambient-exposure-rule.md` sections 1-2. The Blender
//! add-on reads the same factor from the lamp (`starbreaker_light_power_per_intensity`)
//! when it switches light states. Ambient lights get no lamp at all (the caller
//! skips them, WOR-1448): they scale the engine's ambient term and add no light.
//! [`cycles_window`] is the lamp's Cycles distance window (punctual and, since
//! WOR-1517, Planar lights, with a Planar light's spot cone since WOR-2108);
//! [`lamp_clip_box`] turns the light's clip box into
//! the lamp object's frame for the lamp node tree (rule "Light clip box").

use std::f32::consts::PI;

use starbreaker_blend::{LampClipBox, LightDistance, LightWindow, PlanarCone, PlanarWindow};

use crate::types::LightClipBox;

/// Blender power per unit of authored intensity, or `None` where the rule does
/// not apply: a sun, a Planar light without a plane size, or a punctual light with
/// neither a window nor a falloff (`t = 0`). Punctual: `4 pi^2 n^2`, `n` =
/// [`LightWindow::reach_gain`] of its `window`, or the far field `4 pi^2 / t^2` for a
/// light without one; Planar: `pi^2 w h / rb_gpu^2`.
pub(super) fn power_per_intensity(
    lamp_type: i16,
    attenuation_tweak: f32,
    plane_size_m: Option<(f32, f32)>,
    window: Option<&LightDistance>,
) -> Option<f32> {
    match lamp_type {
        1 => None,
        4 => plane_size_m.map(|(width, height)| {
            let rb_gpu = (width + height) / 4.0;
            if rb_gpu > 0.0 { PI * PI * width * height / (rb_gpu * rb_gpu) } else { 0.0 }
        }),
        _ => match window {
            Some(LightDistance::Punctual(window)) => Some(4.0 * PI * PI * window.reach_gain().powi(2)),
            _ if attenuation_tweak > 0.0 => Some(4.0 * PI * PI / (attenuation_tweak * attenuation_tweak)),
            _ => None,
        },
    }
}

/// Smallest bulb radius the engine uploads: `rb_gpu = max(rb, 0.002)` for every
/// Omni, SoftOmni and Projector of the WOR-1733 GPU capture (2 mm LEDs authored
/// 0.35 mm). Engine constant, not in the data; the add-on has the same constant.
pub(super) const ENGINE_MIN_BULB_RADIUS_M: f32 = 0.002;

/// Largest half-angle (degrees) a light has in the engine: its light node stores
/// `min(FOV / 2, 87.5)` and uses that angle everywhere (rule section
/// 1, "The largest angle", WOR-4185). Engine constant, not in the data.
pub(super) const ENGINE_MAX_HALF_ANGLE_DEG: f32 = 87.5;

/// The half-angle (degrees) the engine uses for a light authored with `outer_angle_deg`
/// (`projectorParams.FOV / 2`), or `None` without an angle above 0.
pub(super) fn engine_half_angle(outer_angle_deg: Option<f32>) -> Option<f32> {
    outer_angle_deg.filter(|a| *a > 0.0).map(|a| a.min(ENGINE_MAX_HALF_ANGLE_DEG))
}

/// The bulb radius the engine's shader uses (`1 / attenuationParams.y`, WOR-1733):
/// Omni / SoftOmni `max(rb, 0.002)`; Projector that over `tan` of its [`engine_half_angle`]
/// (`None` without an angle). Other lamp types have none here.
pub(super) fn engine_bulb_radius(lamp_type: i16, bulb_radius_m: f32, outer_angle_deg: Option<f32>) -> Option<f32> {
    let rb = bulb_radius_m.max(ENGINE_MIN_BULB_RADIUS_M);
    match lamp_type {
        0 => Some(rb),
        2 => engine_half_angle(outer_angle_deg).map(|a| rb / a.to_radians().tan()),
        _ => None,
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
/// Omni / SoftOmni / Projector lamp on the engine's bulb radius
/// ([`engine_bulb_radius`]), the forced fade alone for an area (Planar) lamp (rule
/// section 1, "Planar lights"), or `None` for a sun and for a light whose window
/// is undefined: light radius not positive, tweak negative, a projector without an angle.
pub(super) fn cycles_window(
    lamp_type: i16,
    bulb_radius_m: f32,
    outer_angle_deg: Option<f32>,
    attenuation_tweak: f32,
    radius_m: f32,
    plane_size: Option<(f32, f32)>,
) -> Option<LightDistance> {
    if radius_m <= 0.0 {
        return None;
    }
    match lamp_type {
        0 | 2 if attenuation_tweak >= 0.0 => engine_bulb_radius(lamp_type, bulb_radius_m, outer_angle_deg).map(|bulb_radius_m| LightDistance::Punctual(LightWindow {
            bulb_radius_m,
            attenuation_tweak,
            radius_m,
            fade_fraction: FORCED_FADE_FRACTION,
        })),
        4 => Some(LightDistance::Planar(PlanarWindow {
            radius_m,
            fade_fraction: FORCED_FADE_FRACTION,
            cone: planar_cone(outer_angle_deg, plane_size),
        })),
        _ => None,
    }
}

/// The spot cone of a Planar light (WOR-2108) from its [`engine_half_angle`]; the
/// rectangle is `planeWidth` (lamp +X) by `planeHeight`. `None` without an angle or
/// without the plane size.
fn planar_cone(outer_angle_deg: Option<f32>, plane_size: Option<(f32, f32)>) -> Option<PlanarCone> {
    let outer = engine_half_angle(outer_angle_deg)?;
    let (width, height) = plane_size?;
    Some(PlanarCone { cos_outer: outer.to_radians().cos(), half_size: [width * 0.5, height * 0.5] })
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
