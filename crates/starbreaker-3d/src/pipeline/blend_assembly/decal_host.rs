//! The decal host split (`docs/decomposed-export-contract.md`, "Decal host
//! split", WOR-2500): a relief-only POM decal face shades as the host
//! surface under it, so the exporter cuts and binds the faces in the mesh asset.
//!
//! - [`submaterial_role`]: a submaterial is a host, a POM decal or neither. An
//!   opaque Illum surface is a host too (WOR-3172).
//! - [`plan_node_split`]: each part of a POM decal face takes the host triangle
//!   straight under it or just over it (`decal_host_lookup`); a part with no host
//!   near it, or a relief stamp over a painted marking or a light, also of another
//!   node (`decal_paint`), or a part whose copy of a light would not look like it
//!   (`decal_host_light`), keeps its slot (WOR-3172, WOR-3323, WOR-3597, WOR-3643). The faces were first cut along
//!   the host borders (`decal_host_split`), so each part lies over one host
//!   material. A part is the triangles the cut wrote for one polygon (its `parts` id, WOR-2531); it looks up from the
//!   centre of its largest triangle with the part's size as reach, so a sliver triangle of a part binds with the part
//!   and not on its own. Without part ids each triangle is its own part. The writers call it on each object they write
//!   (one NMC node, or a whole flat mesh), so every host it sees shares the decal's space (WOR-2550). A bound face
//!   moves to an extra material slot for its (decal slot, host slot) pair, and the host's UV sets and vertex colour at
//!   its corners go to the `starbreaker_decal_host_*` corner layers. Each corner's game tangent goes to the
//!   `starbreaker_decal_tangent` layer (WOR-2618; the cut blends it at the vertices it adds). The size of
//!   the face that a part with no host here was cut from goes to [`SOURCE_SIZE_LAYER`], for the hosts in other
//!   objects (`foreign_hosts`, WOR-4195). Weights are plane-barycentric (they extrapolate past the host triangle);
//!   colour is interpolated in linear space, alpha as stored.
//! - [`DecalHostLayers`]: the split on the faces the writers write (each part
//!   one polygon, `polygons`, WOR-2582) in the writers' block pattern
//!   (allocate, attribute entries, blocks), like `mesh_steps::MeshStepLayers`, plus the
//!   `starbreaker_decal_host_slots` and `starbreaker_decal_host_cut` mesh ID
//!   properties.
//! - [`needed_attributes`]: the names a reused mesh asset must hold, and
//!   [`cut_is_current`]: its cut marker is [`HOST_CUT_VALUE`] (polygon parts).

use std::collections::BTreeMap;

use rayon::prelude::*;

use starbreaker_blend::relief_hosts::SOURCE_SIZE_LAYER;
use starbreaker_blend::{
    allocate_idprop_blocks, build_attribute, build_attribute_array, bytes4_data, floats2_data, floats4_data,
    write_block, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc, ATTR_DOMAIN_CORNER,
    ATTR_TYPE_BYTE_COLOR, ATTR_TYPE_FLOAT, ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT_COLOR, IDP_INT, SDNA_IDX_ATTRIBUTE_ARRAY,
};

use super::decal_host_light::{copy_shows_light, LightTriangle};
use super::decal_host_lookup::{host_under, surface_at};
use super::decal_host_split::CutPart;
use super::decal_host_polygon::{cross, face_size, length, newell_normal, sub};
use super::decal_paint::{faces_over_paint, is_light, NodeCovers};
use super::nearest_triangle::TriangleTree;
use super::polygons::Polygons;
use super::uv_to_blender;
use crate::mtl::{MtlFile, ShaderFamily, SubMaterial};
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::types::Mesh;

