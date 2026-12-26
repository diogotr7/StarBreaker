//! Instance glow of a GeomLink-linked brush for `scene.blend` (WOR-1381).
//!
//! A baked light's `<GeomLink BrushID>` (scene.json `geom_link_brush_key`)
//! names the brush whose instance glow the light drives. The shader adds
//! `glowColour * instanceGlow * GlowFactor` to the emission
//! (`ShadeLib.CalculateEmissive`); for a `*_Linked` material that is its only
//! glow. The CPU sets the value (read from the LIVE executable,
//! `docs/engine-light-ambient-exposure-rule.md` section 4): the sum over the
//! linked lights of state colour x `intensity_raw` x `glow_multiplier` x the
//! light's geometry term [`link_geometry`] (WOR-1524), in the light's own
//! units (K = 1). With `link_ignores_color` the colour is its Rec. 709
//! luminance in all three channels.
//!
//! [`linked_instance_glows`] reads every light list of scene.json and returns,
//! for each (interior index, brush key), the JSON text of the object property
//! `starbreaker_instance_glow`: `{"active": [r, g, b], "states": {name: [r, g, b]}}`.
//! [`active_glow`] is the value for [`RGB_PROPERTY`], which the materials read: an Attribute
//! node cannot read inside a JSON text.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;
use starbreaker_blend::IdPropValue;

type Rgb = [f64; 3];

/// (interior index, brush key) to the `starbreaker_instance_glow` JSON text.
pub(super) fn linked_instance_glows(scene: &Value) -> HashMap<(usize, String), String> {
    let interiors = scene.get("interiors").and_then(Value::as_array).into_iter().flatten();
    let children = scene.get("children").and_then(Value::as_array).into_iter().flatten();
    let lights = interiors
        .chain(children)
        .chain(scene.get("root_entity"))
        .chain(std::iter::once(scene))
        .filter_map(|owner| owner.get("lights").and_then(Value::as_array))
        .flatten();
    let mut sums: HashMap<(usize, String), (Rgb, BTreeMap<String, Rgb>)> = HashMap::new();
    for light in lights {
        let (Some(brush), Some(container)) = (
            light.get("geom_link_brush_key").and_then(Value::as_str),
            light.get("source_container_index").and_then(Value::as_u64),
        ) else {
            continue;
        };
        let Some(multiplier) = light.get("glow_multiplier").and_then(Value::as_f64) else {
            log::warn!(
                "Light {:?} links brush {brush} but has no glow_multiplier: no instance glow written",
                light.get("name")
            );
            continue;
        };
        let Some(geometry) = link_geometry(light) else {
            log::warn!(
                "Light {:?} links brush {brush} but its type or size gives no glow geometry: no instance glow written",
                light.get("name")
            );
            continue;
        };
        let grey = light.get("link_ignores_color").and_then(Value::as_bool) == Some(true);
        let active_name = light.get("active_state").and_then(Value::as_str).unwrap_or_default();
        let states = light.get("states").and_then(Value::as_object).into_iter().flatten();
        let mut glows = states.filter_map(|(name, state)| Some((name, link_colour(state_glow(state)?, grey).map(|c| c * multiplier * geometry)))).peekable();
        if glows.peek().is_none() {
            continue;
        }
        let (active, by_state) = sums.entry((container as usize, brush.to_string())).or_default();
        for (name, glow) in glows {
            if name == active_name {
                add(active, glow);
            }
            add(by_state.entry(name.clone()).or_default(), glow);
        }
    }
    sums.into_iter()
        .map(|(key, (active, states))| (key, serde_json::json!({"active": active, "states": states}).to_string()))
        .collect()
}

/// The object property with the glow of the active light state, for the materials.
pub(super) const RGB_PROPERTY: &str = "starbreaker_instance_glow_rgb";

/// The object properties of an instance with this glow (`starbreaker_instance_glow` JSON text).
pub(super) fn object_properties(glow: Option<&str>) -> Vec<(String, IdPropValue)> {
    let Some(glow) = glow else { return Vec::new() };
    let rgb = active_glow(glow).map(|rgb| (RGB_PROPERTY.to_string(), IdPropValue::DoubleArray(rgb.to_vec())));
    std::iter::once(("starbreaker_instance_glow".to_string(), IdPropValue::String(glow.to_string()))).chain(rgb).collect()
}

