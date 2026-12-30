//! The arithmetic of Python in Blender, with the same rounding: `mathutils` (float32 values,
//! float64 dot products), `numpy` as Blender builds it (float64, plain loops, no BLAS and no
//! fused multiply-add; checked in 5.1 and 5.3), and `**` and `sum()` of Python itself.
//!
//! [`V3`] is a `Vector`, [`P3`] a numpy row, [`M3`] a numpy 3x3 matrix by rows. [`Place`] is the
//! world matrix of an object with what the pass derives from it. Do not reorder an addition.

use crate::blender_matrix::Mat4;
pub(super) use crate::custom_normals::vector_normalized as normalized;

pub(crate) type V3 = [f32; 3];
pub(crate) type P3 = [f64; 3];
pub(crate) type M3 = [[f64; 3]; 3];

pub(crate) fn wide(v: V3) -> P3 {
    v.map(f64::from)
}

/// `Vector(row)`.
pub(crate) fn narrow(v: P3) -> V3 {
    v.map(|c| c as f32)
}

pub(super) fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] + b[i])
}

pub(super) fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// `vector * number`: the number is rounded to a float first.
pub(super) fn scale(a: V3, by: f64) -> V3 {
    let by = by as f32;
    a.map(|c| c * by)
}

pub(super) fn negated(a: V3) -> V3 {
    a.map(|c| -c)
}

/// `Vector.dot`: float products, summed as doubles from the last one to the first.
pub(super) fn dot(a: V3, b: V3) -> f64 {
    (0..3).rev().fold(0.0, |sum, i| sum + f64::from(a[i] * b[i]))
}

/// `Vector.length`.
pub(super) fn length(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// `Vector.cross`.
pub(super) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `Vector.orthogonal`.
pub(super) fn orthogonal(v: V3) -> V3 {
    let [x, y, z] = v.map(f32::abs);
    if x > y && x > z {
        [-v[1] - v[2], v[0], v[0]]
    } else if x <= y && y > z {
        [v[1], -v[0] - v[2], v[1]]
    } else {
        [v[2], v[2], -v[0] - v[1]]
    }
}

/// `a.lerp(b, part)`.
pub(super) fn lerp(a: V3, b: V3, part: f64) -> V3 {
    let t = 1.0 - part as f32;
    let s = 1.0 - t;
    std::array::from_fn(|i| s * b[i] + t * a[i])
}

/// `a * weights[0] + b * weights[1] + c * weights[2]`.
pub(super) fn mix([a, b, c]: [V3; 3], weights: P3) -> V3 {
    add(add(scale(a, weights[0]), scale(b, weights[1])), scale(c, weights[2]))
}

/// The largest component without its sign, as a double.
pub(super) fn largest(v: V3) -> f64 {
    v.into_iter().fold(0.0, |most, c| most.max(f64::from(c.abs())))
}

/// `matrix @ matrix`.
pub(crate) fn matrix_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    b.map(|column| std::array::from_fn(|row| (0..4).fold(0.0f64, |sum, i| sum + f64::from(a[i][row] * column[i])) as f32))
}

/// `matrix @ point`.
pub(crate) fn transform(m: &Mat4, p: V3) -> V3 {
    let p = [p[0], p[1], p[2], 1.0];
    std::array::from_fn(|row| (0..4).fold(0.0f64, |sum, i| sum + f64::from(m[i][row] * p[i])) as f32)
}

fn determinant2(a: f32, b: f32, c: f32, d: f32) -> f32 {
    a * d - b * c
}

fn determinant3([a, b, c]: [V3; 3]) -> f32 {
    a[0] * determinant2(b[1], b[2], c[1], c[2]) - b[0] * determinant2(a[1], a[2], c[1], c[2])
        + c[0] * determinant2(a[1], a[2], b[1], b[2])
}

