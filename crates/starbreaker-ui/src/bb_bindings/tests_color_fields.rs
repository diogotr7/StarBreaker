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
