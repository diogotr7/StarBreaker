//! Where a host border runs across a decal face, in the face's own plane
//! (`docs/decomposed-export-contract.md`, "Decal host split"; WOR-2488). Ported from the add-on's
//! `relief_pom_host_cut_path.py` at the tag `last-material-builder`.
//!
//! A host border is a chain of short host edges (a curved panel line is many
//! of them). A decal face is cut along the chain itself: in at one point of the
//! face boundary, through the chain's corners inside the face, out at another
//! boundary point. A cut along the whole straight line of each border edge
//! instead cuts the face once per edge and leaves wedges near each bend.
//!
//! - [`border_chains`]: joins border edges (vertex pairs) into chains.
//! - [`junction_paths`]: joins two chains that end at one junction into one
//!   path through it, for a junction inside a decal face (WOR-2537).
//! - [`fold_back_tracks`]: drops the parts of a chain path that go out and
//!   back the same way (a spike through seam vertices, WOR-2522).
//! - [`cut_runs`]: the [`Run`]s of a 2D chain path across a 2D polygon, each
//!   one cut, between two [`BoundaryPoint`]s; a run that crosses itself is
//!   none (WOR-2550).
//! - [`line_through`]: a line across the polygon through a closed path in it that no
//!   run cuts (WOR-3643).

use std::collections::{HashMap, HashSet};

pub(super) type Point = [f64; 2];

/// A point on polygon edge `edge` (from corner `edge` to the next), `t` along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BoundaryPoint {
    pub edge: usize,
    pub t: f64,
    pub point: Point,
}

/// One cut: in at `start`, through chain points `inner` (path indices), out at `end`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub start: BoundaryPoint,
    pub inner: Vec<usize>,
    pub end: BoundaryPoint,
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// Vertex chains of the border edges: a chain ends where a vertex has other
/// than two border edges (an end or a junction); a closed loop comes back to
/// its first vertex. Vertices are visited in first-seen order.
pub(super) fn border_chains(edges: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut order = Vec::new();
    let mut links: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(a, b) in edges {
        for (from, to) in [(a, b), (b, a)] {
            links
                .entry(from)
                .or_insert_with(|| {
                    order.push(from);
                    Vec::new()
                })
                .push(to);
        }
    }
    let mut used: HashSet<(u32, u32)> = HashSet::new();
    let walk = |start: u32, next: u32, used: &mut HashSet<(u32, u32)>| {
        let (mut chain, mut current) = (vec![start], next);
        used.insert(key(start, current));
        loop {
            chain.push(current);
            if links[&current].len() != 2 || current == start {
                return chain;
            }
            let Some(&following) = links[&current].iter().find(|&&v| !used.contains(&key(current, v))) else {
                return chain;
            };
            used.insert(key(current, following));
            current = following;
        }
    };
    let mut chains = Vec::new();
    for &vertex in &order {
        if links[&vertex].len() != 2 {
            for &next in &links[&vertex] {
                if !used.contains(&key(vertex, next)) {
                    chains.push(walk(vertex, next, &mut used));
                }
            }
        }
    }
    for &vertex in &order {
        for &next in &links[&vertex] {
            if !used.contains(&key(vertex, next)) {
                chains.push(walk(vertex, next, &mut used));
            }
        }
    }
    chains
}

/// The paths through each junction (a vertex where border chains end) as
/// (junction, vertex path): for each two chain ends there, one chain in to
/// the junction and the other out. Every chain stops at a junction, so where
/// a junction lies inside a decal face each chain ends inside it and none cuts
/// (`cut_runs` takes no run that ends inside the face); a joined path goes
/// through, in at one border and out at another (WOR-2537). Both ends of one
/// chain (a loop) make no path: the chain itself goes through.
pub(super) fn junction_paths(chains: &[Vec<u32>]) -> Vec<(u32, Vec<u32>)> {
    // (chain, chain starts here) for each chain end, per junction in first-seen order.
    let mut order = Vec::new();
    let mut ends: HashMap<u32, Vec<(usize, bool)>> = HashMap::new();
    for (index, chain) in chains.iter().enumerate() {
        let (Some(&first), Some(&last)) = (chain.first(), chain.last()) else { continue };
        for (vertex, starts) in [(first, true), (last, false)] {
            ends.entry(vertex)
                .or_insert_with(|| {
                    order.push(vertex);
                    Vec::new()
                })
                .push((index, starts));
        }
    }
    let mut paths = Vec::new();
    for junction in order {
        let here = &ends[&junction];
        for (i, &(into, into_starts)) in here.iter().enumerate() {
            for &(out, out_starts) in &here[i + 1..] {
                if into == out {
                    continue;
                }
                let mut path = chains[into].clone();
                if into_starts {
                    path.reverse();
                }
                let mut rest = chains[out].clone();
                if !out_starts {
                    rest.reverse();
                }
                path.extend_from_slice(&rest[1..]);
                paths.push((junction, path));
            }
        }
    }
    paths
}

