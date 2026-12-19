//! Portrait cockpit-screen scale for Fixed stage measures.
//!
//! A `useRaw` cockpit screen that FILLS its mesh-aspect target (`cover_fit &&
//! mesh_aspect_fill`) stretches the authored 1920×1080 landscape canvas to the
//! mesh. Geometry fills non-uniformly, but the Fixed measures the IR carries in
//! target px (font sizes and text spacings, border widths, corner radii and
//! chamfers) are authored for the canvas. On a PORTRAIT mesh (`target_h >
//! target_w`: the LR-indicator 0.64, the RSI annunciator columns 0.223) the
//! cells fill vertically by `sy` (~2.8 and ~8), and the game draws all of these
//! measures at that scale (WOR-2253: the Meteor annunciator outline is ~2% and
//! its chamfer ~12% of the button width in the capture, 8× the 1:1 values).
//!
//! - [`portrait_font_screen_scale`]: the scale, `max(sx, sy)` on a portrait
//!   fill screen, else 1.0.
//! - [`scale_fixed_node_measures`]: applies it to every IR node.

use super::*;

/// The render-time scale for Fixed measures on a cockpit fill-branch screen
/// (called from the IR compile): the vertical fill axis (`max(sx, sy)`, which is
/// `sy` for a landscape canvas on a portrait mesh) on a portrait fill screen.
/// Returns 1.0 for every non-portrait / non-fill screen (frozen baselines
/// untouched).
pub(crate) fn portrait_font_screen_scale(
    canvas_size: (f32, f32),
    target_size: (u32, u32),
    cover_fit: bool,
    mesh_aspect_fill: bool,
) -> f32 {
    let (tw, th) = (target_size.0 as f32, target_size.1 as f32);
    if cover_fit && mesh_aspect_fill && th > tw && canvas_size.0 > 0.0 && canvas_size.1 > 0.0 {
        let sx = tw / canvas_size.0;
        let sy = th / canvas_size.1;
        sx.max(sy)
    } else {
        1.0
    }
}

/// Multiply every node's target-px Fixed measures by `scale` (the portrait
/// screen scale): Fixed font sizes and text spacings, border widths, and corner
/// radii (rounded or chamfered). Rects come from the layout and are untouched.
pub(crate) fn scale_fixed_node_measures(nodes: &mut [UiIrNode], scale: f32) {
    fn scale_style(style: &mut UiIrTextStyle, scale: f32) {
        if let UiIrValue::Fixed { value } = &mut style.font_size {
            *value *= scale;
        }
        if let Some(ls) = style.line_spacing.as_mut() {
            *ls *= scale;
        }
        if let Some(letter) = style.letter_spacing.as_mut() {
            *letter *= scale;
        }
    }
    for node in nodes.iter_mut() {
        if let Some(style) = node.text_style.as_mut() {
            scale_style(style, scale);
        }
        if let Some(style) = node.secondary_text_style.as_mut() {
            scale_style(style, scale);
        }
        if let Some(border) = node.border.as_mut() {
            for side in [&mut border.top, &mut border.right, &mut border.bottom, &mut border.left] {
                side.width *= scale;
            }
        }
        if let Some(radius) = node.corner_radius.as_mut() {
            *radius *= scale;
        }
        if let Some(radii) = node.corner_radii.as_mut() {
            radii.iter_mut().for_each(|r| *r *= scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bordered_node() -> UiIrNode {
        let side = |width: f32| UiIrBorderSide { width, colour: None, colour_token: Some("Base".into()) };
        let json = serde_json::json!({
            "id": 1, "parent_id": null, "children": [], "node_type": "display_widget", "name": "button",
            "is_active": true, "layer": 0, "alpha": 1.0, "anchor": [0.0, 0.0], "pivot": [0.0, 0.0],
            "authored_position": [0.0, 0.0],
            "authored_size": [{"kind": "fixed", "value": 1.0}, {"kind": "fixed", "value": 1.0}],
            "padding": [0.0, 0.0, 0.0, 0.0], "margin": [0.0, 0.0, 0.0, 0.0],
            "computed_rect": {"x": 0.0, "y": 0.0, "w": 1440.0, "h": 600.0},
            "background_fill_colour": null, "stroke_colour": null, "icon_tint_colour": null,
            "text_payload": null, "text_style": null, "asset_ref": null, "custom_shape": null,
            "style_tag_uuids": [], "resolved_style_tags": []
        });
        let mut node: UiIrNode = serde_json::from_value(json).expect("minimal IR node");
        node.border = Some(UiIrBorder { top: side(3.0), right: side(5.0), bottom: side(3.0), left: side(5.0) });
        node.corner_radii = Some([25.0, 25.0, 25.0, 25.0]);
        node.corner_chamfers = Some([true; 4]);
        node.corner_radius = Some(4.0);
        node
    }

    /// The RSI annunciator column (1920×8610 target, 1920×1080 canvas): the
    /// brand outline (3/5) and chamfer (25) scale by `sy` like the text does.
    #[test]
    fn portrait_fill_screen_scales_borders_and_chamfers() {
        let scale = portrait_font_screen_scale((1920.0, 1080.0), (1920, 8610), true, true);
        assert!((scale - 8610.0 / 1080.0).abs() < 1e-3);
        let mut nodes = vec![bordered_node()];
        scale_fixed_node_measures(&mut nodes, scale);
        let border = nodes[0].border.as_ref().unwrap();
        assert!((border.top.width - 3.0 * scale).abs() < 1e-3);
        assert!((border.left.width - 5.0 * scale).abs() < 1e-3);
        assert!((nodes[0].corner_radii.unwrap()[2] - 25.0 * scale).abs() < 1e-3);
        assert!((nodes[0].corner_radius.unwrap() - 4.0 * scale).abs() < 1e-3);
    }

    #[test]
    fn portrait_font_screen_scale_scales_only_portrait_fill_screens() {
        // SQUARE gauge mesh (g-force/velocity ball, countermeasures): not portrait.
        assert!((portrait_font_screen_scale((1920.0, 1080.0), (1920, 1920), true, true) - 1.0).abs() < 1e-4);
        // PORTRAIT LR-indicator mesh (0.64): scale by the vertical fill axis.
        assert!(
            (portrait_font_screen_scale((1920.0, 1080.0), (1920, 3000), true, true) - 3000.0 / 1080.0).abs()
                < 1e-3
        );
        // NON-fill screen (an MFD) stays 1.0 even on a portrait target.
        assert!((portrait_font_screen_scale((1920.0, 1080.0), (1080, 1920), false, false) - 1.0).abs() < 1e-4);
    }
}
