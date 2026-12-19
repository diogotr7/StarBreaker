//! Head-surface wrap field for `WD_*` wrap-deformed attachments.
//!
//! Hair, brows, lashes, beard, scalp and eye-details carry `WD_Elastic*`
//! deformers: the engine fits them to the per-character head SURFACE rather
//! than to joints. [`HeadDeltaField`] reproduces that for the neutral identity:
//! it spreads the head's per-vertex identity deltas (slot 18) into space by
//! modified Shepard interpolation (Franke–Little) over the [`NEIGHBOURS`]
//! nearest head vertices of a point: weight `((R − r) / (R · r))²`, with `R`
//! the distance to the next-nearest head vertex ([`HeadDeltaField::weights`]).
//!
//! The field is continuous (a vertex enters or leaves the neighbour set at
//! weight 0), takes each head vertex's own delta at that vertex, and gives
//! each part vertex a fixed number of weights. So the fit of a part is a
//! small sparse table (part vertex × head vertex) that depends only on the
//! rest shapes: the export writes it for the add-on's live face shape
//! (`face_shape`). The former rule (inverse-square weights over every head
//! vertex in the 3×3×3 grid cells of 3 cm around the point) jumped by up to
//! 3 mm where a point crossed a cell face, and needed about 150 to 1,400
//! weights per vertex.

use std::collections::HashMap;

/// Number of head vertices that weight one point. Our own fit rule, not game data.
pub const NEIGHBOURS: usize = 16;

/// Grid cell size (metres) of the nearest-vertex search.
const CELL: f32 = 0.01;

/// The head's identity displacement as a smooth field over space.
pub struct HeadDeltaField<'a> {
    base: &'a [[f32; 3]],
    deltas: &'a [[f32; 3]],
    origin: [f32; 3],
    /// Cells per axis.
    dims: [i32; 3],
    grid: HashMap<[i32; 3], Vec<u32>>,
}

impl<'a> HeadDeltaField<'a> {
    /// `base` = head vertex positions BEFORE the identity, `deltas` = the
    /// identity displacement of each (same length).
    pub fn new(base: &'a [[f32; 3]], deltas: &'a [[f32; 3]]) -> Self {
        debug_assert_eq!(base.len(), deltas.len());
        let origin = base.iter().fold([f32::MAX; 3], |m, p| [0, 1, 2].map(|k| m[k].min(p[k])));
        let mut field = Self { base, deltas, origin, dims: [0; 3], grid: HashMap::new() };
        for (i, p) in base.iter().enumerate() {
            let c = field.cell(*p);
            field.dims = [0, 1, 2].map(|k| field.dims[k].max(c[k] + 1));
            field.grid.entry(c).or_default().push(i as u32);
        }
        field
    }

    fn cell(&self, p: [f32; 3]) -> [i32; 3] {
        [0, 1, 2].map(|k| ((p[k] - self.origin[k]) / CELL).floor() as i32)
    }

