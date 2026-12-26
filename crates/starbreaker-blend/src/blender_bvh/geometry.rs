//! Triangle and vector arithmetic of [`super::BlenderBvh`], in float32 unless a function says so.
//!
//! Each function gives the bits of its Blender counterpart (named in its doc), so the order of the
//! operations, the parentheses and the order of the tests are part of the contract: do not simplify.
//! No function here depends on the tree.

/// A point or a vector.
pub(super) type V3 = [f32; 3];

pub(super) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `base + along * t`.
pub(super) fn point_along(base: V3, along: V3, t: f32) -> V3 {
    [base[0] + along[0] * t, base[1] + along[1] * t, base[2] + along[2] * t]
}

/// Squared distance of two points (`len_squared_v3v3`).
pub(super) fn distance_squared(a: V3, b: V3) -> f32 {
    let d = sub(b, a);
    dot(d, d)
}

/// `normalize_v3`: a vector that is too short, or has a NaN, becomes zero.
pub(super) fn normalized(v: V3) -> V3 {
    let squared = dot(v, v);
    if squared > 1.0e-35 {
        let scale = 1.0 / squared.sqrt();
        [v[0] * scale, v[1] * scale, v[2] * scale]
    } else {
        [0.0; 3]
    }
}

/// `normal_tri_v3`.
pub(super) fn triangle_normal([a, b, c]: [V3; 3]) -> V3 {
    let (p, q) = (sub(a, b), sub(b, c));
    normalized([p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]])
}

/// Normal of a polygon with more than three corners: Newell's sum from the closing edge on.
pub(super) fn newell_normal(corners: impl DoubleEndedIterator<Item = V3> + Clone) -> V3 {
    let mut sum = [0.0f32; 3];
    let Some(mut last) = corners.clone().next_back() else { return sum };
    for corner in corners {
        sum[0] += (last[1] - corner[1]) * (last[2] + corner[2]);
        sum[1] += (last[2] - corner[2]) * (last[0] + corner[0]);
        sum[2] += (last[0] - corner[0]) * (last[1] + corner[1]);
        last = corner;
    }
    normalized(sum)
}

/// The two axes on which a polygon is projected before its tessellation: the first two rows of
/// `axis_dominant_v3_to_m3_negate`. The plane is seen from behind, so the polygon turns clockwise.
pub(super) fn flat_axes(normal: V3) -> [V3; 2] {
    let n = [-normal[0], -normal[1], -normal[2]];
    let squared = n[0] * n[0] + n[1] * n[1];
    if squared > f32::EPSILON {
        let scale = 1.0 / squared.sqrt();
        let first = [n[1] * scale, -n[0] * scale, 0.0];
        [first, [-n[2] * first[1], n[2] * first[0], n[0] * first[1] - n[1] * first[0]]]
    } else {
        [[if n[2] < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0], [0.0, 1.0, 0.0]]
    }
}

/// The point of the triangle nearest to `p` (`closest_on_tri_to_point_v3`). Blender 5.3 divides
/// first and then scales, which is the same arithmetic.
pub(super) fn nearest_on_triangle(p: V3, [a, b, c]: [V3; 3]) -> V3 {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let from_a = sub(p, a);
    let (ab_a, ac_a) = (dot(ab, from_a), dot(ac, from_a));
    if ab_a <= 0.0 && ac_a <= 0.0 {
        return a;
    }
    let from_b = sub(p, b);
    let (ab_b, ac_b) = (dot(ab, from_b), dot(ac, from_b));
    if ab_b >= 0.0 && ac_b <= ab_b {
        return b;
    }
    let weight_c = ab_a * ac_b - ab_b * ac_a;
    if weight_c <= 0.0 && ab_a >= 0.0 && ab_b <= 0.0 {
        let length = ab_a - ab_b;
        return if length == 0.0 { a } else { point_along(a, ab, ab_a / length) };
    }
    let from_c = sub(p, c);
    let (ab_c, ac_c) = (dot(ab, from_c), dot(ac, from_c));
    if ac_c >= 0.0 && ab_c <= ac_c {
        return c;
    }
    let weight_b = ab_c * ac_a - ab_a * ac_c;
    if weight_b <= 0.0 && ac_a >= 0.0 && ac_c <= 0.0 {
        let length = ac_a - ac_c;
        return if length == 0.0 { a } else { point_along(a, ac, ac_a / length) };
    }
    let weight_a = ab_b * ac_c - ab_c * ac_b;
    if weight_a <= 0.0 && (ac_b - ab_b) >= 0.0 && (ab_c - ac_c) >= 0.0 {
        let length = (ac_b - ab_b) + (ab_c - ac_c);
        if length == 0.0 {
            return b;
        }
        let (bc, t) = (sub(c, b), (ac_b - ab_b) / length);
        return [bc[0] * t + b[0], bc[1] * t + b[1], bc[2] * t + b[2]];
    }
    let scale = 1.0 / (weight_a + weight_b + weight_c);
    let (v, w) = (weight_b * scale, weight_c * scale);
    let on_ab = point_along(a, ab, v);
    [on_ab[0] + ac[0] * w, on_ab[1] + ac[1] * w, on_ab[2] + ac[2] * w]
}

/// A ray made ready for the watertight triangle test (`isect_ray_tri_watertight_v3`): the space is
/// sheared so that the ray runs along its largest axis.
pub(super) struct ShearedRay {
    origin: V3,
    /// The axes that become x, y and z.
    axes: [usize; 3],
    shear: V3,
}

