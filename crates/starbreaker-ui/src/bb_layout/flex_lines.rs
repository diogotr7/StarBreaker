//! Flex line maths shared by the BuildingBlocks flex paths (WOR-2029):
//! `main_limits` reads an item's authored `minWidth`/`maxWidth` (or height)
//! pair, `grow_lines` breaks GROW items into wrapped lines and shares each
//! line's main-axis space by `growProportion`, and `line_cross_slots` places
//! wrapped lines on the cross axis (`crossAxisJustification`, where `Stretch`
//! shares the free cross space equally between the lines).
//!
//! BuildingBlocks differs from CSS in one checked point (WOR-2217, against the
//! fleet capture): when `min > max`, the MAX wins (CSS lets min win).

use crate::bb_scene::{parse_bb_value, BbNode, BbValue};

/// One grow item: its grow proportion and its resolved main-axis limits.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GrowItem {
    pub grow: f32,
    pub min: Option<f32>,
    pub max: Option<f32>,
}

impl GrowItem {
    /// Clamp `v` to the item's limits; the max wins over the min.
    pub(crate) fn clamp(&self, v: f32) -> f32 {
        let v = self.min.map_or(v, |m| v.max(m));
        self.max.map_or(v, |m| v.min(m))
    }
}

/// The authored main-axis `(min, max)` of `node`, resolved against the
/// container's main size. A limit counts only when its `enableMin*`/`enableMax*`
/// flag is set. `Fixed` scales by `scale`; `Percent` is a fraction of
/// `container_main`.
pub(crate) fn main_limits(node: &BbNode, is_row: bool, container_main: f32, scale: f32) -> (Option<f32>, Option<f32>) {
    let Some(sizing) = node.raw.get("sizing") else { return (None, None) };
    let axis = if is_row { "Width" } else { "Height" };
    let limit = |kind: &str| -> Option<f32> {
        let enabled = sizing.get(format!("enable{kind}{axis}")).and_then(|v| v.as_bool()).unwrap_or(false);
        if !enabled {
            return None;
        }
        let key = format!("{}{axis}", kind.to_ascii_lowercase());
        match parse_bb_value(sizing.get(key.as_str())) {
            BbValue::Fixed(v) => Some(v * scale),
            BbValue::Percent(p) => Some(p * container_main),
            // No other behaviour is authored on a min/max limit in the records
            // read so far; ignore it rather than guess a meaning.
            BbValue::Other { .. } => None,
        }
    };
    (limit("Min"), limit("Max"))
}

/// Break grow items into lines and size each item on its line.
///
/// Grow items have a zero flex basis (the existing grow rule: the main size is
/// the item's grow share of the line). With `wrap`, a line breaks when the
/// items' hypothetical sizes (the zero basis clamped to their limits) plus the
/// spacing overflow `avail_main`. Each line then shares
/// `avail_main - spacing` by grow proportion and clamps every share to its
/// limits. Returns, per line, `(item index, main size)`.
pub(crate) fn grow_lines(items: &[GrowItem], avail_main: f32, spacing: f32, wrap: bool) -> Vec<Vec<(usize, f32)>> {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut used = 0.0f32;
    for (i, item) in items.iter().enumerate() {
        let hypo = item.clamp(0.0);
        let proposed = if current.is_empty() { hypo } else { used + spacing + hypo };
        if wrap && !current.is_empty() && proposed > avail_main + 0.5 {
            lines.push(std::mem::take(&mut current));
            used = hypo;
        } else {
            used = proposed;
        }
        current.push(i);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
        .into_iter()
        .map(|line| {
            let free = (avail_main - spacing * (line.len() as f32 - 1.0)).max(0.0);
            let total_grow: f32 = line.iter().map(|&i| items[i].grow).sum();
            line.into_iter()
                .map(|i| (i, items[i].clamp(items[i].grow / total_grow * free)))
                .collect()
        })
        .collect()
}

/// Cross-axis `(offset, size)` of each wrapped line, from the lines' natural
/// cross sizes. `Stretch` shares `avail_cross - spacing` equally between the
/// lines; `Center` / `End` move the packed block; anything else packs at the
/// cross start.
pub(crate) fn line_cross_slots(natural: &[f32], avail_cross: f32, spacing: f32, cross_just: &str) -> Vec<(f32, f32)> {
    let n = natural.len();
    if n == 0 {
        return Vec::new();
    }
    let gaps = spacing * (n as f32 - 1.0);
    let cross_lc = cross_just.to_ascii_lowercase();
    let sizes: Vec<f32> = if cross_lc == "stretch" {
        let share = ((avail_cross - gaps) / n as f32).max(0.0);
        natural.iter().map(|&c| c.max(share)).collect()
    } else {
        natural.to_vec()
    };
    let used: f32 = sizes.iter().sum::<f32>() + gaps;
    let start = match cross_lc.as_str() {
        "center" => ((avail_cross - used) * 0.5).max(0.0),
        "end" | "right" | "bottom" => (avail_cross - used).max(0.0),
        _ => 0.0,
    };
    let mut cursor = start;
    sizes
        .into_iter()
        .map(|s| {
            let slot = (cursor, s);
            cursor += s + spacing;
            slot
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(min: Option<f32>, max: Option<f32>) -> GrowItem {
        GrowItem { grow: 1.0, min, max }
    }

    /// The annunciator row at the portrait size (Zeus, 241 units wide): items
    /// `minWidth 300`, `maxWidth 100%`, gap 50 → one item per line, 241 wide
    /// (the max wins over the min, as the capture shows).
    #[test]
    fn grow_items_wrap_on_min_width_and_max_wins() {
        let items = vec![item(Some(300.0), Some(241.0)); 5];
        let lines = grow_lines(&items, 241.0, 50.0, true);
        assert_eq!(lines.len(), 5);
        for line in &lines {
            assert_eq!(line.len(), 1);
            assert!((line[0].1 - 241.0).abs() < 1e-3);
        }
    }

    /// The same row on a wide strip (3013 units) keeps 5 items on one line and
    /// shares the width (Taffy: 563 each).
    #[test]
    fn grow_items_share_one_line_when_they_fit() {
        let items = vec![item(Some(300.0), Some(3013.0)); 5];
        let lines = grow_lines(&items, 3013.0, 50.0, true);
        assert_eq!(lines.len(), 1);
        assert!((lines[0][0].1 - 562.6).abs() < 0.1);
    }

    /// Without wrap, the old rule holds: one line, equal grow shares.
    #[test]
    fn grow_items_without_wrap_stay_on_one_line() {
        let items = vec![item(Some(300.0), None); 5];
        let lines = grow_lines(&items, 241.0, 0.0, false);
        assert_eq!(lines.len(), 1);
        assert!((lines[0][0].1 - 300.0).abs() < 1e-3);
    }

    /// `crossAxisJustification: Stretch` shares the cross space between lines:
    /// 5 lines in 1080 with gap 60 → 168 each at pitch 228 (Taffy, WOR-2217).
    #[test]
    fn stretch_shares_cross_space_between_lines() {
        let slots = line_cross_slots(&[1.0; 5], 1080.0, 60.0, "Stretch");
        assert_eq!(slots.len(), 5);
        assert!((slots[0].1 - 168.0).abs() < 1e-3);
        assert!((slots[1].0 - 228.0).abs() < 1e-3);
        assert!((slots[4].0 - 912.0).abs() < 1e-3);
        let packed = line_cross_slots(&[10.0, 10.0], 100.0, 5.0, "Start");
        assert_eq!(packed, vec![(0.0, 10.0), (15.0, 10.0)]);
    }
}
