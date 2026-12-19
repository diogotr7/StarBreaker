//! Coordinate method of a canvas nested in a PART of its parent (WOR-2222).
//!
//! A merged child canvas whose host fills the whole parent hands its
//! `coordinateMethod` to the scene (`should_adopt_child_coordinate_method` in
//! `bb_resolve`). A child that fills only a slot (the RSI Meteor HUD wraps the
//! `aspectOverridesWidth` annunciator in a 100% × 70% `canvas_Annunciator`)
//! cannot take over the scene, but it still keeps its own method's rule.
//! [`mark_nested_canvas`] records the child's method on the host node (raw
//! key [`NESTED_CANVAS_KEY`], like the resolver's other `_Marker_` keys), and
//! and canvas size, and [`nested_canvas_scale`] applies the same rule as a
//! top-level `aspectOverridesWidth` canvas in `layout_with_animation_sample`
//! (WOR-2029) with the SLOT as the target: the authored height maps to the
//! slot's inner height (`sy = slot_h / canvas_h`, WOR-2337) and the width can
//! only get narrower (`sx' = max(slot_w / canvas_w, sy)`). On a parent
//! stretched to a portrait mesh (`useRaw` fill, `csx` 1 and `csy` ~8) the slot
//! is then few units wide and flex rows wrap as in the game.
//!
//! Under a parent that is already uniform (`csx == csy`: the MFDs, contain-fit
//! screens) this is a no-op. `aspectOverridesHeight`, `useRaw` and `auto`
//! children are not marked: they keep the parent's scale, as a top-level
//! `aspectOverridesHeight` keeps the plain fill (no capture checks it yet).

use crate::bb_layout::Rect;
use crate::bb_scene::{BbCoordinateMethod, BbNode};

/// Raw-JSON key on a host node holding its nested canvas's coordinate method
/// and authored size: `{"method", "width", "height"}`.
pub(crate) const NESTED_CANVAS_KEY: &str = "_NestedCanvasCoordinates_";

/// Record on `host` that a merged child canvas of `canvas_size` lays out by
/// `method` inside it. Only `aspectOverridesWidth` with a real size is recorded.
pub(crate) fn mark_nested_canvas(host: &mut BbNode, method: BbCoordinateMethod, canvas_size: (f32, f32)) {
    if method != BbCoordinateMethod::AspectOverridesWidth || canvas_size.0 <= 0.0 || canvas_size.1 <= 0.0 {
        return;
    }
    if let Some(map) = host.raw.as_object_mut() {
        map.insert(
            NESTED_CANVAS_KEY.to_string(),
            serde_json::json!({"method": "aspectOverridesWidth", "width": canvas_size.0, "height": canvas_size.1}),
        );
    }
}

