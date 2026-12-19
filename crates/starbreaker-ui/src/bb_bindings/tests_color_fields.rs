//! Tests for colour-field bindings (`color_fields`) and the binding-state-tag
//! text route, modelled on the RSI HUD indicator rows (`rsi_hc_hud_rind`):
//! a `flightcontroller.*` boolean drives the bar `BackgroundColor`
//! (`ColorFromBooleanToggle` -> `BindingsColorField`) and the label's
//! `SecondaryStateTag` (`TagFromBoolean`), which embedded `Parent[Tag]` text
//! entries colour.

use super::*;
use crate::bb_scene::{parse_bb_canvas, BbScene};
use crate::bb_style_engine::{apply, StyleSheet, Tier};
use crate::defaults::DefaultValueRegistry;
use serde_json::{json, Value};

const TAG_ON: &str = "9bc34b47-d6fe-47d3-8ba2-5f333242c7c6";
const TAG_OFF: &str = "9fddec0a-6838-47be-a691-85dfd0ae406f";

fn tag_ref(uuid: &str) -> Value {
    json!({"_RecordName_": format!("Tag.{uuid}"), "_RecordId_": uuid})
}

fn color_style(color: &str, alpha: f64) -> Value {
    json!({"_Type_": "BuildingBlocks_ColorStyle", "color": color, "alpha": alpha})
}

/// Two rows: `bar_on`/`label_on` bound to `fc.on`, `bar_off`/`label_off` to `fc.off`.
fn indicator_canvas() -> Value {
    let mut ops = Vec::new();
    for (i, path) in ["fc.on", "fc.off"].iter().enumerate() {
        let base = 10 * (i + 1);
        let (var, toggle, tag, bar, label) = (base, base + 1, base + 2, base + 3, base + 4);
        ops.push(json!({"_Pointer_": format!("ptr:{var}"),
            "_Type_": "BuildingBlocks_BindingsBooleanVariable", "path": [], "binding": path}));
        ops.push(json!({"_Pointer_": format!("ptr:{toggle}"),
            "_Type_": "BuildingBlocks_ColorFromBooleanToggle",
            "colorIfTrue": color_style("Accent1", 1.0), "colorIfFalse": color_style("Base", 0.2),
            "input": format!("_PointsTo_:ptr:{var}")}));
        ops.push(json!({"_Type_": "BuildingBlocks_BindingsColorField",
            "widget": format!("_PointsTo_:ptr:{bar}"), "field": "BackgroundColor",
            "input": format!("_PointsTo_:ptr:{toggle}")}));
        ops.push(json!({"_Pointer_": format!("ptr:{tag}"),
            "_Type_": "BuildingBlocks_BindingsTagFromBoolean",
            "isTrue": tag_ref(TAG_ON), "isFalse": tag_ref(TAG_OFF),
            "input": format!("_PointsTo_:ptr:{var}")}));
        ops.push(json!({"_Type_": "BuildingBlocks_BindingsStringField",
            "widget": format!("_PointsTo_:ptr:{label}"), "field": "SecondaryStateTag",
            "input": format!("_PointsTo_:ptr:{tag}")}));
    }
    json!({"_RecordValue_": {
        "_Type_": "BuildingBlocks_Canvas",
        "size": {"x": 100.0, "y": 100.0},
        "scene": [
            {"_Pointer_": "ptr:13", "_Type_": "BuildingBlocks_DisplayWidget", "name": "bar_on", "isActive": true},
            {"_Pointer_": "ptr:14", "_Type_": "BuildingBlocks_WidgetTextField", "name": "label_on", "isActive": true},
            {"_Pointer_": "ptr:23", "_Type_": "BuildingBlocks_DisplayWidget", "name": "bar_off", "isActive": true},
            {"_Pointer_": "ptr:24", "_Type_": "BuildingBlocks_WidgetTextField", "name": "label_off", "isActive": true}
        ],
        "operations": ops
    }})
}

fn defaults() -> DefaultValueRegistry {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("fc.on", crate::canvas::Value::Bool(true));
    d.insert_path("fc.off", crate::canvas::Value::Bool(false));
    d
}

fn node<'a>(scene: &'a BbScene, name: &str) -> &'a crate::bb_scene::BbNode {
    scene.nodes.values().find(|n| n.name == name).unwrap_or_else(|| panic!("node {name}"))
}