/// The chain path without the parts that go back the way they came: a point
/// equal to the one before is dropped; a point equal to the one two back ends
/// a spike. A spike encloses nothing, so it is no cut, and a face cut along it
/// folds over itself (WOR-2522).
pub(super) fn fold_back_tracks<T: PartialEq + Clone>(points: &[T]) -> Vec<T> {
    let mut kept: Vec<T> = Vec::new();
    for point in points {
        if kept.last() == Some(point) {
            continue;
        }
        if kept.len() > 1 && kept[kept.len() - 2] == *point {
            kept.pop();
            continue;
        }
        kept.push(point.clone());
    }
    kept
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn distance(a: Point, b: Point) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn on_boundary(polygon: &[Point], p: Point, eps: f64) -> Option<BoundaryPoint> {
    let mut best: Option<(f64, BoundaryPoint)> = None;
    for (i, &a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        let ab = sub(b, a);
        let length2 = ab[0] * ab[0] + ab[1] * ab[1];
        if length2 == 0.0 {
            continue;
        }
        let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / length2).clamp(0.0, 1.0);
        let foot = [a[0] + ab[0] * t, a[1] + ab[1] * t];
        let gap = distance(p, foot);
        if gap <= eps && best.is_none_or(|(best_gap, _)| gap < best_gap) {
            best = Some((gap, BoundaryPoint { edge: i, t, point: foot }));
        }
    }
    best.map(|(_, point)| point)
}

