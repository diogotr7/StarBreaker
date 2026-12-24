//! Decals whose LOD0 texture coordinates are broken in the game file take
//! those of LOD1 (WOR-3616).
//!
//! In some geometry files a node's LOD0 was unwrapped again by a tool: every
//! material of the node then has the same texture density, and its decals no
//! longer lie on their stamps in the decal texture (the dashes on the hinge
//! covers of a Corsair, which are solid lines in LOD1).
//!
//! - [`take_lod1_decal_uvs`]: find those decals and give each face the
//!   coordinates (and tangents, which follow them) of the LOD1 face under it.
//!   The LOD0 shape stays. `entity_export::load_single_mesh` calls it on every
//!   LOD0 mesh; LOD1 is loaded only for a mesh that has a suspect decal.
//! - [`DecalPart`]: one decal, a (node, material slot) pair.
//!
//! "Always take LOD1" is wrong: some files have good decals in LOD0 and broken
//! ones in LOD1. The limits below come from a comparison of LOD0 and LOD1 in
//! about 6,700 ship, ship part and ground vehicle files (WOR-3605); the census
//! is `cargo run -p starbreaker-3d --example decal_lod_uv_census`.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::blend_assembly::decal_host::plane_barycentric;
use super::blend_assembly::decal_host_polygon::{blend_vertex, cross, dot, length, scale, sub, Vec3};
use super::blend_assembly::nearest_triangle::closest_point_on_triangle;
use crate::mtl::MtlFile;
use crate::types::Mesh;

/// The densest material of a node has at most this times the density of the
/// least dense one when a tool unwrapped the node as a whole. An authored node
/// tiles each material at its own density.
const ONE_UNWRAP_SPREAD: f64 = 1.2;
/// A material with less area on a node than this (square metres, 7 x 7 cm) has
/// no density to compare: it is a few slivers, whose own density says nothing
/// about the unwrap (two such materials on the KLWE size 3 laser repeater).
/// The WOR-3605 comparison left these out too.
const MIN_AREA_M2: f64 = 0.005;
/// A broken decal has less than this part of its LOD1 density: the unwrap
/// spreads the whole node over one texture, an authored decal fills its stamp.
const LOST_DENSITY: f64 = 1.0 / 3.0;
/// A decal corner within this distance (metres, per axis) of a LOD1 corner is
/// the same corner: it covers the 16-bit position steps of both files.
const SAME_PLACE_M: f64 = 0.004;
/// Coordinates within this distance (per axis) are the same.
const SAME_UV: f64 = 0.02;
/// The two LODs can be compared when they share this many corners...
const MIN_SHARED_CORNERS: usize = 8;
/// ...and this part of the decal's corners. Fewer: LOD1 left out stamps of the
/// decal, and their faces would get made-up coordinates. In the live files the
/// broken decals that LOD1 has whole share 49% or more, those of the Sabre
/// Firebird's left outer bomb bay door (no plate in LOD1) 34% (WOR-3616; the
/// 30% of WOR-3605 was measured on positions without the decoder's minimum
/// half extent, see `dequant`).
const MIN_SHARED_PART: f64 = 0.4;
/// The part of the shared corners that may keep their coordinates. In the
/// comparison a broken decal keeps at most 1%, the next decal keeps 35%.
const MAX_KEPT_PART: f64 = 0.05;
/// How much farther (metres) a LOD1 face that points sideways counts; one that
/// points the other way counts twice this. It keeps a decal on its own side of
/// a thin panel. The value of the WOR-3605 test render.
const SIDEWAYS_FACE_M: f64 = 0.05;
/// Corners of one vertex whose new coordinates agree to this step (a fraction
/// of the texture) stay one vertex.
const UV_STEP: f64 = 1.0 / 65536.0;

/// A decal of a mesh: a node index and a material slot.
pub type DecalPart = (u16, u32);

/// The new values of one index slot.
struct Corner {
    slot: usize,
    uv: [f32; 2],
    tangent: Option<[f32; 4]>,
}

/// Give the decals of the LOD0 `mesh` whose texture coordinates are broken
/// those of LOD1 (see the module docs) and return these decals. `mesh` and the
/// result of `load_lod1` still have the material slots of their files.
pub fn take_lod1_decal_uvs(
    mesh: &mut Mesh,
    materials: Option<&MtlFile>,
    load_lod1: impl FnOnce() -> Option<Mesh>,
) -> Vec<DecalPart> {
    let Some(materials) = materials else { return Vec::new() };
    let parts = faces_by_part(mesh);
    let suspects = one_unwrap_decals(mesh, &parts, materials);
    if suspects.is_empty() {
        return Vec::new();
    }
    let Some(lod1) = load_lod1() else { return Vec::new() };
    let lod1_parts = faces_by_part(&lod1);

    let mut changed = Vec::new();
    let mut corners = Vec::new();
    for (part, density) in suspects {
        let (faces, Some(lod1_faces)) = (&parts[&part], lod1_parts.get(&part)) else { continue };
        let lost = texture_density(&lod1, lod1_faces).is_some_and(|lod1_density| density < lod1_density * LOST_DENSITY);
        if !lost || !shared_corners_moved(mesh, faces, &lod1, lod1_faces) {
            continue;
        }
        let new = corners_from(mesh, faces, &lod1, lod1_faces);
        if !new.is_empty() {
            corners.extend(new);
            changed.push(part);
        }
    }
    write_corners(mesh, corners);
    changed
}

