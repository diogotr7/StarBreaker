//! Blender's matrix arithmetic, bit-exact with 5.1 and 5.3 on x86-64.
//!
//! A matrix has Blender's layout: `m[i]` is column `i` in math notation, so `m[3]` is the
//! translation (`Matrix` in Python is the transpose). [`mul`] is `mul_m4_m4m4` with its SSE order
//! of additions, [`inverse`] is `invert_m4_m4` (Eigen's 4x4 inverse for SSE), [`inverse_safe`] is
//! `invert_m4_m4_safe`, [`transform_point`] is `mul_v3_m4v3`, and [`from_transform`] is
//! `BKE_object_to_mat4` from its [`Transform`].
//!
//! Do not reorder or merge an addition here: the result then differs in its last bits.

/// 4x4 matrix in Blender's layout (`m[i]` = column `i`).
pub type Mat4 = [[f32; 4]; 4];
type Mat3 = [[f32; 3]; 3];
type V4 = [f32; 4];

pub const IDENTITY: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn zip(a: V4, b: V4, f: impl Fn(f32, f32) -> f32) -> V4 {
    std::array::from_fn(|i| f(a[i], b[i]))
}

fn add4(a: V4, b: V4) -> V4 {
    zip(a, b, |a, b| a + b)
}

fn sub4(a: V4, b: V4) -> V4 {
    zip(a, b, |a, b| a - b)
}

fn mul4(a: V4, b: V4) -> V4 {
    zip(a, b, |a, b| a * b)
}

/// `a · b`.
pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    b.map(|b| {
        let p: [V4; 4] = std::array::from_fn(|k| a[k].map(|a| b[k] * a));
        add4(add4(p[0], p[1]), add4(p[2], p[3]))
    })
}

/// `m · point`, with the translation.
pub fn transform_point(m: &Mat4, point: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = point;
    std::array::from_fn(|i| x * m[0][i] + y * m[1][i] + m[2][i] * z + m[3][i])
}

/// Eigen's `determinant()` of a 4x4 matrix. [`inverse`] uses it only to find a singular matrix.
fn determinant(m: &Mat4) -> f32 {
    let det2 = |i: usize, j: usize| m[0][i] * m[1][j] - m[0][j] * m[1][i];
    let det3 = |i: usize, a: f32, j: usize, b: f32, k: usize, c: f32| m[2][i] * a + (-m[2][j] * b + m[2][k] * c);
    let (d01, d02, d03) = (det2(0, 1), det2(0, 2), det2(0, 3));
    let (d12, d13, d23) = (det2(1, 2), det2(1, 3), det2(2, 3));
    let d0 = det3(1, d23, 2, d13, 3, d12);
    let d1 = det3(0, d23, 2, d03, 3, d02);
    let d2 = det3(0, d13, 1, d03, 3, d01);
    let d3 = det3(0, d12, 1, d02, 2, d01);
    (-m[3][0] * d0 + m[3][1] * d1) + (-m[3][2] * d2 + m[3][3] * d3)
}

/// The inverse of `m`, or `None` for a singular matrix (Blender then gives zeros).
pub fn inverse(m: &Mat4) -> Option<Mat4> {
    if !(determinant(m).abs() > 0.0) {
        return None;
    }
    // Lanes i, j of `p`, then lanes k, l of `q` (`_mm_shuffle_ps`).
    let pick = |p: V4, q: V4, [i, j, k, l]: [usize; 4]| [p[i], p[j], q[k], q[l]];
    let own = |p: V4, lanes: [usize; 4]| pick(p, p, lanes);
    let low = |p: V4, q: V4| pick(p, q, [0, 1, 0, 1]);
    let high = |p: V4, q: V4| pick(p, q, [2, 3, 2, 3]);
    // The four 2x2 blocks of the matrix.
    let (a, b, c, d) = (low(m[0], m[1]), high(m[0], m[1]), low(m[2], m[3]), high(m[2], m[3]));
    // The adjugate of `p` times `q`.
    let adjugate_mul = |p: V4, q: V4| {
        sub4(mul4(own(p, [3, 3, 0, 0]), q), mul4(own(p, [1, 1, 2, 2]), own(q, [2, 3, 0, 1])))
    };
    let (ab, dc) = (adjugate_mul(a, b), adjugate_mul(d, c));
    let det2 = |p: V4| p[3] * p[0] - p[1] * p[2];
    let (det_a, det_b, det_c, det_d) = (det2(a), det2(b), det2(c), det2(d));
    let trace = mul4(own(dc, [0, 2, 1, 3]), ab);
    let trace = (trace[0] + trace[2]) + (trace[1] + trace[3]);
    let factor = 1.0 / ((det_a * det_d + det_b * det_c) - trace);
    let factor = [factor, -factor, -factor, factor];

    let scaled = |p: V4, s: f32| p.map(|p| p * s);
    // p·|s| − q·r, and p·|s| − q·(adjugate of r).
    let block = |p: V4, s: f32, q: V4, r: V4| {
        let product = add4(mul4(own(q, [0, 0, 2, 2]), low(r, r)), mul4(own(q, [1, 1, 3, 3]), high(r, r)));
        mul4(sub4(scaled(p, s), product), factor)
    };
    let block_adjugate = |p: V4, s: f32, q: V4, r: V4| {
        let product = sub4(mul4(q, own(r, [3, 0, 3, 0])), mul4(own(q, [1, 0, 3, 2]), own(r, [2, 1, 2, 1])));
        mul4(sub4(scaled(p, s), product), factor)
    };
    let inverse_a = block(a, det_d, b, dc);
    let inverse_d = block(d, det_a, c, ab);
    let inverse_b = block_adjugate(c, det_b, d, ab);
    let inverse_c = block_adjugate(b, det_c, a, dc);
    Some([
        pick(inverse_a, inverse_b, [3, 1, 3, 1]),
        pick(inverse_a, inverse_b, [2, 0, 2, 0]),
        pick(inverse_c, inverse_d, [3, 1, 3, 1]),
        pick(inverse_c, inverse_d, [2, 0, 2, 0]),
    ])
}

