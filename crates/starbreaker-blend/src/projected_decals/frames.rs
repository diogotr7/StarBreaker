//! The box of a projector: where it is, what it touches, and which of two decals draws above the
//! other. Python arithmetic (`f64`, `sum()` compensated); the matrices of objects are `mathutils`.

use crate::blender_matrix::Mat4;
use crate::relief_hosts::arithmetic::{P3, matrix_inverse, matrix_mul, sum};

/// A 4x4 matrix by rows, for column vectors.
pub type Frame = [[f64; 4]; 4];

/// The scene axes of the exporter to those of Blender (`SCENE_AXIS_CONVERSION`), by columns.
const AXIS_CONVERSION: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The matrix of an object as a frame.
pub fn frame_of(matrix: &Mat4) -> Frame {
    std::array::from_fn(|row| std::array::from_fn(|column| f64::from(matrix[column][row])))
}

/// `matrix @ matrix` of `mathutils`, by columns.
pub fn matrix_times(a: &Mat4, b: &Mat4) -> Mat4 {
    matrix_mul(a, b)
}

/// `mat_mul`.
fn times(a: &Frame, b: &Frame) -> Frame {
    std::array::from_fn(|row| std::array::from_fn(|column| sum((0..4).map(|k| a[row][k] * b[k][column]))))
}

/// `projector_container_matrix`: the unit cube of the projector in the axes of its container.
/// `transform`: `source_to_container_transform`, whose rows in `scene.json` are the columns.
/// Without a proved box (`half_extent`) it is the point and the rotation of the projector only.
pub fn container_frame(position: P3, [x, y, z, w]: [f64; 4], half_extent: Option<f64>, transform: Option<&Frame>) -> Frame {
    let place = [[1.0, 0.0, 0.0, position[0]], [0.0, 1.0, 0.0, position[1]], [0.0, 0.0, 1.0, position[2]], [0.0, 0.0, 0.0, 1.0]];
    let rotation = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut frame = times(&place, &rotation);
    if let Some(half) = half_extent {
        frame = times(&frame, &[[half, 0.0, 0.0, 0.0], [0.0, half, 0.0, 0.0], [0.0, 0.0, half, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    }
    match transform {
        Some(rows) => times(&std::array::from_fn(|row| std::array::from_fn(|column| rows[column][row])), &frame),
        None => frame,
    }
}

/// The matrix of the projector's empty below its container, by columns: placed as a mesh of the
/// container (`_scene_matrix_to_blender`), with the axis conversion that its mesh carries.
pub fn local_matrix(container: &Frame) -> Mat4 {
    let own: Mat4 = std::array::from_fn(|column| std::array::from_fn(|row| container[row][column] as f32));
    let back = matrix_inverse(&AXIS_CONVERSION).expect("a change of axes");
    matrix_mul(&matrix_mul(&matrix_mul(&AXIS_CONVERSION, &own), &back), &AXIS_CONVERSION)
}

/// The unit axes of the box in the world.
pub fn axes(frame: &Frame) -> [P3; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| {
        let axis = std::array::from_fn(|row| dot([frame[row][0], frame[row][1], frame[row][2]], axis));
        let length = dot(axis, axis).sqrt();
        axis.map(|c| c / length)
    })
}

/// `_box_axes`: the centre of a box and its half axes.
fn box_axes(frame: &Frame) -> (P3, [P3; 3]) {
    let column = |c: usize| std::array::from_fn(|row| frame[row][c]);
    (column(3), [column(0), column(1), column(2)])
}

/// Separating axes of two boxes. Boxes that touch intersect.
fn boxes_intersect(a: &Frame, b: &Frame) -> bool {
    let ((centre_a, half_a), (centre_b, half_b)) = (box_axes(a), box_axes(b));
    let offset: P3 = std::array::from_fn(|i| centre_b[i] - centre_a[i]);
    let crosses = half_a.iter().flat_map(|p| half_b.iter().map(|q| cross(*p, *q)));
    half_a.into_iter().chain(half_b).chain(crosses).all(|axis| {
        let length = dot(axis, axis).sqrt();
        // Parallel edges: the face axes cover them.
        length < 1e-12 || {
            let radius = |half: &[P3; 3]| sum(half.iter().map(|h| dot(*h, axis).abs()));
            dot(offset, axis).abs() <= radius(&half_a) + radius(&half_b) + 1e-9 * length
        }
    })
}

/// A projector box with its bounds in the world: a quick test before the exact one.
#[derive(Debug, Clone)]
pub struct Reach {
    frame: Frame,
    low: P3,
    high: P3,
}

impl Reach {
    pub fn new(frame: &Frame) -> Self {
        let (centre, axes) = box_axes(frame);
        let reach: P3 = std::array::from_fn(|i| sum(axes.iter().map(|axis| axis[i].abs())));
        Self { frame: *frame, low: std::array::from_fn(|i| centre[i] - reach[i]), high: std::array::from_fn(|i| centre[i] + reach[i]) }
    }

    /// Whether the box reaches an object with these bounds in the world.
    pub fn touches(&self, (low, high): (P3, P3)) -> bool {
        self.is_near(low, high) && {
            let half: P3 = std::array::from_fn(|i| (high[i] - low[i]) / 2.0);
            let centre: P3 = std::array::from_fn(|i| (high[i] + low[i]) / 2.0);
            let bounds = [[half[0], 0.0, 0.0, centre[0]], [0.0, half[1], 0.0, centre[1]], [0.0, 0.0, half[2], centre[2]], [0.0, 0.0, 0.0, 1.0]];
            boxes_intersect(&self.frame, &bounds)
        }
    }

    fn is_near(&self, low: P3, high: P3) -> bool {
        (0..3).all(|i| self.low[i] <= high[i] && self.high[i] >= low[i])
    }
}

/// For each box, the earlier ones that overlap it.
pub fn lower_overlaps(frames: &[Frame]) -> Vec<Vec<usize>> {
    let boxes: Vec<Reach> = frames.iter().map(Reach::new).collect();
    let is_over = |first: &Reach, second: &Reach| first.is_near(second.low, second.high) && boxes_intersect(&first.frame, &second.frame);
    (0..).zip(&boxes).map(|(i, first)| (0..i).filter(|&j| is_over(first, &boxes[j])).collect()).collect()
}

/// Where the decal meshes of a projector draw, and what their material composes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecalLayer {
    /// The projectors in the material, in the order of the scene, this one last.
    pub chain: Vec<usize>,
    /// 1: on the object itself. A decal is above each earlier one that its box overlaps.
    pub depth: u32,
    /// The earlier overlapping projectors that the limit left out of `chain`.
    pub dropped: usize,
}

/// `lower`: the answer of [`lower_overlaps`]. `limit`: the most projectors in a chain.
pub fn decal_layers(lower: &[Vec<usize>], limit: usize) -> Vec<DecalLayer> {
    let mut layers: Vec<DecalLayer> = Vec::with_capacity(lower.len());
    for (index, below) in lower.iter().enumerate() {
        let depth = 1 + below.iter().map(|&j| layers[j].depth).max().unwrap_or(0);
        let dropped = below.len().saturating_sub(limit - 1);
        layers.push(DecalLayer { chain: below[dropped..].iter().copied().chain([index]).collect(), depth, dropped });
    }
    layers
}
