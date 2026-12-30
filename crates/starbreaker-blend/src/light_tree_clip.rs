//! The engine's light clip box as lamp shader nodes (WOR-1517).
//!
//! [`LampClipBox`] is the box in the lamp object's own frame. [`clip_box_factor`]
//! adds the nodes that compute the engine's `LightBoxFade` at the shaded point
//! (in the lamp's frame, from `light_tree_point.rs`) and returns the factor's
//! socket; `light_tree.rs` multiplies it into the Emission strength. Rule:
//! `docs/engine-light-ambient-exposure-rule.md`, "Light clip box".

use super::*;
use crate::light_tree::{MATH_MULTIPLY, MATH_MULTIPLY_ADD};
use crate::node_tree::NodeTree;
use crate::light_tree_point::{vector_math, VECTOR_MATH_DOT_PRODUCT, VECTOR_MATH_SUBTRACT};

/// A light clip box in the lamp object's frame (Blender axes, metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LampClipBox {
    /// Box corner at `u = 0`.
    pub origin: [f32; 3],
    /// Rows of the inverse of the edge matrix: `u_k = to_box[k] . (p - origin)`.
    pub to_box: [[f32; 3]; 3],
    /// `ClipFadeAABB min`, per axis.
    pub fade_min: [f32; 3],
    /// `ClipFadeAABB max`, per axis.
    pub fade_max: [f32; 3],
}

impl LampClipBox {
    /// The engine factor at point `p` of the lamp's frame (reference for tests).
    pub fn factor(&self, p: [f32; 3]) -> f32 {
        let d = [0, 1, 2].map(|i| p[i] - self.origin[i]);
        let mut product = 1.0;
        for k in 0..3 {
            let u = (0..3).map(|i| self.to_box[k][i] * d[i]).sum::<f32>();
            product *= low_face(u, self.fade_min[k]) * high_face(u, self.fade_max[k]);
        }
        product * product
    }
}

/// `saturate(u / fade_min)`; a zero fade is the hard face `u > 0`.
fn low_face(u: f32, fade_min: f32) -> f32 {
    if fade_min > 0.0 { (u / fade_min).clamp(0.0, 1.0) } else { f32::from(u > 0.0) }
}

/// `saturate((1 - u) / (1 - fade_max))`; a fade of 1 is the hard face `u < 1`.
fn high_face(u: f32, fade_max: f32) -> f32 {
    if fade_max < 1.0 { ((1.0 - u) / (1.0 - fade_max)).clamp(0.0, 1.0) } else { f32::from(u < 1.0) }
}

/// The node that gives the factor of the box.
pub(crate) const CLIP_BOX_NODE: &str = "box squared";
const MATH_LESS_THAN: i16 = 15;
const MATH_GREATER_THAN: i16 = 16;

/// Add the clip-box nodes of `point` (the shaded point) to `g`; returns the (node, socket) of the factor.
pub(crate) fn clip_box_factor(g: &mut NodeTree, ptrs: &mut PtrAlloc, point: (usize, usize), b: &LampClipBox) -> (usize, usize) {
    let from_corner = vector_math(g, ptrs, "p - box corner", VECTOR_MATH_SUBTRACT, b.origin);
    g.link(ptrs, point, (from_corner, 0));

    let mut faces = Vec::with_capacity(6);
    for k in 0..3 {
        let u = vector_math(g, ptrs, "u", VECTOR_MATH_DOT_PRODUCT, b.to_box[k]);
        g.link(ptrs, (from_corner, 0), (u, 0));
        let (fmin, fmax) = (b.fade_min[k], b.fade_max[k]);
        let low = if fmin > 0.0 {
            g.math(ptrs, "low face", MATH_MULTIPLY, true, -1300.0, [0.0, 1.0 / fmin, 0.0])
        } else {
            g.math(ptrs, "low face", MATH_GREATER_THAN, false, -1300.0, [0.0, 0.0, 0.0])
        };
        let high = if fmax < 1.0 {
            let k = 1.0 / (1.0 - fmax);
            g.math(ptrs, "high face", MATH_MULTIPLY_ADD, true, -1300.0, [0.0, -k, k])
        } else {
            g.math(ptrs, "high face", MATH_LESS_THAN, false, -1300.0, [0.0, 1.0, 0.0])
        };
        for face in [low, high] {
            g.link(ptrs, (u, 1), (face, 0));
            faces.push((face, 0));
        }
    }
    let product = faces
        .into_iter()
        .reduce(|acc, next| {
            let m = g.math(ptrs, "box product", MATH_MULTIPLY, false, -1100.0, [0.0; 3]);
            g.link(ptrs, acc, (m, 0));
            g.link(ptrs, next, (m, 1));
            (m, 0)
        })
        .expect("three axes give six faces");
    let squared = g.math(ptrs, CLIP_BOX_NODE, MATH_MULTIPLY, false, -900.0, [0.0; 3]);
    g.link(ptrs, product, (squared, 0));
    g.link(ptrs, product, (squared, 1));
    (squared, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_box(fade_min: [f32; 3], fade_max: [f32; 3]) -> LampClipBox {
        LampClipBox {
            origin: [-1.0, -1.0, -1.0],
            to_box: [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]],
            fade_min,
            fade_max,
        }
    }

    #[test]
    fn factor_is_one_inside_zero_outside_and_fades_at_the_faces() {
        let b = unit_box([0.1, 0.1, 0.2], [0.9, 0.9, 0.5]);
        assert_eq!(b.factor([0.0, 0.0, -0.5]), 1.0); // u = (0.5, 0.5, 0.25)
        assert_eq!(b.factor([1.5, 0.0, -0.5]), 0.0); // u.x = 1.25
        assert_eq!(b.factor([0.0, 0.0, -1.5]), 0.0); // u.z < 0
        // u.z = 0.75 is halfway through the top fade (0.5 .. 1): (0.5)^2.
        assert!((b.factor([0.0, 0.0, 0.5]) - 0.25).abs() < 1e-6);
        // u.x = 0.05 is halfway through the low fade (0 .. 0.1).
        assert!((b.factor([-0.9, 0.0, -0.5]) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn zero_fades_are_hard_faces() {
        let b = unit_box([0.0; 3], [1.0; 3]);
        assert_eq!(b.factor([0.99, -0.99, 0.0]), 1.0);
        assert_eq!(b.factor([1.01, 0.0, 0.0]), 0.0);
        assert_eq!(b.factor([0.0, -1.01, 0.0]), 0.0);
    }
}
