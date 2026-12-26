//! Matrices in single precision with the last bits that Blender gives them: [`Matrix`], and
//! [`Placements`], the world matrix of an object of `scene.blend`.
//!
//! The probe and fog materials hold frames relative to each other. An angle near a quarter turn
//! changes with the last bit, so each step is the one of Blender (`BKE_object_to_mat4`,
//! `mul_m4_m4m4`) or of its Python module `mathutils`.

use std::collections::HashMap;
use std::f64::consts::SQRT_2;

use glam::{Mat3, Vec3};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{f32_at, i16_at, ptr_at};

use super::object_frame::euler;

/// The rows of a 4 by 4 matrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Matrix(pub(super) [[f32; 4]; 4]);

impl Matrix {
    pub(super) const IDENTITY: Self = Self::diagonal([1.0; 3]);

    pub(super) const fn diagonal([x, y, z]: [f32; 3]) -> Self {
        Self([[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0], [0.0, 0.0, 0.0, 1.0]])
    }

    /// `rotation`: W, X, Y, Z (`normalize_qt`, `quat_to_mat3`).
    pub(super) fn from_parts(location: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> Self {
        let length = rotation.iter().map(|part| part * part).fold(0.0, |sum: f32, part| sum + part).sqrt();
        let [w, x, y, z] = if length == 0.0 { [1.0, 0.0, 0.0, 0.0] } else { rotation.map(|part| part * length.recip()) };
        let [w, x, y, z] = [w, x, y, z].map(|part| SQRT_2 * f64::from(part));
        let axes = [
            [1.0 - y * y - z * z, -w * z + x * y, w * y + x * z],
            [w * z + x * y, 1.0 - x * x - z * z, -w * x + y * z],
            [-w * y + x * z, w * x + y * z, 1.0 - x * x - y * y],
        ];
        let mut rows = Self::IDENTITY.0;
        for (row, (axes, location)) in rows.iter_mut().zip(axes.into_iter().zip(location)) {
            for ((cell, axis), scale) in row.iter_mut().zip(axes).zip(scale) {
                *cell = axis as f32 * scale;
            }
            row[3] = location;
        }
        Self(rows)
    }

    /// `self @ other` of `mathutils`.
    pub(super) fn times(&self, other: &Self) -> Self {
        self.product(other, |parts| parts.map(f64::from).iter().sum::<f64>() as f32)
    }

    /// `mul_m4_m4m4`.
    fn times_in_blender(&self, other: &Self) -> Self {
        self.product(other, |[a, b, c, d]| (a + b) + (c + d))
    }

    fn product(&self, other: &Self, sum: impl Fn([f32; 4]) -> f32) -> Self {
        let cell = |row: usize, column: usize| sum(std::array::from_fn(|step| self.0[row][step] * other.0[step][column]));
        Self(std::array::from_fn(|row| std::array::from_fn(|column| cell(row, column))))
    }

    /// `self @ point` of `mathutils`.
    pub(super) fn point(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let point = [x, y, z, 1.0];
        std::array::from_fn(|row| (0..4).map(|step| f64::from(self.0[row][step] * point[step])).sum::<f64>() as f32)
    }

    /// `inverted()` of `mathutils` (`determinant_m4`, `adjoint_m4_m4`). `None`: it has no inverse.
    pub(super) fn inverse(&self) -> Option<Self> {
        // The names of Blender: a letter for each row, a number for each column.
        let [a, b, c, d] = self.0;
        let det3 = |x: [f32; 4], y: [f32; 4], z: [f32; 4], [i, j, k]: [usize; 3]| {
            let det2 = |p: f32, q: f32, r: f32, s: f32| p * s - q * r;
            x[i] * det2(y[j], y[k], z[j], z[k]) - y[i] * det2(x[j], x[k], z[j], z[k]) + z[i] * det2(x[j], x[k], y[j], y[k])
        };
        const REST: [[usize; 3]; 4] = [[1, 2, 3], [0, 2, 3], [0, 1, 3], [0, 1, 2]];
        // The cofactors of row `a`, `b`, `c` and `d`.
        let cofactors = [(b, c, d), (a, c, d), (a, b, d), (a, b, c)].map(|(x, y, z)| REST.map(|columns| det3(x, y, z, columns)));
        let determinant = a[0] * det3(b, c, d, REST[0]) - b[0] * det3(a, c, d, REST[0]) + c[0] * det3(a, b, d, REST[0]) - d[0] * det3(a, b, c, REST[0]);
        let sign = |row: usize, column: usize| if (row + column).is_multiple_of(2) { 1.0 } else { -1.0 };
        (determinant != 0.0)
            .then(|| Self(std::array::from_fn(|row| std::array::from_fn(|column| sign(row, column) * cofactors[column][row] / determinant))))
    }

    pub(super) fn location(&self) -> [f32; 3] {
        [0, 1, 2].map(|row| self.0[row][3])
    }

    /// `to_euler("XYZ")` of `mathutils`.
    pub(super) fn rotation(&self) -> [f32; 3] {
        let axis = |column: usize| {
            let axis = Vec3::from([0, 1, 2].map(|row| self.0[row][column]));
            axis * axis.length().recip()
        };
        euler(Mat3::from_cols(axis(0), axis(1), axis(2)))
    }

    pub(super) fn rows3(&self) -> [[f32; 3]; 3] {
        [0, 1, 2].map(|row| [0, 1, 2].map(|column| self.0[row][column]))
    }
}

/// The parent and the own frame of the objects of a file. A Copy Transforms constraint to a bone
/// (`scene_rigs.rs`) keeps an object in its own frame while the rig is at rest.
#[derive(Default)]
pub(super) struct Placements(HashMap<u64, Placement>);

struct Placement {
    parent: u64,
    /// `None`: the object is on a bone, whose place only the rig has.
    frame: Option<Matrix>,
}

impl Placements {
    /// `objects`: the address and the `Object` of each one. They have a quaternion rotation and no
    /// inverse of the parent.
    pub(super) fn new<'a>(objects: impl IntoIterator<Item = (u64, &'a [u8])>) -> Self {
        let field = |name: &str| layout("Object").offset(name);
        let [parent, parent_type, location, rotation, scale] = ["parent", "partype", "loc", "quat", "size"].map(field);
        let read = |(ptr, data): (u64, &[u8])| {
            let floats = |at: usize| std::array::from_fn(|index| f32_at(data, at + 4 * index));
            let on_bone = i16_at(data, parent_type) != 0;
            let frame = (!on_bone).then(|| Matrix::from_parts(floats(location), std::array::from_fn(|index| f32_at(data, rotation + 4 * index)), floats(scale)));
            (ptr, Placement { parent: ptr_at(data, parent), frame })
        };
        Self(objects.into_iter().map(read).collect())
    }

    /// `None`: the exporter does not know where the object is.
    pub(super) fn world(&self, object: u64) -> Option<Matrix> {
        let placement = self.0.get(&object)?;
        let frame = placement.frame?;
        if placement.parent == 0 { Some(frame) } else { Some(self.world(placement.parent)?.times_in_blender(&frame)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURNED: [f32; 4] = [0.5, -0.5, 0.5, 0.5];

    #[test]
    fn an_inverse_takes_the_matrix_back() {
        let matrix = Matrix::from_parts([1.0, -2.0, 3.0], [0.9, 0.1, -0.3, 0.2], [1.0, 2.0, 0.5]);
        let product = matrix.times(&matrix.inverse().unwrap());
        for (cell, wanted) in product.0.as_flattened().iter().zip(Matrix::IDENTITY.0.as_flattened()) {
            assert!((cell - wanted).abs() < 1e-6, "{product:?}");
        }
        assert_eq!(Matrix::diagonal([0.0, 1.0, 1.0]).inverse(), None);
    }

    /// The rows are the ones of `Quaternion((0.9, 0.1, -0.3, 0.2)).normalized().to_matrix()`.
    #[test]
    fn a_rotation_is_the_one_of_blender() {
        let matrix = Matrix::from_parts([0.0; 3], [0.9, 0.1, -0.3, 0.2], [1.0; 3]);
        let wanted = [[0.726_315_8, -0.442_105_26, -0.526_315_8], [0.315_789_48, 0.894_736_8, -0.315_789_48], [0.610_526_3, 0.063_157_9, 0.789_473_7]];
        for (row, wanted) in matrix.rows3().iter().zip(wanted) {
            assert!(row.iter().zip(wanted).all(|(cell, wanted)| (cell - wanted).abs() < 1e-6), "{matrix:?}");
        }
    }

    #[test]
    fn a_world_matrix_has_the_frames_of_all_parents() {
        let object = |parent: u64, location: [f32; 3], rotation: [f32; 4]| {
            starbreaker_blend::build_empty_object("empty", location, rotation, [1.0; 3], parent)
        };
        let mut on_bone = object(1, [0.0; 3], TURNED);
        starbreaker_blend::parent_to_bone(&mut on_bone, 1, "door", 0.1);
        let objects = [(1, object(0, [1.0, 2.0, 3.0], TURNED)), (2, object(1, [1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0])), (3, on_bone), (4, object(3, [0.0; 3], TURNED))];
        let placements = Placements::new(objects.iter().map(|(ptr, data)| (*ptr, &**data)));
        let turned = Matrix::from_parts([0.0; 3], TURNED, [1.0; 3]).point([1.0, 0.0, 0.0]);
        let world = placements.world(2).unwrap();
        assert_eq!(world.location(), [0, 1, 2].map(|axis| turned[axis] + [1.0, 2.0, 3.0][axis]));
        assert_eq!([placements.world(3), placements.world(4), placements.world(9)], [None; 3]);
    }
}