/// Accent1 = slot 4 blue, Accent2 = slot 5 green, Base = slot 0 orange.
fn palette() -> Value {
    let dummy = json!({"color": {"r": 0, "g": 0, "b": 0, "a": 255}});
    let mut slots = vec![dummy; 17];
    slots[0] = json!({"color": {"r": 255, "g": 158, "b": 57, "a": 255}});
    slots[4] = json!({"color": {"r": 0, "g": 113, "b": 188, "a": 255}});
    slots[5] = json!({"color": {"r": 0, "g": 200, "b": 0, "a": 255}});
    json!({"colorStyles": slots})
}

fn parent_tag_text_entry(name: &str, uuid: &str, color: &str) -> Value {
    json!({"_Type_": "BuildingBlocks_StyleEntry", "name": name,
        "conditionsList": [{"conditions": [
            {"_Type_": "BuildingBlocks_StyleSelectorConditionParent",
             "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionTag", "tag": tag_ref(uuid)}]}
        ]}],
        "modifiers": [{"_Type_": "BuildingBlocks_FieldModifierColor", "field": "FillColor",
            "color": color_style(color, 1.0)}]})
}

#[test]
fn boolean_toggle_resolves_bar_colour_per_state() {
    let mut scene = parse_bb_canvas(&indicator_canvas()).expect("parses");
    resolve_color_fields_into_scene(&mut scene, &defaults());
    let bound = |name: &str| -> Value {
        node(&scene, name).raw["inlineStyles"][0]["modifiers"][0]["color"].clone()
    };
    assert_eq!(bound("bar_on"), color_style("Accent1", 1.0));
    assert_eq!(bound("bar_off"), color_style("Base", 0.2));
}

#[test]
fn bound_bar_colour_reaches_the_cascade() {
    let mut scene = parse_bb_canvas(&indicator_canvas()).expect("parses");
    resolve_color_fields_into_scene(&mut scene, &defaults());
    let palette = palette();
    apply(&mut scene, &[StyleSheet::uniform(Tier::Embedded, "embeddedStyles", &palette, &[])], None);
    let token = |name: &str| node(&scene, name).raw.get("BackgroundColorToken").and_then(|v| v.as_str()).map(str::to_string);
    assert_eq!(token("bar_on").as_deref(), Some("Accent1"));
    assert_eq!(token("bar_off").as_deref(), Some("Base"));
}

/// Embedded `Active Text` / `Inactive Text` (`Parent[Tag]` -> FillColor) are
/// gated on a tag the state-tag BINDING produced, so they colour the label's
/// text format at the embedded tier (an authored-tag conditional entry stays
/// excluded: `embedded_tier_excludes_conditional_text_override_but_brand_keeps_it`).
#[test]
fn embedded_parent_tag_text_entry_routes_for_binding_state_tag() {
    let mut scene = parse_bb_canvas(&indicator_canvas()).expect("parses");
    resolve_state_tags_into_scene(&mut scene, &defaults());
    let palette = palette();
    let entries = [
        parent_tag_text_entry("Active Text", TAG_ON, "Accent1"),
        parent_tag_text_entry("Inactive Text", TAG_OFF, "Accent2"),
    ];
    apply(&mut scene, &[StyleSheet::uniform(Tier::Embedded, "embeddedStyles", &palette, &entries)], None);
    let token = |name: &str| node(&scene, name).raw.get("FillColorToken").and_then(|v| v.as_str()).map(str::to_string);
    assert_eq!(token("label_on").as_deref(), Some("Accent1"));
    assert_eq!(token("label_off").as_deref(), Some("Accent2"));
}

// ---- WOR-2261: the other colour producers -------------------------------

fn solid(r: i64, g: i64, b: i64, a: i64) -> Value {
    json!({"_Type_": "BuildingBlocks_ColorSolid", "color": {"_Type_": "SRGBA8", "r": r, "g": g, "b": b, "a": a}})
}

fn solid_f(r: f64, g: f64, b: f64, a: f64) -> Value {
    json!({"_Type_": "BuildingBlocks_ColorSolid", "color": {"_Type_": "SRGBA8", "r": r, "g": g, "b": b, "a": a}})
}

fn int_var(ptr: u32, path: &str) -> Value {
    json!({"_Pointer_": format!("ptr:{ptr}"), "_Type_": "BuildingBlocks_BindingsIntegerVariable", "path": [], "binding": path})
}

fn num_var(ptr: u32, path: &str) -> Value {
    json!({"_Pointer_": format!("ptr:{ptr}"), "_Type_": "BuildingBlocks_BindingsNumberVariable", "path": [], "binding": path})
}