/// The triangles (first index slot of each) of every (node, material slot).
fn faces_by_part(mesh: &Mesh) -> BTreeMap<DecalPart, Vec<usize>> {
    let mut parts: BTreeMap<DecalPart, Vec<usize>> = BTreeMap::new();
    for submesh in &mesh.submeshes {
        let start = submesh.first_index as usize;
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        let faces = (start..end).step_by(3).filter(|&slot| {
            slot + 3 <= end && mesh.indices[slot..slot + 3].iter().all(|&v| (v as usize) < mesh.positions.len())
        });
        parts.entry((submesh.node_parent_index, submesh.material_id)).or_default().extend(faces);
    }
    parts
}

/// The decals (with their density) of the nodes whose materials, two or more,
/// all have the same texture density (tiny ones do not count).
fn one_unwrap_decals(
    mesh: &Mesh,
    parts: &BTreeMap<DecalPart, Vec<usize>>,
    materials: &MtlFile,
) -> Vec<(DecalPart, f64)> {
    let is_decal = |slot: u32| materials.materials.get(slot as usize).is_some_and(|m| m.is_decal());
    let nodes: HashSet<u16> = parts.keys().filter(|(_, slot)| is_decal(*slot)).map(|&(node, _)| node).collect();
    let mut by_node: BTreeMap<u16, Vec<(DecalPart, f64)>> = BTreeMap::new();
    for (&part, faces) in parts.iter().filter(|((node, _), _)| nodes.contains(node)) {
        if let Some(density) = texture_density(mesh, faces) {
            by_node.entry(part.0).or_default().push((part, density));
        }
    }
    by_node
        .into_values()
        .filter(|node| {
            let (min, max) = node.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), &(_, d)| (lo.min(d), hi.max(d)));
            node.len() >= 2 && min > 0.0 && max <= min * ONE_UNWRAP_SPREAD
        })
        .flatten()
        .filter(|((_, slot), _)| is_decal(*slot))
        .collect()
}

/// Texture lengths per metre: the area-weighted median over the faces. `None`
/// without coordinates or with less than [`MIN_AREA_M2`].
fn texture_density(mesh: &Mesh, faces: &[usize]) -> Option<f64> {
    let uvs = mesh.uvs.as_ref()?;
    let mut densities = faces
        .iter()
        .filter_map(|&slot| {
            let [a, b, c] = triangle(mesh, slot);
            let area = length(cross(sub(b, a), sub(c, a))) / 2.0;
            let [a, b, c] = [0, 1, 2].map(|k| uvs[mesh.indices[slot + k] as usize].map(f64::from));
            let uv_area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0;
            (area > 0.0).then(|| ((uv_area / area).sqrt(), area))
        })
        .collect::<Vec<_>>();
    densities.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total = densities.iter().map(|&(_, area)| area).sum::<f64>();
    if total < MIN_AREA_M2 {
        return None;
    }
    let mut sum = 0.0;
    densities
        .iter()
        .find(|&&(_, area)| {
            sum += area;
            sum >= total / 2.0
        })
        .map(|&(density, _)| density)
}

/// Whether the two LODs share enough corners to compare them, and almost none
/// of the shared corners has the same coordinates in both.
fn shared_corners_moved(mesh: &Mesh, faces: &[usize], lod1: &Mesh, lod1_faces: &[usize]) -> bool {
    let (corners, mut others) = (part_corners(mesh, faces), part_corners(lod1, lod1_faces));
    others.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let near = |a: &[f64], b: &[f64], limit: f64| a.iter().zip(b).all(|(a, b)| (a - b).abs() < limit);
    let (mut shared, mut kept) = (0, 0);
    for (position, uv) in &corners {
        let first = others.partition_point(|(other, _)| other[0] <= position[0] - SAME_PLACE_M);
        let mut same_place = others[first..]
            .iter()
            .take_while(|(other, _)| other[0] < position[0] + SAME_PLACE_M)
            .filter(|(other, _)| near(position, other, SAME_PLACE_M))
            .peekable();
        shared += usize::from(same_place.peek().is_some());
        kept += usize::from(same_place.any(|(_, other)| near(uv, other, SAME_UV)));
    }
    shared >= MIN_SHARED_CORNERS
        && shared as f64 >= corners.len() as f64 * MIN_SHARED_PART
        && kept as f64 <= shared as f64 * MAX_KEPT_PART
}

/// Position and coordinates of each vertex the faces use.
fn part_corners(mesh: &Mesh, faces: &[usize]) -> Vec<(Vec3, [f64; 2])> {
    let mut vertices = faces.iter().flat_map(|&slot| &mesh.indices[slot..slot + 3]).copied().collect::<Vec<_>>();
    vertices.sort_unstable();
    vertices.dedup();
    let uvs = mesh.uvs.as_deref().unwrap_or_default();
    vertices
        .into_iter()
        .filter_map(|v| Some((mesh.positions[v as usize].map(f64::from), uvs.get(v as usize)?.map(f64::from))))
        .collect()
}

