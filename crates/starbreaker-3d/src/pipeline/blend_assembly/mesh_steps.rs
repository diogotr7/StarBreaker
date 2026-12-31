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
//! - [`reads_uv_metric`], [`vertex_uv_metric`]: the UV metric
//!   (`starbreaker_uv_metric`, contract v12) for a mesh with a submaterial of
//!   a family whose table has a `pixel_derivatives` rule (`HairPBR`): the material makes the exact
//!   screen derivatives of the UV set from it.
//! - [`reads_uv_density`], [`vertex_uv_density`]: how much of the UV set is on one
//!   square metre (`starbreaker_uv_density`), for a mesh with a submaterial that takes a cover: the material
//!   works out from it which size of its textures the camera needs (`starbreaker_nodes`, `far_texture.rs`).
//! - [`reads_unpacked_color`]: the values that a plant packs in the bits of its
//!   vertex colour (contract v15), for a mesh with a submaterial that the family
//!   table's `packed_color` rule names. A shader cannot unpack them between
//!   the vertices, where the colour is a mean.
//! - [`MeshStepLayers`]: the writers' block pattern (allocate, attribute
//!   entries, blocks), as for `custom_normals`. It holds each of these that
//!   the mesh needs.
//!
//! A shader that builds a frame from `ddx`/`ddy` of the position `P` and of
//! a UV set uses only ratios of `cross(ddx P, N) * ddy(f)` and so on, so any
//! pair of steps `a`, `b` on the tangent plane, with the change of each UV
//! along them, gives the same frame up to the handedness of the pair
//! (`docs/retirement/hardsurface-uv2-frame.md`). The exporter writes one
//! pair with `N . (a x b) = -1`; the material turns it to follow the screen.

use std::sync::OnceLock;

use starbreaker_blend::{
    build_attribute, build_attribute_array, floats3_data, write_block, PtrAlloc, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT, ATTR_TYPE_FLOAT3,
    SDNA_IDX_ATTRIBUTE_ARRAY,
};
use starbreaker_nodes::{
    BOX_AXIS_ATTRIBUTES, BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE, UNPACKED_COLOR_ATTRIBUTE, UV_DENSITY_ATTRIBUTE,
};
use starbreaker_shadergraph::binding::MeshSteps;
use starbreaker_shadergraph::unpack_color;

use crate::mtl::MtlFile;
use crate::picture_box::box_attributes;
use crate::shader_graph::pass_opacity::{binding_table, binding_tables};
use crate::shader_graph::takes_cover;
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

/// The attribute of the UV metric ([`vertex_uv_metric`]).
pub(crate) const UV_METRIC_ATTRIBUTE: &str = "starbreaker_uv_metric";

/// The `mesh_steps` rule of each family table, by family (shader) name.
fn rules() -> &'static [(String, MeshSteps)] {
    static RULES: OnceLock<Vec<(String, MeshSteps)>> = OnceLock::new();
    RULES.get_or_init(|| {
        binding_tables().iter().filter_map(|table| table.mesh_steps.clone().map(|rule| (table.family.clone(), rule))).collect()
    })
}

/// True when the mesh has a first UV set and a submesh whose submaterial's
/// family table has a `pixel_derivatives` rule: its graph reads `uv_pixel_x`
/// and `uv_pixel_y`, which the material makes from the UV metric.
pub(crate) fn reads_uv_metric(mesh: &Mesh, materials: &Option<MtlFile>) -> bool {
    let (Some(_), Some(mtl)) = (&mesh.uvs, materials) else {
        return false;
    };
    mesh.submeshes.iter().filter_map(|submesh| mtl.materials.get(submesh.material_id as usize)).any(|sub| {
        binding_table(sub).is_some_and(|t| t.pixel_derivatives.is_some())
    })
}

/// True when the mesh has a vertex colour and a submesh whose submaterial the
/// family table's `packed_color` rule names: its graph reads
/// `unpacked_color` and `unpacked_color_alpha`.
pub(crate) fn reads_unpacked_color(mesh: &Mesh, materials: &Option<MtlFile>) -> bool {
    let (Some(_), Some(mtl)) = (&mesh.colors, materials) else {
        return false;
    };
    mesh.submeshes.iter().filter_map(|submesh| mtl.materials.get(submesh.material_id as usize)).any(|sub| {
        binding_table(sub).and_then(|t| t.packed_color.as_ref()).is_some_and(|rule| sub.packs_vertex_color(rule))
    })
}