/// The `(csx, csy)` for the children of `node` when it hosts a nested
/// `aspectOverridesWidth` canvas laid out in the host's inner rect `slot`,
/// under the parent scales `(csx, csy)`. A uniform parent (`csx == csy`)
/// returns `None`: its slot keeps the parent's scale (WOR-2398).
pub(crate) fn nested_canvas_scale(node: &BbNode, slot: Rect, csx: f32, csy: f32) -> Option<(f32, f32)> {
    let mark = node.raw.get(NESTED_CANVAS_KEY)?;
    if mark.get("method")?.as_str()? != "aspectOverridesWidth" || (csx - csy).abs() <= f32::EPSILON * csx.abs().max(csy.abs()) {
        return None;
    }
    let sx = slot.w / mark.get("width")?.as_f64()? as f32;
    let sy = slot.h / mark.get("height")?.as_f64()? as f32;
    Some((sx.max(sy), sy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bb_layout::layout_with_animation_sample;
    use crate::bb_resolve::merge_child_scene;
    use crate::bb_scene::parse_bb_canvas;

    fn canvas(method: &str, scene: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 1920.0, "y": 1080.0}, "coordinateMethod": method, "operations": [], "scene": scene}})
    }

    /// The annunciator button row: `aspectOverridesWidth`, a wrapping Row of 5
    /// grow items with `minWidth 300` / `maxWidth 100%` (h_eng_annunciator).
    fn annunciator_row() -> serde_json::Value {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let fixed = |v: f32| serde_json::json!({"value": v, "behavior": "Fixed"});
        let mut scene = vec![serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
            "name": "row", "isActive": true, "sizing": {"width": pct, "height": pct},
            "layoutPolicy": {"_Type_": "BuildingBlocks_FlexContainer", "direction": "Row", "wrap": "Wrap",
                "columnSpacing": 50.0, "rowSpacing": 60.0, "axisJustification": "Stretch",
                "crossAxisJustification": "Stretch", "itemAlignment": "Stretch"}})];
        for i in 2..7 {
            scene.push(serde_json::json!({"_Pointer_": format!("ptr:{i}"), "_Type_": "BuildingBlocks_DisplayWidget",
                "name": format!("item{i}"), "parent": "_PointsTo_:ptr:1", "isActive": true,
                "layoutPolicyItem": {"growProportion": 1.0},
                "sizing": {"width": fixed(1.0), "height": fixed(1.0), "minWidth": fixed(300.0), "maxWidth": pct,
                    "enableMinWidth": true, "enableMaxWidth": true}}));
        }
        canvas("aspectOverridesWidth", scene)
    }

    /// The RSI Meteor HUD case: a `useRaw` canvas hosts the annunciator row in
    /// a root canvas widget 100% wide and 70% tall. On a portrait 0.223 screen
    /// (1920 × 8610, stretched to the mesh) the row must still wrap one button
    /// per line, as the game draws it, instead of five side by side.
    #[test]
    fn aspect_overrides_canvas_in_partial_slot_wraps_on_portrait_screen() {
        let pct = |v: f32| serde_json::json!({"value": v, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_Annunciator", "isActive": true,
            "sizing": {"width": pct(1.0), "height": pct(0.7)}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        let child = parse_bb_canvas(&annunciator_row()).expect("child parses");
        merge_child_scene(&mut scene, child, "", Some(1), None);
        assert_eq!(scene.coordinate_method, BbCoordinateMethod::UseRaw, "a 70% slot cannot take over the scene");

        let result = layout_with_animation_sample(&scene, 1920, 8610, None, true, true);
        let items: Vec<Rect> = scene
            .nodes
            .values()
            .filter(|n| n.name.starts_with("item"))
            .map(|n| result.rects[&n.id])
            .collect();
        assert_eq!(items.len(), 5);
        for pair in items.windows(2) {
            assert!(pair[1].y > pair[0].y + pair[0].h - 0.5, "one button per line, got {pair:?}");
        }
        for r in &items {
            assert!((r.x).abs() < 0.5 && (r.w - 1920.0).abs() < 0.5, "each button spans the slot, got {r:?}");
        }
    }

    /// The nested canvas's authored height maps to its SLOT, not to the whole
    /// screen (WOR-2337): in a 70% slot of a 8610 px portrait screen one
    /// canvas unit is 0.7 × 8610 / 1080 px tall, so the authored 60-unit row
    /// spacing is ~335 px, not the screen's 60 × 8610 / 1080 = 478 px that
    /// pushed the Meteor HUD's indicator rows off the bottom.
    #[test]
    fn nested_canvas_height_maps_to_its_slot() {
        let pct = |v: f32| serde_json::json!({"value": v, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_Annunciator", "isActive": true,
            "sizing": {"width": pct(1.0), "height": pct(0.7)}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        merge_child_scene(&mut scene, parse_bb_canvas(&annunciator_row()).expect("child parses"), "", Some(1), None);
        let result = layout_with_animation_sample(&scene, 1920, 8610, None, true, true);
        let mut items: Vec<Rect> = scene
            .nodes
            .values()
            .filter(|n| n.name.starts_with("item"))
            .map(|n| result.rects[&n.id])
            .collect();
        items.sort_by(|a, b| a.y.total_cmp(&b.y));
        let unit = 0.7 * 8610.0 / 1080.0;
        for pair in items.windows(2) {
            let gap = pair[1].y - (pair[0].y + pair[0].h);
            assert!((gap - 60.0 * unit).abs() < 1.0, "row gap {gap}, want {}", 60.0 * unit);
        }
        let bottom = items.last().map(|r| r.y + r.h).unwrap_or(0.0);
        assert!((bottom - 0.7 * 8610.0).abs() < 1.0, "rows fill the slot, end at {bottom}");
    }

    /// Under a parent laid out at one uniform scale (an MFD, a contain-fit
    /// screen) the marked slot lays out exactly as before: the gold MFD
    /// baselines (power screen `canvas_PowerSystems`, 70% wide) must not move.
    #[test]
    fn marked_slot_is_a_no_op_under_a_uniform_parent() {
        let pct = |v: f32| serde_json::json!({"value": v, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_PowerSystems", "isActive": true,
            "sizing": {"width": pct(0.7), "height": pct(1.0)}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        merge_child_scene(&mut scene, parse_bb_canvas(&annunciator_row()).expect("child parses"), "", Some(1), None);
        assert!(scene.nodes[&1].raw.get(NESTED_CANVAS_KEY).is_some(), "a 70% slot is marked");
        let marked = layout_with_animation_sample(&scene, 1600, 1080, None, false, false);
        scene.nodes.get_mut(&1).unwrap().raw.as_object_mut().unwrap().remove(NESTED_CANVAS_KEY);
        let plain = layout_with_animation_sample(&scene, 1600, 1080, None, false, false);
        assert_eq!(format!("{:?}", marked.rects), format!("{:?}", plain.rects));
    }

    /// Same under a uniform parent when the child canvas has another aspect
    /// than its slot (WOR-2398): slot-based scaling widened the Clipper power
    /// screen's cards and bars. A uniform 1920 × 1080 target, a 70% slot and a
    /// 1920 × 1200 child: the slot rule would give (0.9, 0.9), not (1, 1).
    #[test]
    fn marked_slot_keeps_uniform_parent_scale_for_other_child_aspect() {
        let pct = |v: f32| serde_json::json!({"value": v, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_PowerSystems", "isActive": true,
            "sizing": {"width": pct(0.7), "height": pct(1.0)}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        let mut child = annunciator_row();
        child["_RecordValue_"]["size"] = serde_json::json!({"x": 1920.0, "y": 1200.0});
        merge_child_scene(&mut scene, parse_bb_canvas(&child).expect("child parses"), "", Some(1), None);
        assert!(scene.nodes[&1].raw.get(NESTED_CANVAS_KEY).is_some(), "a 70% slot is marked");
        let marked = layout_with_animation_sample(&scene, 1920, 1080, None, false, false);
        scene.nodes.get_mut(&1).unwrap().raw.as_object_mut().unwrap().remove(NESTED_CANVAS_KEY);
        let plain = layout_with_animation_sample(&scene, 1920, 1080, None, false, false);
        assert_eq!(format!("{:?}", marked.rects), format!("{:?}", plain.rects));
    }

    /// A child whose host fills the whole parent still hands its method to the
    /// scene and is not marked (the Zeus / Constellation case, WOR-2029).
    #[test]
    fn full_slot_child_is_adopted_not_marked() {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_annunciator", "isActive": true,
            "sizing": {"width": pct, "height": pct}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        merge_child_scene(&mut scene, parse_bb_canvas(&annunciator_row()).expect("child parses"), "", Some(1), None);
        assert_eq!(scene.coordinate_method, BbCoordinateMethod::AspectOverridesWidth);
        assert!(scene.nodes[&1].raw.get(NESTED_CANVAS_KEY).is_none());
    }
}
