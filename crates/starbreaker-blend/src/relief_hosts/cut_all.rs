//! Cuts the relief decal faces of all objects at the borders of the hosts in other objects:
//! [`cut_all`].
//!
//! The result is that of the old add-on (tag `last-material-builder`), which cut one object after
//! the other and read the host border of an object once, when the first other object needed it. So
//! the border is the one before or after the cuts of that object itself: a cut that ends on an edge
//! shared with a host face puts a point on the border.
//!
//! Here all objects are cut at the same time, with the borders before any cut. Then each object, in
//! the order of the scene, is checked against the borders that it would have read there. When one is
//! another border, the object is cut again with the right ones.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use super::cut::{Borders, cut_at_foreign_borders};
use super::part::Part;
use super::rays::HostTree;
use super::timing::CutTiming;
use super::{Across, CutRound};
use crate::job_timing::JobTimer;

/// The cut faces of one object.
struct CutObject<'a> {
    part: Part<'a>,
    rounds: Vec<CutRound>,
    /// The other objects, in the order in which their borders were read first.
    read: Vec<u32>,
}

/// The input of [`cut_object`] for one object.
struct Work<'a> {
    number: u32,
    decals: &'a BTreeMap<u32, u32>,
    /// The faces to cut in the first round.
    across: BTreeMap<u32, Across>,
}

fn cut_object<'a>(
    mut part: Part<'a>,
    work: &Work,
    hosts: &HostTree,
    lights: Option<&HostTree>,
    border_of: &mut dyn FnMut(u32) -> Result<Arc<Borders>, String>,
) -> Result<CutObject<'a>, String> {
    let (mut rounds, mut read) = (Vec::new(), Vec::new());
    let mut faces: Vec<u32> = work.decals.keys().copied().collect();
    let mut across = work.across.clone();
    while !across.is_empty() {
        let corners = |part: &Part, face: u32| part.face_corners(face).len();
        let before: Vec<usize> = faces.iter().map(|&face| corners(&part, face)).collect();
        let cut = cut_at_foreign_borders(&part, &across, &mut |other| {
            if !read.contains(&other) {
                read.push(other);
            }
            border_of(other)
        })?;
        let mut cuts = 0;
        if let Some((shape, count)) = cut {
            (part.shape, cuts) = (shape, count);
        }
        // A cut that ends on a shared edge gives the face beyond it a corner there, on the
        // border: that face can now show a host that no sample point met before (WOR-3760).
        faces = faces
            .into_iter()
            .zip(before)
            .filter(|&(face, before)| cuts > 0 && !across.contains_key(&face) && corners(&part, face) != before)
            .map(|(face, _)| face)
            .collect();
        rounds.push(CutRound { object: work.number, across, cuts });
        across = hosts.faces_across_others(&part, work.number, faces.iter().copied(), lights);
    }
    Ok(CutObject { part, rounds, read })
}

/// Cut the decal faces at the borders of the hosts in other objects.
pub(super) fn cut_all(
    parts: &mut [Part],
    relief: &[(u32, BTreeMap<u32, u32>)],
    hosts: &HostTree,
    lights: Option<&HostTree>,
    host_slots: &[Vec<bool>],
) -> Result<(Vec<CutRound>, CutTiming), String> {
    let border = |parts: &[Part], number: u32| Borders::new(&parts[number as usize], &host_slots[number as usize]).map(Arc::new);
    let uncut: Vec<OnceLock<Result<Arc<Borders>, String>>> = parts.iter().map(|_| OnceLock::new()).collect();
    let uncut_border = |parts: &[Part], number: u32| uncut[number as usize].get_or_init(|| border(parts, number)).clone();
    let parallel = Instant::now();
    let all: Vec<(Work, CutObject, Duration, Duration)> = {
        let parts = &*parts;
        relief
            .par_iter()
            .map(|(number, decals)| {
                let part = &parts[*number as usize];
                let timer = JobTimer::start();
                let across = hosts.faces_across_others(part, *number, decals.keys().copied(), lights);
                let query_time = timer.elapsed();
                let work = Work { number: *number, decals, across };
                let cut = cut_object(part.clone(), &work, hosts, lights, &mut |other| uncut_border(parts, other))?;
                Ok((work, cut, query_time, timer.elapsed() - query_time))
            })
            .collect::<Result<_, String>>()?
    };

    let mut timing = CutTiming { parallel: parallel.elapsed(), ..CutTiming::default() };

    let reconcile = Instant::now();
    let mut rounds = Vec::new();
    let mut is_cut = BTreeSet::new();
    // The borders that a cut in turn reads.
    let mut borders: BTreeMap<u32, Arc<Borders>> = BTreeMap::new();
    for (work, mut cut, first_query, first_cut) in all {
        timing.first_query += first_query;
        timing.worker_cut += first_cut;
        let mut read = |parts: &[Part], other: u32| -> Result<Arc<Borders>, String> {
            if let Some(border) = borders.get(&other) {
                return Ok(border.clone());
            }
            let border = if is_cut.contains(&other) { border(parts, other)? } else { uncut_border(parts, other)? };
            borders.insert(other, border.clone());
            Ok(border)
        };
        let mut is_right = true;
        for &other in &cut.read {
            let (wanted, used) = (read(parts, other)?, uncut_border(parts, other)?);
            is_right = Arc::ptr_eq(&wanted, &used) || wanted == used;
            if !is_right {
                break; // the borders after this one are perhaps not read
            }
        }
        if !is_right {
            cut = cut_object(parts[work.number as usize].clone(), &work, hosts, lights, &mut |other| read(parts, other))?;
        }
        if cut.rounds.iter().any(|round| round.cuts > 0) {
            is_cut.insert(work.number);
            parts[work.number as usize] = cut.part;
        }
        rounds.append(&mut cut.rounds);
    }
    timing.reconcile = reconcile.elapsed();
    Ok((rounds, timing))
}