/// Even-odd crossing test.
pub(super) fn inside(polygon: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (i, &a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// How far past the end of an edge (a share of it) a crossing still counts: at a
/// corner, rounding can put it just past the end of both edges there, and the
/// crossing was lost (WOR-3643).
const ROUNDING: f64 = 1e-12;

/// Points where segment p-q crosses the polygon boundary, in order from p, not at p or q.
fn crossings(polygon: &[Point], p: Point, q: Point, eps: f64) -> Vec<BoundaryPoint> {
    let mut found = Vec::new();
    let pq = sub(q, p);
    for (i, &a) in polygon.iter().enumerate() {
        let ab = sub(polygon[(i + 1) % polygon.len()], a);
        let denominator = cross(pq, ab);
        if denominator == 0.0 {
            continue;
        }
        let ap = sub(a, p);
        let s = cross(ap, ab) / denominator;
        let t = cross(ap, pq) / denominator;
        if (0.0..=1.0).contains(&s) && (-ROUNDING..=1.0 + ROUNDING).contains(&t) {
            let t = t.clamp(0.0, 1.0);
            let point = [p[0] + pq[0] * s, p[1] + pq[1] * s];
            if distance(point, p) > eps && distance(point, q) > eps {
                found.push((s, BoundaryPoint { edge: i, t, point }));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, point)| point).collect()
}

/// True when two segments of the open line that are not next to each other
/// cross. A touch within `eps` of a segment end is no crossing (a repeated
/// point makes segments `i` and `i + 2` share an end).
fn crosses_itself(line: &[Point], eps: f64) -> bool {
    let segments = line.len().saturating_sub(1);
    (0..segments).any(|i| {
        (i + 2..segments).any(|j| {
            let (a, b, c, d) = (line[i], line[i + 1], line[j], line[j + 1]);
            let denominator = cross(sub(b, a), sub(d, c));
            if denominator == 0.0 {
                return false;
            }
            let s = cross(sub(c, a), sub(d, c)) / denominator;
            let t = cross(sub(c, a), sub(b, a)) / denominator;
            if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&t) {
                return false;
            }
            let point = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
            [a, b, c, d].iter().all(|&end| distance(point, end) > eps)
        })
    })
}

/// The ends of a line across `polygon` that cuts the closed path `inner` in two,
/// or `None` when a point of the path is outside, or none is inside: the rest may
/// touch the boundary (within `eps`), which is no run either. The line goes through
/// the mean of the path's points, so it has points on both sides, and from there to
/// the nearest boundary point: the cut is short on that side.
pub(super) fn line_through(polygon: &[Point], inner: &[Point], eps: f64) -> Option<[Point; 2]> {
    let corners = &inner[..inner.len() - 1];
    let touches = |p: Point| on_boundary(polygon, p, eps).is_some();
    if corners.iter().all(|&p| touches(p)) || corners.iter().any(|&p| !touches(p) && !inside(polygon, p)) {
        return None;
    }
    let mean = [0, 1].map(|axis| corners.iter().map(|p| p[axis]).sum::<f64>() / corners.len() as f64);
    if touches(mean) || !inside(polygon, mean) {
        return None;
    }
    let near = on_boundary(polygon, mean, f64::INFINITY)?.point;
    let far = 2.0 * polygon.iter().map(|&p| distance(p, mean)).fold(0.0, f64::max) / distance(near, mean);
    let away = [0, 1].map(|axis| mean[axis] + (mean[axis] - near[axis]) * far);
    Some([near, crossings(polygon, mean, away, eps).first()?.point])
}

/// The box of a polygon with a margin: a path segment outside it changes no run,
/// so [`cut_runs`] does not look for its crossings (WOR-4159).
///
/// The segment keeps its two end points, and only a segment wholly on one side
/// of the box is outside: two points outside can have the polygon between them.
/// Why the runs stay the same, for a segment p-q beyond one side of the box:
///
/// - p and q are `Event::Out`. Each boundary point that `on_boundary` compares
///   lies in the bare box, up to a few roundings of the largest polygon
///   coordinate, so p is further than `eps` from it. `inside` is false: beyond a
///   side along y no edge spans the point; beyond one along x the spanning edges
///   are all on one side of it, and a closed polygon has an even number of them.
/// - [`crossings`] can still report points there: where p-q lies in line with an
///   edge, both cross products are rounding noise, and so are `s` and `t`. But
///   each point it reports is `p + (q - p) * s` with `s` in 0..=1, so it, and the
///   middle of two of them, is beyond the same side, up to a few roundings of
///   the larger end. A run between two of them needs a middle inside the polygon
///   (`inner` is empty after the `Out` of p), and there is none; the `Out` of q
///   then clears the start they left.
///
/// The margin is `2 * eps` for the tolerance, and for the rounding a share
/// [`ROUNDING`] of the coordinates, about 9000 times the rounding of one step.
struct Reach {
    min: Point,
    max: Point,
}

impl Reach {
    fn new(polygon: &[Point], eps: f64) -> Self {
        let largest = polygon.iter().flatten().fold(0.0f64, |m, c| m.max(c.abs()));
        let margin = 2.0 * eps + ROUNDING * largest;
        Self {
            min: [0, 1].map(|axis| polygon.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min) - margin),
            max: [0, 1].map(|axis| polygon.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max) + margin),
        }
    }

    /// Whether segment p-q is wholly beyond one side of the box.
    fn misses(&self, p: Point, q: Point) -> bool {
        [0, 1].into_iter().any(|axis| {
            let (low, high) = (p[axis].min(q[axis]), p[axis].max(q[axis]));
            let rounding = ROUNDING * low.abs().max(high.abs());
            low - rounding > self.max[axis] || high + rounding < self.min[axis]
        })
    }
}

enum Event {
    In(usize),
    Out,
    On(BoundaryPoint),
}

