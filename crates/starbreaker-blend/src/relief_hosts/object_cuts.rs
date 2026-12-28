//! The cuts that a run of the pass leaves for the next one, for each object by itself: [`ObjectCuts`].
//!
//! A paint can change what a few objects are, and the cuts of the others stay the same. How far an
//! object is from such a change does not tell which: a far object can change the order in which the
//! ray tree meets two hosts at the same distance, and a cut can change the border that a later object
//! reads. So nothing is guessed. `cut_all` asks for the hosts under each object again, and takes the
//! old cut only when all that the cut reads is the same ([`ObjectCut::is_for`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use super::cut::Borders;
use super::part::{Part, Shape};
use super::{Across, Mesh};

/// The first round of the cut of one object: all that it reads, and what came out.
pub(super) struct ObjectCut {
    /// The mesh before the cut.
    pub(super) mesh: Arc<Mesh>,
    /// The decal faces of the object.
    pub(super) faces: Vec<u32>,
    /// The faces to cut.
    pub(super) across: BTreeMap<u32, Across>,
    /// The borders of the other objects in `across`, by object number.
    pub(super) borders: Vec<Arc<Borders>>,
    /// The new shape and the number of cuts; `None` without a cut.
    pub(super) cut: Option<(Shape, usize)>,
}

impl ObjectCut {
    /// Whether a cut with this input is this one. The place of an object is the same in all runs, and
    /// its decal lift is only in `across`.
    /// `borders`: from [`ObjectCuts::shared`], so equal ones are one `Arc`.
    pub(super) fn is_for(&self, part: &Part, faces: &[u32], across: &BTreeMap<u32, Across>, borders: &[Arc<Borders>]) -> bool {
        Arc::ptr_eq(&self.mesh, &part.shape.mesh)
            && self.borders.len() == borders.len()
            && self.borders.iter().zip(borders).all(|(own, other)| Arc::ptr_eq(own, other))
            && self.across == *across
            && self.faces == faces
    }
}

/// See the module text.
#[derive(Clone, Default)]
pub(super) struct ObjectCuts {
    /// The cuts of an object that had one round: with the borders before any cut, then with those that
    /// the add-on reads, where these are others.
    pub(super) cuts: BTreeMap<u32, Vec<Arc<ObjectCut>>>,
    /// (object, whether it was cut before) -> its border.
    pub(super) borders: BTreeMap<(u32, bool), Arc<Borders>>,
}

impl ObjectCuts {
    /// The cuts of the object `number`.
    pub(super) fn of(&self, number: u32) -> &[Arc<ObjectCut>] {
        self.cuts.get(&number).map(Vec::as_slice).unwrap_or_default()
    }

