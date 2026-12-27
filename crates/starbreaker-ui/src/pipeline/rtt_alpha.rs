//! The alpha of an exported UI canvas: the UI's own coverage, as in the
//! engine's render target (WOR-2147).
//!
//! The engine clears a UI render target to transparent, and both shaders that
//! read it multiply the UI colour by its alpha: UIPlane `fOpacity =
//! fObjectOpacity * fTextureAlpha` (the holographic MFDs and HUDs show the
//! cabin through the canvas where no UI is drawn), and glassLib
//! `emissiveBack *= emissiveTex.a` for DisplayScreen. One canvas image can
//! feed both kinds of surface.
//!
//! - [`render_with_coverage_alpha`]: renders the canvas over the style
//!   background (the RGB of covered pixels), renders it concurrently over a
//!   transparent clear, and takes the alpha of the second. Two renders
//!   because the additive (linear-light) draws do not split into "over
//!   transparent, then over the background".
//! - Where the coverage is partial, `unmix_background` takes the background
//!   back out of the RGB (linear light), so the image is straight alpha, as
//!   the shader-graph reader expects (WOR-2343).
//! - Where no UI is drawn (alpha 0) the pixel is 0,0,0,0, as in the cleared
//!   render target (WOR-2173): UIPlane's `%EMISSIVE_DROP_SHADOW`
//!   (`SampleDropShadow`) blurs the RGB regardless of alpha, so a background
//!   RGB there draws as a glowing slab.

use image::RgbaImage;

use super::timing::timed;
use crate::canvas::RgbaColor;
use crate::error::UiError;

const TRANSPARENT: RgbaColor = RgbaColor { r: 0, g: 0, b: 0, a: 0 };

/// Render with `render(clear)` over `background` and over a transparent
/// clear; the image has the RGB of the first and the alpha of the second,
/// except where that alpha is 0: there it is the second's pixel, 0,0,0,0.
/// Where the alpha is partial the RGB is the first's with the background
/// taken out, the straight UI colour.
pub(super) fn render_with_coverage_alpha(
    background: RgbaColor,
    render: impl Fn(RgbaColor) -> Result<RgbaImage, UiError> + Sync,
) -> Result<RgbaImage, UiError> {
    let draw_background = || timed("render_background", || render(background));
    if background.a == 0 {
        return draw_background();
    }
    // A cold atlas entry can be decoded by both draws. Each gets the
    // same pixels, and the atlas releases its lock before decoding.
    let (image, coverage) = rayon::join(draw_background, || {
        timed("render_coverage", || render(TRANSPARENT))
    });
    // Keep the background error if both draws fail.
    let image = image?;
    apply_coverage(background, image, coverage?)
}

fn apply_coverage(
    background: RgbaColor,
    mut image: RgbaImage,
    coverage: RgbaImage,
) -> Result<RgbaImage, UiError> {
    if coverage.dimensions() != image.dimensions() {
        return Err(UiError::RenderError(format!(
            "coverage render is {:?}, the canvas render {:?}",
            coverage.dimensions(),
            image.dimensions()
        )));
    }
    for (pixel, covered) in image.pixels_mut().zip(coverage.pixels()) {
        match covered.0[3] {
            // No UI here: the cleared render target, RGB 0 (WOR-2173).
            0 => *pixel = *covered,
            255 => {}
            alpha => unmix_background(&mut pixel.0, background, alpha),
        }
    }
    Ok(image)
}

