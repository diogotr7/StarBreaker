//! Metre-space canvases seen through a render-to-texture camera (WOR-2179).
//!
//! A HUD projector entity (`H_Dashboard_Projector_HUD_*`) authors its
//! `UIBuildingBlocksEntityComponentParams.defaultPreviewScene` as a world-root
//! RTT scene (`BuildingBlocks_PreviewSceneEnhancedRealityRtt`,
//! `cardsUseStageRadius: true`). Its canvas is then a 3D scene in METRES (the
//! Gladius HUD root is `Fixed` 1.2 x 0.9, centred on the origin) that a
//! perspective camera (`UIRenderToTextureEntityComponentParams.fieldOfView`)
//! renders into the canvas-size target. The cards sit on the stage sphere of
//! radius `UISimpleRenderNodeEntityComponentParams.cardStageRadius` around that
//! camera, so the metre-to-pixel scale at the cards is
//!
//! ```text
//! canvas_units_per_metre = (canvas_h / 2) / (cardStageRadius * tan(fieldOfView / 2))
//! ```
//!
//! `fieldOfView` is VERTICAL: the CryEngine/Star Engine `CCamera` frustum takes
//! a vertical FOV and derives the horizontal one from the aspect
//! (`aspectRatioOverride`), so the aspect does not enter the scale.
//!
//! Content rendered by Flash (`rendererType: "Flash"`, the card's 2D texture —
//! text, shapes) stays in PIXELS: the stage radius maps a card pixel to one
//! target pixel, which is why a 30 px font reads as 30 px on the RTT.
//!
//! [`metre_scene_to_canvas_units`] rewrites the metre measurements of such a
//! scene into canvas units so the ordinary pixel layout places it, with the
//! world origin at the canvas centre. Public type: [`RttStage`].

use std::collections::BTreeMap;

use super::size_bounds::scale_fixed_bounds;
use crate::bb_scene::{BbCoordinateMethod, BbNode, BbNodeId, BbScene, BbValue};

/// The RTT camera of a world-root preview scene whose cards use the stage
/// radius. Built from the source entity's DataCore components by the exporter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RttStage {
    /// `UIRenderToTextureEntityComponentParams.fieldOfView` (degrees, vertical).
    pub field_of_view_deg: f32,
    /// `UISimpleRenderNodeEntityComponentParams.cardStageRadius` (metres): the
    /// camera-to-card distance.
    pub card_stage_radius_m: f32,
}

impl RttStage {
    /// Canvas units per metre at the stage radius for a canvas `canvas_h` units
    /// tall. `None` for a degenerate FOV or radius.
    pub fn canvas_units_per_metre(&self, canvas_h: f32) -> Option<f32> {
        let half_fov = self.field_of_view_deg.to_radians() * 0.5;
        let visible_half_h = self.card_stage_radius_m * half_fov.tan();
        let k = canvas_h * 0.5 / visible_half_h;
        (self.field_of_view_deg > 0.0
            && self.field_of_view_deg < 180.0
            && self.card_stage_radius_m > 0.0
            && k.is_finite()
            && k > 0.0)
            .then_some(k)
    }
}