/// One widget `w` (ptr:1) whose `field` is bound to the producer at ptr:2.
fn bound_colour(field: &str, mut ops: Vec<Value>, defaults: &DefaultValueRegistry) -> Option<Value> {
    ops.push(json!({"_Type_": "BuildingBlocks_BindingsColorField",
        "widget": "_PointsTo_:ptr:1", "field": field, "input": "_PointsTo_:ptr:2"}));
    let canvas = json!({"_RecordValue_": {
        "_Type_": "BuildingBlocks_Canvas", "size": {"x": 10.0, "y": 10.0},
        "scene": [{"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget", "name": "w", "isActive": true}],
        "operations": ops}});
    let mut scene = parse_bb_canvas(&canvas).expect("parses");
    resolve_color_fields_into_scene(&mut scene, defaults);
    let inline = node(&scene, "w").raw.get("inlineStyles")?.as_array()?.clone();
    inline.iter().find_map(|e| {
        let m = &e["modifiers"][0];
        (m["field"] == field).then(|| m["color"].clone())
    })
}

fn integer_switch(default: Value) -> Value {
    json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromIntegerSwitch",
        "defaultValue": default, "input": "_PointsTo_:ptr:3",
        "pairs": [
            {"_Type_": "BuildingBlocks_ColorIntegerPairDef", "integer": 0, "color": color_style("Positive", 1.0)},
            {"_Type_": "BuildingBlocks_ColorIntegerPairDef", "integer": 2, "color": solid(255, 0, 0, 255)}]})
}

#[test]
fn integer_switch_picks_matching_pair_else_default() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("sel", crate::canvas::Value::Int(2));
    let ops = vec![integer_switch(color_style("Base", 1.0)), int_var(3, "sel")];
    assert_eq!(bound_colour("StrokeColor", ops.clone(), &d), Some(solid(255, 0, 0, 255)));
    d.insert_path("sel", crate::canvas::Value::Int(7));
    assert_eq!(bound_colour("StrokeColor", ops, &d), Some(color_style("Base", 1.0)));
}

#[test]
fn integer_switch_without_match_or_default_keeps_styled_colour() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("sel", crate::canvas::Value::Int(7));
    let ops = vec![integer_switch(Value::Null), int_var(3, "sel")];
    assert_eq!(bound_colour("FillColor", ops, &d), None);
}

fn colour_param() -> Value {
    json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorComponentParameter",
        "name": "hostility", "parameter": "ParamInput0",
        "defaultValue": {"_Type_": "SRGBA8", "r": 255, "g": 255, "b": 255, "a": 255}})
}

#[test]
fn component_parameter_unwired_keeps_styled_colour() {
    // WOR-2397: `ManufacturerLogoWidgetStandard` binds FillColor/StrokeColor to
    // an unset colour parameter (editor default white); in the game the logo
    // keeps its brand `Base` FillColor, so the default must not be written.
    let got = bound_colour("FillColor", vec![colour_param()], &DefaultValueRegistry::default());
    assert_eq!(got, None);
}

#[test]
fn component_parameter_takes_static_host_input() {
    let synth = json!({"_Pointer_": "ptr:2", "_Type_": "_SynthColorParam_",
        "resolvedColor": {"_Type_": "SRGBA8", "r": 10, "g": 20, "b": 30, "a": 255}});
    let got = bound_colour("FillColor", vec![colour_param(), synth], &DefaultValueRegistry::default());
    assert_eq!(got, Some(solid_f(10.0, 20.0, 30.0, 255.0)));
}

#[test]
fn component_parameter_takes_wired_host_colour() {
    // The host's `BindingsColorField` on `ParamInput0` feeds the parameter.
    let toggle = json!({"_Pointer_": "ptr:5", "_Type_": "BuildingBlocks_ColorFromBooleanToggle",
        "colorIfTrue": color_style("Critical", 1.0), "colorIfFalse": color_style("Base", 1.0),
        "input": "_PointsTo_:ptr:6"});
    let var = json!({"_Pointer_": "ptr:6", "_Type_": "BuildingBlocks_BindingsBooleanVariable", "path": [], "binding": "fc.on"});
    let host = json!({"_Type_": "BuildingBlocks_BindingsColorField",
        "widget": "_PointsTo_:ptr:9", "field": "ParamInput0", "input": "_PointsTo_:ptr:5"});
    let got = bound_colour("FillColor", vec![colour_param(), toggle, var, host], &defaults());
    assert_eq!(got, Some(color_style("Critical", 1.0)));
}

