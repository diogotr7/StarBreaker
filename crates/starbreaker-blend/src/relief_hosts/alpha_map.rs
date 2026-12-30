//! [`AlphaMap`]: the alpha of the `TexSlot1` map of a decal, as `relief_pom_host_foreign_cover.py`
//! at the tag `last-material-builder` read it (`_read_map`), and whether the map paints a marking.

/// A map is reduced to at most this many pixels on a side.
const MAX_MAP_SIDE: usize = 1024;
/// A map paints a marking when most of what shows (first) is nearly opaque (second).
const VISIBLE_ALPHA: f32 = (64.0f64 / 255.0) as f32;
const OPAQUE_ALPHA: f32 = (224.0f64 / 255.0) as f32;

/// The alpha of a map, bottom row first.
#[derive(Debug, Clone, PartialEq)]
pub struct AlphaMap {
    width: usize,
    height: usize,
    /// `None`: the picture has no alpha, so it is opaque.
    alpha: Option<Vec<f32>>,
    is_marking: bool,
}

impl AlphaMap {
    /// From `Image.pixels`: the bottom row first, an 8-bit value `v` as `v * (1.0 / 255.0)` in
    /// float32 (not `v / 255.0`). `alpha` is `None` for a picture without an alpha channel. `None`
    /// for a picture without pixels.
    ///
    /// # Panics
    /// When `alpha` does not have `width * height` values.
    pub fn new(width: usize, height: usize, alpha: Option<Vec<f32>>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let Some(alpha) = alpha else { return Some(Self { width, height, alpha: None, is_marking: true }) };
        assert_eq!(alpha.len(), width * height, "the pixels of a map");
        let step = width.max(height).div_ceil(MAX_MAP_SIDE);
        let (width, height, alpha) = if step > 1 && width % step == 0 && height % step == 0 {
            (width / step, height / step, reduced(&alpha, width, step))
        } else {
            (width, height, alpha)
        };
        let count = |least: f32| alpha.iter().filter(|&&a| a >= least).count();
        let visible = count(VISIBLE_ALPHA);
        let is_marking = visible > 0 && 2 * count(OPAQUE_ALPHA) > visible;
        Some(Self { width, height, alpha: Some(alpha), is_marking })
    }

    /// Whether the map paints a marking.
    pub(super) fn is_marking(&self) -> bool {
        self.is_marking
    }

    /// The alpha at a UV; the map repeats.
    pub(super) fn at(&self, uv: [f64; 2]) -> f32 {
        let Some(alpha) = &self.alpha else { return 1.0 };
        let place = |coordinate: f64, size: usize| {
            // `np.mod(coordinate, 1.0)`: a tiny negative number gives exactly 1.
            let part = coordinate % 1.0;
            let part = if part < 0.0 { part + 1.0 } else { part };
            ((part * size as f64) as usize).min(size - 1)
        };
        alpha[place(uv[1], self.height) * self.width + place(uv[0], self.width)]
    }
}

/// `alpha.reshape(...).mean(axis=(1, 3))`: each row of a block is summed alone, then the rows.
fn reduced(alpha: &[f32], width: usize, step: usize) -> Vec<f32> {
    let count = (step * step) as f32;
    let mut out = Vec::with_capacity(alpha.len() / (step * step));
    for block in alpha.chunks_exact(width * step) {
        for x in (0..width).step_by(step) {
            let row = |y: usize| block[y * width + x..][..step].iter().fold(0.0f32, |sum, &a| sum + a);
            out.push((0..step).fold(0.0f32, |sum, y| sum + row(y)) / count);
        }
    }
    out
}
