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
//!   background (the RGB of covered pixels), renders it again over a
//!   transparent clear, and takes the alpha of the second. Two renders
//!   because the additive (linear-light) draws do not split into "over
//!   transparent, then over the background".
//! - Where no UI is drawn (alpha 0) the pixel is 0,0,0,0, as in the cleared
//!   render target (WOR-2173): UIPlane's `%EMISSIVE_DROP_SHADOW`
//!   (`SampleDropShadow`) blurs the RGB regardless of alpha, so a background
//!   RGB there draws as a glowing slab.

use image::RgbaImage;

use crate::canvas::RgbaColor;
use crate::error::UiError;

const TRANSPARENT: RgbaColor = RgbaColor { r: 0, g: 0, b: 0, a: 0 };

/// Render with `render(clear)` over `background` and over a transparent
/// clear; the image has the RGB of the first and the alpha of the second,
/// except where that alpha is 0: there it is the second's pixel, 0,0,0,0.
pub(super) fn render_with_coverage_alpha(
    background: RgbaColor,
    render: impl Fn(RgbaColor) -> Result<RgbaImage, UiError>,
) -> Result<RgbaImage, UiError> {
    let mut image = render(background)?;
    if background.a == 0 {
        return Ok(image);
    }
    let coverage = render(TRANSPARENT)?;
    if coverage.dimensions() != image.dimensions() {
        return Err(UiError::RenderError(format!(
            "coverage render is {:?}, the canvas render {:?}",
            coverage.dimensions(),
            image.dimensions()
        )));
    }
    for (pixel, covered) in image.pixels_mut().zip(coverage.pixels()) {
        if covered.0[3] == 0 {
            // No UI here: the cleared render target, RGB 0 (WOR-2173).
            *pixel = *covered;
        } else {
            pixel.0[3] = covered.0[3];
        }
    }
    Ok(image)
}