fn interpolate(input: Option<&str>, amount: f64, a: Value, b: Value) -> Value {
    json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromNumberInterpolate",
        "defaultColorA": a, "defaultColorB": b, "amount": amount,
        "input": input, "inputColorA": null, "inputColorB": null,
        "hsvMode": false, "threeChannels": false})
}

#[test]
fn number_interpolate_endpoints_keep_palette_tokens() {
    let mut d = DefaultValueRegistry::default();
    let (a, b) = (color_style("Critical", 1.0), color_style("Positive", 1.0));
    let ops = vec![interpolate(Some("_PointsTo_:ptr:3"), 1.0, a.clone(), b.clone()), num_var(3, "t")];
    d.insert_path("t", crate::canvas::Value::Float(0.0));
    assert_eq!(bound_colour("StrokeColor", ops.clone(), &d), Some(a));
    d.insert_path("t", crate::canvas::Value::Float(1.0));
    assert_eq!(bound_colour("StrokeColor", ops.clone(), &d), Some(b));
    // Between two tokens needs the palette: left to the styled colour.
    d.insert_path("t", crate::canvas::Value::Float(0.5));
    assert_eq!(bound_colour("StrokeColor", ops, &d), None);
}

#[test]
fn number_interpolate_blends_literals_and_falls_back_to_amount() {
    let ops = vec![interpolate(None, 0.25, solid(0, 0, 0, 255), solid(200, 100, 40, 255))];
    let got = bound_colour("BorderColorTop", ops, &DefaultValueRegistry::default());
    assert_eq!(got, Some(solid_f(50.0, 25.0, 10.0, 255.0)));
}

#[test]
fn number_interpolate_reads_a_colour_producer_endpoint() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("t", crate::canvas::Value::Float(1.0));
    d.insert_path("sel", crate::canvas::Value::Int(2));
    let mut op = interpolate(Some("_PointsTo_:ptr:3"), 1.0, color_style("Critical", 1.0), Value::Null);
    op["inputColorB"] = json!("_PointsTo_:ptr:4");
    let mut switch = integer_switch(Value::Null);
    switch["_Pointer_"] = json!("ptr:4");
    switch["input"] = json!("_PointsTo_:ptr:5");
    let ops = vec![op, num_var(3, "t"), switch, int_var(5, "sel")];
    assert_eq!(bound_colour("StrokeColor", ops, &d), Some(solid(255, 0, 0, 255)));
}

#[test]
fn integer_rgba_reads_bound_channels_and_defaults() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("r", crate::canvas::Value::Int(12));
    let op = json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromIntegerRGBA",
        "inputRed": "_PointsTo_:ptr:3", "inputGreen": null, "inputBlue": null, "inputAlpha": null,
        "defaultRedValue": 255, "defaultGreenValue": 34, "defaultBlueValue": 56, "defaultAlphaValue": 255});
    let got = bound_colour("SegmentColor", vec![op, int_var(3, "r")], &d);
    assert_eq!(got, Some(solid_f(12.0, 34.0, 56.0, 255.0)));
}

#[test]
fn number_rgba_reads_bound_channels_and_defaults() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("b", crate::canvas::Value::Float(128.0));
    let op = json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromNumberRGBA",
        "inputRed": null, "inputGreen": null, "inputBlue": "_PointsTo_:ptr:3", "inputAlpha": null,
        "defaultRedValue": 0.0, "defaultGreenValue": 0.0, "defaultBlueValue": 0.0, "defaultAlphaValue": 255.0});
    let got = bound_colour("BackgroundColor", vec![op, num_var(3, "b")], &d);
    assert_eq!(got, Some(solid_f(0.0, 0.0, 128.0, 255.0)));
}

#[test]
fn string_and_packed_producers_stay_unresolved() {
    let mut d = DefaultValueRegistry::default();
    d.insert_path("s", crate::canvas::Value::Str("255,0,0".into()));
    d.insert_path("p", crate::canvas::Value::Int(0x00ff_0000));
    let string = json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromString",
        "input": "_PointsTo_:ptr:3", "threeChannels": true});
    let s_var = json!({"_Pointer_": "ptr:3", "_Type_": "BuildingBlocks_BindingsStringVariable", "path": [], "binding": "s"});
    assert_eq!(bound_colour("FillColor", vec![string, s_var], &d), None);
    let packed = json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorFromIntegerPacked",
        "input": "_PointsTo_:ptr:3"});
    assert_eq!(bound_colour("FillColor", vec![packed, int_var(3, "p")], &d), None);
}