/// The runs of `path` across `polygon`: between two boundary points, through
/// the interior only. A `None` path point (too far from the face) breaks the
/// path. A run along the boundary (an earlier cut) is no cut. A run that
/// crosses itself is no cut: a border loop off the face plane can do so in the
/// plane (a figure 8), and a cut along it leaves a part that crosses itself,
/// which every later pass cuts again (WOR-2550, Aurora Mk2 face 202197). A
/// path that goes back out where it came in (within `eps`) ends its run
/// there with no cut: what follows can be outside the part, and a cut along
/// it makes a part on top of a part cut off before, which the next pass
/// cuts back again without end (WOR-2550, the same face: a closed border
/// loop passes 10 um from a corner of the part). `eps`: the
/// boundary tolerance. A closed path (first point equal to the last) is walked
/// from a point that is not inside the face, so a run across its seam is kept.
/// The closed test is exact equality: `border_chains` ends a loop on its first
/// vertex and the caller maps each vertex to the same point, so the two ends
/// are bit-equal. A path built another way must keep that.
///
/// A chain that ends inside the face (at a junction of border chains under
/// it) gives no run here; the face is still cut there by the path that
/// [`junction_paths`] joins through the junction (WOR-2537; WOR-2536, Aurora
/// Mk2 face 15231: a junction about 50 um inside the face).
pub(super) fn cut_runs(polygon: &[Point], path: &[Option<Point>], eps: f64) -> Vec<Run> {
    let reach = Reach::new(polygon, eps);
    runs_with(polygon, path, eps, |p, q| if reach.misses(p, q) { Vec::new() } else { crossings(polygon, p, q, eps) })
}

/// [`cut_runs`], with `crossings_of` for the crossings of one path segment.
fn runs_with(
    polygon: &[Point],
    path: &[Option<Point>],
    eps: f64,
    crossings_of: impl Fn(Point, Point) -> Vec<BoundaryPoint>,
) -> Vec<Run> {
    let event = |index: usize| match path[index] {
        None => Event::Out,
        Some(p) => match on_boundary(polygon, p, eps) {
            Some(on) => Event::On(on),
            None if inside(polygon, p) => Event::In(index),
            None => Event::Out,
        },
    };
    let closed = path.len() > 1 && path[0].is_some() && path.first() == path.last();
    let order: Vec<usize> = match closed.then(|| (0..path.len()).find(|&i| !matches!(event(i), Event::In(_)))) {
        Some(Some(first)) => (first..path.len() - 1).chain(0..=first).collect(),
        _ => (0..path.len()).collect(),
    };

    let mut events = Vec::new();
    for (step, &index) in order.iter().enumerate() {
        events.push(event(index));
        if let (Some(p), Some(Some(q))) = (path[index], order.get(step + 1).map(|&next| path[next])) {
            events.extend(crossings_of(p, q).into_iter().map(Event::On));
        }
    }

    let mut runs = Vec::new();
    let mut start: Option<BoundaryPoint> = None;
    let mut inner: Vec<usize> = Vec::new();
    for event in events {
        match event {
            Event::Out => {
                start = None;
                inner.clear();
            }
            Event::In(index) => {
                if start.is_some() {
                    inner.push(index);
                }
            }
            Event::On(end) => {
                let apart = start.is_some_and(|s| distance(s.point, end.point) > eps);
                if let (Some(s), true) = (start, apart) {
                    let middle = [(s.point[0] + end.point[0]) / 2.0, (s.point[1] + end.point[1]) / 2.0];
                    let through = !inner.is_empty()
                        || (inside(polygon, middle) && on_boundary(polygon, middle, eps).is_none());
                    let line = std::iter::once(s.point)
                        .chain(inner.iter().filter_map(|&k| path[k]))
                        .chain(std::iter::once(end.point))
                        .collect::<Vec<_>>();
                    if through && !crosses_itself(&line, eps) {
                        runs.push(Run { start: s, inner: inner.clone(), end });
                    }
                }
                // Back on the boundary where the run came in: after inner
                // points it went in and back out (no cut), and the path goes
                // on from here.
                if start.is_none() || apart || !inner.is_empty() {
                    start = Some(end);
                    inner.clear();
                }
            }
        }
    }
    runs
}