    /// The `NEIGHBOURS + 1` head vertices nearest to `p` (fewer when the head
    /// has fewer), nearest first, with their distances. Searches growing
    /// shells of grid cells until the farthest kept vertex is closer than
    /// any unsearched cell can be.
    fn nearest(&self, p: [f32; 3]) -> Vec<(u32, f32)> {
        let want = (NEIGHBOURS + 1).min(self.base.len());
        let c = self.cell(p);
        // Shells beyond this reach no cell of the grid.
        let reach = (0..3).map(|k| (c[k]).abs().max((self.dims[k] - 1 - c[k]).abs())).max().unwrap_or(0);
        let mut found: Vec<(u32, f32)> = Vec::new();
        for ring in 0..=reach {
            for dz in -ring..=ring {
                for dy in -ring..=ring {
                    for dx in -ring..=ring {
                        if dx.abs().max(dy.abs()).max(dz.abs()) != ring {
                            continue;
                        }
                        let Some(ids) = self.grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) else { continue };
                        found.extend(ids.iter().map(|&i| (i, dist2(p, self.base[i as usize]).sqrt())));
                    }
                }
            }
            if found.len() >= want {
                found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                // Every point within `ring · CELL` of `p` is in a searched cell.
                if found[want - 1].1 <= ring as f32 * CELL {
                    break;
                }
            }
        }
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        found.truncate(want);
        found
    }

    /// The field at `p` as weights of head vertices (summing to 1): the
    /// modified Shepard weights of its [`NEIGHBOURS`] nearest head vertices.
    /// At a head vertex the weight is that vertex alone.
    pub fn weights(&self, p: [f32; 3]) -> Vec<(u32, f64)> {
        let mut near = self.nearest(p);
        if near.is_empty() {
            return Vec::new();
        }
        if near[0].1 == 0.0 {
            return vec![(near[0].0, 1.0)];
        }
        // R: the distance of the next-nearest vertex (with a head of
        // NEIGHBOURS vertices or fewer, every vertex weights).
        let radius = if near.len() > NEIGHBOURS { near.pop().unwrap().1 as f64 } else { f64::INFINITY };
        let mut out: Vec<(u32, f64)> = near
            .iter()
            .map(|&(i, r)| {
                let r = r as f64;
                let w = if radius.is_finite() { ((radius - r) / (radius * r)).powi(2) } else { 1.0 / (r * r) };
                (i, w)
            })
            .collect();
        let sum: f64 = out.iter().map(|w| w.1).sum();
        if sum > 0.0 {
            out.iter_mut().for_each(|w| w.1 /= sum);
        } else {
            // All kept vertices as far as the next one (equal distances): the
            // limit of the rule is their plain mean.
            let n = out.len() as f64;
            out.iter_mut().for_each(|w| w.1 = 1.0 / n);
        }
        out
    }

    /// The identity displacement at point `p` (metres, the head's space).
    pub fn sample(&self, p: [f32; 3]) -> [f32; 3] {
        let mut acc = [0.0f64; 3];
        for (i, w) in self.weights(p) {
            let d = self.deltas[i as usize];
            for k in 0..3 {
                acc[k] += w * d[k] as f64;
            }
        }
        acc.map(|a| a as f32)
    }

    /// Displace `positions` in place by the field.
    pub fn apply(&self, positions: &mut [[f32; 3]]) {
        for p in positions {
            let d = self.sample(*p);
            for k in 0..3 {
                p[k] += d[k];
            }
        }
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| (a[k] - b[k]) * (a[k] - b[k])).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3], eps: f32) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < eps)
    }

    fn lattice() -> Vec<[f32; 3]> {
        let mut v = Vec::new();
        for x in 0..5 {
            for y in 0..5 {
                v.push([x as f32 * 0.01, y as f32 * 0.01, 0.0]);
            }
        }
        v
    }

    #[test]
    fn constant_field_moves_everything_equally() {
        let base = lattice();
        let deltas = vec![[0.001, -0.002, 0.003]; base.len()];
        let f = HeadDeltaField::new(&base, &deltas);
        for p in [[0.02, 0.02, 0.005], [0.0, 0.04, -0.01], [0.013, 0.007, 0.02]] {
            assert!(close(f.sample(p), [0.001, -0.002, 0.003], 1e-7));
        }
    }

    #[test]
    fn on_a_head_vertex_takes_its_delta() {
        let base = lattice();
        let deltas: Vec<[f32; 3]> = (0..base.len()).map(|i| [i as f32 * 1e-3, 0.0, 0.0]).collect();
        let f = HeadDeltaField::new(&base, &deltas);
        assert!(close(f.sample(base[12]), deltas[12], 1e-6), "{:?}", f.sample(base[12]));
    }

    /// Only the NEIGHBOURS nearest vertices weight a point, also far from
    /// the head, and the weights sum to 1.
    #[test]
    fn a_point_takes_its_nearest_vertices_only() {
        let base = lattice();
        let deltas = vec![[0.0; 3]; base.len()];
        let f = HeadDeltaField::new(&base, &deltas);
        for p in [[0.04, 0.04, 0.5], [0.013, 0.021, 0.002]] {
            let w = f.weights(p);
            assert_eq!(w.len(), NEIGHBOURS);
            assert!((w.iter().map(|x| x.1).sum::<f64>() - 1.0).abs() < 1e-12);
            let mut d: Vec<f32> = base.iter().map(|b| dist2(p, *b)).collect();
            d.sort_by(f32::total_cmp);
            assert!(w.iter().all(|&(i, _)| dist2(p, base[i as usize]) <= d[NEIGHBOURS - 1]));
        }
    }

    /// The field is continuous where the neighbour set changes, and across
    /// the faces of the former rule's 3 cm cells (it jumped there). A 20 cm
    /// square of vertices 1 cm apart, walked across x = 6 cm in 1 um steps:
    /// a smooth field changes by at most its slope (here < 3) times the step.
    #[test]
    fn field_is_continuous_across_neighbour_changes() {
        let base: Vec<[f32; 3]> = (0..400).map(|i| [(i % 20) as f32 * 0.01, (i / 20) as f32 * 0.01, 0.0]).collect();
        let deltas: Vec<[f32; 3]> = (0..base.len()).map(|i| [((i * 7919) % 13) as f32 * 1e-3, 0.0, 0.0]).collect();
        let f = HeadDeltaField::new(&base, &deltas);
        let at = |step: i32| f.sample([0.059 + step as f32 * 1e-6, 0.103, 0.004])[0];
        let worst = (0..2000).map(|s| (at(s + 1) - at(s)).abs()).fold(0.0f32, f32::max);
        assert!(worst < 3e-6, "largest step over 1 um: {worst}");
    }

    #[test]
    fn field_is_smooth_between_vertices() {
        let base = lattice();
        // A ramp along x.
        let deltas: Vec<[f32; 3]> = base.iter().map(|p| [p[0] * 0.1, 0.0, 0.0]).collect();
        let f = HeadDeltaField::new(&base, &deltas);
        let a = f.sample([0.0200, 0.02, 0.004]);
        let b = f.sample([0.0201, 0.02, 0.004]);
        assert!((a[0] - b[0]).abs() < 1e-5, "{a:?} vs {b:?}");
        // and stays within the ramp's range
        assert!(a[0] > 0.0 && a[0] < 0.004);
    }

    #[test]
    fn apply_displaces_in_place() {
        let base = lattice();
        let deltas = vec![[0.0, 0.0, 0.01]; base.len()];
        let f = HeadDeltaField::new(&base, &deltas);
        let mut pts = vec![[0.02, 0.02, 0.0]];
        f.apply(&mut pts);
        assert!(close(pts[0], [0.02, 0.02, 0.01], 1e-7));
    }
}