impl ShearedRay {
    pub(super) fn new(origin: V3, direction: V3) -> Self {
        let [x, y, z] = direction.map(f32::abs);
        let along = if x > y {
            if x > z { 0 } else { 2 }
        } else if y > z {
            1
        } else {
            2
        };
        let (mut across, mut up) = ((along + 1) % 3, (along + 2) % 3);
        if direction[along] < 0.0 {
            // Keeps the turning direction of the triangles.
            std::mem::swap(&mut across, &mut up);
        }
        let inverse = 1.0 / direction[along];
        let shear = [direction[across] * inverse, direction[up] * inverse, inverse];
        Self { origin, axes: [across, up, along], shear }
    }

    /// Distance to the triangle; `f32::MAX` when the ray does not meet it, as in
    /// `bvhtree_ray_tri_intersection`. Both sides of the triangle count.
    pub(super) fn distance(&self, triangle: [V3; 3]) -> f32 {
        let [across, up, along] = self.axes;
        let [shear_x, shear_y, scale] = self.shear;
        let [a, b, c] = triangle.map(|corner| {
            let local = sub(corner, self.origin);
            let depth = local[along];
            [local[across] - shear_x * depth, local[up] - shear_y * depth, depth]
        });
        let u = c[0] * b[1] - c[1] * b[0];
        let v = a[0] * c[1] - a[1] * c[0];
        let w = b[0] * a[1] - b[1] * a[0];
        if (u < 0.0 || v < 0.0 || w < 0.0) && (u > 0.0 || v > 0.0 || w > 0.0) {
            return f32::MAX;
        }
        let det = u + v + w;
        if det == 0.0 || !det.is_finite() {
            return f32::MAX;
        }
        let t = (u * a[2] + v * b[2] + w * c[2]) * scale;
        let behind = if det.is_sign_negative() { -t } else { t };
        if behind < 0.0 {
            return f32::MAX;
        }
        t * (1.0 / det)
    }
}

/// Whether two triangles cross (`isect_tri_tri_v3`). The planes are in float64, the sides of the
/// corners and the ranges on the common line in float32. Coplanar triangles do not cross,
/// nor do ranges that only share an end; a corner on the inside of the other triangle does.
pub(super) fn triangles_cross(a: [V3; 3], b: [V3; 3]) -> bool {
    let plane_a = Plane::of(a);
    let sides_b = b.map(|corner| plane_a.side(corner));
    if sides_b == [0.0; 3] || all_on_one_side(sides_b) {
        return false;
    }
    let plane_b = Plane::of(b);
    let sides_a = a.map(|corner| plane_b.side(corner));
    if all_on_one_side(sides_a) {
        return false;
    }
    let line = cross64(plane_a.normal, plane_b.normal);
    let (min_a, max_a) = range_on_line(line, a, sides_a);
    let (min_b, max_b) = range_on_line(line, b, sides_b);
    max_a > min_b && min_a < max_b
}

struct Plane {
    normal: [f64; 3],
    offset: f64,
}

impl Plane {
    fn of([a, b, c]: [V3; 3]) -> Self {
        let normal = cross64(sub64(a, b), sub64(c, b));
        Self { normal, offset: -dot64(normal, b) }
    }

    fn side(&self, point: V3) -> f32 {
        (dot64(self.normal, point) + self.offset) as f32
    }
}

fn sub64(a: V3, b: V3) -> [f64; 3] {
    [f64::from(a[0]) - f64::from(b[0]), f64::from(a[1]) - f64::from(b[1]), f64::from(a[2]) - f64::from(b[2])]
}

fn dot64(a: [f64; 3], b: V3) -> f64 {
    a[0] * f64::from(b[0]) + a[1] * f64::from(b[1]) + a[2] * f64::from(b[2])
}

fn cross64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Both off the plane (a NaN counts as off) and on the same side of it.
fn same_side(a: f32, b: f32) -> bool {
    a != 0.0 && b != 0.0 && (a < 0.0) == (b < 0.0)
}

fn all_on_one_side(sides: [f32; 3]) -> bool {
    same_side(sides[0], sides[1]) && same_side(sides[0], sides[2])
}

/// The range that a triangle covers on the line where the two planes meet.
fn range_on_line(line: [f64; 3], triangle: [V3; 3], sides: [f32; 3]) -> (f32, f32) {
    // The corner in the middle is the one alone on its side of the other plane.
    let [first, alone, last] = if same_side(sides[0], sides[1]) {
        [1, 2, 0]
    } else if same_side(sides[1], sides[2]) {
        [2, 0, 1]
    } else {
        [0, 1, 2]
    };
    let at_alone = dot64(line, triangle[alone]);
    let side = sides[alone];
    if side == 0.0 {
        return (at_alone as f32, at_alone as f32);
    }
    let at_first = dot64(line, triangle[first]);
    let at_last = dot64(line, triangle[last]);
    let offset_first = f64::from(side / (side - sides[first])) * (at_first - at_alone);
    let offset_last = f64::from(side / (side - sides[last])) * (at_last - at_alone);
    let (low, high) =
        if offset_first > offset_last { (offset_last, offset_first) } else { (offset_first, offset_last) };
    ((at_alone + low) as f32, (at_alone + high) as f32)
}