/// The mesh ID property: per mesh slot, the host slot of a split slot, or -1.
pub(crate) const HOST_SLOTS_PROPERTY: &str = "starbreaker_decal_host_slots";
/// Per mesh slot, the authored material ID of the bound host, or -1.
const HOST_MATERIAL_IDS_PROPERTY: &str = "starbreaker_decal_host_material_ids";
/// The mesh ID property that marks a mesh whose POM decal faces were cut
/// along the host borders and bound to the host straight under them (WOR-2527);
/// a mesh asset without it was bound by the older nearest-host rule.
pub(crate) const HOST_CUT_PROPERTY: &str = "starbreaker_decal_host_cut";
/// The [`HOST_CUT_PROPERTY`] value the writers write; reuse needs this value.
/// 19 since relief beside a light does not take it as host, and a cut part with no host has the size of its
/// source face ([`SOURCE_SIZE_LAYER`], WOR-4195). Value 18: a painted
/// marking counts as under the relief where the lift draws it so (WOR-3874). Value 17: an opaque light is lifted with the mark under it that draws its own
/// surface, and such a mark is no relief (WOR-3831). Value 16: such a light goes up over the relief above it (WOR-3768). Value 15: a
/// light that blends counts as a light, and is lifted with the relief under it (WOR-3725). Value 14: a light
/// inside a relief face is cut out of it, and a copy that would
/// not look like the light has no host (WOR-3643). Value 13: the host is the top
/// surface within the lift (WOR-3636). Value 12:
/// faint relief over a light or paint has no host (WOR-3629). Value 11:
/// relief over a light, over a marking of another node, or over one
/// less than 0.1 mm under it has no host (WOR-3597). Value 10: a host far below
/// the centre of a face gives way to the surface of the larger share of the face
/// (WOR-3553). Value 9: an Illum relief decal without
/// parallax takes a host (WOR-3538). Value 8: the host just above a face, and the
/// marking under such a host, are looked up within the 5 mm lift of a large hull,
/// not 1 mm, and a host more than 1 mm above must be the surface of the larger
/// share of the face (WOR-3532). Value 7: an Illum relief decal follows the paint
/// rule of value 4 (WOR-3528). Value 6: a relief decal with a tint mask does too
/// (WOR-3402). Value 5: a name from the palette is a painted marking (WOR-3494).
/// Value 4: a relief stamp over painted markings has no host, a surface just
/// above a face can be its host and a NoDraw surface cannot (WOR-3323). Value 3:
/// an opaque Illum surface is a host and the nearest host has a distance limit
/// (WOR-3172). Value 2 marked parts bound without both, value 1 cut parts
/// written as triangles, whose needles can flip under the decal offset (WOR-2582).
pub(crate) const HOST_CUT_VALUE: i32 = 19;
/// The host's first UV set at each corner (CORNER / FLOAT2).
pub(crate) const HOST_UV_LAYER: &str = "starbreaker_decal_host_uv";
/// The host's second UV set at each corner (CORNER / FLOAT2).
pub(crate) const HOST_UV2_LAYER: &str = "starbreaker_decal_host_uv2";
/// The host's vertex colour at each corner (CORNER / BYTE_COLOR).
pub(crate) const HOST_COLOR_LAYER: &str = "starbreaker_decal_host_color";
/// The game's vertex tangent at each corner (CORNER / FLOAT_COLOR: object-space
/// axis in xyz, bitangent sign in w), on every mesh with a POM decal face and
/// game tangents (WOR-2618). The material makes the decal tangent frame from it: a POM decal's UVs
/// can have zero area on a face, where MikkTSpace on the UV set is undefined.
pub(crate) const DECAL_TANGENT_LAYER: &str = "starbreaker_decal_tangent";

/// What a material slot is to the split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotRole {
    /// A surface a deferred decal draws over: it writes the G-buffer.
    Host,
    /// A POM decal, or an Illum relief decal without parallax (WOR-3538).
    PomDecal,
    /// Neither: another decal, a forward-drawn (transparent) surface that
    /// writes no G-buffer and never takes a deferred decal (WOR-2488), or a
    /// NoDraw surface, which nothing draws (WOR-3239).
    Other,
}

