//! Whether an opaque copy of a light looks like the light (WOR-3643), for the decal
//! host split (`decal_host`).
//!
//! A bound part takes the UVs and vertex colours of one host triangle, carried on
//! to its corners. On hull metal that is right: the texture goes on evenly. A light
//! has its picture at one place of its texture, and its UVs and colours can change
//! from triangle to triangle (a ring that glows only along its middle): the copy is
//! then dark or too bright there. Beside the light the copy glows where there is no
//! light: a lamp can be the only host of its mesh, with the hull under it in another
//! object, and is then the nearest host of relief that does not lie on it (WOR-4195).
//!
//! - [`copy_shows_light`]: the test; a part that fails it keeps its slot.

use super::decal_host::{interpolate_color, plane_barycentric};
use super::decal_host_polygon::{add, cross, length, scale, sub, Vec3};
use super::decal_paint::grid_weights;

/// A UV farther than this from the light's own (as a share of the texture), or a
/// colour channel (as a share of its range), shows another look.
const SAME_LOOK: f64 = 0.05;

/// A copy that is wrong on more than this share of its area is worse than none.
const MAX_WRONG_SHARE: f64 = 0.5;

/// The values of a light triangle that its look depends on, at its corners.
pub(super) struct LightTriangle {
    pub points: [Vec3; 3],
    pub uvs: [[f32; 2]; 3],
    /// `None` when its material does not read the vertex colour.
    pub colors: Option<[[u8; 4]; 3]>,
}

impl LightTriangle {
    fn weights(&self, point: Vec3) -> Option<[f64; 3]> {
        let [a, b, c] = self.points;
        plane_barycentric(point, a, b, c)
    }

    /// Its UV at `weights`.
    fn uv(&self, weights: [f64; 3]) -> [f64; 2] {
        [0, 1].map(|axis| (0..3).map(|k| weights[k] * f64::from(self.uvs[k][axis])).sum())
    }
}

/// Whether a copy of the light triangle `host` on the triangles `part` shows the
/// light on most of its area. `light_at` finds the triangle of the light at a point;
/// where there is none, the copy is wrong.
pub(super) fn copy_shows_light(part: &[[Vec3; 3]], host: &LightTriangle, light_at: impl Fn(Vec3) -> Option<LightTriangle>) -> bool {
    let (mut all, mut wrong) = (0.0, 0.0);
    for points in part {
        let [Some(a), Some(b), Some(c)] = points.map(|point| host.weights(point)) else { continue };
        let corner_colors = host.colors.map(|colors| [a, b, c].map(|weights| interpolate_color(colors, weights)));
        let area = length(cross(sub(points[1], points[0]), sub(points[2], points[0])));
        for w in grid_weights() {
            let point = (0..3).fold([0.0; 3], |sum, k| add(sum, scale(points[k], w[k])));
            all += area;
            let Some((light, at)) = light_at(point).and_then(|light| light.weights(point).map(|at| (light, at))) else {
                wrong += area;
                continue;
            };
            let (copy, own) = (host.uv([0, 1, 2].map(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k])), light.uv(at));
            // The texture repeats, so a whole step is no difference.
            let other_uv = (0..2).any(|axis| (copy[axis] - own[axis] - (copy[axis] - own[axis]).round()).abs() > SAME_LOOK);
            let other_color = corner_colors.zip(light.colors).is_some_and(|(copy, own)| {
                let (copy, own) = (interpolate_color(copy, w), interpolate_color(own, at));
                (0..3).any(|channel| f64::from(copy[channel].abs_diff(own[channel])) > SAME_LOOK * 255.0)
            });
            wrong += if other_uv || other_color { area } else { 0.0 };
        }
    }
    wrong <= MAX_WRONG_SHARE * all
}