/// `Matrix.inverted()`: the adjugate divided by the determinant; not the inverse of
/// `blender_matrix`, which rounds otherwise. `None` for a singular matrix (an exception in Python).
pub(crate) fn matrix_inverse(m: &Mat4) -> Option<Mat4> {
    // The 3x3 determinant without column `column` and component `row`, by components.
    let minor = |column: usize, row: usize| {
        let columns: Vec<usize> = (0..4).filter(|&c| c != column).collect();
        let rows: Vec<usize> = (0..4).filter(|&r| r != row).collect();
        determinant3(std::array::from_fn(|i| std::array::from_fn(|k| m[columns[k]][rows[i]])))
    };
    let determinant = m[0][0] * minor(0, 0) - m[0][1] * minor(0, 1) + m[0][2] * minor(0, 2) - m[0][3] * minor(0, 3);
    if determinant == 0.0 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|k| {
            let minor = minor(k, i);
            (if (i + k) % 2 == 0 { minor } else { -minor }) / determinant
        })
    }))
}

/// `matrix.to_3x3().inverted_safe().transposed()`, by columns.
fn normal_matrix(m: &Mat4) -> [V3; 3] {
    let mut m: [V3; 3] = std::array::from_fn(|i| std::array::from_fn(|k| m[i][k]));
    // The arguments of `determinant_m3` are the rows.
    let by_rows = |m: &[V3; 3]| determinant3(std::array::from_fn(|i| std::array::from_fn(|k| m[k][i])));
    let mut determinant = by_rows(&m);
    if determinant == 0.0 {
        for (i, column) in m.iter_mut().enumerate() {
            column[i] += 1e-8;
        }
        determinant = determinant3(m);
        if determinant == 0.0 {
            (m, determinant) = ([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 1.0);
        }
    }
    let [[m00, m01, m02], [m10, m11, m12], [m20, m21, m22]] = m;
    let adjugate = [
        [m11 * m22 - m12 * m21, -m01 * m22 + m02 * m21, m01 * m12 - m02 * m11],
        [-m10 * m22 + m12 * m20, m00 * m22 - m02 * m20, -m00 * m12 + m02 * m10],
        [m10 * m21 - m11 * m20, -m00 * m21 + m01 * m20, m00 * m11 - m01 * m10],
    ];
    std::array::from_fn(|i| std::array::from_fn(|k| adjugate[k][i] / determinant))
}

/// `np.dot` of two rows, a sum of products over the last axis.
pub(crate) fn np_dot(a: P3, b: P3) -> f64 {
    0.0 + a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `np.linalg.norm`.
pub(crate) fn np_norm(a: P3) -> f64 {
    np_dot(a, a).sqrt()
}

pub(crate) fn np_sub(a: P3, b: P3) -> P3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// `np.cross`.
pub(crate) fn np_cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `sum()` of a numpy array: by pairs, not from left to right.
pub(crate) fn np_sum(values: &[f64]) -> f64 {
    fn pairwise(values: &[f64]) -> f64 {
        if values.len() < 8 {
            return values.iter().fold(0.0, |sum, value| sum + value);
        }
        if values.len() > 128 {
            let half = values.len() / 2;
            let (first, second) = values.split_at(half - half % 8);
            return pairwise(first) + pairwise(second);
        }
        let (rows, rest) = values.as_chunks::<8>();
        let r = rows[1..].iter().fold(rows[0], |sums, row| std::array::from_fn(|i| sums[i] + row[i]));
        let sum = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        rest.iter().fold(sum, |sum, value| sum + value)
    }
    0.0 + pairwise(values)
}

/// `max(abs(s) for s in matrix.to_scale())`: the largest scale of the three axes.
pub fn largest_scale(matrix: &Mat4) -> f64 {
    matrix[..3].iter().fold(0.0f64, |most, &[x, y, z, _]| {
        let square = x * x + y * y + z * z;
        most.max(f64::from(if square > 1.0e-35 { square.sqrt() } else { 0.0 }))
    })
}

/// `row @ matrix`, also for a matrix of three rows and `N` columns.
pub(crate) fn row_times<const N: usize>(row: P3, m: &[[f64; N]; 3]) -> [f64; N] {
    std::array::from_fn(|k| 0.0 + row[0] * m[0][k] + row[1] * m[1][k] + row[2] * m[2][k])
}

/// LAPACK's `dgetf2`: the factors in one matrix, the source row of each row, and whether the
/// determinant is negative.
fn factors<const N: usize>(m: &[[f64; N]; N]) -> ([[f64; N]; N], [usize; N], bool) {
    let (mut a, mut rows, mut negative) = (*m, std::array::from_fn(|row| row), false);
    for j in 0..N {
        let pivot = (j + 1..N).fold(j, |best, i| if a[i][j].abs() > a[best][j].abs() { i } else { best });
        a.swap(j, pivot);
        rows.swap(j, pivot);
        negative ^= (pivot != j) ^ (a[j][j] < 0.0);
        let factor = 1.0 / a[j][j];
        for i in j + 1..N {
            a[i][j] *= factor;
            for k in j + 1..N {
                a[i][k] -= a[i][j] * a[j][k];
            }
        }
    }
    (a, rows, negative)
}

/// `np.linalg.inv`.
pub(crate) fn np_inverse<const N: usize>(m: &[[f64; N]; N]) -> [[f64; N]; N] {
    let (a, rows, _) = factors(m);
    let mut out: [[f64; N]; N] = rows.map(|row| std::array::from_fn(|column| f64::from(u8::from(row == column))));
    for column in 0..N {
        for k in 0..N {
            for i in k + 1..N {
                out[i][column] -= out[k][column] * a[i][k];
            }
        }
        for k in (0..N).rev() {
            out[k][column] /= a[k][k];
            for i in 0..k {
                out[i][column] -= out[k][column] * a[i][k];
            }
        }
    }
    out
}

/// `a ** b`: the `pow` of the C library, which is not always `a * a` or the square root. The
/// exponent is hidden from the compiler, which would put those in its place.
pub(super) fn power(a: f64, b: f64) -> f64 {
    a.powf(std::hint::black_box(b))
}

/// `sum()` of floats: compensated since Python 3.12.
pub(crate) fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut rest) = (0.0f64, 0.0f64);
    for value in values {
        let next = total + value;
        rest += if total.abs() >= value.abs() { (total - next) + value } else { (value - next) + total };
        total = next;
    }
    if rest != 0.0 && rest.is_finite() { total + rest } else { total }
}

