//! Hull parts that the hull mesh lacks and another mesh of the ship still has.
//!
//! [`add_missing_hull_parts`] merges the checked-in entries for a hull
//! (`data/hull_part_repairs.json`, provenance in `data/hull_part_repairs.notes.md`)
//! into its mesh. An entry names a loose part by the box it fills in a source
//! mesh. Each part gets its own hull node, at the centre of its box, and draws
//! with the hull's material of the same name. An entry that the game data no
//! longer fits is skipped and logged.
use std::collections::HashMap;

use glam::{Affine3A, Mat4, Vec3};
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use super::nmc_bridge::{compute_nmc_world_transforms, mat3x4_from_mat4};
use crate::mtl::MtlFile;
use crate::nmc::{NmcNode, NodeMeshCombo};
use crate::types::Mesh;

/// How far a part's box may be from the entry's box (the entries have 1 cm steps).
const BOX_TOLERANCE_M: f32 = 0.02;
/// A decal floats this close above the part that it belongs to.
const DECAL_GAP_M: f32 = 0.1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Repairs {
    hulls: Vec<HullEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HullEntry {
    hull: String,
    source: String,
    #[allow(dead_code)] // for the reader of the data file
    evidence: String,
    parts: Vec<PartEntry>,
    mirrored: Vec<MirrorEntry>,
}

/// The loose part of `node` that fills the box `min`..`max` (ship space).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartEntry {
    name: String,
    node: String,
    min: [f32; 3],
    max: [f32; 3],
}

/// A left-right mirror of the part `of`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorEntry {
    name: String,
    of: String,
    without_materials: Vec<String>,
    #[allow(dead_code)]
    evidence: String,
}

fn built_in() -> Repairs {
    serde_json::from_str(include_str!("../../data/hull_part_repairs.json"))
        .expect("the checked-in hull_part_repairs.json is valid")
}

/// Merge the parts that `hull_path` lacks into its mesh and node table.
pub(super) fn add_missing_hull_parts(
    p4k: &MappedP4k,
    hull_path: &str,
    materials: Option<&MtlFile>,
    mesh: &mut Mesh,
    hull: &mut NodeMeshCombo,
) {
    for entry in built_in().hulls.iter().filter(|entry| same_path(&entry.hull, hull_path)) {
        // The boxes fit full detail only: the corners move with each lower level.
        let opts = super::ExportOptions {
            material_mode: super::MaterialMode::Colors,
            lod_level: 0,
            ..Default::default()
        };
        let source = super::entity_export::load_single_mesh(
            p4k,
            &entry.source,
            "",
            &opts,
            &mut super::PngCache::new(),
            false,
        );
        match source {
            Ok((source, Some(source_materials), _, Some(nodes))) => {
                add_parts(entry, &source, &source_materials, &nodes, materials, mesh, hull);
            }
            Ok(_) => log::warn!("hull parts: {} has no nodes or no materials", entry.source),
            Err(error) => log::warn!("hull parts: {} did not load: {error}", entry.source),
        }
    }
}

pub(super) fn same_path(a: &str, b: &str) -> bool {
    let key = |path: &str| {
        let path = path.replace('\\', "/").to_ascii_lowercase();
        path.strip_prefix("data/").map(str::to_string).unwrap_or(path)
    };
    key(a) == key(b)
}

fn add_parts(
    entry: &HullEntry,
    source: &Mesh,
    source_materials: &MtlFile,
    source_nodes: &NodeMeshCombo,
    hull_materials: Option<&MtlFile>,
    mesh: &mut Mesh,
    hull: &mut NodeMeshCombo,
) {
    let mut found: HashMap<&str, Mesh> = HashMap::new();
    for part in &entry.parts {
        match cut_part(part, source, source_nodes) {
            Some(cut) => {
                found.insert(&part.name, cut);
            }
            None => log::warn!("hull part '{}': no loose part of {} fills its box", part.name, entry.source),
        }
    }
    for mirror in &entry.mirrored {
        if let Some(original) = found.get(mirror.of.as_str()) {
            let kept: Vec<usize> = (0..original.submeshes.len())
                .filter(|&i| {
                    let name = material_name(source_materials, original.submeshes[i].material_id);
                    !mirror.without_materials.iter().any(|skip| name.is_some_and(|name| name.eq_ignore_ascii_case(skip)))
                })
                .collect();
            let mut part = original.subset(&kept).0;
            mirror_left_right(&mut part);
            found.insert(&mirror.name, part);
        }
    }
    let names = entry.parts.iter().map(|part| &part.name).chain(entry.mirrored.iter().map(|part| &part.name));
    for name in names {
        let Some(mut part) = found.remove(name.as_str()) else { continue };
        if hull.nodes.iter().any(|node| node.name.eq_ignore_ascii_case(name)) {
            log::info!("hull part '{name}' is not needed: the hull has it");
        } else if let Err(reason) = use_hull_materials(&mut part, source_materials, hull_materials) {
            log::warn!("hull part '{name}' skipped: {reason}");
        } else if mesh.tangents.is_some() && part.tangents.is_none() {
            // Merging would drop the tangents of the whole hull.
            log::warn!("hull part '{name}' skipped: it has no tangents and the hull has");
        } else if attach(name, part, mesh, hull) {
            log::info!("hull part '{name}' taken from {}", entry.source);
        }
    }
}

