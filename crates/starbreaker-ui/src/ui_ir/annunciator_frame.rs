//! Annunciator 25px edge frame — measured engine pin (fallback register).
//!
//! [`pin_annunciator_frame`] raises the padding of `root_annunciator_items`
//! to 25 TARGET pixels on every side. Layout multiplies padding by the node's
//! canvas scale (`csx` left/right, `csy` top/bottom), so the pin is divided by
//! that scale first. The horizontal scale follows the same rule as layout: the
//! fill scale `target_w / canvas_w`, narrowed by any nested
//! `aspectOverridesWidth` host above the node (`nested_canvas_scale`,
//! WOR-2222), which scales from the host's laid-out inner rect (WOR-2337), so
//! a scene with such a host is laid out once first to find it. Without that, the RSI Meteor portrait annunciator (csx ~8)
//! got ~200 px side padding and buttons ~80% of the column (WOR-2258).
//!
//! Derivation attempt exhausted (plan P5.2, 2026-06-12): the value is in
//! NO authored source — the content canvas authors padding 15 TRBL
//! (h_eng_annunciator.json) with no drak brand override (drak's brand
//! entry is only a background-image swap; mrai/rsi DO author
//! Root_Annunciator_Items Padding* overrides via brand entries — none of
//! them 25 either), M_Physical_Screen frames two zero-padding
//! full-percent nodes, staticVariables are null on all three records,
//! and the full BuildingBlocks_root.swf AVM1 dump has no 25-valued
//! pushes (examples/swf_avm1_dump.rs). Like the MFD 44px content-view
//! inset this is a C++-host-side placement; the capture-measured insets
//! (~33/28/17px under skew) bracket the tuned uniform 25. Replace only
//! if an engine-side data source ever surfaces; the brand Padding*
//! overrides above become relevant when mrai/rsi ships onboard.

use crate::bb_layout::{layout_with_animation_sample, nested_canvas_scale, NESTED_CANVAS_KEY};
use crate::bb_scene::BbScene;

/// Registered host constant: the annunciator edge frame in target pixels.
const ANNUNCIATOR_FRAME_PX: f32 = 25.0;

