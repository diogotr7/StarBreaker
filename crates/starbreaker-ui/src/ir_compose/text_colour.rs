//! Text glyph colour for the IR compositor: [`resolved_text_colour`] turns a
//! `UiIrTextStyle`'s resolved RGBA, or its colour token scaled by the token's
//! authored alpha, into the draw colour (split from engine_01 — line-cap guard).

use super::{resolve_colour_token, rgba_to_u8, style_colour_slot_rgba};
use crate::compose::ComposeContext;
use crate::ui_ir::UiIrTextStyle;

/// A text style's glyph colour: its resolved `colour`, else its
/// `colour_token` resolved and scaled by `colour_alpha` (white when neither).
pub(crate) fn resolved_text_colour(style: Option<&UiIrTextStyle>, ctx: &ComposeContext<'_>) -> [u8; 4] {
    style
        .and_then(|style| style.colour)
        .or_else(|| {
            let style = style?;
            let mut colour = resolve_text_colour_token(ctx, style.colour_token.as_deref()?)?;
            colour[3] *= style.colour_alpha.unwrap_or(1.0);
            Some(colour)
        })
        .map(rgba_to_u8)
        .unwrap_or([255, 255, 255, 255])
}

/// Glyph token resolution. Unlike icon/image foreground (`resolve_colour_token`,
/// `Accent1` → slot 0 on the medical icon overlays), a text field's `Accent1`
/// keeps its `BB_ColorStyle` enum slot 4: the RSI Apollo annunciator's
/// `Moderate - Text` (`Accent1`) renders `s_rsi_hud_2025` slot 4 orange in the
/// capture, and the brand text-style path already resolves `Accent1` by enum
/// (`resolve_enum_divergent_fill_rgba`).
fn resolve_text_colour_token(ctx: &ComposeContext<'_>, token: &str) -> Option<[f32; 4]> {
    if token.trim().eq_ignore_ascii_case("Accent1") {
        let slot = crate::style::colour_roles::bb_colour_style_enum_index("accent1")?;
        return style_colour_slot_rgba(ctx, slot);
    }
    resolve_colour_token(ctx, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_ir::UiIrValue;

    fn text_style(token: &str, alpha: Option<f32>) -> UiIrTextStyle {
        UiIrTextStyle {
            font_record: None,
            resolved_font_record: None,
            font_size: UiIrValue::Fixed { value: 28.0 },
            line_spacing: None,
            letter_spacing: None,
            alignment: "Left".to_string(),
            vertical_alignment: "Center".to_string(),
            anchor_to_parent_x: None,
            anchor_to_parent_y: None,
            colour: None,
            colour_token: Some(token.to_string()),
            colour_alpha: alpha,
            label_style: None,
        }
    }

    fn with_ctx(check: impl FnOnce(&ComposeContext<'_>)) {
        let style = crate::test_palettes::brand_style("s_drak_hud");
        let defaults = crate::defaults::DefaultValueRegistry::with_well_known_path_defaults();
        let assets = crate::swf_assets::SwfAssetLibrary::new(vec![
            b'F', b'W', b'S', 6, 21, 0, 0, 0, 0x00, 0x18, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ])
        .expect("minimal swf should parse");
        let ctx = ComposeContext { style: &style, defaults: &defaults, assets: &assets, hologram_fetcher: None };
        check(&ctx);
    }

    #[test]
    fn text_token_alpha_scales_the_resolved_role() {
        with_ctx(|ctx| {
            let full = resolved_text_colour(Some(&text_style("Base", None)), ctx);
            let dim = resolved_text_colour(Some(&text_style("Base", Some(0.3))), ctx);
            assert_eq!(dim[..3], full[..3]);
            assert_eq!(dim[3], (full[3] as f32 * 0.3).round() as u8);
        });
    }

    #[test]
    fn text_accent1_keeps_enum_slot_four_while_icons_keep_slot_zero() {
        with_ctx(|ctx| {
            assert_ne!(style_colour_slot_rgba(ctx, 4), style_colour_slot_rgba(ctx, 0), "precondition");
            let slot4 = style_colour_slot_rgba(ctx, 4).map(rgba_to_u8).expect("slot 4");
            assert_eq!(resolved_text_colour(Some(&text_style("Accent1", None)), ctx), slot4);
            assert_eq!(resolve_colour_token(ctx, "Accent1"), style_colour_slot_rgba(ctx, 0));
        });
    }
}