/// The UV metric of each vertex: `(Pu . Pu, Pu . Pv, Pv . Pv)`, where `Pu`
/// and `Pv` are the changes of the position for a unit change of `u` and of
/// `v` of the first UV set (the game's convention, V down), in the mesh's
/// own units. Each UV set is affine on a triangle, so `Pu` and `Pv` are
/// exact there: with edges `e1`, `e2` and UV changes `(du1, dv1)`,
/// `(du2, dv2)`, `Pu = (e1 dv2 - e2 dv1) / det`, `Pv = (e2 du1 - e1 du2) / det`,
/// `det = du1 dv2 - du2 dv1`. A vertex takes the area-weighted mean of its
/// triangles' metrics. The metric does not change when the mesh turns (an
/// armature pose), so the material combines it with the deformed tangent frame. Returns `None` when
/// the mesh has no UV set.
pub(crate) fn vertex_uv_metric(mesh: &Mesh) -> Option<Vec<[f32; 3]>> {
    let uv = mesh.uvs.as_ref()?;
    let count = mesh.positions.len();
    let mut sums = vec![[0.0f32; 3]; count];
    let mut weights = vec![0.0f32; count];
    for tri in mesh.indices.chunks_exact(3) {
        let [i0, i1, i2] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        if i0.max(i1).max(i2) >= count || i0.max(i1).max(i2) >= uv.len() {
            continue;
        }
        let p0 = mesh.positions[i0];
        let (e1, e2) = (sub(mesh.positions[i1], p0), sub(mesh.positions[i2], p0));
        let (du1, dv1) = (uv[i1][0] - uv[i0][0], uv[i1][1] - uv[i0][1]);
        let (du2, dv2) = (uv[i2][0] - uv[i0][0], uv[i2][1] - uv[i0][1]);
        let det = du1 * dv2 - du2 * dv1;
        let n = cross(e1, e2);
        let area = dot(n, n).sqrt();
        if !(det != 0.0 && det.is_finite() && area > 0.0 && area.is_finite()) {
            continue;
        }
        let pu = scale(sub(scale(e1, dv2), scale(e2, dv1)), 1.0 / det);
        let pv = scale(sub(scale(e2, du1), scale(e1, du2)), 1.0 / det);
        let metric = [dot(pu, pu), dot(pu, pv), dot(pv, pv)];
        if metric.iter().any(|m| !m.is_finite()) {
            continue;
        }
        for i in [i0, i1, i2] {
            add_to(&mut sums[i], scale(metric, area));
            weights[i] += area;
        }
    }
    Some(sums.iter().zip(&weights).map(|(m, &w)| if w > 0.0 { scale(*m, 1.0 / w) } else { [0.0; 3] }).collect())
}

/// True when the mesh has a first UV set and a submesh whose submaterial takes a cover ([`takes_cover`]).
pub(crate) fn reads_uv_density(mesh: &Mesh, materials: &Option<MtlFile>) -> bool {
    let (Some(_), Some(mtl)) = (&mesh.uvs, materials) else {
        return false;
    };
    mesh.submeshes.iter().filter_map(|submesh| mtl.materials.get(submesh.material_id as usize)).any(takes_cover)
}

/// For each vertex the area of the first UV set on one square metre of its submesh: nearly the number that the game has in the
/// record of the submesh ([`crate::ivo::skin::SubMeshDescriptor::uv_density`]). 0 where a submesh has no area. `None`: no UV set.
pub(crate) fn vertex_uv_density(mesh: &Mesh) -> Option<Vec<f32>> {
    let uv = mesh.uvs.as_ref()?;
    let mut densities = vec![0.0; mesh.positions.len()];
    for submesh in &mesh.submeshes {
        let first = submesh.first_index as usize;
        let indices = mesh.indices.get(first..first + submesh.num_indices as usize)?;
        let (mut on_uv, mut on_surface) = (0.0f64, 0.0f64);
        for corners in indices.chunks_exact(3) {
            let [a, b, c] = [corners[0] as usize, corners[1] as usize, corners[2] as usize];
            let normal = cross(sub(mesh.positions[b], mesh.positions[a]), sub(mesh.positions[c], mesh.positions[a]));
            let [ab, ac] = [b, c].map(|corner| [uv[corner][0] - uv[a][0], uv[corner][1] - uv[a][1]]);
            // Both are two times the area of the triangle.
            on_surface += f64::from(dot(normal, normal).sqrt());
            on_uv += f64::from((ab[0] * ac[1] - ab[1] * ac[0]).abs());
        }
        if on_surface > 0.0 {
            indices.iter().for_each(|index| densities[*index as usize] = (on_uv / on_surface) as f32);
        }
    }
    Some(densities)
}

/// True when an uncompressed `.blend` has each attribute in `names`.
pub(crate) fn has_attributes(blend_bytes: &[u8], names: &[&str]) -> bool {
    names.iter().all(|name| {
        let needle = format!("{name}\0");
        blend_bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
    })
}