#[cfg(test)]
mod tests_reach;

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [Point; 4] = [[0.0, 0.0], [4.0, 0.0], [4.0, 2.0], [0.0, 2.0]];
    const EPS: f64 = 1e-6;

    #[test]
    fn chain_joins_edges_in_any_order() {
        let chains = border_chains(&[(1, 2), (0, 1), (2, 3)]);
        assert_eq!(chains.len(), 1);
        assert_eq!(chains[0].len(), 4);
    }

    #[test]
    fn chains_end_at_a_junction() {
        let mut lengths = border_chains(&[(0, 1), (1, 2), (1, 3)]).iter().map(Vec::len).collect::<Vec<_>>();
        lengths.sort();
        assert_eq!(lengths, [2, 2, 2]);
    }

    #[test]
    fn junction_paths_join_each_two_chain_ends_through_the_junction() {
        let chains = border_chains(&[(0, 1), (1, 2), (1, 3)]);
        let mut ends = junction_paths(&chains)
            .into_iter()
            .map(|(v, mut path)| {
                assert_eq!((v, path.len(), path[1]), (1, 3, 1), "{path:?}");
                path.sort();
                path
            })
            .collect::<Vec<_>>();
        ends.sort();
        assert_eq!(ends, [vec![0, 1, 2], vec![0, 1, 3], vec![1, 2, 3]]);
    }

    #[test]
    fn a_closed_loop_has_no_junction_path() {
        assert!(junction_paths(&border_chains(&[(0, 1), (1, 2), (2, 0)])).is_empty());
    }

    #[test]
    fn closed_loop_comes_back() {
        let chains = border_chains(&[(0, 1), (1, 2), (2, 0)]);
        assert_eq!(chains.len(), 1);
        assert_eq!(chains[0].first(), chains[0].last());
    }

    #[test]
    fn fold_back_drops_spikes() {
        assert_eq!(fold_back_tracks(&['a', 'b', 'c', 'b', 'd']), ['a', 'b', 'd']);
        assert_eq!(fold_back_tracks(&['a', 'b', 'c', 'd', 'c', 'b', 'e']), ['a', 'b', 'e']);
        assert_eq!(fold_back_tracks(&['a', 'a', 'b', 'b']), ['a', 'b']);
        assert_eq!(fold_back_tracks(&['a', 'b', 'c', 'a']), ['a', 'b', 'c', 'a']);
        assert_eq!(fold_back_tracks(&['a', 'b', 'a']), ['a']);
    }

    fn path(points: &[Option<Point>]) -> Vec<Option<Point>> {
        points.to_vec()
    }

    #[test]
    fn bent_chain_is_one_run_through_its_corner() {
        let runs = cut_runs(&SQUARE, &path(&[Some([2.0, -1.0]), Some([2.0, 1.0]), Some([2.1, 3.0])]), EPS);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].inner, [1]);
        assert_eq!((runs[0].start.edge, runs[0].end.edge), (0, 2));
    }

    #[test]
    fn chain_along_the_boundary_is_no_cut() {
        assert!(cut_runs(&SQUARE, &path(&[Some([-1.0, 0.0]), Some([5.0, 0.0])]), EPS).is_empty());
    }

    #[test]
    fn chain_beside_the_face_is_no_cut() {
        assert!(cut_runs(&SQUARE, &path(&[Some([5.0, -1.0]), Some([5.0, 3.0])]), EPS).is_empty());
    }

    #[test]
    fn far_point_breaks_the_path() {
        assert!(cut_runs(&SQUARE, &path(&[Some([2.0, -1.0]), None, Some([2.0, 3.0])]), EPS).is_empty());
    }

    #[test]
    fn chain_ending_inside_is_no_cut() {
        assert!(cut_runs(&SQUARE, &path(&[Some([2.0, -1.0]), Some([2.0, 1.0])]), EPS).is_empty());
    }

    #[test]
    fn closed_loop_cuts_across_its_seam() {
        // The loop starts and ends at a point inside the face: it enters
        // through the top edge just before the seam and leaves through the
        // right edge just after it.
        let inside = Some([2.0, 1.0]);
        let runs = cut_runs(&SQUARE, &path(&[inside, Some([6.0, 1.0]), Some([6.0, 3.0]), Some([2.0, 3.0]), inside]), EPS);
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].start.edge, runs[0].end.edge), (2, 1));
        assert_eq!(runs[0].inner, [0]);
    }

    #[test]
    fn run_that_crosses_itself_is_no_cut() {
        // In at the bottom edge, back across its own first segment, out at the top edge.
        let crossing = [Some([1.0, -1.0]), Some([3.0, 1.5]), Some([3.0, 0.5]), Some([1.0, 1.0]), Some([1.0, 3.0])];
        assert!(cut_runs(&SQUARE, &path(&crossing), EPS).is_empty());
        // The same turn without the crossing cuts.
        let simple = [Some([1.0, -1.0]), Some([3.0, 0.5]), Some([3.0, 1.5]), Some([1.0, 1.0]), Some([1.0, 3.0])];
        assert_eq!(cut_runs(&SQUARE, &path(&simple), EPS).len(), 1);
    }

    #[test]
    fn repeated_point_is_no_crossing() {
        let repeated = [Some([1.0, -1.0]), Some([1.0, 1.0]), Some([1.0, 1.0]), Some([2.0, 1.5]), Some([2.0, 3.0])];
        assert_eq!(cut_runs(&SQUARE, &path(&repeated), EPS).len(), 1);
    }

    #[test]
    fn run_back_out_where_it_came_in_is_no_cut() {
        // A U: the notch between the arms is outside. The path comes in on the
        // left arm's inner wall at (1, 2), turns inside the arm, goes back out
        // through (1, 2) and across the notch to its floor at (2, 1).
        let u = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [3.0, 4.0], [3.0, 1.0], [1.0, 1.0], [1.0, 4.0], [0.0, 4.0]];
        let back_out = [Some([1.0, 2.0]), Some([0.5, 2.5]), Some([2.0, 1.0])];
        assert!(cut_runs(&u, &path(&back_out), EPS).is_empty());
    }

    #[test]
    fn a_crossing_at_a_corner_is_found() {
        // Measured on a light (WOR-3643): its long sides cross the polygon at the
        // corners 3 and 4, where the cut of the face beside it had put them.
        let polygon = [
            [0.0, 0.0],
            [-0.09637384781540476, 0.0493482908551322],
            [-0.023512778480136283, -0.023512778480136283],
            [-0.017750967113908982, -0.017750967113908982],
            [-0.014255012470475855, -0.014255012470475855],
        ];
        let light = [
            [-0.025548681997455018, -0.009953252230362947],
            [-0.009953252230362947, -0.025548681997455018],
            [-0.006457297586929819, -0.022052727354021893],
            [-0.022052727354021893, -0.006457297586929819],
            [-0.025548681997455018, -0.009953252230362947],
        ];
        let runs = cut_runs(&polygon, &light.map(Some), 1e-5);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].inner, [3, 0]);
    }

    #[test]
    fn a_line_cuts_a_loop_that_no_run_reaches() {
        let line = |points: &[Point]| line_through(&SQUARE, &[points, &points[..1]].concat(), EPS);
        assert_eq!(line(&[[1.0, 0.25], [2.0, 0.25], [2.0, 0.75], [1.0, 0.75]]), Some([[1.5, 0.0], [1.5, 2.0]]));
        let touching = [[0.0, 0.0], [1.0, 0.5], [0.5, 1.0]];
        assert!(line(&touching).is_some(), "one corner on the boundary");
        assert!(cut_runs(&SQUARE, &path(&[touching[0], touching[1], touching[2], touching[0]].map(Some)), EPS).is_empty());
        assert!(line(&SQUARE).is_none(), "the face itself");
        assert!(line(&[[3.0, 1.0], [5.0, 1.0], [3.0, 1.5]]).is_none(), "a run cuts it");
    }

    #[test]
    fn chain_through_a_corner_cuts_from_it() {
        let runs = cut_runs(&SQUARE, &path(&[Some([-1.0, -1.0]), Some([5.0, 5.0])]), EPS);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].start.point[0].abs() < 1e-9);
        assert!((runs[0].end.point[0] - 2.0).abs() < 1e-9);
    }
}