/// The role of a submaterial. A MeshDecal with POM is a POM decal, and so is
/// an Illum with both the DECAL and POM tokens. An Illum relief decal needs no parallax: its shape
/// can be in the normal map alone, so only a copy of its host can show it (WOR-3538). The other
/// decal families and the forward-drawn families are neither, and so is an Illum that blends with
/// what is behind it (a decal, a glow card, an opacity below 1); an opaque Illum writes the
/// G-buffer (WOR-3172). A NoDraw surface is never drawn, so a decal bound to it would vanish
/// (WOR-3239). Every other family is a host.
pub(crate) fn submaterial_role(sub: &SubMaterial) -> SlotRole {
    let mask = sub.decoded_string_gen_mask();
    match sub.shader_family() {
        ShaderFamily::MeshDecal if mask.has_parallax_occlusion_mapping => SlotRole::PomDecal,
        ShaderFamily::Illum if mask.has_decal && mask.has_parallax_occlusion_mapping => SlotRole::PomDecal,
        ShaderFamily::Illum if is_relief_multiply(sub) => SlotRole::PomDecal,
        ShaderFamily::Illum if !sub.draws_blended() => SlotRole::Host,
        ShaderFamily::MeshDecal
        | ShaderFamily::Illum
        | ShaderFamily::GlassPbr
        | ShaderFamily::Hologram
        | ShaderFamily::HologramCig
        | ShaderFamily::ShieldHolo
        | ShaderFamily::UiMesh
        | ShaderFamily::NoDraw => SlotRole::Other,
        _ => SlotRole::Host,
    }
}

/// The role of each face, from its submesh's submaterial (`Other` without one).
pub(super) fn face_roles(mesh: &Mesh, materials: &Option<MtlFile>) -> Vec<SlotRole> {
    face_values(mesh, materials, SlotRole::Other, submaterial_role)
}

/// `value` of each face's submaterial; `none` for a face without one.
pub(super) fn face_values<'a, T: Copy>(
    mesh: &Mesh,
    materials: &'a Option<MtlFile>,
    none: T,
    value: impl Fn(&'a SubMaterial) -> T,
) -> Vec<T> {
    let faces = mesh.indices.len() / 3;
    let mut values = vec![none; faces];
    let Some(mtl) = materials else {
        return values;
    };
    for submesh in &mesh.submeshes {
        let Some(sub) = mtl.materials.get(submesh.material_id as usize) else {
            continue;
        };
        let start = (submesh.first_index / 3) as usize;
        let end = (start + (submesh.num_indices / 3) as usize).min(faces);
        values[start.min(end)..end].fill(value(sub));
    }
    values
}

fn has_role(mesh: &Mesh, materials: &Option<MtlFile>, role: SlotRole) -> bool {
    let Some(mtl) = materials else {
        return false;
    };
    mesh.submeshes
        .iter()
        .filter(|submesh| submesh.num_indices >= 3)
        .filter_map(|submesh| mtl.materials.get(submesh.material_id as usize))
        .any(|sub| submaterial_role(sub) == role)
}

/// True when the `.blend` bytes hold a [`HOST_CUT_PROPERTY`] and each one is
/// an `IDP_INT` of [`HOST_CUT_VALUE`] (one per mesh of a hierarchy asset). The
/// name sits at byte 20 of its `IDProperty`, the type at byte 16 and the
/// value at byte 120 (`starbreaker_blend::build_idproperty`).
pub(crate) fn cut_is_current(blend_bytes: &[u8]) -> bool {
    let needle = format!("{HOST_CUT_PROPERTY}\0");
    let starts: Vec<usize> = blend_bytes
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle.as_bytes())
        .map(|(at, _)| at)
        .collect();
    !starts.is_empty()
        && starts.iter().all(|&at| {
            let Some(base) = at.checked_sub(20) else { return false };
            blend_bytes.get(base + 16) == Some(&IDP_INT)
                && blend_bytes.get(base + 120..base + 124).map(|v| i32::from_le_bytes([v[0], v[1], v[2], v[3]]))
                    == Some(HOST_CUT_VALUE)
        })
}

/// The names a reused mesh asset must hold: the host-slots and host-cut
/// properties when the mesh has a POM decal face (the writers put them on
/// every such mesh, the slots all -1 when no face binds), and the decal
/// tangent layer when it also has game tangents.
pub(crate) fn needed_attributes(mesh: &Mesh, materials: &Option<MtlFile>) -> Vec<&'static str> {
    if !has_role(mesh, materials, SlotRole::PomDecal) {
        return Vec::new();
    }
    let mut names = vec![HOST_SLOTS_PROPERTY, HOST_CUT_PROPERTY];
    if mesh.tangents.is_some() {
        names.push(DECAL_TANGENT_LAYER);
    }
    names
}

