//! Colour producers: evaluate a `BuildingBlocks_BindingsColorBase` op to a
//! `ColorBase` JSON value (`ColorStyle`, `ColorSolid`, ...) that a
//! `FieldModifierColor` accepts. Entry point: [`BindingResolver::eval_color_ptr`].
//!
//! Resolved producers (schema from DataCore, semantics from the sibling
//! number/integer ops):
//! - `ColorFromBooleanToggle`: `colorIfTrue` / `colorIfFalse` by its boolean `input`.
//! - `BindingsColorFromIntegerSwitch`: the `pairs` entry whose `integer`
//!   matches the integer `input`, else `defaultValue` (as `NumberFromIntegerSwitch`).
//! - `BindingsColorComponentParameter`: the host's colour wired to `parameter`
//!   (a parent `BindingsColorField` on `ParamInputN`, or a static
//!   `ComponentParameterInputColor` injected as `_SynthColorParam_`). Unwired
//!   it writes nothing: the authored `defaultValue` is the editor value, and
//!   the game keeps the widget's styled colour (the manufacturer logo's brand
//!   `Base` FillColor, WOR-2397).
//! - `BindingsColorFromNumberInterpolate`: endpoints `inputColorA|B` (else
//!   `defaultColorA|B`), position `input` (else the static `amount`, as
//!   `NumberArithmatic`'s `amount` stands in for `inputB`). At 0 / 1 the
//!   endpoint itself (a palette token keeps its token); between, two literal
//!   endpoints blend per channel in RGB mode.
//! - `BindingsColorFromIntegerRGBA` / `BindingsColorFromNumberRGBA`: each
//!   channel from its input, else `default<Channel>Value` (0..255 scale in data).
//!
//! Not resolved (return `None`, the widget keeps its styled colour):
//! `BindingsColorFromString` and `BindingsColorFromIntegerPacked` — the text /
//! byte layout is an engine convention absent from game data, and every
//! sampled input is an engine runtime variable unbound in a static render.
//! `ColorFromNumberInterpolate` between two palette tokens, or in `hsvMode` /
//! `threeChannels`, also returns `None` (needs the palette / unknown channel rule).

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::bb_scene::BbNodeId;
use crate::defaults::DefaultValueRegistry;

use super::util::parse_points_to_or_ptr_str;
use super::BindingResolver;

const RGBA: [&str; 4] = ["Red", "Green", "Blue", "Alpha"];

/// `ColorSolid` wrapping an SRGBA8 with 0..255 channels.
fn color_solid(channels: [f64; 4]) -> Value {
    let [r, g, b, a] = channels;
    json!({"_Type_": "BuildingBlocks_ColorSolid",
        "color": {"_Type_": "SRGBA8", "r": r, "g": g, "b": b, "a": a}})
}

/// SRGBA8 channels of a `ColorSolid` (or bare SRGBA8) value.
fn solid_channels(value: &Value) -> Option<[f64; 4]> {
    let c = if value.get("_Type_").and_then(|v| v.as_str()) == Some("BuildingBlocks_ColorSolid") {
        value.get("color")?
    } else {
        value
    };
    let ch = |k: &str| c.get(k).and_then(|v| v.as_f64());
    Some([ch("r")?, ch("g")?, ch("b")?, ch("a")?])
}

fn non_null(v: Option<&Value>) -> Option<Value> {
    v.filter(|c| !c.is_null()).cloned()
}

fn ptr_of(op: &Value, key: &str) -> Option<BbNodeId> {
    op.get(key).and_then(|v| v.as_str()).and_then(parse_points_to_or_ptr_str)
}

