//! Size bounds routed through the style cascade and the canvas layout entry point.

use super::layout;
use crate::bb_scene::{BbScene, parse_bb_canvas};
use crate::bb_style_engine::{SheetScope, StyleSheet, Tier, apply};
use serde_json::{Value, json};

fn fixed(value: f32) -> Value {
    json!({"value": value, "behavior": "Fixed"})
}

fn canvas(direction: Option<&str>, grows: bool, limits: Value) -> BbScene {
    let mut parent = json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
        "name": "parent", "isActive": true, "sizing": {"width": fixed(100.0), "height": fixed(80.0)}});
    if let Some(direction) = direction {
        parent["layoutPolicy"] = json!({"_Type_": "BuildingBlocks_FlexContainer", "direction": direction,
            "crossAxisJustification": "Stretch", "axisJustification": "Start"});
    }
    let child = |id, mut size: Value| {
        size["width"] = fixed(50.0);
        size["height"] = fixed(40.0);
        json!({"_Pointer_": format!("ptr:{id}"), "_Type_": "BuildingBlocks_DisplayWidget",
            "name": format!("item_{id}"), "parent": "_PointsTo_:ptr:1", "isActive": true,
            "layoutPolicyItem": {"growProportion": if grows { 1.0 } else { 0.0 }}, "sizing": size})
    };
    parse_bb_canvas(&json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
        "size": {"x": 100.0, "y": 80.0}, "coordinateMethod": "useRaw", "operations": [],
        "scene": [parent, child(2, limits), child(3, json!({}))]}}))
    .unwrap()
}

fn style(scene: &mut BbScene, modifiers: Vec<Value>) {
    let entries = [json!({"modifiers": modifiers})];
    let palette = json!({});
    let mut sheet = StyleSheet::uniform(Tier::Embedded, "embeddedStyles", &palette, &entries);
    sheet.scope = SheetScope::Subtree(2);
    apply(scene, &[sheet], None);
}

fn enabled(field: &str, value: bool) -> Value {
    json!({"_Type_": "BuildingBlocks_FieldModifierBoolean", "field": field, "value": value})
}

fn number(field: &str, value: f32) -> Value {
    json!({"_Type_": "BuildingBlocks_FieldModifierNumber", "field": field, "value": value})
}

#[test]
fn styled_flex_bounds_affect_both_axes() {
    for (direction, expected, sibling_main) in
        [("Row", (30.0, 40.0), 30.0), ("Column", (30.0, 40.0), 40.0)]
    {
        let mut scene = canvas(Some(direction), true, json!({}));
        style(
            &mut scene,
            vec![
                enabled("EnableMaxWidth", true),
                number("MaxSizeX", 0.30),
                json!({"_Type_": "BuildingBlocks_FieldModifierEnumerated", "field": {
                "_Type_": "BuildingBlocks_FieldModifierEnumeratedTypeMaxWidthBehavior", "value": "Percent"}}),
                enabled("EnableMinHeight", true),
                number("MinSizeY", 60.0),
                enabled("EnableMaxHeight", true),
                number("MaxSizeY", 40.0),
            ],
        );
        let result = layout(&scene, 100, 80);
        let rect = result.rects[&2];
        assert!(
            (rect.w - expected.0).abs() < 0.001 && (rect.h - expected.1).abs() < 0.001,
            "{direction}: {rect:?}"
        );
        let sibling = result.rects[&3];
        let offset = if direction == "Row" {
            sibling.x
        } else {
            sibling.y
        };
        assert!(
            (offset - sibling_main).abs() < 0.001,
            "{direction}: {sibling:?}"
        );
    }
}

#[test]
fn a_minimum_can_expand_an_item_beyond_its_grow_share() {
    let mut scene = canvas(Some("Row"), true, json!({}));
    style(
        &mut scene,
        vec![
            enabled("EnableMinWidth", true),
            number("MinSizeX", 70.0),
            enabled("EnableMinHeight", true),
            number("MinSizeY", 90.0),
        ],
    );
    let result = layout(&scene, 100, 80);
    let item = result.rects[&2];
    assert_eq!((item.w, item.h, result.rects[&3].x), (70.0, 90.0, 70.0));
}

#[test]
fn styled_limits_cap_normal_flow_and_overlay_items() {
    for direction in [Some("Row"), Some("Column"), None] {
        let mut scene = canvas(direction, false, json!({"maxWidth": fixed(18.0)}));
        style(
            &mut scene,
            vec![
                enabled("EnableMaxWidth", true),
                enabled("EnableMaxHeight", true),
                number("MaxSizeY", 22.0),
            ],
        );
        let result = layout(&scene, 100, 80);
        let rect = result.rects[&2];
        assert_eq!((rect.w, rect.h), (18.0, 22.0), "{direction:?}");
    }
}

#[test]
fn enabling_an_unset_limit_does_not_collapse_an_item() {
    for (styling, expected) in [(None, 40.0), (Some(0.0), 0.0)] {
        let mut scene = canvas(
            None,
            false,
            json!({"maxHeight": fixed(0.0), "enableMaxHeight": false}),
        );
        let mut mods = vec![enabled("EnableMaxHeight", true)];
        if let Some(value) = styling {
            mods.push(number("MaxSizeY", value));
        }
        style(&mut scene, mods);
        assert_eq!(layout(&scene, 100, 80).rects[&2].h, expected);
    }
}

#[test]
fn unstyled_grow_limits_and_disabled_flags_keep_their_meaning() {
    for (inputs, disable, width) in [
        (json!({}), false, 50.0),
        (
            json!({"maxWidth": fixed(20.0), "enableMaxWidth": true}),
            false,
            20.0,
        ),
        (
            json!({"maxWidth": fixed(20.0), "enableMaxWidth": false}),
            false,
            50.0,
        ),
        (
            json!({"maxWidth": fixed(20.0), "enableMaxWidth": true}),
            true,
            50.0,
        ),
        (
            json!({"maxWidth": {"value": 0.25, "behavior": "Percent"}, "enableMaxWidth": true}),
            false,
            25.0,
        ),
    ] {
        let mut scene = canvas(Some("Row"), true, inputs);
        if disable {
            style(&mut scene, vec![enabled("EnableMaxWidth", false)]);
        }
        let bounds = layout(&scene, 100, 80).rects[&2];
        assert_eq!((bounds.w, bounds.h), (width, 80.0));
    }
}
