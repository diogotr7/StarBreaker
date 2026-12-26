//! A face cut to the box of a projector (`projected_decal_geometry.clip_to_box`).

use crate::relief_hosts::arithmetic::P3;

/// The corners of the source face that a corner of the cut is made from, each with its weight, in
/// the order in which the add-on adds them.
pub(super) type Weights = Vec<(u32, f64)>;

/// The part of a convex face inside the cube `[-1, 1]^3`: Sutherland-Hodgman, one plane after the
/// other. Empty when nothing is left.
pub(super) fn clip_to_box(points: &[P3]) -> Vec<Weights> {
    let mut polygon: Vec<(P3, Weights)> = (0..).zip(points).map(|(i, point)| (*point, vec![(i, 1.0)])).collect();
    for axis in 0..3 {
        for sign in [1.0, -1.0] {
            let Some(mut previous) = polygon.last() else { return Vec::new() };
            let mut clipped = Vec::with_capacity(polygon.len() + 1);
            for corner in &polygon {
                let (inside, before) = (1.0 - sign * corner.0[axis], 1.0 - sign * previous.0[axis]);
                // A corner on the plane counts as inside: no cut there, so no repeated corner.
                if (inside > 0.0 && before < 0.0) || (inside < 0.0 && before > 0.0) {
                    let t = before / (before - inside);
                    let point = std::array::from_fn(|i| previous.0[i] + t * (corner.0[i] - previous.0[i]));
                    clipped.push((point, mixed(&previous.1, &corner.1, t)));
                }
                if inside >= 0.0 {
                    clipped.push(corner.clone());
                }
                previous = corner;
            }
            polygon = clipped;
        }
    }
    if polygon.len() < 3 { Vec::new() } else { polygon.into_iter().map(|(_, weights)| weights).collect() }
}

/// `(1 - t) * from + t * to`, without the corners that drop out.
fn mixed(from: &Weights, to: &Weights, t: f64) -> Weights {
    let mut out: Weights = from.iter().map(|&(corner, weight)| (corner, weight * (1.0 - t))).collect();
    for &(corner, weight) in to {
        match out.iter_mut().find(|(known, _)| *known == corner) {
            Some((_, sum)) => *sum += weight * t,
            None => out.push((corner, 0.0 + weight * t)),
        }
    }
    out.retain(|(_, weight)| *weight != 0.0);
    out
}
