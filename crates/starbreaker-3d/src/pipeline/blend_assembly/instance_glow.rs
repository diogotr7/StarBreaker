//! Instance glow of a GeomLink-linked brush for `scene.blend` (WOR-1381).
//!
//! A baked light's `<GeomLink BrushID>` (scene.json `geom_link_brush_key`)
//! names the brush whose instance glow the light drives. The shader adds
//! `glowColour * instanceGlow * GlowFactor` to the emission
//! (`ShadeLib.CalculateEmissive`); for a `*_Linked` material that is its only
//! glow. The CPU sets the value and the shader cache does not show it. The
//! working rule (`docs/decomposed-export-contract.md`, Light Records): the
//! sum over the linked lights of state colour x `intensity_raw` x
//! `glow_multiplier`, in the light's own units (K = 1,
//! `docs/engine-light-ambient-exposure-rule.md` section 4).
//!
//! [`linked_instance_glows`] reads every light list of scene.json and returns,
//! for each (interior index, brush key), the JSON text of the object property
//! `starbreaker_instance_glow`: `{"active": [r, g, b], "states": {name: [r, g, b]}}`.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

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
        let active_name = light.get("active_state").and_then(Value::as_str).unwrap_or_default();
        let states = light.get("states").and_then(Value::as_object).into_iter().flatten();
        let mut glows = states.filter_map(|(name, state)| Some((name, state_glow(state)?.map(|c| c * multiplier)))).peekable();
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

/// Colour x `intensity_raw` of one light state, or `None` if the state lacks
/// either. A state with `use_temperature` has the colour of its temperature,
/// as the light itself (`socpak::temperature_rgb`).
fn state_glow(state: &Value) -> Option<Rgb> {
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