/// Turn a pixel of the render over `background` into the straight UI colour
/// at coverage `alpha` (WOR-2343). Over the background the pixel is, in
/// premultiplied linear light, `a·U + (1 − a)·ab·B`; the export is straight
/// alpha (the screen shaders multiply by the alpha themselves), so keeping
/// that mix would weigh the colour by the alpha twice: white text at alpha
/// 0.2 over black read as 124,124,124,51 instead of 255,255,255,51.
fn unmix_background(pixel: &mut [u8; 4], background: RgbaColor, alpha: u8) {
    use crate::colour::{linear_channel_to_srgb, u8_to_linear};
    let a = alpha as f32 / 255.0;
    let mixed_a = pixel[3] as f32 / 255.0;
    let background_a = background.a as f32 / 255.0;
    let background_rgb = [background.r, background.g, background.b];
    for (c, b) in pixel.iter_mut().zip(background_rgb) {
        let premul = u8_to_linear(*c) * mixed_a - (1.0 - a) * background_a * u8_to_linear(b);
        // The additive draws can leave the 0..1 range that one byte encodes.
        let straight = (premul / a).clamp(0.0, 1.0);
        *c = (linear_channel_to_srgb(straight) * 255.0).round() as u8;
    }
    pixel[3] = alpha;
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use image::{Rgba, RgbaImage};

    use super::*;

    /// One pixel: `clear`, then a straight source-over in linear light of
    /// `rgb` at alpha `a`, as the compositor draws a translucent element.
    fn one_pixel(
        rgb: [u8; 3],
        a: f32,
    ) -> impl Fn(RgbaColor) -> Result<RgbaImage, UiError> + Sync {
        move |clear: RgbaColor| {
            let mut img = RgbaImage::from_pixel(1, 1, Rgba([clear.r, clear.g, clear.b, clear.a]));
            crate::colour::blend_straight_linear(&mut img.get_pixel_mut(0, 0).0, rgb, a);
            Ok(img)
        }
    }

    const BLACK: RgbaColor = RgbaColor { r: 0, g: 0, b: 0, a: 255 };

    #[test]
    fn transparent_background_draws_once() {
        let draws = AtomicUsize::new(0);
        let expected = one_pixel([255; 3], 0.5)(TRANSPARENT).unwrap();
        let image = render_with_coverage_alpha(TRANSPARENT, |clear| {
            draws.fetch_add(1, Ordering::Relaxed);
            one_pixel([255; 3], 0.5)(clear)
        })
        .unwrap();
        assert_eq!(draws.load(Ordering::Relaxed), 1);
        assert_eq!(image, expected);
    }

    #[test]
    fn both_draws_fail_with_background_error_first() {
        let draws = AtomicUsize::new(0);
        let error = render_with_coverage_alpha(BLACK, |clear| {
            draws.fetch_add(1, Ordering::Relaxed);
            let message = if clear.a == 0 {
                "coverage"
            } else {
                "background"
            };
            Err(UiError::RenderError(message.into()))
        })
        .unwrap_err();
        assert_eq!(draws.load(Ordering::Relaxed), 2);
        assert!(matches!(error, UiError::RenderError(message) if message == "background"));
    }

    #[test]
    fn concurrent_draws_match_sequential_pixels() {
        let render = |RgbaColor { r, g, b, a }| {
            let mut image = RgbaImage::from_pixel(3, 1, Rgba([r, g, b, a]));
            for (pixel, alpha) in image.pixels_mut().zip([0.0, 0.5, 1.0]) {
                crate::colour::blend_straight_linear(&mut pixel.0, [255; 3], alpha);
            }
            Ok::<_, UiError>(image)
        };
        let background = render(BLACK).unwrap();
        let coverage = render(TRANSPARENT).unwrap();
        let sequential = apply_coverage(BLACK, background, coverage).unwrap();
        let concurrent = render_with_coverage_alpha(BLACK, render).unwrap();
        assert_eq!(concurrent, sequential);
    }

    #[test]
    fn translucent_white_over_black_stays_straight_white() {
        // WOR-2343: `base_Battery` authors alpha 0.2 on white text. The
        // render target holds white at alpha 0.2; the export is straight
        // alpha, so the pixel is 255,255,255,51, not white mixed into black.
        let image = render_with_coverage_alpha(BLACK, one_pixel([255, 255, 255], 0.2)).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 51]);
    }

    #[test]
    fn translucent_colour_over_coloured_background_keeps_its_colour() {
        // hardcoding-guard: synthetic — an arbitrary non-neutral background,
        // not a game colour.
        let background = RgbaColor { r: 40, g: 90, b: 20, a: 255 };
        let image = render_with_coverage_alpha(background, one_pixel([200, 100, 50], 0.5)).unwrap();
        let [r, g, b, a] = image.get_pixel(0, 0).0;
        assert_eq!(a, 128);
        for (got, want) in [(r, 200u8), (g, 100), (b, 50)] {
            assert!(got.abs_diff(want) <= 2, "{:?} is not 200,100,50", [r, g, b]);
        }
    }

    #[test]
    fn opaque_and_uncovered_pixels_are_unchanged() {
        let opaque = render_with_coverage_alpha(BLACK, one_pixel([10, 200, 30], 1.0)).unwrap();
        assert_eq!(opaque.get_pixel(0, 0).0, [10, 200, 30, 255]);
        let empty = render_with_coverage_alpha(BLACK, one_pixel([10, 200, 30], 0.0)).unwrap();
        assert_eq!(empty.get_pixel(0, 0).0, [0, 0, 0, 0]);
    }
}
