//! The shaded point in a lamp's own frame, and the projector gobo lookup from it.
//!
//! [`shaded_point_in_lamp`] adds the nodes for the point being lit, in the lamp
//! object's frame: `Texture Coordinate > Object + (World -> Object)(Geometry >
//! Incoming) * Ray Length` (checked in Cycles 5.3.1, parented and rotated lamp).
//! The light clip box (`light_tree_clip.rs`), [`gobo_uv`] and
//! [`centre_distance`] read it. [`centre_distance`] is the engine's light
//! distance, `length(surfaceToLightCenterCR)` (`MergedTiledShading`): Ray Length
//! runs to the sampled point on the bulb, which for a large bulb is much nearer
//! than the centre (WOR-1611).
//!
//! [`gobo_uv`] is the engine's projector lookup (`MergedTiledShading`:
//! `SpotTexArray.Sample(projectorMatrix * surfacePos)`): the texture coordinate
//! comes from the light's centre. Cycles' own spot UV comes from the sampled
//! point on the bulb, so a lamp with a radius blurs the gobo by the bulb size
//! (WOR-1570). The UV keeps Cycles' orientation: `u` along the lamp's +X, `v`
//! along +Y, `0.5 + 0.5 (x, y) / (-z tan(spot_size / 2))`.
//! [`vector_math`] is the Vector Math node helper both use.

use super::*;
use crate::light_tree::{light_path, Graph, Kind};

const SH_NODE_NEW_GEOMETRY: i16 = 141;
const SH_NODE_TEX_COORD: i16 = 155;
const SH_NODE_VECT_TRANSFORM: i16 = 182;
const SH_NODE_VECTOR_MATH: i16 = 116;
const SH_NODE_SEPARATE_XYZ: i16 = 188;
const SH_NODE_COMBINE_XYZ: i16 = 189;
pub(crate) const VECTOR_MATH_ADD: i16 = 0;
pub(crate) const VECTOR_MATH_SUBTRACT: i16 = 1;
pub(crate) const VECTOR_MATH_DOT_PRODUCT: i16 = 7;
const VECTOR_MATH_LENGTH: i16 = 9;
const VECTOR_MATH_SCALE: i16 = 10;
const MATH_ADD: i16 = 0;
const MATH_MULTIPLY: i16 = 2;
const MATH_DIVIDE: i16 = 3;
/// `NodeShaderVectTransform` in the writer's DNA (`dna1_blender501.bin`).
const SDNA_IDX_NODE_VECT_TRANSFORM: u32 = 543;
/// `SHD_VECT_TRANSFORM_TYPE_VECTOR`, `SHD_VECT_TRANSFORM_SPACE_WORLD` / `_OBJECT`.
const VECT_TRANSFORM_VECTOR_WORLD_TO_OBJECT: [i32; 3] = [0, 0, 1];

/// The texture coordinate [`gobo_uv`] computes for point `p` of the lamp's
/// frame (reference for tests).
#[cfg(test)]
fn gobo_uv_at(p: [f32; 3], spot_size: f32) -> [f32; 2] {
    let scale = -2.0 * (spot_size * 0.5).tan() * p[2];
    [p[0] / scale + 0.5, p[1] / scale + 0.5]
}

/// Add the shaded-point nodes to `g`; returns the (node, socket) of the point.
pub(crate) fn shaded_point_in_lamp(g: &mut Graph, out: &mut Vec<u8>, ptrs: &mut PtrAlloc) -> (usize, usize) {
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
    g.link(ptrs, (geometry, 4), (transform, 0));
    g.link(ptrs, (transform, 0), (to_lamp, 0));
    g.link(ptrs, (path, 0), (to_lamp, 3));
    g.link(ptrs, (tex_coord, 3), (point, 0));
    g.link(ptrs, (to_lamp, 0), (point, 1));
    (point, 0)
}

/// Add `length(point)` to `g`, the distance from the lamp's centre; returns its
/// (node, socket).
pub(crate) fn centre_distance(g: &mut Graph, ptrs: &mut PtrAlloc, point: (usize, usize)) -> (usize, usize) {
    let length = vector_math(g, ptrs, "centre distance", VECTOR_MATH_LENGTH, [0.0; 3]);
    g.link(ptrs, point, (length, 0));
    (length, 1)
}

/// Add the gobo projection of `point` to `g`; returns the (node, socket) of the
/// texture coordinate for the gobo's Image Texture.
pub(crate) fn gobo_uv(g: &mut Graph, ptrs: &mut PtrAlloc, point: (usize, usize), spot_size: f32) -> (usize, usize) {
    let separate = g.node(
        ptrs,
        "Separate XYZ",
        "ShaderNodeSeparateXYZ",
        SH_NODE_SEPARATE_XYZ,
        [-1700.0, 300.0],
        vec![("Vector", "Vector", Kind::Vector([0.0; 3]))],
        vec![("X", "X", Kind::Float(0.0)), ("Y", "Y", Kind::Float(0.0)), ("Z", "Z", Kind::Float(0.0))],
    );
    let combine = g.node(
        ptrs,
        "Combine XYZ",
        "ShaderNodeCombineXYZ",
        SH_NODE_COMBINE_XYZ,
        [-500.0, 300.0],
        vec![("X", "X", Kind::Float(0.0)), ("Y", "Y", Kind::Float(0.0)), ("Z", "Z", Kind::Float(0.0))],
        vec![("Vector", "Vector", Kind::Vector([0.0; 3]))],
    );
    g.link(ptrs, point, (separate, 0));
    let scale = -2.0 * (spot_size * 0.5).tan();
    let depth = g.math(ptrs, "-2 z tan(cone / 2)", MATH_MULTIPLY, false, -1500.0, [0.0, scale, 0.0]);
    g.link(ptrs, (separate, 2), (depth, 0));
    for axis in 0..2 {
        let ratio = g.math(ptrs, "axis / depth", MATH_DIVIDE, false, -1100.0, [0.0; 3]);
        let shifted = g.math(ptrs, "+ 0.5", MATH_ADD, false, -800.0, [0.0, 0.5, 0.0]);
        g.link(ptrs, (separate, axis), (ratio, 0));
        g.link(ptrs, (depth, 0), (ratio, 1));
        g.link(ptrs, (ratio, 0), (shifted, 0));
        g.link(ptrs, (shifted, 0), (combine, axis));
    }
    (combine, 0)
}

/// A Vector Math node `op(a, b)` with `b` a constant until linked.
pub(crate) fn vector_math(g: &mut Graph, ptrs: &mut PtrAlloc, label: &str, op: i16, b: [f32; 3]) -> usize {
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

    #[test]
    fn gobo_uv_is_the_centre_projection_over_the_cone() {
        let spot = 95f32.to_radians();
        // On the axis: the texture centre.
        assert_eq!(gobo_uv_at([0.0, 0.0, -2.0], spot), [0.5, 0.5]);
        // On the cone edge along +X / +Y: u (v) = 1, independent of depth.
        let edge = (spot * 0.5).tan();
        let [u, v] = gobo_uv_at([edge * 3.0, 0.0, -3.0], spot);
        assert!((u - 1.0).abs() < 1e-6 && (v - 0.5).abs() < 1e-6);
        let [u, v] = gobo_uv_at([0.0, -edge, -1.0], spot);
        assert!((u - 0.5).abs() < 1e-6 && v.abs() < 1e-6);
        // The glass point of WOR-1570: 35.6 degrees off the axis, at the gobo's edge.
        let [_, v] = gobo_uv_at([0.039, 0.637, -0.892], spot);
        assert!((v - 0.827).abs() < 1e-3, "v = {v}");
    }
}
