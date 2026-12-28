//! Relief pass stage times and per-object differences between consecutive solver inputs.

use std::sync::Arc;
use std::time::Duration;

use super::CutInput;

/// The number of positional objects with different values, including additions and removals.
pub fn changed_objects<T: PartialEq>(previous: &[T], current: &[T]) -> usize {
    previous.iter().zip(current).filter(|(a, b)| a != b).count()
        + previous.len().abs_diff(current.len())
}

/// Counts of objects whose cut inputs differ from the previous solver run.
#[derive(Debug, PartialEq, Eq)]
pub struct CutChanges {
    pub hosts: usize,
    pub lights: usize,
    pub relief: usize,
    pub lifts: usize,
}

impl CutChanges {
    pub(super) fn between(previous: &CutInput, current: &CutInput) -> Self {
        Self {
            hosts: changed_objects(&previous.hosts, &current.hosts),
            lights: changed_objects(&previous.lights, &current.lights),
            relief: changed_objects(&previous.relief, &current.relief),
            lifts: changed_objects(&previous.lifts, &current.lifts),
        }
    }
}

/// Stage totals for the most recent solver run. Unused stages are zero.
#[derive(Default)]
pub struct RunTiming {
    pub prepare: Duration,
    pub trees: Duration,
    pub cut: CutTiming,
    pub rays: Duration,
    pub bind: Duration,
    pub cut_reused: bool,
    pub changes: Option<CutChanges>,
    pub(super) previous: Option<Arc<CutInput>>,
}

/// Wall times for the two cut passes and per-object elapsed times summed across workers.
#[derive(Default)]
pub struct CutTiming {
    pub parallel: Duration,
    pub reconcile: Duration,
    /// First border queries, with nested object jobs on the same worker excluded.
    pub first_query: Duration,
    /// Cuts and their follow-up border queries, with nested object jobs excluded.
    pub worker_cut: Duration,
    /// Objects with a face to cut, and those of them whose first round is from the run before.
    pub objects: usize,
    pub reused: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_objects_with_changed_cut_inputs() {
        let input = |hosts, lights, relief, lifts| CutInput { hosts, lights, relief, lifts };
        let before = input(vec![vec![true, false], vec![true]], vec![vec![false]], vec![vec![false]], vec![1.0, 0.0]);
        let after = input(vec![vec![false, true]], vec![vec![false]], vec![vec![true]], vec![1.0, 2.0]);
        assert_eq!(CutChanges::between(&before, &after), CutChanges { hosts: 2, lights: 0, relief: 1, lifts: 1 });
        assert_eq!(changed_objects(&[1, 2], &[1, 2, 3]), 1);
    }
}