/// True when the mesh has a box with pictures of the object ([`box_attributes`]).
fn has_pictures(mesh: &Mesh, materials: &Option<MtlFile>) -> bool {
    materials.as_ref().is_some_and(|mtl| box_attributes(mesh, mtl).is_some())
}

/// The attributes that the graphs of the mesh's submaterials read: the
/// mesh steps, the UV metric, the UV density, the unpacked vertex colour, the box
/// of pictures, or none.
pub(crate) fn needed_attributes(mesh: &Mesh, materials: &Option<MtlFile>) -> Vec<&'static str> {
    let mut names = Vec::new();
    if reads_mesh_steps(mesh, materials) {
        names.extend(MESH_STEP_ATTRIBUTES);
    }
    if reads_uv_metric(mesh, materials) {
        names.push(UV_METRIC_ATTRIBUTE);
    }
    if reads_uv_density(mesh, materials) {
        names.push(UV_DENSITY_ATTRIBUTE);
    }
    if reads_unpacked_color(mesh, materials) {
        names.extend([UNPACKED_COLOR_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE]);
    }
    if has_pictures(mesh, materials) {
        names.extend([BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE]);
        names.extend(BOX_AXIS_ATTRIBUTES);
    }
    names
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
    /// `ATTR_TYPE_FLOAT3`, or `ATTR_TYPE_FLOAT` for a number.
    data_type: i16,
    data: Vec<u8>,
}

/// The attributes of one mesh ([`needed_attributes`]) and their block pointers.
#[derive(Debug, Clone)]
pub(super) struct MeshStepLayers {
    vertices: usize,
    layers: Vec<Layer>,
}

impl MeshStepLayers {
    /// The steps ([`reads_mesh_steps`]), the UV metric ([`reads_uv_metric`])
    /// the unpacked vertex colour ([`reads_unpacked_color`]) and the box of
    /// pictures ([`box_attributes`]) of `mesh`, or `None` when it needs none of them.
    pub fn allocate(ptrs: &mut PtrAlloc, mesh: &Mesh, materials: &Option<MtlFile>) -> Option<Self> {
        let mut values: Vec<(&'static str, i16, Vec<u8>)> = Vec::new();
        let vectors = |name, vectors: Vec<[f32; 3]>| (name, ATTR_TYPE_FLOAT3, floats3_data(&vectors));
        if reads_mesh_steps(mesh, materials) {
            if let Some(steps) = vertex_steps(mesh) {
                values.extend(MESH_STEP_ATTRIBUTES.into_iter().zip(steps).map(|(name, step)| vectors(name, step)));
            }
        }
        if reads_uv_metric(mesh, materials) {
            if let Some(metric) = vertex_uv_metric(mesh) {
                values.push(vectors(UV_METRIC_ATTRIBUTE, metric));
            }
        }
        if reads_uv_density(mesh, materials) {
            if let Some(densities) = vertex_uv_density(mesh) {
                values.push((UV_DENSITY_ATTRIBUTE, ATTR_TYPE_FLOAT, densities.iter().flat_map(|density| density.to_le_bytes()).collect()));
            }
        }
        if let Some(colors) = mesh.colors.as_ref().filter(|_| reads_unpacked_color(mesh, materials)) {
            let unpacked: Vec<[f32; 4]> = colors.iter().map(|color| unpack_color(*color)).collect();
            values.push(vectors(UNPACKED_COLOR_ATTRIBUTE, unpacked.iter().map(|[x, y, z, _]| [*x, *y, *z]).collect()));
            let mask = unpacked.iter().flat_map(|v| v[3].to_le_bytes()).collect();
            values.push((UNPACKED_COLOR_ALPHA_ATTRIBUTE, ATTR_TYPE_FLOAT, mask));
        }
        if let Some(picture) = materials.as_ref().and_then(|mtl| box_attributes(mesh, mtl)) {
            values.extend([vectors(BOX_POINT_ATTRIBUTE, picture.points), vectors(BOX_SIZE_ATTRIBUTE, vec![picture.size; mesh.positions.len()])]);
            values.extend((0..3).map(|k| vectors(BOX_AXIS_ATTRIBUTES[k], vec![picture.axes[k]; mesh.positions.len()])));
        }
        if values.is_empty() {
            return None;
        }
        let layers = values
            .into_iter()
            .map(|(name, data_type, data)| Layer {
                name,
                name_ptr: ptrs.alloc(),
                array_ptr: ptrs.alloc(),
                raw_ptr: ptrs.alloc(),
                data_type,
                data,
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
            .flat_map(|layer| build_attribute(layer.name_ptr, layer.data_type, ATTR_DOMAIN_POINT, layer.array_ptr))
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