/// The `active` glow of a `starbreaker_instance_glow` JSON text (`instance_glow_rgb` in the
/// add-on's `runtime/instance_glow.py`).
pub(super) fn active_glow(text: &str) -> Option<Rgb> {
    let glow: Value = serde_json::from_str(text).ok()?;
    let channels: Option<Vec<f64>> = glow.get("active")?.as_array()?.iter().map(Value::as_f64).collect();
    channels?.try_into().ok()
}

/// Smallest bulb radius and plane side the engine's light setters accept (m).
const MIN_LINK_BULB_RADIUS: f64 = 0.002;
const MIN_LINK_PLANE_SIDE: f64 = 0.004;
/// Largest projector half FOV the glow amount uses (degrees).
const MAX_LINK_HALF_FOV_DEG: f64 = 87.5;
/// Rec. 709 luminance weights, as `common.GetLuminance`.
const REC709: Rgb = [0.2126, 0.7152, 0.0722];

/// The light-side geometry term of the linked glow amount, `S (1 + 1/r)²`:
/// omni `4π r²`, projector `Ω r²` with `Ω = 4 asin(sin² a)` (`a` the half FOV,
/// `outer_angle`) and half that with a projector texture, planar `w h` with
/// `r = (w + h) / 4`. `None` for another light type or a missing size. The
/// projector form with `4 r²` (a node flag not mapped yet) and the second
/// per-light colour (taken as white) are open (section 4 of the light rule).
fn link_geometry(light: &Value) -> Option<f64> {
    let number = |key: &str| light.get(key).and_then(Value::as_f64);
    let bulb = || Some(number("bulb_radius_m")?.max(MIN_LINK_BULB_RADIUS));
    match light.get("light_type")?.as_str()? {
        "Omni" | "SoftOmni" => Some(4.0 * std::f64::consts::PI * (1.0 + bulb()?).powi(2)),
        "Projector" => {
            let half_fov = number("outer_angle")?.min(MAX_LINK_HALF_FOV_DEG).to_radians();
            let omega = 4.0 * half_fov.sin().powi(2).asin();
            let textured = light.get("projector_texture").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
            Some(omega * (1.0 + bulb()?).powi(2) * if textured { 0.5 } else { 1.0 })
        }
        "Planar" => {
            let width = number("plane_width_m")?.max(MIN_LINK_PLANE_SIDE);
            let height = number("plane_height_m")?.max(MIN_LINK_PLANE_SIDE);
            let radius = (width + height) / 4.0;
            Some(width * height * (1.0 + 1.0 / radius).powi(2))
        }
        _ => None,
    }
}

/// The light colour, or its luminance in all three channels for a light
/// with `link_ignores_color`.
fn link_colour(colour: Rgb, grey: bool) -> Rgb {
    if !grey {
        return colour;
    }
    let luminance = colour.iter().zip(REC709).map(|(c, w)| c * w).sum::<f64>();
    [luminance; 3]
}

/// Colour x `intensity_raw` of one light state, or `None` if the state lacks
/// either. A state with `use_temperature` has the colour of its temperature,
/// as the light itself (`socpak::temperature_rgb`).
pub(super) fn state_glow(state: &Value) -> Option<Rgb> {
    let intensity = state.get("intensity_raw")?.as_f64()?;
    let temperature = state.get("temperature").and_then(Value::as_f64);
    let colour = match (state.get("use_temperature").and_then(Value::as_bool), temperature) {
        (Some(true), Some(kelvin)) => crate::socpak::temperature_rgb(kelvin as f32).map(f64::from),
        _ => {
            let c = state.get("color")?.as_array()?;
            [c.first()?.as_f64()?, c.get(1)?.as_f64()?, c.get(2)?.as_f64()?]
        }
    };
    Some(colour.map(|c| c * intensity))
}

fn add(sum: &mut Rgb, value: Rgb) {
    for (s, v) in sum.iter_mut().zip(value) {
        *s += v;
    }
}
