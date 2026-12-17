//! WOR-2285: a resolved `BindingsColorField` on a field beyond Fill/Background
//! reaches the UI IR the renderer draws from. Each test binds a literal red
//! to one field, runs the production chain (binding ->
//! inline `FieldModifierColor` -> style cascade -> IR compile) and checks the
//! IR value the renderer reads. Field census (dcb_canvas, 412 canvases):
//! StrokeColor 127, BorderColor* 120, SegmentColor 21 bindings.

use super::*;
use crate::bb_scene::parse_bb_canvas;
use crate::bb_style_engine::{apply, StyleSheet, Tier};
use crate::defaults::DefaultValueRegistry;
use crate::ui_ir::{compile_ui_ir_from_scene, UiIrNode};
use serde_json::{json, Value};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// Palette slot 0 (`Base`) orange; the rest black.
fn palette() -> Value {
    let dummy = json!({"color": {"r": 0, "g": 0, "b": 0, "a": 255}});
    let mut slots = vec![dummy; 17];
    slots[0] = json!({"color": {"r": 255, "g": 158, "b": 57, "a": 255}});
    json!({"colorStyles": slots})
}

/// Compile widget `w` (ptr:1, `widget` JSON merged in) with `field` bound to
/// an unwired colour parameter whose authored default is literal red.
fn compile_bound(field: &str, widget: Value) -> UiIrNode {
    let mut w = json!({"_Pointer_": "ptr:1", "name": "w", "isActive": true,
        "size": {"width": {"behavior": "Fixed", "value": 40.0},
                 "height": {"behavior": "Fixed", "value": 20.0}}});
    w.as_object_mut().unwrap().extend(widget.as_object().unwrap().clone());
    let canvas = json!({"_RecordName_": "BuildingBlocks_Canvas.TestColorRoute", "_RecordValue_": {
        "_Type_": "BuildingBlocks_Canvas", "size": {"x": 100.0, "y": 100.0},
        "scene": [w],
        "operations": [
            {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_BindingsColorComponentParameter",
             "name": "tint", "parameter": "ParamInput0",
             "defaultValue": {"_Type_": "SRGBA8", "r": 255, "g": 0, "b": 0, "a": 255}},
            {"_Type_": "BuildingBlocks_BindingsColorField",
             "widget": "_PointsTo_:ptr:1", "field": field, "input": "_PointsTo_:ptr:2"}
        ]}});
    let defaults = DefaultValueRegistry::default();
    let mut scene = parse_bb_canvas(&canvas).expect("parses");
    resolve_color_fields_into_scene(&mut scene, &defaults);
    apply(&mut scene, &[StyleSheet::uniform(Tier::Embedded, "embeddedStyles", &palette(), &[])], None);
    let ir = compile_ui_ir_from_scene(
        &scene, None, "guid-color-route", Some("BuildingBlocks_Canvas.TestColorRoute"),
        (100, 100), &defaults, None, None, &[], Vec::new(), Vec::new(), 100,
    );
    ir.nodes.into_iter().find(|n| n.name == "w").expect("node w")
}

#[test]
fn bound_stroke_colour_reaches_the_ir() {
    let node = compile_bound("StrokeColor", json!({"_Type_": "BuildingBlocks_WidgetCircle"}));
    assert_eq!(node.stroke_colour, Some(RED));
}

/// A stroke binding recolours the stroke only, never the widget's background.
#[test]
fn bound_border_sides_reach_the_ir() {
    for (field, side) in [
        ("BorderColorTop", 0),
        ("BorderColorRight", 1),
        ("BorderColorBottom", 2),
        ("BorderColorLeft", 3),
    ] {
        let node = compile_bound(field, json!({"_Type_": "BuildingBlocks_DisplayWidget",
            "border": {"top": {"width": 1.0}, "right": {"width": 1.0},
                       "bottom": {"width": 1.0}, "left": {"width": 1.0}}}));
        let border = node.border.as_ref().unwrap_or_else(|| panic!("{field}: no border"));
        let sides = [&border.top, &border.right, &border.bottom, &border.left];
        for (i, s) in sides.iter().enumerate() {
            if i == side {
                assert_eq!(s.colour, Some(RED), "{field}: bound side");
            } else {
                assert_ne!(s.colour, Some(RED), "{field}: side {i} must keep its colour");
            }
        }
    }
}

#[test]
fn bound_segment_colour_reaches_the_ir() {
    let node = compile_bound("SegmentColor", json!({"_Type_": "BuildingBlocks_DisplayWidget",
        "segmentedFill": {"enable": true, "segmentSize": {"value": 4.0}, "spaceSize": {"value": 2.0}}}));
    let fill = node.segmented_fill.as_ref().expect("segmented fill");
    assert_eq!(fill.segment_colour, Some(RED));
}
