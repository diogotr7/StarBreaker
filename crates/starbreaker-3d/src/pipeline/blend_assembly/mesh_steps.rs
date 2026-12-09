//! The mesh steps (`docs/decomposed-export-contract.md`, "Mesh steps"): six
//! point-domain `FLOAT_VECTOR` attributes that stand for the screen
//! derivatives of the position and of both UV sets in a translated graph
//! (shader-graph contract v10, `position_step_x` and so on), for the flat
//! and NMC-hierarchy mesh writers.
//!
//! - [`reads_mesh_steps`]: a mesh gets them when it has both UV sets and a
//!   submaterial that the family table's `mesh_steps` rule names.
//! - [`vertex_steps`]: the six vectors of each vertex (the maths).
//! - [`has_mesh_steps`]: a reused mesh asset already has them.
//! - [`MeshStepLayers`]: the writers' block pattern (allocate, attribute
//!   entries, blocks), as for `custom_normals`.
//!
//! A shader that builds a frame from `ddx`/`ddy` of the position `P` and of
//! a UV set uses only ratios of `cross(ddx P, N) * ddy(f)` and so on, so any
//! pair of steps `a`, `b` on the tangent plane, with the change of each UV
//! along them, gives the same frame up to the handedness of the pair
//! (`docs/retirement/hardsurface-uv2-frame.md`). The exporter writes one
//! pair with `N . (a x b) = -1`; the add-on turns it to follow the screen.

use std::sync::OnceLock;

use starbreaker_blend::{
    build_attribute, build_attribute_array, floats3_data, write_block, PtrAlloc, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT3,
    SDNA_IDX_ATTRIBUTE_ARRAY,
};
use starbreaker_shadergraph::binding::{tables, MeshSteps};

use crate::mtl::MtlFile;
use crate::types::Mesh;

/// The attribute names, in the order of [`vertex_steps`]'s six vectors.
pub(crate) const MESH_STEP_ATTRIBUTES: [&str; 6] = [
    "starbreaker_step_x",
    "starbreaker_step_y",
    "starbreaker_uv_step_x",
    "starbreaker_uv_step_y",
    "starbreaker_uv2_step_x",
    "starbreaker_uv2_step_y",
];

/// The `mesh_steps` rule of each family table, by family (shader) name.
fn rules() -> &'static [(String, MeshSteps)] {
    static RULES: OnceLock<Vec<(String, MeshSteps)>> = OnceLock::new();
    RULES.get_or_init(|| {
        tables()
            .expect("the binding tables built into starbreaker-shadergraph parse")
            .into_iter()
            .filter_map(|table| table.mesh_steps.map(|rule| (table.family, rule)))
            .collect()
    })
}