impl BindingResolver {
    pub(super) fn eval_color_ptr(
        &self,
        ptr: BbNodeId,
        defaults: &DefaultValueRegistry,
        seen: &mut HashSet<BbNodeId>,
    ) -> Option<Value> {
        if !seen.insert(ptr) {
            return None;
        }
        let op = self.ptr_to_op.get(&ptr)?;
        match op.get("_Type_").and_then(|v| v.as_str())? {
            "BuildingBlocks_ColorFromBooleanToggle" => {
                let value = self.eval_bool_ptr_from_field(op.get("input"), defaults, &mut HashSet::new())?;
                non_null(op.get(if value { "colorIfTrue" } else { "colorIfFalse" }))
            }
            "BuildingBlocks_BindingsColorFromIntegerSwitch" => {
                let selector = self.eval_integer_ptr_from_field(
                    op.get("input").and_then(|v| v.as_str()),
                    defaults,
                    &mut HashSet::new(),
                );
                let matched = selector.and_then(|sel| {
                    op.get("pairs")?.as_array()?.iter().find_map(|pair| {
                        (pair.get("integer")?.as_i64()? == sel).then(|| non_null(pair.get("color")))?
                    })
                });
                matched.or_else(|| non_null(op.get("defaultValue")))
            }
            "_SynthColorParam_" => op.get("resolvedColor").and_then(solid_channels).map(color_solid),
            "BuildingBlocks_BindingsColorComponentParameter" => {
                let parameter = op.get("parameter").and_then(|v| v.as_str());
                // Unwired: no write. The authored `defaultValue` is the editor
                // value; the game keeps the widget's styled colour (WOR-2397).
                parameter
                    .and_then(|p| self.field_name_to_input_ptrs.get(p))
                    .and_then(|ptrs| {
                        ptrs.iter()
                            .filter(|&&p| p != ptr)
                            .find_map(|&p| self.eval_color_ptr(p, defaults, &mut seen.clone()))
                    })
            }
            "BuildingBlocks_BindingsColorFromNumberInterpolate" => {
                self.eval_color_interpolate(op, defaults, seen)
            }
            "BuildingBlocks_BindingsColorFromIntegerRGBA" => {
                let mut channels = [0.0; 4];
                for (slot, name) in channels.iter_mut().zip(RGBA) {
                    let bound = ptr_of(op, &format!("input{name}"))
                        .and_then(|p| self.eval_integer_ptr(p, defaults, &mut HashSet::new()));
                    *slot = bound.or_else(|| op.get(format!("default{name}Value"))?.as_i64())? as f64;
                }
                Some(color_solid(channels))
            }
            "BuildingBlocks_BindingsColorFromNumberRGBA" => {
                let mut channels = [0.0; 4];
                for (slot, name) in channels.iter_mut().zip(RGBA) {
                    let bound = ptr_of(op, &format!("input{name}"))
                        .and_then(|p| self.eval_number_ptr(p, defaults, &mut HashSet::new()));
                    *slot = bound.or_else(|| op.get(format!("default{name}Value"))?.as_f64())?;
                }
                Some(color_solid(channels))
            }
            _ => None,
        }
    }

    fn eval_color_interpolate(
        &self,
        op: &Value,
        defaults: &DefaultValueRegistry,
        seen: &mut HashSet<BbNodeId>,
    ) -> Option<Value> {
        let endpoint = |input: &str, default: &str| {
            ptr_of(op, input)
                .and_then(|p| self.eval_color_ptr(p, defaults, &mut seen.clone()))
                .or_else(|| non_null(op.get(default)))
        };
        let a = endpoint("inputColorA", "defaultColorA");
        let b = endpoint("inputColorB", "defaultColorB");
        let t = match ptr_of(op, "input") {
            Some(p) => self.eval_number_ptr(p, defaults, &mut HashSet::new())?,
            None => op.get("amount")?.as_f64()?,
        };
        if t <= 0.0 {
            return a;
        }
        if t >= 1.0 {
            return b;
        }
        let rgb_mode = op.get("hsvMode").and_then(|v| v.as_bool()) == Some(false)
            && op.get("threeChannels").and_then(|v| v.as_bool()) == Some(false);
        if !rgb_mode {
            return None;
        }
        let (ca, cb) = (solid_channels(&a?)?, solid_channels(&b?)?);
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = ca[i] + (cb[i] - ca[i]) * t;
        }
        Some(color_solid(out))
    }
}