    /// The border of these runs when it has the same content, else the new one. Many objects read the
    /// border of a hull, and this compares it once.
    pub(super) fn shared(&self, number: u32, is_cut: bool, border: Borders) -> Arc<Borders> {
        match self.borders.get(&(number, is_cut)) {
            Some(old) if old.has_same_bits(&border) => old.clone(),
            _ => Arc::new(border),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::tests::{rectangles, with_slots};
    use super::super::{
        Answer, CutTiming, HostLayer, Kept, LightKind, Material, Object, RunTiming, Scene, find_foreign_hosts,
        find_foreign_hosts_timed,
    };

    const OTHER: Material = Material { is_host: false, light: None, is_relief: false, cover: None, alpha_map: None };
    const RELIEF: Material = Material { is_relief: true, ..OTHER };
    const HOST: Material = Material { is_host: true, ..OTHER };

    /// The answer after the runs in `kept`, which is the one of a run with nothing kept.
    fn solve(objects: &[Object], materials: &[Material], kept: &mut Kept) -> (Answer, CutTiming) {
        let scene = Scene {
            objects,
            materials,
            refused: &BTreeSet::new(),
            alpha_map: &|_| None,
            layers: &[HostLayer { graph: "UVMap", host: "starbreaker_decal_host_uv", is_color: false }],
        };
        let mut timing = RunTiming::default();
        let answer = find_foreign_hosts_timed(&scene, kept, &mut timing).unwrap();
        assert_eq!(answer, find_foreign_hosts(&scene).unwrap());
        assert!(!timing.cut_reused, "each run has another input");
        (answer, timing.cut)
    }

    fn cuts(answer: &Answer) -> usize {
        answer.rounds.iter().map(|round| round.cuts).sum()
    }

    /// A decal beside a host face, a decal across the edge between them, two hosts below, and a far
    /// object. The cut of the first decal changes the border that the second one reads. Materials: 0 and
    /// 3 are the decals, 1 and 2 the hosts, 4 is the far object.
    fn decals_in_a_row() -> Vec<Object> {
        vec![
            with_slots(rectangles(&[([0.0, 0.0, 1.0, 1.0], 0.0, 1), ([1.0, 0.0, 2.0, 1.0], 0.0, 0)]), &[3, 1]),
            with_slots(rectangles(&[([0.5, 0.2, 1.5, 0.7], 0.0005, 0)]), &[0]),
            with_slots(rectangles(&[([0.5, -1.0, 3.0, 0.4], -0.001, 0), ([0.5, 0.4, 3.0, 2.0], -0.001, 1)]), &[1, 2]),
            with_slots(rectangles(&[([10.0, 0.0, 11.0, 1.0], 0.0, 0)]), &[4]),
        ]
    }

    #[test]
    fn a_change_of_a_far_object_cuts_no_other_object_again() {
        let mut objects = decals_in_a_row();
        let mut kept = Kept::default();
        let (first, timing) = solve(&objects, &[RELIEF, HOST, HOST, RELIEF, OTHER], &mut kept);
        assert_eq!((timing.objects, timing.reused), (2, 0));
        // The second decal takes its cut with the changed border, not only the one before all cuts.
        let (second, timing) = solve(&objects, &[RELIEF, HOST, HOST, RELIEF, HOST], &mut kept);
        assert_eq!((timing.objects, timing.reused), (2, 2));
        assert_eq!(second.rounds, first.rounds);

        // Another mesh for the far object, then for the second decal.
        objects[3].mesh = rectangles(&[([12.0, 0.0, 13.0, 1.0], 0.0, 0)]);
        let mut kept = kept.for_other_meshes();
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, RELIEF, HOST], &mut kept);
        assert_eq!((timing.objects, timing.reused), (2, 2));
        objects[1].mesh = rectangles(&[([0.6, 0.2, 1.5, 0.7], 0.0005, 0)]);
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, RELIEF, HOST], &mut kept.for_other_meshes());
        assert_eq!((timing.objects, timing.reused), (2, 1));
    }

    #[test]
    fn a_cut_that_changes_the_border_of_a_later_object_cuts_that_one_again() {
        let objects = decals_in_a_row();
        let mut kept = Kept::default();
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, OTHER, HOST], &mut kept);
        assert_eq!((timing.objects, timing.reused), (1, 0));
        // The first object is a decal now. The hosts under the second one are the same as before.
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, RELIEF, HOST], &mut kept);
        assert_eq!((timing.objects, timing.reused), (2, 0));
        // And back: the border before all cuts is the right one again.
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, OTHER, HOST], &mut kept);
        assert_eq!((timing.objects, timing.reused), (1, 1));
    }

    #[test]
    fn a_far_object_that_changes_the_order_of_equal_hits_cuts_again() {
        // The first two hosts have the same face under the left half of the decal. The first one also has
        // a border just below it, so the cuts tell which of the two the tree meets first.
        let left = ([0.0, -1.0, 1.0, 2.0], -0.001, 0);
        let objects = [
            with_slots(rectangles(&[([0.5, 0.2, 1.5, 0.8], 0.0005, 0)]), &[0]),
            with_slots(rectangles(&[left, ([0.7, -1.0, 3.0, 0.5], -0.00102, 0)]), &[1]),
            with_slots(rectangles(&[left]), &[1]),
            with_slots(rectangles(&[([1.0, -1.0, 3.0, 2.0], -0.001, 0)]), &[1]),
            with_slots(rectangles(&[([10.0, 0.0, 11.0, 1.0], 0.0, 0)]), &[2]),
            with_slots(rectangles(&[([0.0, 10.0, 1.0, 11.0], 0.0, 0)]), &[3]),
        ];
        let mut kept = Kept::default();
        let (second_host, _) = solve(&objects, &[RELIEF, HOST, HOST, OTHER], &mut kept);
        let (first_host, timing) = solve(&objects, &[RELIEF, HOST, OTHER, HOST], &mut kept);
        let others = |answer: &Answer| answer.rounds[0].across[&0].others.clone();
        assert_eq!((others(&second_host), others(&first_host)), (BTreeSet::from([2, 3]), BTreeSet::from([1, 3])));
        assert_ne!(cuts(&second_host), cuts(&first_host));
        assert_eq!((timing.objects, timing.reused), (1, 0));
    }

    #[test]
    fn a_light_that_adds_sample_points_cuts_again() {
        // No corner of the decal and no centre lies over the narrow host, only points of the grid do.
        let objects = [
            with_slots(rectangles(&[([0.5, 0.2, 1.5, 0.8], 0.0005, 0)]), &[0]),
            with_slots(rectangles(&[([0.0, -1.0, 1.0, 2.0], -0.001, 0), ([1.0, -1.0, 3.0, 2.0], -0.001, 1)]), &[1, 2]),
            with_slots(rectangles(&[([0.7, -1.0, 0.8, 2.0], -0.0005, 0)]), &[1]),
            with_slots(rectangles(&[([1.0, 1.5, 1.2, 1.7], 0.0, 0)]), &[3]),
        ];
        let glow = Material { light: Some(LightKind::Blended), ..OTHER };
        let mut kept = Kept::default();
        let (dark, _) = solve(&objects, &[RELIEF, HOST, HOST, OTHER], &mut kept);
        let (lit, timing) = solve(&objects, &[RELIEF, HOST, HOST, glow], &mut kept);
        assert!(cuts(&dark) > 0 && cuts(&lit) > cuts(&dark));
        assert_eq!((timing.objects, timing.reused), (1, 0));
    }

    #[test]
    fn a_host_that_only_the_query_after_the_cut_meets_gives_another_round() {
        // The cut of the left face ends on the edge of the right one, which gets a corner there. The small
        // host lies at that corner, away from all sample points before the cut.
        let objects = [
            with_slots(rectangles(&[([0.0, 0.0, 1.0, 1.0], 0.0005, 0), ([1.0, 0.0, 2.0, 1.0], 0.0005, 0)]), &[0]),
            with_slots(
                rectangles(&[
                    ([-1.0, -1.0, 1.01, 0.5], -0.001, 0),
                    ([-1.0, 0.5, 1.01, 2.0], -0.001, 1),
                    ([1.01, -1.0, 3.0, 2.0], -0.001, 0),
                ]),
                &[1, 2],
            ),
            with_slots(rectangles(&[([1.0, 0.42, 1.2, 0.58], -0.0005, 0)]), &[3]),
        ];
        let mut kept = Kept::default();
        let (without, _) = solve(&objects, &[RELIEF, HOST, HOST, OTHER], &mut kept);
        let (with, timing) = solve(&objects, &[RELIEF, HOST, HOST, HOST], &mut kept);
        assert_eq!((without.rounds.len(), with.rounds.len()), (1, 2));
        assert_eq!(without.rounds[0], with.rounds[0]);
        assert_eq!((timing.objects, timing.reused), (1, 1), "the first round is the old one");
        // An object with two rounds is not kept.
        let (_, timing) = solve(&objects, &[RELIEF, HOST, HOST, OTHER], &mut kept);
        assert_eq!((timing.objects, timing.reused), (1, 0));
    }
}
