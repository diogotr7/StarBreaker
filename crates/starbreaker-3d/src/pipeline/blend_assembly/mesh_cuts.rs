//! Bounded, ordered decal cutting for ship meshes and alternate paint splits.
//! `collect_ship_meshes` selects the winning geometry before dispatching cuts.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;

use super::paint_table::HULL;
use super::{AssetSpace, MeshDataEntry};
use crate::{mtl::MtlFile, nmc::NodeMeshCombo, types::Mesh};

/// Bound the number of prepared meshes and concurrent cut scratch buffers.
pub(super) const CUT_BATCH_SIZE: usize = 4;

pub(super) struct MeshToCut {
    pub mesh: Mesh,
    pub materials: Option<MtlFile>,
    pub nmc: Option<NodeMeshCombo>,
    pub space: AssetSpace,
}

pub(super) type CutJob<'a, T> = (&'a str, T, MeshToCut);

/// Rayon collects this indexed iterator in input order. Emit timing lines on
/// the caller thread, after all jobs in the batch have finished. Each worker
/// calls `finish` on its cut before returning the result.
pub(super) fn cut_batch<'a, T: Send, R: Send, F>(
    jobs: Vec<CutJob<'a, T>>,
    finish: F,
) -> impl Iterator<Item = R> + use<'a, T, R, F>
where
    F: Fn(&'a str, T, MeshDataEntry) -> R + Sync,
{
    let cut: Vec<_> = jobs.into_par_iter().map(|(name, tag, job)| {
        let start = Instant::now();
        let entry = MeshDataEntry::new(job.mesh, job.materials, job.nmc, job.space);
        let elapsed = start.elapsed();
        (name, finish(name, tag, entry), elapsed)
    }).collect();
    cut.into_iter().map(|(name, result, elapsed)| {
        MeshDataEntry::log_cut_time(name, elapsed);
        result
    })
}

#[derive(Default)]
pub(super) struct ShipMeshes {
    pub meshes: HashMap<String, Arc<MeshDataEntry>>,
    pub child_meshes: HashMap<String, Arc<MeshDataEntry>>,
    pub uncut: HashMap<String, Mesh>,
    pub child_assets: Vec<String>,
}

/// Prepare the hull and every child serially, including those whose cuts are
/// superseded. The paint pass separately keeps the last repainted geometry.
pub(super) fn collect_ship_meshes(
    hull: &str,
    children: &[String],
    repainted: &HashSet<i32>,
    mut prepare: impl FnMut(i32) -> MeshToCut,
) -> ShipMeshes {
    let parts: Vec<_> = std::iter::once((HULL, hull))
        .chain((0..).zip(children.iter().map(String::as_str)))
        .map(|(place, name)| (place, name, name.to_ascii_lowercase()))
        .collect();
    let mut last = HashMap::new();
    for (place, _, key) in &parts {
        last.insert(key.as_str(), *place);
    }

    let mut out = ShipMeshes::default();
    let mut batch = Vec::new();
    for (place, name, key) in &parts {
        if *place != HULL {
            out.child_assets.push(key.clone());
        }
        let job = prepare(*place);
        let wins_cut = last[key.as_str()] == *place;
        if !wins_cut {
            if repainted.contains(place) {
                out.uncut.insert(key.clone(), job.mesh);
            }
            continue;
        }
        if repainted.contains(place) {
            out.uncut.insert(key.clone(), job.mesh.clone());
        }
        batch.push((*name, (*place, key), job));
        if batch.len() == CUT_BATCH_SIZE {
            out.insert_cuts(std::mem::take(&mut batch));
        }
    }
    out.insert_cuts(batch);
    out
}

impl ShipMeshes {
    fn insert_cuts(&mut self, batch: Vec<CutJob<'_, (i32, &String)>>) {
        for (_, (place, key), entry) in cut_batch(batch, |name, tag, entry| (name, tag, entry)) {
            let entry = Arc::new(entry);
            if place != HULL {
                self.child_meshes.insert(key.clone(), Arc::clone(&entry));
            }
            self.meshes.insert(key.clone(), entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::blend_assembly::tests_decal_sheets::{quads, square};

    fn check_collision(hull: &str, children: &[&str], repainted_place: i32, last_place: i32) {
        let children: Vec<_> = children.iter().map(|&name| name.to_string()).collect();
        let geometry = |place| quads(&[(0, square(place as f32, 0.0, 0.0))]);
        let mut prepared = Vec::new();
        let found = collect_ship_meshes(hull, &children, &HashSet::from([repainted_place]), |place| {
            prepared.push(place);
            MeshToCut { mesh: geometry(place), materials: None, nmc: None, space: AssetSpace::Entity }
        });

        assert_eq!(prepared, (HULL..children.len() as i32).collect::<Vec<_>>());
        assert_eq!(found.child_assets, children.iter().map(|name| name.to_ascii_lowercase()).collect::<Vec<_>>());
        let key = "shared.blend";
        assert_eq!(found.uncut[key].positions, geometry(repainted_place).positions);
        assert_eq!(found.meshes[key].mesh.positions, geometry(last_place).positions);
        assert_eq!(found.child_meshes[key].mesh.positions, geometry(last_place).positions);
        assert!(Arc::ptr_eq(&found.meshes[key], &found.child_meshes[key]));
    }

    #[test]
    fn two_children_can_have_different_cut_and_uncut_winners() {
        check_collision("hull.blend", &["Shared.blend", "shared.blend"], 0, 1);
    }

    #[test]
    fn the_repainted_hull_can_share_its_key_with_an_unpainted_child() {
        check_collision("Shared.blend", &["shared.blend"], HULL, 0);
    }
}
