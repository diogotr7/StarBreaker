//! The location, rotation and size of an object from its matrix, as Blender's
//! `Object.matrix_local` stores them: [`ObjectFrame::from_matrix`].
//!
//! Blender keeps an XYZ Euler rotation in single precision. Two sets of angles give one
//! rotation, but their rounding differs, so the choice here is Blender's
//! (`mat4_to_loc_rot_size`, `mat3_normalized_to_eul`). Blender also takes the rotation through a
//! quaternion (`BKE_object_mat3_to_rot`), so a quarter turn is not the nearest number to it.

use std::f64::consts::SQRT_2;

use glam::{DMat3, DMat4, DVec3, Mat3, Quat, Vec3};

/// Up to this the Y rotation is a quarter turn, and X and Z turn about one axis (`EULER_HYPOT_EPSILON`).
/// With a smaller limit the angles of X and Z are rounding errors, and the object turns by degrees.
const QUARTER_TURN_LIMIT: f32 = 0.0000375;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ObjectFrame {
    pub(super) location: [f32; 3],
    /// XYZ Euler angles, in radians.
    pub(super) rotation: [f32; 3],
    pub(super) scale: [f32; 3],
}

impl ObjectFrame {
    pub(super) fn from_matrix(matrix: DMat4) -> Self {
        // Blender multiplies with the inverse of the identity: a negative zero becomes zero.
        let column = |index: usize| matrix.col(index).truncate().as_vec3() + Vec3::ZERO;
        let mut axes = Mat3::from_cols(column(0), column(1), column(2));
        let mut scale = Vec3::new(axes.x_axis.length(), axes.y_axis.length(), axes.z_axis.length());
        // Not a division: the last bit differs.
        axes = Mat3::from_cols(axes.x_axis * scale.x.recip(), axes.y_axis * scale.y.recip(), axes.z_axis * scale.z.recip());
        if axes.determinant() < 0.0 {
            axes = -axes;
            scale = -scale;
        }
        Self { location: column(3).to_array(), rotation: euler(through_quaternion(axes)), scale: scale.to_array() }
    }
}

/// Blender makes the quaternion in single precision and the matrix from it in double precision
/// (`quat_to_mat3`). `DMat3::from_quat` doubles the products and has no root of two: another last bit.
fn through_quaternion(axes: Mat3) -> Mat3 {
    let [x, y, z, w] = quaternion(axes).to_array().map(|part| SQRT_2 * f64::from(part));
    DMat3::from_cols(
        DVec3::new(1.0 - y * y - z * z, w * z + x * y, -(w * y) + x * z),
        DVec3::new(-(w * z) + x * y, 1.0 - x * x - z * z, w * x + y * z),
        DVec3::new(w * y + x * z, -(w * x) + y * z, 1.0 - x * x - y * y),
    )
    .as_mat3()
}

/// `mat3_normalized_to_quat_fast`. `Quat::from_mat3` is the same rotation with another last bit.
pub(super) fn quaternion(axes: Mat3) -> Quat {
    let [x, y, z] = [axes.x_axis, axes.y_axis, axes.z_axis];
    // `trace` is four times the square of the largest part. The sign makes W positive.
    let parts = |trace: f32, negative: bool| {
        let size = if negative { -2.0 * trace.sqrt() } else { 2.0 * trace.sqrt() };
        (0.25 * size, size.recip())
    };
    if z.z < 0.0 && x.x > y.y {
        let (largest, s) = parts(1.0 + x.x - y.y - z.z, y.z < z.y);
        Quat::from_xyzw(largest, (x.y + y.x) * s, (z.x + x.z) * s, (y.z - z.y) * s)
    } else if z.z < 0.0 {
        let (largest, s) = parts(1.0 - x.x + y.y - z.z, z.x < x.z);
        Quat::from_xyzw((x.y + y.x) * s, largest, (y.z + z.y) * s, (z.x - x.z) * s)
    } else if x.x < -y.y {
        let (largest, s) = parts(1.0 - x.x - y.y + z.z, x.y < y.x);
        Quat::from_xyzw((z.x + x.z) * s, (y.z + z.y) * s, largest, (x.y - y.x) * s)
    } else {
        let (largest, s) = parts(1.0 + x.x + y.y + z.z, false);
        Quat::from_xyzw((y.z - z.y) * s, (z.x - x.z) * s, (x.y - y.x) * s, largest)
    }
}

/// The nearest `f32` to the angle. `f32::atan2` calls the C library of the system, and the last bit of
/// its answer differs between them (glibc 2.35 and 2.43), so an export would depend on the PC.
fn atan2(y: f32, x: f32) -> f32 {
    f64::from(y).atan2(f64::from(x)) as f32
}