/// The loose part of the entry with its decals, in ship space.
fn cut_part(entry: &PartEntry, source: &Mesh, nodes: &NodeMeshCombo) -> Option<Mesh> {
    let node = nodes.nodes.iter().position(|node| node.name.eq_ignore_ascii_case(&entry.node))?;
    let on_node: Vec<usize> = (0..source.submeshes.len())
        .filter(|&i| source.submeshes[i].node_parent_index as usize == node)
        .collect();
    let mut mesh = source.subset(&on_node).0;
    let to_ship = *compute_nmc_world_transforms(nodes).get(node)?;
    mesh.transform(Affine3A::from_mat4(to_ship));

    let (min, max) = (Vec3::from(entry.min), Vec3::from(entry.max));
    let points: Vec<Vec3> = mesh.positions.iter().map(|&p| p.into()).collect();
    let loose = loose_parts(&points, &mesh.indices);
    let bounds: Vec<(Vec3, Vec3)> = loose.iter().map(|triangles| bounds(&points, triangles)).collect();
    let body = bounds.iter().position(|&(lo, hi)| {
        (lo - min).abs().max_element() <= BOX_TOLERANCE_M && (hi - max).abs().max_element() <= BOX_TOLERANCE_M
    })?;
    let on_body = |triangles: &[[u32; 3]]| {
        triangles.iter().flatten().all(|&corner| {
            loose[body]
                .iter()
                .any(|t| distance(points[corner as usize], t.map(|i| points[i as usize])) <= DECAL_GAP_M)
        })
    };
    let kept: std::collections::HashSet<[u32; 3]> = loose
        .iter()
        .enumerate()
        .filter(|&(i, triangles)| {
            let (lo, hi) = bounds[i];
            let inside = (lo - min).min_element() >= -DECAL_GAP_M && (max - hi).min_element() >= -DECAL_GAP_M;
            i == body || (inside && on_body(triangles))
        })
        .flat_map(|(_, triangles)| triangles.iter().copied())
        .collect();
    keep_triangles(&mut mesh, &kept);
    let every = (0..mesh.submeshes.len()).collect::<Vec<_>>();
    Some(mesh.subset(&every).0)
}