#[cfg(test)]
mod tests {
    use super::super::part::Shape;
    use super::super::rays::HostTree;
    use super::super::tests::object;
    use super::super::{Mesh, Object, Slot};
    use super::*;
    use crate::blender_bmesh::{Layer, MeshArrays};

    /// Rectangles (low x, low y, high x, high y, height, slot) that share the points at one place.
    fn rectangles(faces: &[([f32; 4], f32, i32)]) -> Arc<Mesh> {
        let mut arrays = MeshArrays { face_offsets: vec![0], ..MeshArrays::default() };
        for &([left, low, right, high], z, slot) in faces {
            let corners = [[left, low, z], [right, low, z], [right, high, z], [left, high, z]].map(|point| {
                let place = arrays.positions.iter().position(|own| *own == point);
                place.unwrap_or_else(|| {
                    arrays.positions.push(point);
                    arrays.positions.len() - 1
                }) as u32
            });
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                let place = arrays.edges.iter().position(|edge| *edge == [a, b] || *edge == [b, a]);
                arrays.corner_edges.push(place.unwrap_or_else(|| {
                    arrays.edges.push([a, b]);
                    arrays.edges.len() - 1
                }) as u32);
            }
            arrays.corner_verts.extend(corners);
            arrays.face_offsets.push(arrays.corner_verts.len() as i32);
            arrays.material_index.push(slot);
        }
        arrays.corner_layers = vec![Layer::Float2(vec![[0.0; 2]; arrays.corner_verts.len()])];
        Arc::new(Mesh { arrays, vert_names: Vec::new(), corner_names: vec!["UVMap".to_string()] })
    }

    fn with_slots(mesh: Arc<Mesh>, slots: &[u32]) -> Object {
        Object { slots: slots.iter().map(|&material| Slot::Material(material)).collect(), ..object(mesh, 0) }
    }

    /// The cuts one object after the other.
    fn cut_in_turn(parts: &mut [Part], relief: &[(u32, BTreeMap<u32, u32>)], hosts: &HostTree, host_slots: &[Vec<bool>]) -> Vec<CutRound> {
        let (mut rounds, mut borders) = (Vec::new(), BTreeMap::new());
        for (number, decals) in relief {
            let part = parts[*number as usize].clone();
            let across = hosts.faces_across_others(&part, *number, decals.keys().copied(), None);
            let work = Work { number: *number, decals, across };
            let cut = cut_object(part, &work, hosts, None, &mut |other| {
                let border = || Borders::new(&parts[other as usize], &host_slots[other as usize]).map(Arc::new);
                Ok(borders.entry(other).or_insert(border()?).clone())
            });
            let cut = cut.unwrap();
            parts[*number as usize] = cut.part;
            rounds.extend(cut.rounds);
        }
        rounds
    }

    #[test]
    fn a_border_that_an_earlier_cut_changed_is_read_as_the_add_on_reads_it() {
        // Slot 0 is the relief, the others are hosts. The cut of the decal of the first object ends on
        // the edge that it shares with the host face beside it, so that host gets a point there. The
        // decal of the second object lies across that edge.
        let beside = rectangles(&[([0.0, 0.0, 1.0, 1.0], 0.0, 1), ([1.0, 0.0, 2.0, 1.0], 0.0, 0)]);
        let across = rectangles(&[([0.5, 0.2, 1.5, 0.8], 0.0005, 0)]);
        let below = rectangles(&[([0.5, -1.0, 3.0, 0.4], -0.001, 1), ([0.5, 0.4, 3.0, 2.0], -0.001, 2)]);
        for order in [[0, 1, 2], [1, 0, 2], [2, 0, 1]] {
            let all = [with_slots(beside.clone(), &[0, 1]), with_slots(across.clone(), &[0]), with_slots(below.clone(), &[0, 1, 2])];
            let objects: Vec<Object> = order.iter().map(|&place| all[place].clone()).collect();
            let shapes = Shape::all(&objects).unwrap();
            let parts = || -> Vec<Part> { Part::of(&objects, &shapes) };
            let host_slots: Vec<Vec<bool>> = objects.iter().map(|object| (0..object.slots.len()).map(|slot| slot > 0).collect()).collect();
            let relief: Vec<(u32, BTreeMap<u32, u32>)> = (0..)
                .zip(parts())
                .map(|(number, part)| (number, (0..part.face_count()).filter(|&face| part.slot_of(face) == 0).map(|face| (face, 0)).collect()))
                .filter(|(_, faces): &(u32, BTreeMap<u32, u32>)| !faces.is_empty())
                .collect();
            let hosts = HostTree::new(&parts(), &host_slots, false).unwrap().unwrap();

            let (mut wanted, mut found) = (parts(), parts());
            let rounds = cut_in_turn(&mut wanted, &relief, &hosts, &host_slots);
            assert_eq!(cut_all(&mut found, &relief, &hosts, None, &host_slots).unwrap().0, rounds, "{order:?}");
            for (found, wanted) in found.iter().zip(&wanted) {
                assert_eq!(found.shape.mesh, wanted.shape.mesh, "{order:?}");
            }
            let first = order.iter().position(|&place| place == 0).unwrap();
            let border = |part: &Part| Borders::new(part, &host_slots[first]).unwrap();
            assert!(border(&wanted[first]) != border(&parts()[first]), "the cut changes the border");
            assert!(rounds.iter().any(|round| round.object != first as u32 && round.cuts > 0));
        }
    }
}
