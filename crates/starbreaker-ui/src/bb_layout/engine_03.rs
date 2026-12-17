#[allow(unused_imports)]
use super::*;
#[allow(unused_imports)]
use std::collections::BTreeMap;
#[allow(unused_imports)]
use image::{Rgba, RgbaImage};
#[allow(unused_imports)]
use log::warn;
#[allow(unused_imports)]
use crate::bb_scene::{BbCoordinateMethod, BbNode, BbNodeId, BbNodeType, BbScene, BbValue};

// Consolidated engine chunk 03: additional bb_layout tests that would push
// engine_02.part past the 3000-line cap (crates/starbreaker-ui/docs/ui-workflow.md rule 5).

#[cfg(test)]
mod materialised_entry_tests {
    use super::*;
    use crate::bb_scene::parse_bb_canvas;

    /// Two materialised LIST ENTRIES (Auto height, flagged `_MaterialisedEntry_`)
    /// in a SpaceEvenly column content-fit their text and DISTRIBUTE down the
    /// column instead of overlaying at one anchor (Auto's fill fallback) — the
    /// countermeasure list shows one launcher panel per entry. Without the
    /// materialised-entry content-fit both clones fill the column and pile onto
    /// one spot.
    #[test]
    fn materialised_list_entries_distribute_not_overlap() {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let pair = |e: u32, t: u32, txt: &str| {
            [
                serde_json::json!({"_Pointer_": format!("ptr:{e}"), "_Type_": "BuildingBlocks_DisplayWidget",
                    "name": "base_CountermeasureEntry", "parent": "_PointsTo_:ptr:1", "isActive": true,
                    "_MaterialisedEntry_": true, "sizing": {"width": pct, "height": {"value": 1.0, "behavior": "Auto"}}}),
                serde_json::json!({"_Pointer_": format!("ptr:{t}"), "_Type_": "BuildingBlocks_WidgetTextField",
                    "name": "text", "parent": format!("_PointsTo_:ptr:{e}"), "isActive": true,
                    "_ResolvedText_": txt, "text": txt, "fontSize": {"value": 40.0, "behavior": "Fixed"},
                    "sizing": {"width": pct, "height": {"value": 0.0, "behavior": "Auto"}}}),
            ]
        };
        let mut scene = vec![serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetList",
            "name": "List_Countermeasures", "isActive": true, "sizing": {"width": pct, "height": pct},
            "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Column", "axisJustification": "SpaceEvenly"}})];
        scene.extend(pair(2, 3, "48"));
        scene.extend(pair(4, 5, "5"));
        let canvas = serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 600.0, "y": 600.0}, "coordinateMethod": "useRaw", "operations": [], "scene": scene}});
        let result = layout(&parse_bb_canvas(&canvas).expect("fixture parses"), 600, 600);
        let (e0, e1) = (result.rects[&2], result.rects[&4]);
        assert!(e0.h < 300.0 && e1.h < 300.0, "entries content-fit, got {} / {}", e0.h, e1.h);
        let overlap = (e0.y.max(e1.y)) < (e0.y + e0.h).min(e1.y + e1.h);
        assert!(!overlap, "materialised entries must not overlap: {e0:?} vs {e1:?}");
    }

    /// A 16:9 `useRaw` canvas on a SQUARE target with `cover_fit` FILLS the target
    /// non-uniformly (`sx`/`sy`): a full-width/height `Percent` panel spans the
    /// whole square — NOT cover-overflowed (w>target, the old uniform-max path) nor
    /// contain-letterboxed (w<target). This is the cockpit countermeasure/ball
    /// screen fit (the 16:9 UI is stretched onto the square physical screen).
    #[test]
    fn useraw_cover_fit_fills_square_target_non_uniformly() {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let canvas = serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 1920.0, "y": 1080.0}, "coordinateMethod": "useRaw", "operations": [],
            "scene": [serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "panel", "isActive": true, "sizing": {"width": pct, "height": pct}})]}});
        let parsed = parse_bb_canvas(&canvas).expect("fixture parses");
        let result = layout_with_animation_sample(&parsed, 1920, 1920, None, true, true);
        let panel = result.rects[&1];
        assert!(
            (panel.w - 1920.0).abs() < 1.0 && (panel.h - 1920.0).abs() < 1.0,
            "fill: full-bleed panel must span the whole square target (no overflow / no letterbox), got {panel:?}"
        );
    }

    /// A CENTER cross-justified column item with a centred PIVOT (0.5) sits at
    /// the container cross-centre: the `(container.w - w) * 0.5` base already
    /// centres the item box, so the child pivot must NOT additionally shift it.
    /// The medical ghost-button close ✕ (pivot 0.5 in its Center-justified icon
    /// column) rendered a half-width LEFT of centre until the spurious
    /// `- pivot.x * w` was dropped from the cross-centre branch.
    #[test]
    fn flex_column_center_cross_axis_centers_pivoted_item() {
        let fixed = |v: f32| serde_json::json!({"value": v, "behavior": "Fixed"});
        let scene = vec![
            serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "root", "isActive": true, "sizing": {"width": fixed(100.0), "height": fixed(100.0)},
                "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Column",
                    "axisJustification": "Center", "crossAxisJustification": "Center", "itemAlignment": "Center"}}),
            serde_json::json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_WidgetIcon",
                "name": "IconWidgetInstance", "parent": "_PointsTo_:ptr:1", "isActive": true,
                "pivot": {"x": 0.5, "y": 0.5, "z": 0.0},
                "sizing": {"width": fixed(40.0), "height": fixed(40.0)}}),
        ];
        let canvas = serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 100.0, "y": 100.0}, "coordinateMethod": "useRaw", "operations": [], "scene": scene}});
        let result = layout(&parse_bb_canvas(&canvas).expect("fixture parses"), 100, 100);
        let rect = result.rects[&2];
        // Cross-axis (X) and main-axis (Y) both centre a 40px item in 100px: (100-40)/2 = 30.
        assert!((rect.x - 30.0).abs() < 0.5, "expected pivot-0.5 item centred at x=30, got {}", rect.x);
        assert!((rect.y - 30.0).abs() < 0.5, "expected item centred at y=30, got {}", rect.y);
    }

    /// The companion to the ✕ fix: a Center cross-justified column item that
    /// DOES author a cross-axis anchor keeps its overlay `anchor.x*W - pivot.x*w`
    /// offset. A self-consistent anchor==pivot==0.5 (the countermeasure firing
    /// box / list entries) cancels to stay centred and must NOT be box-centred
    /// away — guards the scope of the anchor.x==0 carve-out.
    #[test]
    fn flex_column_center_cross_axis_keeps_authored_anchor_offset() {
        let fixed = |v: f32| serde_json::json!({"value": v, "behavior": "Fixed"});
        let scene = vec![
            serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "root", "isActive": true, "sizing": {"width": fixed(100.0), "height": fixed(100.0)},
                "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Column",
                    "axisJustification": "Center", "crossAxisJustification": "Center", "itemAlignment": "Center"}}),
            serde_json::json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "entry", "parent": "_PointsTo_:ptr:1", "isActive": true,
                "anchor": {"x": 0.5, "y": 0.5, "z": 0.0}, "pivot": {"x": 0.5, "y": 0.5, "z": 0.0},
                "sizing": {"width": fixed(40.0), "height": fixed(40.0)}}),
        ];
        let canvas = serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 100.0, "y": 100.0}, "coordinateMethod": "useRaw", "operations": [], "scene": scene}});
        let result = layout(&parse_bb_canvas(&canvas).expect("fixture parses"), 100, 100);
        let rect = result.rects[&2];
        // anchor.x != 0, so the overlay offset is KEPT (the carve-out only applies
        // to anchor.x == 0). Legacy value: box-centre (100-40)/2 = 30, plus the
        // overlay term anchor.x*W - pivot.x*w = 0.5*100 - 0.5*40 = 30, so x = 60.
        // The assertion pins that an authored-anchor item is unchanged by the fix
        // (a box-centre carve-out would have given 30).
        assert!((rect.x - 60.0).abs() < 0.5, "expected authored-anchor item to keep overlay offset x=60, got {}", rect.x);
    }

    /// The annunciator button row (WOR-2029): an `aspectOverridesWidth`
    /// 1920×1080 canvas whose row (Wrap, gaps 50/60, `crossAxisJustification:
    /// Stretch`) holds 5 grow items with `minWidth 300` and `maxWidth 100%`.
    fn annunciator_row_canvas() -> serde_json::Value {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let fixed = |v: f32| serde_json::json!({"value": v, "behavior": "Fixed"});
        let mut scene = vec![serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
            "name": "row", "isActive": true, "sizing": {"width": pct, "height": pct},
            "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Row", "wrap": "Wrap",
                "columnSpacing": 50.0, "rowSpacing": 60.0, "axisJustification": "Stretch",
                "crossAxisJustification": "Stretch", "itemAlignment": "Stretch"}})];
        for i in 2..7 {
            scene.push(serde_json::json!({"_Pointer_": format!("ptr:{i}"), "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "item", "parent": "_PointsTo_:ptr:1", "isActive": true,
                "layoutPolicyItem": {"growProportion": 1.0},
                "sizing": {"width": fixed(1.0), "height": fixed(1.0), "minWidth": fixed(300.0), "maxWidth": pct,
                    "enableMinWidth": true, "enableMaxWidth": true}}));
        }
        serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 1920.0, "y": 1080.0}, "coordinateMethod": "aspectOverridesWidth", "operations": [], "scene": scene}})
    }

    /// On a PORTRAIT screen (aspect 0.223) the canvas is 1080 units tall and
    /// 241 wide at one uniform scale: the items wrap one per line, 241 wide
    /// (max wins), and the lines share the height: 168 units at pitch 228
    /// (Taffy, WOR-2217).
    #[test]
    fn annunciator_row_wraps_one_item_per_line_on_portrait_screen() {
        // 1080 units → 4320 px (scale 4); width 241 units → 964 px.
        let result = layout(&parse_bb_canvas(&annunciator_row_canvas()).expect("fixture parses"), 964, 4320);
        for (line, id) in (2..7).enumerate() {
            let r = result.rects[&id];
            assert!((r.x).abs() < 0.5 && (r.w - 964.0).abs() < 0.5, "item {id} spans the width, got {r:?}");
            assert!((r.h - 168.0 * 4.0).abs() < 0.5, "item {id} is 168 units tall, got {r:?}");
            assert!((r.y - 228.0 * 4.0 * line as f32).abs() < 0.5, "item {id} at pitch 228, got {r:?}");
        }
    }

    /// On a WIDE strip (aspect 5.58, 1920×344 px) the width is NOT widened: the
    /// canvas stays 1920 units wide at `sx` 1 and only the height is squeezed,
    /// so the 5 items share one line, 344 px wide with 50 px gaps, as the
    /// Clipper annunciator capture shows. A uniform `sy` gave 6028 units and
    /// ~371 px items with 16 px gaps (WOR-2029 review).
    #[test]
    fn annunciator_row_keeps_authored_width_on_wide_strip() {
        let result = layout(&parse_bb_canvas(&annunciator_row_canvas()).expect("fixture parses"), 1920, 344);
        for (col, id) in (2..7).enumerate() {
            let r = result.rects[&id];
            assert!((r.w - 344.0).abs() < 0.5, "item {id} is 344 px wide, got {r:?}");
            assert!((r.x - 394.0 * col as f32).abs() < 0.5, "item {id} at pitch 394, got {r:?}");
            assert!((r.y).abs() < 0.5 && (r.h - 344.0).abs() < 0.5, "item {id} fills the height, got {r:?}");
        }
    }

    /// `axisJustification: Stretch` shares the free main space between the
    /// items: the annunciator's combined column holds two 1×1 px row canvases,
    /// which become two half-height rows instead of piling at the top (WOR-2029).
    #[test]
    fn axis_stretch_shares_main_space_between_items() {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let fixed = |v: f32| serde_json::json!({"value": v, "behavior": "Fixed"});
        let mut scene = vec![serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
            "name": "combined", "isActive": true, "sizing": {"width": pct, "height": pct},
            "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Column", "wrap": "Wrap",
                "axisJustification": "Stretch", "crossAxisJustification": "Stretch", "itemAlignment": "Stretch"}})];
        for i in 2..4 {
            scene.push(serde_json::json!({"_Pointer_": format!("ptr:{i}"), "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "rowcanvas", "parent": "_PointsTo_:ptr:1", "isActive": true,
                "sizing": {"width": fixed(1.0), "height": fixed(1.0)}}));
        }
        let canvas = serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 1920.0, "y": 1080.0}, "coordinateMethod": "useRaw", "operations": [], "scene": scene}});
        let result = layout(&parse_bb_canvas(&canvas).expect("fixture parses"), 1920, 1080);
        let (a, b) = (result.rects[&2], result.rects[&3]);
        assert!((a.y).abs() < 0.5 && (a.h - 540.0).abs() < 0.5, "first row is the top half, got {a:?}");
        assert!((b.y - 540.0).abs() < 0.5 && (b.h - 540.0).abs() < 0.5, "second row is the bottom half, got {b:?}");
        assert!((a.w - 1920.0).abs() < 0.5, "rows stretch across, got {a:?}");
    }

    /// An OVERLAY-placed textfield (parent not a flex container) with a
    /// normalised Auto width (1.0) sizes to its text, not to the parent: e.g.
    /// the power MFD's `text_TotalAvailable`
    /// (anchor/pivot x 1.0) hugs the right edge at its digit width, so its
    /// `text_LeadZeroes` child (anchor x 0, pivot x 0.96) sits just left of
    /// the digits ("00" + "14") instead of hanging off the screen's left edge.
    #[test]
    fn overlay_placed_normalised_auto_text_field_fits_text_so_children_hug_it() {
        let canvas = serde_json::json!({
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"x": 389.0, "y": 80.0},
                "coordinateMethod": "useRaw",
                "scene": [
                    {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "top_number", "isActive": true,
                     "sizing": {"width": {"value": 1.0, "behavior": "Percent"},
                                "height": {"value": 1.0, "behavior": "Percent"}}},
                    {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_WidgetTextField",
                     "name": "value", "parent": "_PointsTo_:ptr:1", "isActive": true,
                     "anchor": {"x": 1.0, "y": 0.5, "z": 0.0},
                     "pivot": {"x": 1.0, "y": 0.5, "z": 0.0},
                     "textAlignment": "Right",
                     "_ResolvedText_": "14",
                     "text": "14",
                     "fontSize": {"value": 40.0, "behavior": "Fixed"},
                     "sizing": {"width": {"value": 1.0, "behavior": "Auto"},
                                "height": {"value": 1.0, "behavior": "Percent"}}},
                    {"_Pointer_": "ptr:3", "_Type_": "BuildingBlocks_WidgetTextField",
                     "name": "lead_zeroes", "parent": "_PointsTo_:ptr:2", "isActive": true,
                     "affectsLayout": false,
                     "anchor": {"x": 0.0, "y": 0.5, "z": 0.0},
                     "pivot": {"x": 0.96, "y": 0.5, "z": 0.0},
                     "textAlignment": "Right",
                     "_ResolvedText_": "00",
                     "text": "00",
                     "fontSize": {"value": 40.0, "behavior": "Fixed"},
                     "sizing": {"width": {"value": 1.0, "behavior": "Auto"},
                                "height": {"value": 1.0, "behavior": "Percent"}}}
                ],
                "operations": []
            }
        });
        let scene = parse_bb_canvas(&canvas).expect("fixture parses");
        let result = layout(&scene, 389, 80);
        let value = result.rects[&2];
        let zeros = result.rects[&3];
        assert!(value.w > 5.0 && value.w < 120.0, "value fits its text, got w {}", value.w);
        assert!(
            (value.x + value.w - 389.0).abs() < 0.6,
            "value hugs the right edge, right {}",
            value.x + value.w
        );
        assert!(zeros.x >= 0.0, "lead zeros stay on screen, x {}", zeros.x);
        let zeros_right = zeros.x + zeros.w;
        assert!(
            zeros_right > value.x - 1.0 && zeros_right < value.x + 0.1 * value.w,
            "lead zeros end just left of the digits: zeros right {zeros_right}, value x {}",
            value.x
        );
    }

    /// One textfield (Auto 1.0 width, text "txt") under a 389-wide parent whose
    /// raw `layoutPolicy` is `policy`.
    fn auto_textfield_canvas(txt: &str, policy: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"x": 389.0, "y": 80.0},
                "coordinateMethod": "useRaw",
                "scene": [
                    {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "row", "isActive": true, "layoutPolicy": policy,
                     "sizing": {"width": {"value": 1.0, "behavior": "Percent"},
                                "height": {"value": 1.0, "behavior": "Percent"}}},
                    {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_WidgetTextField",
                     "name": "label", "parent": "_PointsTo_:ptr:1", "isActive": true,
                     "anchor": {"x": 0.0, "y": 0.5, "z": 0.0},
                     "pivot": {"x": 0.0, "y": 0.5, "z": 0.0},
                     "_ResolvedText_": txt,
                     "text": txt,
                     "fontSize": {"value": 40.0, "behavior": "Fixed"},
                     "sizing": {"width": {"value": 1.0, "behavior": "Auto"},
                                "height": {"value": 1.0, "behavior": "Percent"}}}
                ],
                "operations": []
            }
        })
    }

    /// Content-fit never makes an overlay textfield wider than its parent: a
    /// line longer than the parent keeps the parent's width (and wraps there,
    /// as it did before content-fit) instead of running past the edge.
    #[test]
    fn overlay_placed_auto_text_field_wider_than_parent_keeps_parent_width() {
        let long = "WARNING: QUANTUM DRIVE SPOOL INTERRUPTED BY MASS INTERFERENCE";
        let scene = parse_bb_canvas(&auto_textfield_canvas(long, serde_json::Value::Null)).expect("fixture parses");
        let rect = layout(&scene, 389, 80).rects[&2];
        assert!((rect.w - 389.0).abs() < 0.5, "long text keeps the parent width, got w {}", rect.w);
    }

    /// The content-fit rule is for overlay placement only: a textfield that
    /// FLOWS in a flex column keeps the flex path's cross-axis width (the
    /// full column width), as before the rule existed.
    #[test]
    fn flex_column_auto_text_field_keeps_cross_axis_fill() {
        let policy = serde_json::json!({
            "_Type_": "BuildingBlocks_FlexContainer",
            "direction": "Column",
            "wrap": "NoWrap",
            "axisJustification": "Start",
            "crossAxisJustification": "Start",
            "columnSpacing": 0,
            "rowSpacing": 0
        });
        let scene = parse_bb_canvas(&auto_textfield_canvas("14", policy)).expect("fixture parses");
        let rect = layout(&scene, 389, 80).rects[&2];
        assert!((rect.w - 389.0).abs() < 0.5, "flex-column textfield keeps the column width, got w {}", rect.w);
    }
}
