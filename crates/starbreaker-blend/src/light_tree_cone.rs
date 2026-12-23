//! The spot cone of a Planar (area) lamp (WOR-2108).
//!
//! Star Engine multiplies every Planar light by `GetSpotAttenuation(PdotL,
//! spotInner, falloffWidth)` (`MergedTiledShading`, `TiledLight_ProcessLight`):
//! `1 - saturate((spotInner - cos t) / falloffWidth)^2`, with `t` the angle off the
//! light's axis of the direction from the closest point of the rectangle
//! (`PlanarLightClosestPointToPos`). The engine uploads `spotInner = c + c(1 - c)`
//! and `falloffWidth = c(1 - c)`, `c = cos(FOV / 2)` of `projectorParams.FOV`
//! (read from the projector matrices of the RenderDoc captures, every Planar light).
//! [`PlanarCone`] holds `c` and the half size; [`cone_factor`] adds the nodes,
//! in the lamp object's frame (axis -Z, `planeWidth` along +X): the closest point
//! is the shaded point clamped to the rectangle (Vector Math Minimum / Maximum).
//! Rule: `docs/engine-light-ambient-exposure-rule.md` section 1, "Planar lights".

use super::*;
use crate::light_tree::{MATH_MULTIPLY, MATH_MULTIPLY_ADD};
use crate::node_tree::NodeTree;
use crate::light_tree_point::{vector_math, VECTOR_MATH_DOT_PRODUCT, VECTOR_MATH_SUBTRACT};

/// Blender `NodeVectorMathOperation` values (Blender 5.3.1).
const VECTOR_MATH_NORMALIZE: i16 = 11;
const VECTOR_MATH_MINIMUM: i16 = 18;
const VECTOR_MATH_MAXIMUM: i16 = 19;

/// The spot cone of one Planar light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanarCone {
    /// `c = cos(FOV / 2)`, `projectorParams.FOV` (the light record's `outer_angle`
    /// is `FOV / 2`).
    pub cos_outer: f32,
    /// Half of `planeWidth` (lamp +X) and of `planeHeight` (lamp +Y), metres.
    pub half_size: [f32; 2],
}

impl PlanarCone {
    /// `(spotInner, falloffWidth)` as the engine uploads them.
    pub fn spot_terms(&self) -> (f32, f32) {
        let c = self.cos_outer;
        let width = c * (1.0 - c);
        (c + width, width)
    }

    /// The factor at point `p` of the lamp's frame (reference for tests).
    pub fn strength(&self, p: [f32; 3]) -> f32 {
        let [hx, hy] = self.half_size;
        let q = [p[0] - p[0].clamp(-hx, hx), p[1] - p[1].clamp(-hy, hy), p[2]];
        let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
        let cos_t = if length > 0.0 { -q[2] / length } else { 1.0 };
        let (inner, width) = self.spot_terms();
        let t = ((inner - cos_t) / width).clamp(0.0, 1.0);
        1.0 - t * t
    }
}

/// Add the cone factor of `point` (the shaded point in the lamp's frame) to `g`;
/// returns its (node, socket).
pub(crate) fn cone_factor(g: &mut NodeTree, ptrs: &mut PtrAlloc, point: (usize, usize), cone: &PlanarCone) -> (usize, usize) {
    let [hx, hy] = cone.half_size;
    let upper = vector_math(g, ptrs, "min(p, half size)", VECTOR_MATH_MINIMUM, [hx, hy, 0.0]);
    let closest = vector_math(g, ptrs, "closest point", VECTOR_MATH_MAXIMUM, [-hx, -hy, 0.0]);
    let from_panel = vector_math(g, ptrs, "from closest point", VECTOR_MATH_SUBTRACT, [0.0; 3]);
    let direction = vector_math(g, ptrs, "direction", VECTOR_MATH_NORMALIZE, [0.0; 3]);
    let cos_t = vector_math(g, ptrs, "cos off axis", VECTOR_MATH_DOT_PRODUCT, [0.0, 0.0, -1.0]);
    g.link(ptrs, point, (upper, 0));
    g.link(ptrs, (upper, 0), (closest, 0));
    g.link(ptrs, point, (from_panel, 0));
    g.link(ptrs, (closest, 0), (from_panel, 1));
    g.link(ptrs, (from_panel, 0), (direction, 0));
    g.link(ptrs, (direction, 0), (cos_t, 0));
    let (inner, width) = cone.spot_terms();
    let t = g.math(ptrs, "spot falloff", MATH_MULTIPLY_ADD, true, -1100.0, [0.0, -1.0 / width, inner / width]);
    let t2 = g.math(ptrs, "falloff squared", MATH_MULTIPLY, false, -900.0, [0.0; 3]);
    let cone_out = g.math(ptrs, "planar cone", MATH_MULTIPLY_ADD, false, -700.0, [0.0, -1.0, 1.0]);
    g.link(ptrs, (cos_t, 1), (t, 0));
    g.link(ptrs, (t, 0), (t2, 0));
    g.link(ptrs, (t, 0), (t2, 1));
    g.link(ptrs, (t2, 0), (cone_out, 0));
    (cone_out, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cone(fov_deg: f32) -> PlanarCone {
        PlanarCone { cos_outer: (fov_deg * 0.5).to_radians().cos(), half_size: [0.1, 0.1] }
    }

    #[test]
    fn spot_terms_are_the_uploaded_projector_values() {
        // RenderDoc constants (TiledLightsProjectorMatricesCB row 3 .zw) of Planar lights
        // with FOV 65 (Scorpius wing keys) and FOV 100, measured values rounded to 4 places.
        for (fov, inner, width) in [(65.0, 0.9755, 0.1321), (100.0, 0.8724, 0.2296)] {
            let (i, w) = cone(fov).spot_terms();
            assert!((i - inner).abs() < 1e-4 && (w - width).abs() < 1e-4, "{fov}: {i} {w}");
        }
    }

    #[test]
    fn strength_is_full_inside_and_zero_past_the_half_fov() {
        let c = cone(65.0);
        let at = |deg: f32| {
            let a = deg.to_radians();
            c.strength([100.0 * a.sin(), 0.0, -100.0 * a.cos()])
        };
        assert_eq!(at(0.0), 1.0);
        assert!(at(12.0) > 0.99, "{}", at(12.0));
        assert!(at(25.0) > 0.0 && at(25.0) < 0.9, "{}", at(25.0));
        assert_eq!(at(33.0), 0.0);
        assert_eq!(c.strength([0.0, 0.0, 1.0]), 0.0, "behind the panel");
        // Measured from the closest point: beside the panel, straight out, is on the axis.
        assert_eq!(c.strength([0.1, -0.05, -0.5]), 1.0);
    }
}