/// The split of one mesh.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SplitPlan {
    /// The material slot of each face, with the bound decal faces in their split slots.
    pub material_indices: Vec<i32>,
    /// (decal slot, host slot) of each split slot, in order: split slot `i` is
    /// mesh slot `slot_count + i` and keeps the decal slot's material.
    pub split_slots: Vec<(usize, usize)>,
    /// Per mesh slot (original, then split): the host slot, or -1.
    pub host_slots: Vec<i32>,
    /// Per corner, in Blender's UV space; `None` without a bound face or the UV set.
    pub host_uv: Option<Vec<[f32; 2]>>,
    pub host_uv2: Option<Vec<[f32; 2]>>,
    /// Per corner (sRGB bytes, as the `Color` layer); `None` without a bound face or colours.
    pub host_color: Option<Vec<[u8; 4]>>,
    /// Per corner, the game tangent of its vertex ([`DECAL_TANGENT_LAYER`]);
    /// `None` without game tangents. Written whether or not a face binds.
    pub decal_tangent: Option<Vec<[f32; 4]>>,
    /// Per corner, `CutPart::source_size` of a face with no host ([`SOURCE_SIZE_LAYER`]), 0 for a
    /// bound face: it has the host it lies on, and a search farther out finds what is behind that
    /// (WOR-4195). `None` when all are 0.
    pub source_size: Option<Vec<f32>>,
}

