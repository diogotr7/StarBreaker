//! The engine's light clip box as lamp shader nodes (WOR-1517).
//!
//! [`LampClipBox`] is the box in the lamp object's own frame. [`clip_box_factor`]
//! adds the nodes that compute the engine's `LightBoxFade` at the shaded point
//! and returns the factor's socket; `light_tree.rs` multiplies it into the
//! Emission strength. The shaded point in the lamp's frame is
//! `Texture Coordinate > Object + (World -> Object)(Geometry > Incoming) * Ray Length`
//! (checked in Cycles 5.3.1, parented and rotated lamp). Rule:
//! `docs/engine-light-ambient-exposure-rule.md`, "Light clip box".

use super::*;
use crate::light_tree::{light_path, Graph, Kind, MATH_MULTIPLY, MATH_MULTIPLY_ADD};

/// A light clip box in the lamp object's frame (Blender axes, metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LampClipBox {
    /// Box corner at `u = 0`.
    pub origin: [f32; 3],
    /// Rows of the inverse of the edge matrix: `u_k = to_box[k] . (p - origin)`.
    pub to_box: [[f32; 3]; 3],
    /// `ClipFadeAABB min`, per axis.
    pub fade_min: [f32; 3],
    /// `ClipFadeAABB max`, per axis.
    pub fade_max: [f32; 3],
}

impl LampClipBox {
    /// The engine factor at point `p` of the lamp's frame (reference for tests).
    pub fn factor(&self, p: [f32; 3]) -> f32 {
        let d = [0, 1, 2].map(|i| p[i] - self.origin[i]);
        let mut product = 1.0;
        for k in 0..3 {
            let u = (0..3).map(|i| self.to_box[k][i] * d[i]).sum::<f32>();
            product *= low_face(u, self.fade_min[k]) * high_face(u, self.fade_max[k]);
        }
        product * product
    }
}

/// `saturate(u / fade_min)`; a zero fade is the hard face `u > 0`.
fn low_face(u: f32, fade_min: f32) -> f32 {
    if fade_min > 0.0 { (u / fade_min).clamp(0.0, 1.0) } else { f32::from(u > 0.0) }
}

/// `saturate((1 - u) / (1 - fade_max))`; a fade of 1 is the hard face `u < 1`.
fn high_face(u: f32, fade_max: f32) -> f32 {
    if fade_max < 1.0 { ((1.0 - u) / (1.0 - fade_max)).clamp(0.0, 1.0) } else { f32::from(u < 1.0) }
}

const SH_NODE_NEW_GEOMETRY: i16 = 141;
const SH_NODE_TEX_COORD: i16 = 155;
const SH_NODE_VECT_TRANSFORM: i16 = 182;
const SH_NODE_VECTOR_MATH: i16 = 116;
const VECTOR_MATH_ADD: i16 = 0;
const VECTOR_MATH_SUBTRACT: i16 = 1;
const VECTOR_MATH_DOT_PRODUCT: i16 = 7;
const VECTOR_MATH_SCALE: i16 = 10;
const MATH_LESS_THAN: i16 = 15;
const MATH_GREATER_THAN: i16 = 16;
/// `NodeShaderVectTransform` in the writer's DNA (`dna1_blender501.bin`).
const SDNA_IDX_NODE_VECT_TRANSFORM: u32 = 543;
/// `SHD_VECT_TRANSFORM_TYPE_VECTOR`, `SHD_VECT_TRANSFORM_SPACE_WORLD` / `_OBJECT`.
const VECT_TRANSFORM_VECTOR_WORLD_TO_OBJECT: [i32; 3] = [0, 0, 1];