/// Rewrite every metre measurement of `scene` into canvas units for `stage`,
/// and anchor each root at the canvas centre (the camera axis). Measurements
/// inside a Flash-rendered subtree are pixels already and stay as they are.
///
/// Only a `useRaw` canvas keeps its raw (metre) units in the stage. The same
/// preview scene also hosts the holographic MFD / physical screens
/// (`vehicle_screen_mfd_holographic_*`, FOV 5, radius 2), whose canvases are
/// `auto` with `Percent` roots: those fit to the display and stay pixel-space.
/// (Census, 16 Dec 2026: all 109 HUD projector canvases are `useRaw` with
/// `Fixed` metre roots; all 8 holo-display canvases are `auto`.)
/// Returns `false` (scene untouched) for any other canvas or a degenerate stage.
pub fn metre_scene_to_canvas_units(scene: &mut BbScene, stage: RttStage) -> bool {
    if scene.coordinate_method != BbCoordinateMethod::UseRaw {
        return false;
    }
    let Some(k) = stage.canvas_units_per_metre(scene.canvas_size.1) else {
        return false;
    };
    // Whether each node's OWN content (its children's space) is Flash pixels.
    let mut content_is_pixels: BTreeMap<BbNodeId, bool> = BTreeMap::new();
    let mut stack: Vec<(BbNodeId, bool)> = scene.roots.iter().map(|&id| (id, false)).collect();
    while let Some((id, parent_space_is_pixels)) = stack.pop() {
        if content_is_pixels.contains_key(&id) {
            continue;
        }
        let Some(node) = scene.nodes.get_mut(&id) else { continue };
        let own_content_is_pixels = parent_space_is_pixels || is_flash_rendered(node);
        if !parent_space_is_pixels {
            scale_outer_geometry(node, k);
        }
        if !own_content_is_pixels {
            scale_inner_geometry(node, k);
        }
        content_is_pixels.insert(id, own_content_is_pixels);
        stack.extend(node.children.iter().map(|&c| (c, own_content_is_pixels)));
    }
    for root in scene.roots.clone() {
        if let Some(node) = scene.nodes.get_mut(&root) {
            // The root's parent is the world origin, a point: whatever anchor is
            // authored resolves to it, which is the canvas centre.
            node.anchor.x = 0.5;
            node.anchor.y = 0.5;
        }
    }
    true
}

fn is_flash_rendered(node: &BbNode) -> bool {
    node.raw.get("rendererType").and_then(|v| v.as_str()) == Some("Flash")
}

/// Position, fixed size and margin: measured in the PARENT's space.
fn scale_outer_geometry(node: &mut BbNode, k: f32) {
    node.position.x *= k;
    node.position.y *= k;
    node.position_offset.x *= k;
    node.position_offset.y *= k;
    for value in [&mut node.sizing.width, &mut node.sizing.height] {
        if let BbValue::Fixed(v) = value {
            *v *= k;
        }
    }
    scale_fixed_bounds(node, k, k);
    let m = &mut node.margin;
    for v in [&mut m.top, &mut m.right, &mut m.bottom, &mut m.left] {
        *v *= k;
    }
}