/// `mat3_normalized_to_eul`.
pub(super) fn euler(axes: Mat3) -> [f32; 3] {
    let [x, y, z] = [axes.x_axis, axes.y_axis, axes.z_axis];
    let cos_y = x.x.hypot(x.y);
    if cos_y <= QUARTER_TURN_LIMIT {
        return [atan2(-z.y, y.y), atan2(-x.z, cos_y), 0.0];
    }
    let first = [atan2(y.z, z.z), atan2(-x.z, cos_y), atan2(x.y, x.x)];
    let second = [atan2(-y.z, -z.z), atan2(-x.z, -cos_y), atan2(-x.y, -x.x)];
    let size = |angles: [f32; 3]| angles.into_iter().map(f32::abs).sum::<f32>();
    if size(first) > size(second) { second } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI};

    /// The matrix of the frame, as Blender makes it (`Rz * Ry * Rx`).
    fn matrix(frame: &ObjectFrame) -> DMat4 {
        let [x, y, z] = frame.rotation.map(f64::from);
        let turn = DMat3::from_rotation_z(z) * DMat3::from_rotation_y(y) * DMat3::from_rotation_x(x);
        let size = DMat3::from_diagonal(DVec3::from(frame.scale.map(f64::from)));
        DMat4::from_translation(frame.location.map(f64::from).into()) * DMat4::from_mat3(turn * size)
    }

    #[test]
    fn the_frame_gives_the_matrix_back() {
        for (turn, scale) in [
            (DMat3::from_rotation_x(FRAC_PI_2), [1.5, 4.5, 1.1]),
            (DMat3::from_rotation_y(FRAC_PI_2), [1.0, 2.0, 3.0]),
            (DMat3::from_rotation_z(2.5) * DMat3::from_rotation_y(-0.75) * DMat3::from_rotation_x(3.0), [0.5, 1.0, 2.0]),
            (DMat3::from_rotation_z(0.5), [-1.0, 1.0, 1.0]),
        ] {
            let wanted = DMat4::from_translation(DVec3::new(1.0, -2.0, 3.0)) * DMat4::from_mat3(turn * DMat3::from_diagonal(scale.into()));
            let made = matrix(&ObjectFrame::from_matrix(wanted));
            assert!(made.abs_diff_eq(wanted, 1e-6), "{made} is not {wanted}");
        }
    }

    /// The angles that Blender 5.1 gives the radar card of the Origin 125a (`T * Rz(180) * Rx(-105)`)
    /// and a fog volume with no rotation of its own under the scene axes.
    #[test]
    fn of_two_sets_of_angles_it_takes_the_one_of_blender() {
        let card = DMat4::from_mat3(DMat3::from_rotation_z(PI) * DMat3::from_rotation_x((-105.0f64).to_radians()));
        let [x, y, z] = ObjectFrame::from_matrix(card).rotation;
        assert!((x - 1.308_996_8).abs() < 1e-6 && (y + std::f32::consts::PI).abs() < 1e-6 && z.abs() < 1e-6, "{x} {y} {z}");
        let [x, y, z] = ObjectFrame::from_matrix(DMat4::from_rotation_x(FRAC_PI_2)).rotation;
        assert!((x - std::f32::consts::FRAC_PI_2).abs() < 1e-6 && y == 0.0 && z == 0.0, "{x} {y} {z}");
    }

    /// Rows of Blender 5.1.2: a matrix by rows, and the angles and the size that `Object.matrix_local` stores for it.
    /// The numbers are equal to the last bit: a quarter turn times a large size shows an error of one bit.
    /// The last rows are just off a quarter turn of Y, on both sides of the limit.
    #[test]
    fn the_angles_have_the_bits_of_blender() {
        let rows: Vec<([f64; 9], [f32; 3], [f32; 3])> =
            serde_json::from_str(include_str!("../../../tests/fixtures/blender_object_angles.json")).unwrap();
        let mut wrong = Vec::new();
        for (matrix, rotation, scale) in &rows {
            let made = ObjectFrame::from_matrix(DMat4::from_mat3(DMat3::from_cols_array(matrix).transpose()));
            if made.rotation != *rotation || made.scale != *scale {
                wrong.push(format!("{matrix:?}\n  {:?} {:?}\n  {rotation:?} {scale:?}", made.rotation, made.scale));
            }
        }
        assert!(wrong.is_empty(), "{} of {} rows:\n{}", wrong.len(), rows.len(), wrong.join("\n"));
    }
}