/// Plane-barycentric weights of `p` in the plane of `a b c`, or `None` for a
/// degenerate triangle (ported from the add-on's `relief_pom_host.py` at the tag
/// `last-material-builder`).
pub(crate) fn plane_barycentric(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<[f64; 3]> {
    let sub = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let (e1, e2, d) = (sub(b, a), sub(c, a), sub(p, a));
    let (d11, d12, d22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let det = d11 * d22 - d12 * d12;
    if det <= 1e-12 * d11 * d22 || det == 0.0 {
        return None;
    }
    let (d1, d2) = (dot(d, e1), dot(d, e2));
    let v = (d22 * d1 - d12 * d2) / det;
    let w = (d11 * d2 - d12 * d1) / det;
    Some([1.0 - v - w, v, w])
}

/// Blender's `srgb_to_linearrgb`.
fn srgb_to_linear(c: f64) -> f64 {
    if c < 0.04045 {
        if c < 0.0 { 0.0 } else { c / 12.92 }
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Blender's `linearrgb_to_srgb`.
fn linear_to_srgb(c: f64) -> f64 {
    if c < 0.0031308 {
        if c < 0.0 { 0.0 } else { c * 12.92 }
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Blender's `unit_float_to_uchar_clamp`.
fn unit_to_byte(f: f64) -> u8 {
    if f <= 0.0 {
        0
    } else if f > 1.0 - 0.5 / 255.0 {
        255
    } else {
        (255.0 * f + 0.5) as u8
    }
}

/// The colour at `weights` of three byte colours: RGB through linear space
/// (as Blender's float view of a byte colour), alpha as stored, clamped to 0..1.
pub(super) fn interpolate_color(colors: [[u8; 4]; 3], weights: [f64; 3]) -> [u8; 4] {
    let mut out = [0u8; 4];
    for (channel, value) in out.iter_mut().enumerate() {
        let to_float = |byte: u8| {
            let f = byte as f64 / 255.0;
            if channel < 3 { srgb_to_linear(f) } else { f }
        };
        let f = (0..3).map(|k| weights[k] * to_float(colors[k][channel])).sum::<f64>().clamp(0.0, 1.0);
        *value = unit_to_byte(if channel < 3 { linear_to_srgb(f) } else { f });
    }
    out
}

fn interpolate_uv(uvs: [[f32; 2]; 3], weights: [f64; 3]) -> [f32; 2] {
    [0, 1].map(|axis| (0..3).map(|k| weights[k] * uvs[k][axis] as f64).sum::<f64>() as f32)
}

/// [`plan_node_split`] of a mesh that is no node of a larger asset.
#[cfg(test)]
pub(crate) fn plan_split(
    mesh: &Mesh,
    materials: &Option<MtlFile>,
    material_indices: &[i32],
    slot_count: usize,
    parts: Option<&[CutPart]>,
) -> Option<SplitPlan> {
    plan_node_split(mesh, materials, material_indices, slot_count, parts, None)
}

/// The split of `mesh`, whose face `f` is in material slot `material_indices[f]`
/// of `slot_count` and in part `parts[f]` of the border cut (`None`: each face
/// is its own part). `None` when the mesh has no POM decal face; with no host
/// face (or none that binds) the plan has no split slot, all -1 and no layers.
/// `nodes`: the covers of the asset, when `mesh` is one node of it (the index).
pub(super) fn plan_node_split(
    mesh: &Mesh,
    materials: &Option<MtlFile>,
    material_indices: &[i32],
    slot_count: usize,
    parts: Option<&[CutPart]>,
    nodes: Option<(&NodeCovers, usize)>,
) -> Option<SplitPlan> {
    let roles = face_roles(mesh, materials);
    if !roles.contains(&SlotRole::PomDecal) {
        return None;
    }
    let position = |vertex: u32| mesh.positions[vertex as usize].map(f64::from);
    let corners = |face: usize| [0, 1, 2].map(|k| mesh.indices[face * 3 + k]);
    let host_faces = (0..roles.len()).filter(|&face| roles[face] == SlotRole::Host).collect::<Vec<_>>();
    let host_triangles = host_faces.iter().map(|&face| corners(face).map(position)).collect::<Vec<_>>();
    let tree = TriangleTree::new(host_triangles.clone());
    let part_of = |face: usize| parts.map_or(face, |parts| parts[face].id as usize);
    // A bound face hides the paint or light under it, so its stamp keeps its slot (WOR-3323, WOR-3597).
    let over_paint = faces_over_paint(mesh, materials, &tree, &host_triangles, part_of, nodes);

    // The POM decal triangles of each part, in face order.
    let mut part_faces: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for face in (0..roles.len()).filter(|&face| roles[face] == SlotRole::PomDecal) {
        part_faces.entry(part_of(face)).or_default().push(face);
    }
    let lights = face_values(mesh, materials, false, is_light);
    let reads_color = face_values(mesh, materials, false, |sub| sub.decoded_string_gen_mask().has_vertex_colors);
    // (decal face, host face, weights of the decal corners in the host triangle).
    let bind_part = |faces: &[usize], bound: &mut Vec<_>| {
        if faces.iter().any(|&face| over_paint[face]) {
            return;
        }
        // The lookup point: the centre of the part's largest triangle; its reach: the part's size
        // (its corners' largest distance from the first).
        let area = |face: usize| {
            let [a, b, c] = corners(face).map(position);
            length(cross(sub(b, a), sub(c, a)))
        };
        let largest = faces.iter().copied().fold(faces[0], |best, face| if area(face) > area(best) { face } else { best });
        let points = corners(largest).map(position);
        let centre = [0, 1, 2].map(|axis| (points[0][axis] + points[1][axis] + points[2][axis]) / 3.0);
        let part = faces.iter().map(|&face| corners(face).map(position)).collect::<Vec<_>>();
        let (normal, reach) = (newell_normal(&points), face_size(&part.concat()));
        let material = |index: usize| material_indices[host_faces[index]];
        let Some(host) = host_under(&tree, &host_triangles, centre, normal, reach, &part, material)
        else {
            return;
        };
        if let Some(uvs) = mesh.uvs.as_ref().filter(|_| lights[host_faces[host]]) {
            let light = |index: usize| {
                let face = host_faces[index];
                let colors = mesh.colors.as_ref().filter(|_| reads_color[face]);
                LightTriangle {
                    points: host_triangles[index],
                    uvs: corners(face).map(|vertex| uvs[vertex as usize]),
                    colors: colors.map(|colors| corners(face).map(|vertex| colors[vertex as usize])),
                }
            };
            let light_at = |point| {
                let (_, index) = surface_at(&tree, &host_triangles, point, normal, reach)?;
                (material(index) == material(host)).then(|| light(index))
            };
            if !copy_shows_light(&part, &light(host), light_at) {
                return;
            }
        }
        let host = host_faces[host];
        let [a, b, c] = corners(host).map(position);
        for &face in faces {
            let weights = corners(face).map(|vertex| plane_barycentric(position(vertex), a, b, c));
            let [Some(w0), Some(w1), Some(w2)] = weights else {
                break; // a degenerate host triangle: the part keeps its slot
            };
            bound.push((face, host, [w0, w1, w2]));
        }
    };
    let face_groups = part_faces.into_values().collect::<Vec<_>>();
    // Assign contiguous ranges to the export pool. The indexed collect keeps part order.
    let chunk_size = face_groups.len().div_ceil(rayon::current_num_threads()).max(1);
    let bound = face_groups
        .par_chunks(chunk_size)
        .map(|chunk| {
            let mut bound = Vec::new();
            for faces in chunk {
                bind_part(faces, &mut bound);
            }
            bound
        })
        .collect::<Vec<_>>();

    let mut pairs = BTreeMap::new();
    for &(face, host, _) in bound.iter().flatten() {
        pairs.insert((material_indices[face] as usize, material_indices[host] as usize), 0usize);
    }
    for (rank, slot) in pairs.values_mut().enumerate() {
        *slot = slot_count + rank;
    }
    let split_slots = pairs.keys().copied().collect::<Vec<_>>();
    let mut host_slots = vec![-1i32; slot_count];
    host_slots.extend(split_slots.iter().map(|&(_, host)| host as i32));
    let mut new_indices = material_indices.to_vec();
    for &(face, host, _) in bound.iter().flatten() {
        new_indices[face] = pairs[&(material_indices[face] as usize, material_indices[host] as usize)] as i32;
    }

    let any_bound = bound.iter().any(|chunk| !chunk.is_empty());
    let uv_layer = |uvs: &Option<Vec<[f32; 2]>>| {
        let uvs = uvs.as_ref().filter(|_| any_bound)?;
        let plain = |vertex: u32| uvs.get(vertex as usize).copied().map(uv_to_blender).unwrap_or([0.0; 2]);
        let mut layer = mesh.indices.iter().map(|&vertex| plain(vertex)).collect::<Vec<_>>();
        for &(face, host, weights) in bound.iter().flatten() {
            let host_uvs = corners(host).map(plain);
            for k in 0..3 {
                layer[face * 3 + k] = interpolate_uv(host_uvs, weights[k]);
            }
        }
        Some(layer)
    };
    let host_color = mesh.colors.as_ref().filter(|_| any_bound).map(|colors| {
        let plain = |vertex: u32| colors.get(vertex as usize).copied().unwrap_or([255; 4]);
        let mut layer = mesh.indices.iter().map(|&vertex| plain(vertex)).collect::<Vec<_>>();
        for &(face, host, weights) in bound.iter().flatten() {
            let host_colors = corners(host).map(plain);
            for k in 0..3 {
                layer[face * 3 + k] = interpolate_color(host_colors, weights[k]);
            }
        }
        layer
    });
    let source_size = parts.map(|parts| {
        let mut sizes = parts.iter().map(|part| part.source_size).collect::<Vec<_>>();
        bound.iter().flatten().for_each(|&(face, ..)| sizes[face] = 0.0);
        sizes
    });
    Some(SplitPlan {
        material_indices: new_indices,
        split_slots,
        host_slots,
        host_uv: uv_layer(&mesh.uvs),
        host_uv2: uv_layer(&mesh.secondary_uvs),
        host_color,
        decal_tangent: mesh.tangents.as_ref().map(|tangents| {
            mesh.indices.iter().map(|&vertex| tangents[vertex as usize]).collect()
        }),
        source_size: source_size
            .filter(|sizes| sizes.iter().any(|&size| size > 0.0))
            .map(|sizes| sizes.into_iter().flat_map(|size| [size; 3]).collect()),
    })
}

/// One corner layer's block pointers and data.
#[derive(Debug, Clone)]
struct Layer {
    name: &'static str,
    data_type: i16,
    name_ptr: u64,
    array_ptr: u64,
    raw_ptr: u64,
    data: Vec<u8>,
}

/// The split of one mesh with its block pointers: the host layers and the
/// host-slots property.
#[derive(Debug, Clone)]
pub(super) struct DecalHostLayers {
    loops: usize,
    layers: Vec<Layer>,
    properties: IdPropBlocks,
    material_indices: Vec<i32>,
    split_slots: Vec<(usize, usize)>,
}

impl DecalHostLayers {
    /// The split ([`plan_node_split`]) of `mesh` on the faces the writer writes
    /// (`polys`, whose polygons are the cut parts), or `None` when it has no
    /// POM decal face.
    pub fn allocate(
        ptrs: &mut PtrAlloc,
        mesh: &Mesh,
        polys: &Polygons,
        materials: &Option<MtlFile>,
        material_indices: &[i32],
        source_ids: &[Option<u32>],
        parts: Option<&[CutPart]>,
        nodes: Option<(&NodeCovers, usize)>,
    ) -> Option<Self> {
        let plan = plan_node_split(mesh, materials, material_indices, source_ids.len(), parts, nodes)?;
        let mut values: Vec<(&'static str, i16, Vec<u8>)> = Vec::new();
        if let Some(uv) = &plan.host_uv {
            values.push((HOST_UV_LAYER, ATTR_TYPE_FLOAT2, floats2_data(&polys.corners(uv))));
        }
        if let Some(uv) = &plan.host_uv2 {
            values.push((HOST_UV2_LAYER, ATTR_TYPE_FLOAT2, floats2_data(&polys.corners(uv))));
        }
        if let Some(color) = &plan.host_color {
            values.push((HOST_COLOR_LAYER, ATTR_TYPE_BYTE_COLOR, bytes4_data(&polys.corners(color))));
        }
        if let Some(tangent) = &plan.decal_tangent {
            values.push((DECAL_TANGENT_LAYER, ATTR_TYPE_FLOAT_COLOR, floats4_data(&polys.corners(tangent))));
        }
        if let Some(sizes) = &plan.source_size {
            let data = polys.corners(sizes).into_iter().flat_map(f32::to_le_bytes).collect();
            values.push((SOURCE_SIZE_LAYER, ATTR_TYPE_FLOAT, data));
        }
        let layers = values
            .into_iter()
            .map(|(name, data_type, data)| Layer {
                name,
                data_type,
                name_ptr: ptrs.alloc(),
                array_ptr: ptrs.alloc(),
                raw_ptr: ptrs.alloc(),
                data,
            })
            .collect();
        let host_material_ids = plan.host_slots.iter().map(|&host| {
            usize::try_from(host)
                .ok()
                .and_then(|slot| source_ids[slot])
                .map_or(-1, |id| id as i32)
        }).collect();
        let properties = allocate_idprop_blocks(
            ptrs,
            vec![
                (HOST_SLOTS_PROPERTY.to_string(), IdPropValue::IntArray(plan.host_slots)),
                (HOST_MATERIAL_IDS_PROPERTY.to_string(), IdPropValue::IntArray(host_material_ids)),
                (HOST_CUT_PROPERTY.to_string(), IdPropValue::Int(HOST_CUT_VALUE)),
            ],
        )?;
        Some(Self {
            loops: polys.loops(),
            layers,
            properties,
            material_indices: polys.faces_of(&plan.material_indices),
            split_slots: plan.split_slots,
        })
    }

    /// The material slot of each face after the split.
    pub fn material_indices(&self) -> &[i32] {
        &self.material_indices
    }

    /// (decal slot, host slot) of each split slot, appended after the mesh's own slots.
    pub fn split_slots(&self) -> &[(usize, usize)] {
        &self.split_slots
    }

    /// The mesh ID's `properties` pointer.
    pub fn properties_ptr(&self) -> u64 {
        self.properties.root_ptr
    }

    /// The number of `Attribute` entries ([`Self::attributes`]).
    pub fn len(&self) -> u32 {
        self.layers.len() as u32
    }

    /// The `Attribute` structs for the mesh's attribute array.
    pub fn attributes(&self) -> Vec<u8> {
        self.layers
            .iter()
            .flat_map(|layer| build_attribute(layer.name_ptr, layer.data_type, ATTR_DOMAIN_CORNER, layer.array_ptr))
            .collect()
    }

    /// Write the property blocks, then each layer's name, `AttributeArray` and raw data.
    pub fn write(&self, out: &mut Vec<u8>) {
        write_idprop_blocks(out, &self.properties);
        for layer in &self.layers {
            let name = format!("{}\0", layer.name);
            write_block(out, b"DATA", 0, layer.name_ptr, 1, name.as_bytes());
            write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, layer.array_ptr, 1,
                &build_attribute_array(layer.raw_ptr, self.loops as i64));
            write_block(out, b"DATA", 0, layer.raw_ptr, 1, &layer.data);
        }
    }
}