/// Padding, border widths and flex spacing: measured in the node's OWN space.
fn scale_inner_geometry(node: &mut BbNode, k: f32) {
    let p = &mut node.padding;
    for v in [&mut p.top, &mut p.right, &mut p.bottom, &mut p.left] {
        *v *= k;
    }
    if let Some(b) = node.border.as_mut() {
        for side in [&mut b.top, &mut b.right, &mut b.bottom, &mut b.left] {
            side.width *= k;
        }
    }
    if let Some(policy) = node.raw.get_mut("layoutPolicy").and_then(|v| v.as_object_mut()) {
        for key in ["columnSpacing", "rowSpacing"] {
            if let Some(v) = policy.get(key).and_then(|v| v.as_f64()) {
                policy.insert(key.to_string(), serde_json::json!(v * k as f64));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bb_layout::layout;
    use crate::bb_scene::parse_bb_canvas;
    use serde_json::json;

    const GLADIUS_HUD_STAGE: RttStage = RttStage { field_of_view_deg: 90.0, card_stage_radius_m: 1.0 };

    fn size(w: (&str, f32), h: (&str, f32)) -> serde_json::Value {
        json!({ "width": { "value": w.1, "behavior": w.0 }, "height": { "value": h.1, "behavior": h.0 } })
    }

    /// The Gladius HUD shape: a `Fixed` 1.2 x 0.9 m root centred on the origin,
    /// a `Percent` child, and a Flash text card with a pixel `Fixed` size.
    fn metre_hud_scene() -> BbScene {
        let canvas = json!({
            "_RecordValue_": {
                "size": { "x": 1920.0, "y": 1080.0 },
                "coordinateMethod": "useRaw",
                "scene": [
                    { "_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget", "name": "base_RootBounds",
                      "anchor": { "x": 0.0, "y": 0.0 }, "pivot": { "x": 0.5, "y": 0.5 },
                      "sizing": size(("Fixed", 1.2), ("Fixed", 0.9)) },
                    { "_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_DisplayWidget", "name": "base_Half",
                      "parent": "_PointsTo_:ptr:1", "rendererType": "Primitive",
                      "anchor": { "x": 0.0, "y": 0.0 }, "pivot": { "x": 0.0, "y": 0.0 },
                      "position": { "x": 0.1, "y": 0.0 },
                      "sizing": size(("Percent", 0.5), ("Percent", 1.0)) },
                    { "_Pointer_": "ptr:3", "_Type_": "BuildingBlocks_DisplayWidget", "name": "base_FlashPixels",
                      "parent": "_PointsTo_:ptr:2", "rendererType": "Flash",
                      "anchor": { "x": 0.0, "y": 0.0 }, "pivot": { "x": 0.0, "y": 0.0 },
                      "sizing": size(("Percent", 1.0), ("Percent", 1.0)) },
                    { "_Pointer_": "ptr:4", "_Type_": "BuildingBlocks_DisplayWidget", "name": "base_PixelBox",
                      "parent": "_PointsTo_:ptr:3", "rendererType": "Flash",
                      "anchor": { "x": 0.0, "y": 0.0 }, "pivot": { "x": 0.0, "y": 0.0 },
                      "position": { "x": 4.0, "y": 2.0 },
                      "sizing": size(("Fixed", 30.0), ("Fixed", 20.0)) }
                ]
            }
        });
        parse_bb_canvas(&canvas).expect("scene parses")
    }

    fn rect_of(scene: &BbScene, rects: &BTreeMap<BbNodeId, crate::bb_layout::Rect>, name: &str) -> crate::bb_layout::Rect {
        let id = scene.nodes.values().find(|n| n.name == name).map(|n| n.id).expect("node");
        rects[&id]
    }

    #[test]
    fn vertical_fov_90_at_one_metre_is_540_units_per_metre_on_1080() {
        let k = GLADIUS_HUD_STAGE.canvas_units_per_metre(1080.0).unwrap();
        assert!((k - 540.0).abs() < 1e-3, "{k}");
        assert_eq!(RttStage { field_of_view_deg: 0.0, card_stage_radius_m: 1.0 }.canvas_units_per_metre(1080.0), None);
        assert_eq!(RttStage { field_of_view_deg: 90.0, card_stage_radius_m: 0.0 }.canvas_units_per_metre(1080.0), None);
    }

    #[test]
    fn an_auto_canvas_on_the_same_stage_stays_pixel_space() {
        // Holographic MFDs share the preview scene but author `auto` canvases.
        let mut scene = metre_hud_scene();
        scene.coordinate_method = BbCoordinateMethod::Auto;
        let before = layout(&scene, 1920, 1080).rects;
        assert!(!metre_scene_to_canvas_units(&mut scene, RttStage { field_of_view_deg: 5.0, card_stage_radius_m: 2.0 }));
        assert_eq!(layout(&scene, 1920, 1080).rects, before);
    }

    #[test]
    fn metre_root_fills_its_projected_pixel_rect_centred_on_the_target() {
        let mut scene = metre_hud_scene();
        assert!(metre_scene_to_canvas_units(&mut scene, GLADIUS_HUD_STAGE));
        let result = layout(&scene, 1920, 1080);

        // 1.2 x 0.9 m at 540 px/m = 648 x 486 px, centred on (960, 540).
        let root = rect_of(&scene, &result.rects, "base_RootBounds");
        let expect = (960.0 - 324.0, 540.0 - 243.0, 648.0, 486.0);
        assert!(
            (root.x - expect.0).abs() < 0.5
                && (root.y - expect.1).abs() < 0.5
                && (root.w - expect.2).abs() < 0.5
                && (root.h - expect.3).abs() < 0.5,
            "root {root:?} expected {expect:?}"
        );

        // Percent child inside the metre root; its 0.1 m position is 54 px.
        let half = rect_of(&scene, &result.rects, "base_Half");
        assert!((half.x - (root.x + 54.0)).abs() < 0.5, "{half:?}");
        assert!((half.w - 324.0).abs() < 0.5 && (half.h - 486.0).abs() < 0.5, "{half:?}");

        // Flash content keeps its pixel measurements.
        let px = rect_of(&scene, &result.rects, "base_PixelBox");
        assert!((px.w - 30.0).abs() < 0.5 && (px.h - 20.0).abs() < 0.5, "{px:?}");
        assert!((px.x - (half.x + 4.0)).abs() < 0.5 && (px.y - (half.y + 2.0)).abs() < 0.5, "{px:?}");
    }
}