/// Raise `root_annunciator_items` padding to the 25 px frame in target pixels.
/// `cover_fit` / `mesh_aspect_fill` are the flags the scene is laid out with.
pub(crate) fn pin_annunciator_frame(
    scene: &mut BbScene,
    target_size: (u32, u32),
    cover_fit: bool,
    mesh_aspect_fill: bool,
) {
    let (canvas_w, canvas_h) = scene.canvas_size;
    let scale = |target: u32, canvas: f32| if canvas > 0.0 { target as f32 / canvas } else { 1.0 };
    let (sx, sy) = (scale(target_size.0, canvas_w), scale(target_size.1, canvas_h));
    let Some(id) = scene
        .nodes
        .values()
        .find(|node| node.name.eq_ignore_ascii_case("root_annunciator_items"))
        .map(|node| node.id)
    else {
        return;
    };
    // Ancestors outermost first, as layout applies their scale rules.
    let mut ancestors = Vec::new();
    let mut parent = scene.nodes[&id].parent;
    while let Some(pid) = parent {
        let Some(node) = scene.nodes.get(&pid) else { break };
        ancestors.push(node);
        parent = node.parent;
    }
    let rects = ancestors
        .iter()
        .any(|node| node.raw.get(NESTED_CANVAS_KEY).is_some())
        .then(|| layout_with_animation_sample(scene, target_size.0, target_size.1, None, cover_fit, mesh_aspect_fill).rects);
    let (csx, csy) = ancestors.iter().rev().fold((sx, sy), |(csx, csy), node| {
        let Some(rect) = rects.as_ref().and_then(|rects| rects.get(&node.id)) else { return (csx, csy) };
        let p = &node.padding;
        let inner = rect.inset(p.top * csy, p.right * csx, p.bottom * csy, p.left * csx);
        nested_canvas_scale(node, inner, csx, csy).unwrap_or((csx, csy))
    });
    let frame = |s: f32| if s > 0.0 { ANNUNCIATOR_FRAME_PX / s } else { ANNUNCIATOR_FRAME_PX };
    let (side, top_bottom) = (frame(csx), frame(csy));
    let padding = &mut scene.nodes.get_mut(&id).expect("node found above").padding;
    padding.top = padding.top.max(top_bottom);
    padding.bottom = padding.bottom.max(top_bottom);
    padding.left = padding.left.max(side);
    padding.right = padding.right.max(side);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bb_layout::{layout_with_animation_sample, Rect};
    use crate::bb_resolve::merge_child_scene;
    use crate::bb_scene::parse_bb_canvas;

    fn canvas(method: &str, scene: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 1920.0, "y": 1080.0}, "coordinateMethod": method, "operations": [], "scene": scene}})
    }

    /// `Root_Annunciator_Items` (100% × 100%, no authored padding) holding one
    /// full-size button.
    fn annunciator(method: &str) -> serde_json::Value {
        let pct = serde_json::json!({"value": 1.0, "behavior": "Percent"});
        canvas(method, vec![
            serde_json::json!({"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "Root_Annunciator_Items", "isActive": true, "sizing": {"width": pct, "height": pct}}),
            serde_json::json!({"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_DisplayWidget",
                "name": "button", "parent": "_PointsTo_:ptr:1", "isActive": true,
                "sizing": {"width": pct, "height": pct}}),
        ])
    }

    fn button_rect(scene: &BbScene, w: u32, h: u32, fill: bool) -> Rect {
        let result = layout_with_animation_sample(scene, w, h, None, fill, fill);
        let id = scene.nodes.values().find(|n| n.name == "button").expect("button").id;
        result.rects[&id]
    }

    /// RSI Meteor portrait column: the annunciator sits in a 100% × 70% slot of
    /// a `useRaw` canvas stretched to 1920 × 8610 (WOR-2222). The frame must be
    /// 25 px on each side, not 25 × the nested horizontal scale (~200 px).
    #[test]
    fn nested_portrait_frame_is_25_target_px_on_the_sides() {
        let pct = |v: f32| serde_json::json!({"value": v, "behavior": "Percent"});
        let parent = canvas("useRaw", vec![serde_json::json!({"_Pointer_": "ptr:1",
            "_Type_": "BuildingBlocks_WidgetCanvas", "name": "canvas_Annunciator", "isActive": true,
            "sizing": {"width": pct(1.0), "height": pct(0.7)}})]);
        let mut scene = parse_bb_canvas(&parent).expect("parent parses");
        let child = parse_bb_canvas(&annunciator("aspectOverridesWidth")).expect("child parses");
        merge_child_scene(&mut scene, child, "", Some(1), None);
        pin_annunciator_frame(&mut scene, (1920, 8610), true, true);
        let r = button_rect(&scene, 1920, 8610, true);
        assert!((r.x - 25.0).abs() < 0.5, "left frame 25 px, got {r:?}");
        assert!((r.w - 1870.0).abs() < 0.5, "button spans the column minus 2 × 25 px, got {r:?}");
    }

    /// Landscape annunciator strip (Clipper/Cutlass, 1920 × 344 target on a
    /// 1920 × 1080 `aspectOverridesWidth` canvas): unchanged 25 px frame.
    #[test]
    fn landscape_frame_stays_25_px() {
        let mut scene = parse_bb_canvas(&annunciator("aspectOverridesWidth")).expect("parses");
        pin_annunciator_frame(&mut scene, (1920, 344), false, false);
        let r = button_rect(&scene, 1920, 344, false);
        assert!((r.x - 25.0).abs() < 0.5 && (r.w - 1870.0).abs() < 0.5, "sides 25 px, got {r:?}");
        assert!((r.y - 25.0).abs() < 0.5 && (r.h - 294.0).abs() < 0.5, "top/bottom 25 px, got {r:?}");
    }
}