/// Triangles in groups that share corner positions (to 1 mm).
fn loose_parts(points: &[Vec3], indices: &[u32]) -> Vec<Vec<[u32; 3]>> {
    let mut ids: HashMap<[i32; 3], usize> = HashMap::new();
    let corner: Vec<usize> = points
        .iter()
        .map(|p| {
            let next = ids.len();
            *ids.entry((*p * 1000.0).round().as_ivec3().to_array()).or_insert(next)
        })
        .collect();
    let mut parent: Vec<usize> = (0..ids.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for t in indices.chunks_exact(3) {
        let first = root(&mut parent, corner[t[0] as usize]);
        for &other in &t[1..] {
            let other = root(&mut parent, corner[other as usize]);
            parent[other] = first;
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<[u32; 3]>> = Default::default();
    for t in indices.chunks_exact(3) {
        groups.entry(root(&mut parent, corner[t[0] as usize])).or_default().push([t[0], t[1], t[2]]);
    }
    groups.into_values().collect()
}

fn bounds(points: &[Vec3], triangles: &[[u32; 3]]) -> (Vec3, Vec3) {
    triangles
        .iter()
        .flatten()
        .map(|&i| points[i as usize])
        .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// Distance from `p` to the triangle.
fn distance(p: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
    let to_edge = |from: Vec3, to: Vec3| {
        let edge = to - from;
        if edge == Vec3::ZERO {
            return p.distance(from);
        }
        let along = ((p - from).dot(edge) / edge.length_squared()).clamp(0.0, 1.0);
        p.distance(from + edge * along)
    };
    let normal = (b - a).cross(c - a);
    let inside = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|&(from, to)| (to - from).cross(p - from).dot(normal) >= 0.0);
    if inside && normal != Vec3::ZERO {
        (p - a).dot(normal.normalize()).abs()
    } else {
        to_edge(a, b).min(to_edge(b, c)).min(to_edge(c, a))
    }
}

/// Drop every triangle that is not in `kept`; submeshes keep their order.
fn keep_triangles(mesh: &mut Mesh, kept: &std::collections::HashSet<[u32; 3]>) {
    let mut indices = Vec::new();
    for submesh in &mut mesh.submeshes {
        let range = submesh.first_index as usize..(submesh.first_index + submesh.num_indices) as usize;
        submesh.first_index = indices.len() as u32;
        for t in mesh.indices[range].chunks_exact(3).filter(|t| kept.contains(&[t[0], t[1], t[2]])) {
            indices.extend_from_slice(t);
        }
        submesh.num_indices = indices.len() as u32 - submesh.first_index;
    }
    mesh.indices = indices;
}

/// Mirror across the ship's centre plane (x = 0), with the faces still outward.
fn mirror_left_right(mesh: &mut Mesh) {
    mesh.transform(Affine3A::from_scale(Vec3::new(-1.0, 1.0, 1.0)));
    for triangle in mesh.indices.chunks_exact_mut(3) {
        triangle.swap(1, 2);
    }
    for tangent in mesh.tangents.iter_mut().flatten() {
        tangent[3] = -tangent[3];
    }
}

fn material_name(materials: &MtlFile, slot: u32) -> Option<&str> {
    materials.materials.get(slot as usize).map(|material| material.name.as_str())
}

/// Point each submesh at the hull material of the same name. Without hull
/// materials the export draws none, so the slots do not matter.
fn use_hull_materials(part: &mut Mesh, source: &MtlFile, hull: Option<&MtlFile>) -> Result<(), String> {
    let Some(hull) = hull else { return Ok(()) };
    for submesh in &mut part.submeshes {
        let name = material_name(source, submesh.material_id)
            .ok_or_else(|| format!("the source has no material {}", submesh.material_id))?;
        let slot = hull
            .materials
            .iter()
            .position(|material| material.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("the hull has no material '{name}'"))?;
        submesh.material_name = Some(hull.materials[slot].name.clone());
        submesh.material_id = slot as u32;
        submesh.source_material_id = Some(slot as u32);
    }
    Ok(())
}

/// Add `part` (ship space) below the hull root, with a node at its centre.
fn attach(name: &str, mut part: Mesh, mesh: &mut Mesh, hull: &mut NodeMeshCombo) -> bool {
    let Some(root) = hull.nodes.iter().position(|node| node.parent_index.is_none()) else {
        return false;
    };
    let ship_box = (part.model_min, part.model_max);
    let centre = (Vec3::from(ship_box.0) + Vec3::from(ship_box.1)) / 2.0;
    part.transform(Affine3A::from_translation(-centre));
    let local = compute_nmc_world_transforms(hull)[root].inverse() * Mat4::from_translation(centre);
    for submesh in &mut part.submeshes {
        submesh.node_parent_index = hull.nodes.len() as u16;
    }
    hull.nodes.push(NmcNode {
        name: name.to_string(),
        parent_index: Some(root as u16),
        bone_to_world: mat3x4_from_mat4(local),
        world_to_bone: mat3x4_from_mat4(local.inverse()),
        scale: [1.0; 3],
        geometry_type: 0,
        properties: Default::default(),
    });
    // The hull's model box is in ship space; its scaling box is for its own file.
    (part.model_min, part.model_max) = ship_box;
    (part.scaling_min, part.scaling_max) = (mesh.scaling_min, mesh.scaling_max);
    mesh.merge_from(part);
    true
}

#[cfg(test)]
#[path = "hull_parts_tests.rs"]
mod tests;