/// True when the mesh has both UV sets and a submesh whose submaterial is
/// one that a family table's `mesh_steps` rule names: the translated graph
/// of that submaterial reads the steps.
pub(crate) fn reads_mesh_steps(mesh: &Mesh, materials: &Option<MtlFile>) -> bool {
    let (Some(_), Some(_), Some(mtl)) = (&mesh.uvs, &mesh.secondary_uvs, materials) else {
        return false;
    };
    mesh.submeshes.iter().filter_map(|submesh| mtl.materials.get(submesh.material_id as usize)).any(|sub| {
        rules().iter().any(|(family, rule)| family.eq_ignore_ascii_case(&sub.shader) && rule.applies(&sub.string_gen_mask))
    })
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn add_to(a: &mut [f32; 3], b: [f32; 3]) {
    a[0] += b[0];
    a[1] += b[1];
    a[2] += b[2];
}
/// `a` without its part along the unit vector `n`.
fn in_plane(a: [f32; 3], n: [f32; 3]) -> [f32; 3] {
    sub(a, scale(n, dot(a, n)))
}
fn unit(a: [f32; 3]) -> Option<[f32; 3]> {
    let len = dot(a, a).sqrt();
    (len > 0.0 && len.is_finite()).then(|| scale(a, 1.0 / len))
}

/// The six step vectors of each vertex: `a`, `b`, then `(du, dv, 0)` of the
/// first and of the second UV set along `a` and along `b`.
///
/// Each UV coordinate is affine on a triangle, so its gradient there is
/// exact: with edges `e1`, `e2` and `n = e1 x e2`,
/// `grad f = (df1 (e2 x n) + df2 (n x e1)) / |n|^2`. A vertex takes the
/// area-weighted mean of the gradients of its triangles, on the plane of its
/// normal (`Mesh::normals`, else the area-weighted face normal). `a` is the
/// direction of the gradient of `u` of the first UV set (any direction on
/// the plane gives the same frame; that one is stable), `b = a x N`.
/// Returns `None` when the mesh lacks a UV set.
pub(crate) fn vertex_steps(mesh: &Mesh) -> Option<[Vec<[f32; 3]>; 6]> {
    let (uv1, uv2) = (mesh.uvs.as_ref()?, mesh.secondary_uvs.as_ref()?);
    let count = mesh.positions.len();
    // Per vertex: summed gradients of u1, v1, u2, v2, and the summed face normal.
    let mut grads = vec![[[0.0f32; 3]; 4]; count];
    let mut face_normals = vec![[0.0f32; 3]; count];
    let mut weights = vec![0.0f32; count];
    for tri in mesh.indices.chunks_exact(3) {
        let [i0, i1, i2] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        if i0.max(i1).max(i2) >= count {
            continue;
        }
        let p0 = mesh.positions[i0];
        let (e1, e2) = (sub(mesh.positions[i1], p0), sub(mesh.positions[i2], p0));
        let n = cross(e1, e2);
        let n2 = dot(n, n);
        if !(n2 > 0.0 && n2.is_finite()) {
            continue;
        }
        let (along1, along2) = (scale(cross(e2, n), 1.0 / n2), scale(cross(n, e1), 1.0 / n2));
        let value = |k: usize, i: usize| if k < 2 { uv1[i][k] } else { uv2[i][k - 2] };
        let mut tri_grads = [[0.0f32; 3]; 4];
        for (k, g) in tri_grads.iter_mut().enumerate() {
            let (f0, f1, f2) = (value(k, i0), value(k, i1), value(k, i2));
            *g = [0.0; 3];
            add_to(g, scale(along1, f1 - f0));
            add_to(g, scale(along2, f2 - f0));
        }
        // |n| is twice the area: the weight.
        let area = n2.sqrt();
        for i in [i0, i1, i2] {
            for k in 0..4 {
                add_to(&mut grads[i][k], scale(tri_grads[k], area));
            }
            add_to(&mut face_normals[i], n);
            weights[i] += area;
        }
    }
    let mut out: [Vec<[f32; 3]>; 6] = Default::default();
    for v in &mut out {
        v.reserve(count);
    }
    for i in 0..count {
        let normal = mesh.normals.as_ref().and_then(|normals| normals.get(i).copied()).and_then(unit);
        let Some(normal) = normal.or_else(|| unit(face_normals[i])) else {
            for v in &mut out {
                v.push([0.0; 3]);
            }
            continue;
        };
        let w = if weights[i] > 0.0 { 1.0 / weights[i] } else { 0.0 };
        let g = grads[i].map(|g| in_plane(scale(g, w), normal));
        // Any unit vector on the plane will do when u1 has no gradient here.
        let a = unit(g[0]).or_else(|| unit(in_plane([1.0, 0.0, 0.0], normal))).or_else(|| unit(in_plane([0.0, 1.0, 0.0], normal)));
        let a = a.unwrap_or([0.0; 3]);
        let b = cross(a, normal);
        out[0].push(a);
        out[1].push(b);
        out[2].push([dot(g[0], a), dot(g[1], a), 0.0]);
        out[3].push([dot(g[0], b), dot(g[1], b), 0.0]);
        out[4].push([dot(g[2], a), dot(g[3], a), 0.0]);
        out[5].push([dot(g[2], b), dot(g[3], b), 0.0]);
    }
    Some(out)
}

/// True when an uncompressed `.blend` has the step attributes (a reused
/// mesh asset, [`reads_mesh_steps`]).
pub(crate) fn has_mesh_steps(blend_bytes: &[u8]) -> bool {
    let needle = format!("{}\0", MESH_STEP_ATTRIBUTES[0]);
    blend_bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// One attribute's block pointers and data.
#[derive(Debug, Clone)]
struct Layer {
    name: &'static str,
    name_ptr: u64,
    array_ptr: u64,
    raw_ptr: u64,
    data: Vec<u8>,
}

/// The six step attributes of one mesh and their block pointers.
#[derive(Debug, Clone)]
pub(super) struct MeshStepLayers {
    vertices: usize,
    layers: Vec<Layer>,
}

impl MeshStepLayers {
    /// The steps of `mesh`, or `None` when it needs none ([`reads_mesh_steps`]).
    pub fn allocate(ptrs: &mut PtrAlloc, mesh: &Mesh, materials: &Option<MtlFile>) -> Option<Self> {
        if !reads_mesh_steps(mesh, materials) {
            return None;
        }
        let steps = vertex_steps(mesh)?;
        let layers = MESH_STEP_ATTRIBUTES
            .iter()
            .zip(steps.iter())
            .map(|(name, values)| Layer {
                name,
                name_ptr: ptrs.alloc(),
                array_ptr: ptrs.alloc(),
                raw_ptr: ptrs.alloc(),
                data: floats3_data(values),
            })
            .collect();
        Some(Self { vertices: mesh.positions.len(), layers })
    }

    /// The number of `Attribute` entries ([`Self::attributes`]).
    pub fn len(&self) -> u32 {
        self.layers.len() as u32
    }

    /// The `Attribute` structs for the mesh's attribute array.
    pub fn attributes(&self) -> Vec<u8> {
        self.layers
            .iter()
            .flat_map(|layer| build_attribute(layer.name_ptr, ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, layer.array_ptr))
            .collect()
    }

    /// Write each attribute's name, `AttributeArray` and raw data blocks.
    pub fn write(&self, out: &mut Vec<u8>) {
        for layer in &self.layers {
            let name = format!("{}\0", layer.name);
            write_block(out, b"DATA", 0, layer.name_ptr, 1, name.as_bytes());
            write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, layer.array_ptr, 1,
                &build_attribute_array(layer.raw_ptr, self.vertices as i64));
            write_block(out, b"DATA", 0, layer.raw_ptr, 1, &layer.data);
        }
    }
}
