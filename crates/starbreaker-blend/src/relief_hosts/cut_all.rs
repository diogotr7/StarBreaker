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
//!
//! An object takes its cut from the run before (`object_cuts.rs`) when all input of that cut is the same.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use super::cut::{Borders, cut_at_foreign_borders};
use super::object_cuts::{ObjectCut, ObjectCuts};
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
    /// Its cut, for the next run. `None` unless it had one round.
    kept: Option<Arc<ObjectCut>>,
    /// Whether the first round is from an earlier run.
    is_reused: bool,
}

/// The input of [`cut_object`] for one object.
struct Work<'a> {
    number: u32,
    decals: &'a BTreeMap<u32, u32>,
    /// The faces to cut in the first round.
    across: BTreeMap<u32, Across>,
}

/// The first round of an object: one of the `old` cuts when it had the same input, and whether it is one.
fn first_cut(
    part: &Part,
    faces: &[u32],
    across: &BTreeMap<u32, Across>,
    old: &[Arc<ObjectCut>],
    border_of: &mut dyn FnMut(u32) -> Result<Arc<Borders>, String>,
) -> Result<(Arc<ObjectCut>, bool), String> {
    // The borders that `cut_at_foreign_borders` reads, in its order.
    let others: BTreeSet<u32> = across.values().flat_map(|across| &across.others).copied().collect();
    let borders = others.into_iter().map(&mut *border_of).collect::<Result<Vec<_>, String>>()?;
    if let Some(same) = old.iter().find(|old| old.is_for(part, faces, across, &borders)) {
        return Ok((same.clone(), true));
    }
    let cut = cut_at_foreign_borders(part, across, border_of)?;
    let mesh = part.shape.mesh.clone();
    Ok((Arc::new(ObjectCut { mesh, faces: faces.to_vec(), across: across.clone(), borders, cut }), false))
}

/// `old`: the cuts of the object in the run before.
fn cut_object<'a>(
    mut part: Part<'a>,
    work: &Work,
    hosts: &HostTree,
    lights: Option<&HostTree>,
    old: &[Arc<ObjectCut>],
    border_of: &mut dyn FnMut(u32) -> Result<Arc<Borders>, String>,
) -> Result<CutObject<'a>, String> {
    let (mut rounds, mut read) = (Vec::new(), Vec::new());
    let mut faces: Vec<u32> = work.decals.keys().copied().collect();
    let mut across = work.across.clone();
    let (mut first, mut is_reused) = (None, false);
    while !across.is_empty() {
        let corners = |part: &Part, face: u32| part.face_corners(face).len();
        let before: Vec<usize> = faces.iter().map(|&face| corners(&part, face)).collect();
        let mut border = |other: u32| {
            if !read.contains(&other) {
                read.push(other);
            }
            border_of(other)
        };
        let cut = if rounds.is_empty() {
            let (cut, is_old) = first_cut(&part, &faces, &across, old, &mut border)?;
            is_reused = is_old;
            first.insert(cut).cut.clone()
        } else {
            cut_at_foreign_borders(&part, &across, &mut border)?
        };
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
        // With the tree of this run, also after an old cut: it can show a host that was not there before.
        across = hosts.faces_across_others(&part, work.number, faces.iter().copied(), lights);
    }
    let kept = first.filter(|_| rounds.len() == 1);
    Ok(CutObject { part, rounds, read, kept, is_reused })
}

/// Cut the decal faces at the borders of the hosts in other objects. `old`: from the run before; the
/// second result is for the next one.
pub(super) fn cut_all(
    parts: &mut [Part],
    relief: &[(u32, BTreeMap<u32, u32>)],
    hosts: &HostTree,
    lights: Option<&HostTree>,
    host_slots: &[Vec<bool>],
    old: &ObjectCuts,
) -> Result<(Vec<CutRound>, ObjectCuts, CutTiming), String> {
    let border = |parts: &[Part], number: u32, is_cut: bool| {
        Borders::new(&parts[number as usize], &host_slots[number as usize]).map(|border| old.shared(number, is_cut, border))
    };
    let uncut: Vec<OnceLock<Result<Arc<Borders>, String>>> = parts.iter().map(|_| OnceLock::new()).collect();
    let uncut_border = |parts: &[Part], number: u32| uncut[number as usize].get_or_init(|| border(parts, number, false)).clone();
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
                let cut = cut_object(part.clone(), &work, hosts, lights, old.of(*number), &mut |other| uncut_border(parts, other))?;
                Ok((work, cut, query_time, timer.elapsed() - query_time))
            })
            .collect::<Result<_, String>>()?
    };

    let mut timing = CutTiming { parallel: parallel.elapsed(), ..CutTiming::default() };

    let reconcile = Instant::now();
    let mut rounds = Vec::new();
    let mut is_cut = BTreeSet::new();
    let mut object_cuts = ObjectCuts::default();
    // The borders that a cut in turn reads.
    let mut borders: BTreeMap<u32, Arc<Borders>> = BTreeMap::new();
    for (work, mut cut, first_query, first_cut) in all {
        timing.first_query += first_query;
        timing.worker_cut += first_cut;
        let mut read = |parts: &[Part], other: u32| -> Result<Arc<Borders>, String> {
            if let Some(border) = borders.get(&other) {
                return Ok(border.clone());
            }
            let border = if is_cut.contains(&other) {
                let border = border(parts, other, true)?;
                object_cuts.borders.insert((other, true), border.clone());
                border
            } else {
                uncut_border(parts, other)?
            };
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
        let mut kept: Vec<Arc<ObjectCut>> = cut.kept.take().into_iter().collect();
        if !is_right {
            let part = parts[work.number as usize].clone();
            cut = cut_object(part, &work, hosts, lights, old.of(work.number), &mut |other| read(parts, other))?;
            kept.extend(cut.kept.take());
        }
        if !kept.is_empty() {
            object_cuts.cuts.insert(work.number, kept);
        }
        timing.objects += usize::from(!cut.rounds.is_empty());
        timing.reused += usize::from(cut.is_reused);
        if cut.rounds.iter().any(|round| round.cuts > 0) {
            is_cut.insert(work.number);
            parts[work.number as usize] = cut.part;
        }
        rounds.append(&mut cut.rounds);
    }
    for (number, border) in (0..).zip(uncut) {
        if let Some(Ok(border)) = border.into_inner() {
            object_cuts.borders.insert((number, false), border);
        }
    }
    timing.reconcile = reconcile.elapsed();
    Ok((rounds, object_cuts, timing))
}

#[cfg(test)]
mod tests {
    use super::super::part::Shape;
    use super::super::rays::HostTree;
    use super::super::tests::{rectangles, with_slots};
    use super::super::Object;
    use super::*;

    /// The cuts one object after the other.
    fn cut_in_turn(parts: &mut [Part], relief: &[(u32, BTreeMap<u32, u32>)], hosts: &HostTree, host_slots: &[Vec<bool>]) -> Vec<CutRound> {
        let (mut rounds, mut borders) = (Vec::new(), BTreeMap::new());
        for (number, decals) in relief {
            let part = parts[*number as usize].clone();
            let across = hosts.faces_across_others(&part, *number, decals.keys().copied(), None);
            let work = Work { number: *number, decals, across };
            let cut = cut_object(part, &work, hosts, None, &[], &mut |other| {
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
            assert_eq!(cut_all(&mut found, &relief, &hosts, None, &host_slots, &ObjectCuts::default()).unwrap().0, rounds, "{order:?}");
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
