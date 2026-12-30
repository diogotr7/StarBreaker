//! Weights of a polygon's corners at a point in its plane, bit-exact with
//! Blender's `interp_weights_poly_v2` (`math_geom.cc`): mean value coordinates in
//! double precision, or a linear mix when the point is on a corner or an edge.

type V2 = [f32; 2];

fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: V2, b: V2) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// Direction and distance from the point to a corner.
#[derive(Clone, Copy)]
struct Ray {
    dir: [f64; 2],
    len: f64,
}

impl Ray {
    fn new(corner: V2, from: V2) -> Self {
        let dir = [f64::from(corner[0]) - f64::from(from[0]), f64::from(corner[1]) - f64::from(from[1])];
        Self { dir, len: (dir[0] * dir[0] + dir[1] * dir[1]).sqrt() }
    }
}

/// `mean_value_half_tan_v2_db`: tangent of half the angle between two rays.
fn half_tangent(a: &Ray, b: &Ray) -> f64 {
    let area = a.dir[0] * b.dir[1] - a.dir[1] * b.dir[0];
    if area == 0.0 {
        return 0.0;
    }
    let dot = a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1];
    let result = (a.len * b.len - dot) / area;
    if result.is_finite() { result } else { 0.0 }
}

/// `dist_squared_to_line_segment_v2`.
fn segment_distance_squared(p: V2, a: V2, b: V2) -> f32 {
    let along = sub(b, a);
    let square = dot(along, along);
    // Blender takes 0 for a segment without length.
    let factor = if square == 0.0 { 0.0 } else { dot(along, sub(p, a)) / square };
    let closest = if factor <= 0.0 {
        a
    } else if factor >= 1.0 {
        b
    } else {
        [a[0] + along[0] * factor, a[1] + along[1] * factor]
    };
    let d = sub(p, closest);
    dot(d, d)
}

/// `line_point_factor_v2`, clamped to the segment.
fn segment_factor(p: V2, a: V2, b: V2) -> f32 {
    let along = sub(b, a);
    let square = dot(along, along);
    let factor = if square > 0.0 { dot(along, sub(p, a)) / square } else { 0.0 };
    factor.clamp(0.0, 1.0)
}

/// One weight per corner of `polygon` (three or more) for the point `at`. They sum to
/// about one; a weight can be negative in a concave polygon.
pub(super) fn polygon_weights(polygon: &[V2], at: V2) -> Vec<f32> {
    let len = polygon.len();
    let mut largest = 0.0f32;
    for corner in polygon {
        for axis in 0..2 {
            let offset = (corner[axis] - at[axis]).abs();
            largest = if largest > offset { largest } else { offset };
        }
    }
    let epsilon = 16.0 * f32::EPSILON * largest;
    let epsilon_squared = epsilon * epsilon;

    let mut weights = vec![0.0f32; len];
    let mut total = 0.0f32;
    let mut next = Ray::new(polygon[len - 1], at);
    let mut tangent_before = half_tangent(&Ray::new(polygon[len - 2], at), &next);
    let mut i = len - 1;
    for i_next in 0..len {
        if next.len < f64::from(epsilon) {
            weights.fill(0.0);
            weights[i] = 1.0;
            return weights;
        }
        if segment_distance_squared(at, polygon[i], polygon[i_next]) < epsilon_squared {
            let factor = segment_factor(at, polygon[i], polygon[i_next]);
            weights.fill(0.0);
            weights[i] = 1.0 - factor;
            weights[i_next] = factor;
            return weights;
        }
        let current = next;
        next = Ray::new(polygon[i_next], at);
        let tangent = half_tangent(&current, &next);
        weights[i] = if current.len == 0.0 { 0.0 } else { ((tangent_before + tangent) / current.len) as f32 };
        total += weights[i];
        i = i_next;
        tangent_before = tangent;
    }
    if total != 0.0 {
        for weight in &mut weights {
            *weight /= total;
        }
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUAD: [V2; 4] = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];

    #[test]
    fn a_point_on_a_corner_takes_that_corner() {
        assert_eq!(polygon_weights(&QUAD, [2.0, 2.0]), [0.0, 0.0, 1.0, 0.0]);
        assert_eq!(polygon_weights(&QUAD, [0.0, 2.0]), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_point_on_an_edge_mixes_its_two_corners() {
        assert_eq!(polygon_weights(&QUAD, [0.5, 0.0]), [0.75, 0.25, 0.0, 0.0]);
        assert_eq!(polygon_weights(&QUAD, [0.0, 0.5]), [0.75, 0.0, 0.0, 0.25]);
    }

    #[test]
    fn a_point_inside_mixes_all_corners() {
        let weights = polygon_weights(&QUAD, [1.0, 1.0]);
        assert!(weights.iter().all(|w| (w - 0.25).abs() < 1e-7), "{weights:?}");
    }
}