/// The world matrix of an object.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub(super) matrix: Mat4,
    /// The rotation and scale of the matrix as numpy rows.
    axes: M3,
    /// `np.linalg.inv` of them: turns a row of normals to the world.
    normal_axes: M3,
    /// As `normal_axes`, but as `mathutils` computes it, by columns.
    normal_matrix: [V3; 3],
    /// Whether the object is placed with a mirror.
    pub(super) is_mirrored: bool,
    /// The largest scale of the three axes (`to_scale`).
    pub(super) scale: f64,
}

impl Place {
    pub(super) fn new(matrix: &Mat4) -> Self {
        let axes: M3 = std::array::from_fn(|row| std::array::from_fn(|column| f64::from(matrix[column][row])));
        Self {
            matrix: *matrix,
            axes,
            normal_axes: np_inverse(&axes),
            normal_matrix: normal_matrix(matrix),
            is_mirrored: factors(&axes).2,
            scale: largest_scale(matrix),
        }
    }

    /// `co @ matrix[:3, :3].T + matrix[:3, 3]`.
    pub(super) fn point(&self, p: P3) -> P3 {
        std::array::from_fn(|row| np_dot(p, self.axes[row]) + f64::from(self.matrix[3][row]))
    }

    /// A normal in the world by numpy, not of unit length.
    pub(super) fn normal(&self, n: P3) -> P3 {
        row_times(n, &self.normal_axes)
    }

    /// The unit world normal by `mathutils`.
    pub(super) fn unit_normal(&self, n: V3) -> V3 {
        normalized(std::array::from_fn(|row| {
            (0..3).fold(0.0f64, |sum, i| sum + f64::from(self.normal_matrix[i][row] * n[i])) as f32
        }))
    }
}