/// Add the clip-box nodes to `g`; returns the (node, socket) of the factor.
pub(crate) fn clip_box_factor(g: &mut Graph, out: &mut Vec<u8>, ptrs: &mut PtrAlloc, b: &LampClipBox) -> (usize, usize) {
    let vec3 = |name: &'static str| (name, name, Kind::Vector([0.0; 3]));
    let tex_coord = g.node(
        ptrs,
        "Texture Coordinate",
        "ShaderNodeTexCoord",
        SH_NODE_TEX_COORD,
        [-2300.0, -600.0],
        vec![],
        ["Generated", "Normal", "UV", "Object", "Camera", "Window", "Reflection"].map(vec3).into(),
    );
    let geometry = g.node(
        ptrs,
        "Geometry",
        "ShaderNodeNewGeometry",
        SH_NODE_NEW_GEOMETRY,
        [-2300.0, -900.0],
        vec![],
        vec![
            vec3("Position"),
            vec3("Normal"),
            vec3("Tangent"),
            vec3("True Normal"),
            vec3("Incoming"),
            vec3("Parametric"),
            ("Backfacing", "Backfacing", Kind::Float(0.0)),
            ("Pointiness", "Pointiness", Kind::Float(0.0)),
            ("Random Per Island", "Random Per Island", Kind::Float(0.0)),
        ],
    );
    let transform = g.node(
        ptrs,
        "Vector Transform",
        "ShaderNodeVectorTransform",
        SH_NODE_VECT_TRANSFORM,
        [-2100.0, -900.0],
        vec![vec3("Vector")],
        vec![vec3("Vector")],
    );
    let storage_ptr = ptrs.alloc();
    g.set_storage(transform, storage_ptr);
    let mut storage = vec![0u8; 16];
    for (k, v) in VECT_TRANSFORM_VECTOR_WORLD_TO_OBJECT.iter().enumerate() {
        storage[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
    }
    write_block(out, b"DATA", SDNA_IDX_NODE_VECT_TRANSFORM, storage_ptr, 1, &storage);
    let path = light_path(g, ptrs);

    let to_lamp = vector_math(g, ptrs, "incoming * d", VECTOR_MATH_SCALE, [0.0; 3]);
    let point = vector_math(g, ptrs, "shaded point", VECTOR_MATH_ADD, [0.0; 3]);
    let from_corner = vector_math(g, ptrs, "p - box corner", VECTOR_MATH_SUBTRACT, b.origin);
    g.link(ptrs, (geometry, 4), (transform, 0));
    g.link(ptrs, (transform, 0), (to_lamp, 0));
    g.link(ptrs, (path, 0), (to_lamp, 3));
    g.link(ptrs, (tex_coord, 3), (point, 0));
    g.link(ptrs, (to_lamp, 0), (point, 1));
    g.link(ptrs, (point, 0), (from_corner, 0));

    let mut faces = Vec::with_capacity(6);
    for k in 0..3 {
        let u = vector_math(g, ptrs, "u", VECTOR_MATH_DOT_PRODUCT, b.to_box[k]);
        g.link(ptrs, (from_corner, 0), (u, 0));
        let (fmin, fmax) = (b.fade_min[k], b.fade_max[k]);
        let low = if fmin > 0.0 {
            g.math(ptrs, "low face", MATH_MULTIPLY, true, -1300.0, [0.0, 1.0 / fmin, 0.0])
        } else {
            g.math(ptrs, "low face", MATH_GREATER_THAN, false, -1300.0, [0.0, 0.0, 0.0])
        };
        let high = if fmax < 1.0 {
            let k = 1.0 / (1.0 - fmax);
            g.math(ptrs, "high face", MATH_MULTIPLY_ADD, true, -1300.0, [0.0, -k, k])
        } else {
            g.math(ptrs, "high face", MATH_LESS_THAN, false, -1300.0, [0.0, 1.0, 0.0])
        };
        for face in [low, high] {
            g.link(ptrs, (u, 1), (face, 0));
            faces.push((face, 0));
        }
    }
    let product = faces
        .into_iter()
        .reduce(|acc, next| {
            let m = g.math(ptrs, "box product", MATH_MULTIPLY, false, -1100.0, [0.0; 3]);
            g.link(ptrs, acc, (m, 0));
            g.link(ptrs, next, (m, 1));
            (m, 0)
        })
        .expect("three axes give six faces");
    let squared = g.math(ptrs, "box squared", MATH_MULTIPLY, false, -900.0, [0.0; 3]);
    g.link(ptrs, product, (squared, 0));
    g.link(ptrs, product, (squared, 1));
    (squared, 0)
}

/// A Vector Math node `op(a, b)` with `b` a constant until linked.
fn vector_math(g: &mut Graph, ptrs: &mut PtrAlloc, label: &str, op: i16, b: [f32; 3]) -> usize {
    let idx = g.node(
        ptrs,
        label,
        "ShaderNodeVectorMath",
        SH_NODE_VECTOR_MATH,
        [-1700.0, -600.0],
        vec![
            ("Vector", "Vector", Kind::Vector([0.0; 3])),
            ("Vector_001", "Vector", Kind::Vector(b)),
            ("Vector_002", "Vector", Kind::Vector([0.0; 3])),
            ("Scale", "Scale", Kind::Float(1.0)),
        ],
        vec![("Vector", "Vector", Kind::Vector([0.0; 3])), ("Value", "Value", Kind::Float(0.0))],
    );
    g.set_custom1(idx, op);
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_box(fade_min: [f32; 3], fade_max: [f32; 3]) -> LampClipBox {
        LampClipBox {
            origin: [-1.0, -1.0, -1.0],
            to_box: [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]],
            fade_min,
            fade_max,
        }
    }

    #[test]
    fn factor_is_one_inside_zero_outside_and_fades_at_the_faces() {
        let b = unit_box([0.1, 0.1, 0.2], [0.9, 0.9, 0.5]);
        assert_eq!(b.factor([0.0, 0.0, -0.5]), 1.0); // u = (0.5, 0.5, 0.25)
        assert_eq!(b.factor([1.5, 0.0, -0.5]), 0.0); // u.x = 1.25
        assert_eq!(b.factor([0.0, 0.0, -1.5]), 0.0); // u.z < 0
        // u.z = 0.75 is halfway through the top fade (0.5 .. 1): (0.5)^2.
        assert!((b.factor([0.0, 0.0, 0.5]) - 0.25).abs() < 1e-6);
        // u.x = 0.05 is halfway through the low fade (0 .. 0.1).
        assert!((b.factor([-0.9, 0.0, -0.5]) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn zero_fades_are_hard_faces() {
        let b = unit_box([0.0; 3], [1.0; 3]);
        assert_eq!(b.factor([0.99, -0.99, 0.0]), 1.0);
        assert_eq!(b.factor([1.01, 0.0, 0.0]), 0.0);
        assert_eq!(b.factor([0.0, -1.01, 0.0]), 0.0);
    }
}