/// The inverse, or zeros for a singular matrix, as Blender's `invert_m4_m4` leaves it.
pub fn inverse_or_zero(m: &Mat4) -> Mat4 {
    inverse(m).unwrap_or([[0.0; 4]; 4])
}

/// The inverse of `m`; a singular matrix is moved a little first, as Blender does.
pub fn inverse_safe(m: &Mat4) -> Mat4 {
    inverse(m).unwrap_or_else(|| {
        let mut moved = *m;
        for (i, column) in moved.iter_mut().enumerate().take(3) {
            column[i] += 1e-8;
        }
        inverse(&moved).unwrap_or(IDENTITY)
    })
}

/// `a · b` (`mul_m3_m3m3`).
fn mul3(a: &Mat3, b: &Mat3) -> Mat3 {
    b.map(|b| std::array::from_fn(|i| b[0] * a[0][i] + b[1] * a[1][i] + b[2] * a[2][i]))
}

/// `normalize_qt`, then `quat_to_mat3`. `q` is `[w, x, y, z]`.
fn quaternion_matrix(q: [f32; 4]) -> Mat3 {
    let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let q = if length != 0.0 { q.map(|c| c * (1.0 / length)) } else { [0.0, 1.0, 0.0, 0.0] };
    let [w, x, y, z] = q.map(|c| std::f64::consts::SQRT_2 * f64::from(c));
    let (wx, wy, wz) = (w * x, w * y, w * z);
    let (xx, xy, xz) = (x * x, x * y, x * z);
    let (yy, yz, zz) = (y * y, y * z, z * z);
    [
        [1.0 - yy - zz, wz + xy, -wy + xz],
        [-wz + xy, 1.0 - xx - zz, wx + yz],
        [wy + xz, -wx + yz, 1.0 - xx - yy],
    ]
    .map(|column| column.map(|v| v as f32))
}

/// `eulO_to_mat3` for the order XYZ.
fn euler_matrix(angles: [f32; 3]) -> Mat3 {
    let [(si, ci), (sj, cj), (sh, ch)] = angles.map(|a| f64::from(a).sin_cos());
    let (cc, cs, sc, ss) = (ci * ch, ci * sh, si * ch, si * sh);
    [[cj * ch, cj * sh, -sj], [sj * sc - cs, sj * ss + cc, cj * si], [sj * cc + ss, sj * cs - sc, cj * ci]]
        .map(|column| column.map(|v| v as f32))
}

/// The rotation of an object, with its delta rotation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rotation {
    /// `[w, x, y, z]`; the length need not be 1.
    Quaternion { rotation: [f32; 4], delta: [f32; 4] },
    /// Radians, order XYZ.
    Euler { rotation: [f32; 3], delta: [f32; 3] },
}

/// The transform fields of an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub location: [f32; 3],
    pub delta_location: [f32; 3],
    pub rotation: Rotation,
    pub scale: [f32; 3],
    pub delta_scale: [f32; 3],
}

/// The matrix of an object without its parent (`Object.matrix_basis` with the deltas).
pub fn from_transform(t: &Transform) -> Mat4 {
    let rotation = match t.rotation {
        Rotation::Quaternion { rotation, delta } => mul3(&quaternion_matrix(delta), &quaternion_matrix(rotation)),
        Rotation::Euler { rotation, delta } => mul3(&euler_matrix(delta), &euler_matrix(rotation)),
    };
    let mut scale = [[0.0; 3]; 3];
    for (i, column) in scale.iter_mut().enumerate() {
        column[i] = t.scale[i] * t.delta_scale[i];
    }
    affine(&mul3(&rotation, &scale), std::array::from_fn(|i| t.location[i] + t.delta_location[i]))
}

/// The 4x4 matrix with these axes and this translation.
pub(crate) fn affine(axes: &[[f32; 3]; 3], translation: [f32; 3]) -> Mat4 {
    let column = |v: [f32; 3], w: f32| [v[0], v[1], v[2], w];
    [column(axes[0], 0.0), column(axes[1], 0.0), column(axes[2], 0.0), column(translation, 1.0)]
}