/// The new corners of `faces`: each face takes the texture plane of the LOD1
/// face nearest to its middle.
fn corners_from(mesh: &Mesh, faces: &[usize], lod1: &Mesh, lod1_faces: &[usize]) -> Vec<Corner> {
    let Some(lod1_uvs) = lod1.uvs.as_ref() else { return Vec::new() };
    let lod1_tangents = mesh.tangents.as_ref().and(lod1.tangents.as_ref());
    let targets = lod1_faces
        .iter()
        .map(|&slot| (slot, triangle(lod1, slot)))
        .filter(|(_, [a, b, c])| plane_barycentric(*a, *a, *b, *c).is_some())
        .map(|(slot, corners)| (slot, corners, normal(corners)))
        .collect::<Vec<_>>();
    let mut new = Vec::with_capacity(faces.len() * 3);
    for &slot in faces {
        let corners = triangle(mesh, slot);
        let middle = [0, 1, 2].map(|axis| corners.iter().map(|corner| corner[axis]).sum::<f64>() / 3.0);
        let facing = normal(corners);
        let distance = |[a, b, c]: [Vec3; 3], other: Vec3| {
            length(sub(closest_point_on_triangle(middle, a, b, c), middle)) + SIDEWAYS_FACE_M * (1.0 - dot(facing, other))
        };
        let nearest = targets
            .iter()
            .map(|(target, points, other)| (target, points, distance(*points, *other)))
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let Some((&target, &[a, b, c], _)) = nearest else { continue };
        let source = [0, 1, 2].map(|k| lod1.indices[target + k] as usize);
        for (k, corner) in corners.into_iter().enumerate() {
            let Some(weights) = plane_barycentric(corner, a, b, c) else { continue };
            let uv = [0, 1].map(|axis| (0..3).map(|i| weights[i] * f64::from(lod1_uvs[source[i]][axis])).sum::<f64>() as f32);
            let tangent = lod1_tangents.map(|tangents| blend_tangent(source.map(|v| tangents[v]), weights));
            new.push(Corner { slot: slot + k, uv, tangent });
        }
    }
    new
}

/// The tangent at `weights` of a face. A corner past the face's edge takes the
/// value on the edge; the sign is that of the heaviest corner.
fn blend_tangent(tangents: [[f32; 4]; 3], weights: [f64; 3]) -> [f32; 4] {
    let weights = weights.map(|w| w.max(0.0));
    let axis = [0, 1, 2].map(|k| (0..3).map(|i| weights[i] * f64::from(tangents[i][k])).sum::<f64>());
    let heaviest = (0..3).max_by(|&a, &b| weights[a].total_cmp(&weights[b])).unwrap_or(0);
    let [x, y, z] = unit(axis).map(|c| c as f32);
    [x, y, z, tangents[heaviest][3]]
}

/// Write the new corners. A vertex that other faces use, or whose corners got
/// different coordinates, is copied to the end of the vertex streams.
fn write_corners(mesh: &mut Mesh, corners: Vec<Corner>) {
    if corners.is_empty() {
        return;
    }
    let slots: HashSet<usize> = corners.iter().map(|corner| corner.slot).collect();
    let mut in_use: HashSet<u32> =
        mesh.indices.iter().enumerate().filter(|(slot, _)| !slots.contains(slot)).map(|(_, &v)| v).collect();
    let mut written: HashMap<(u32, [i64; 2], bool), u32> = HashMap::new();
    for Corner { slot, uv, tangent } in corners {
        let old = mesh.indices[slot];
        let key = (old, uv.map(|c| (f64::from(c) / UV_STEP).round() as i64), tangent.is_some_and(|t| t[3] < 0.0));
        let vertex = *written.entry(key).or_insert_with(|| {
            let vertex = if in_use.insert(old) {
                old
            } else {
                let position = mesh.positions[old as usize].map(f64::from);
                blend_vertex(mesh, &[(old, 1.0)], position)
            };
            if let Some(uvs) = mesh.uvs.as_mut() {
                uvs[vertex as usize] = uv;
            }
            if let (Some(tangents), Some(tangent)) = (mesh.tangents.as_mut(), tangent) {
                tangents[vertex as usize] = tangent;
            }
            vertex
        });
        mesh.indices[slot] = vertex;
    }
}

fn triangle(mesh: &Mesh, slot: usize) -> [Vec3; 3] {
    [0, 1, 2].map(|k| mesh.positions[mesh.indices[slot + k] as usize].map(f64::from))
}

/// The unit normal of a triangle, or zero without area.
fn normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    unit(cross(sub(b, a), sub(c, a)))
}

fn unit(v: Vec3) -> Vec3 {
    let len = length(v);
    if len == 0.0 { v } else { scale(v, 1.0 / len) }
}

#[cfg(test)]
#[path = "decal_lod_uvs_tests.rs"]
mod tests;
