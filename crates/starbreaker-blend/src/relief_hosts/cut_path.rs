//! Where a host border runs across a decal face, in the plane of the face: a port of the
//! add-on's `relief_pom_host_cut_path.py` at the tag `last-material-builder`, bit for bit.
//!
//! The exporter's own `decal_host_cut_path.rs` is not the same: it rounds a little otherwise.
//!
//! [`border_chains`] joins border edges to chains, [`fold_back_tracks`] drops the parts of a path
//! that go out and back the same way, [`cut_runs`] gives the runs of a chain across a polygon,
//! each of them one cut.

use super::arithmetic::power;
use rustc_hash::{FxHashMap, FxHashSet};

pub(super) type Point = [f64; 2];

/// A point on polygon edge `edge` (from corner `edge` to the next), at the part `t` of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BoundaryPoint {
    pub(super) edge: usize,
    pub(super) t: f64,
    pub(super) point: Point,
}

/// One cut: in at `start`, through the chain points `inner`, out at `end`. `span`: where `start`
/// and `end` lie on the chain, as a point index plus the part of the way to the next point.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub(super) start: BoundaryPoint,
    pub(super) inner: Vec<usize>,
    pub(super) end: BoundaryPoint,
    pub(super) span: [f64; 2],
}

/// Vertex chains of the border edges. A chain ends where a vertex has other than two border
/// edges; a closed loop comes back to its first vertex.
pub(super) fn border_chains(edges: &[[usize; 2]]) -> Vec<Vec<usize>> {
    let mut order = Vec::new();
    let mut links: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for &[a, b] in edges {
        for (from, to) in [(a, b), (b, a)] {
            links.entry(from).or_insert_with(|| {
                order.push(from);
                Vec::new()
            });
            links.get_mut(&from).expect("just made").push(to);
        }
    }
    let mut used: FxHashSet<[usize; 2]> = FxHashSet::default();
    let key = |a: usize, b: usize| [a.min(b), a.max(b)];
    let walk = |start: usize, next: usize, used: &mut FxHashSet<[usize; 2]>| {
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
    for from_ends in [true, false] {
        for &vertex in &order {
            if from_ends && links[&vertex].len() == 2 {
                continue;
            }
            for &next in &links[&vertex] {
                if !used.contains(&key(vertex, next)) {
                    chains.push(walk(vertex, next, &mut used));
                }
            }
        }
    }
    chains
}

/// The path without the parts that go back the way they came: a spike encloses nothing.
pub(super) fn fold_back_tracks<T: PartialEq>(points: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut kept: Vec<T> = Vec::new();
    for point in points {
        if kept.last() == Some(&point) {
            continue;
        }
        if kept.len() > 1 && kept[kept.len() - 2] == point {
            kept.pop();
            continue;
        }
        kept.push(point);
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
    power(power(a[0] - b[0], 2.0) + power(a[1] - b[1], 2.0), 0.5)
}

/// Each edge of the polygon: its number and its two ends.
fn edges(polygon: &[Point]) -> impl Iterator<Item = (usize, Point, Point)> + '_ {
    polygon.iter().enumerate().map(|(i, &a)| (i, a, polygon[(i + 1) % polygon.len()]))
}

fn on_boundary(polygon: &[Point], p: Point, eps: f64) -> Option<BoundaryPoint> {
    let mut best: Option<(f64, BoundaryPoint)> = None;
    for (edge, a, b) in edges(polygon) {
        let ab = sub(b, a);
        let squared = power(ab[0], 2.0) + power(ab[1], 2.0);
        if squared == 0.0 {
            continue;
        }
        let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / squared).max(0.0).min(1.0);
        let foot = [a[0] + ab[0] * t, a[1] + ab[1] * t];
        let gap = distance(p, foot);
        if gap <= eps && best.is_none_or(|(least, _)| gap < least) {
            best = Some((gap, BoundaryPoint { edge, t, point: foot }));
        }
    }
    best.map(|(_, point)| point)
}

fn is_inside(polygon: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (_, a, b) in edges(polygon) {
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            inside ^= p[0] < x;
        }
    }
    inside
}

/// (part of the way from `p`, point) where the segment crosses the polygon boundary, in order
/// from `p`, not at `p` or `q`.
fn crossings(polygon: &[Point], p: Point, q: Point, eps: f64) -> Vec<(f64, BoundaryPoint)> {
    let mut found = Vec::new();
    let pq = sub(q, p);
    for (edge, a, b) in edges(polygon) {
        let ab = sub(b, a);
        let denominator = cross(pq, ab);
        if denominator == 0.0 {
            continue;
        }
        let ap = sub(a, p);
        let (s, t) = (cross(ap, ab) / denominator, cross(ap, pq) / denominator);
        if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
            let point = [p[0] + pq[0] * s, p[1] + pq[1] * s];
            if distance(point, p) > eps && distance(point, q) > eps {
                found.push((s, BoundaryPoint { edge, t, point }));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found
}

/// Whether two segments of the open line that are not next to each other cross. A touch within
/// `eps` of a segment end is no crossing.
fn crosses_itself(line: &[Point], eps: f64) -> bool {
    (0..line.len() - 1).any(|i| {
        (i + 2..line.len() - 1).any(|j| {
            let [a, b, c, d] = [line[i], line[i + 1], line[j], line[j + 1]];
            let (ab, cd, ac) = (sub(b, a), sub(d, c), sub(c, a));
            let denominator = cross(ab, cd);
            if denominator == 0.0 {
                return false;
            }
            let (s, t) = (cross(ac, cd) / denominator, cross(ac, ab) / denominator);
            let point = [a[0] + ab[0] * s, a[1] + ab[1] * s];
            (0.0..=1.0).contains(&s)
                && (0.0..=1.0).contains(&t)
                && [a, b, c, d].into_iter().all(|end| distance(point, end) > eps)
        })
    })
}

#[derive(Clone, Copy)]
enum Event {
    In(usize),
    Out,
    /// A boundary point and its place on the chain.
    On(BoundaryPoint, f64),
}

/// The runs of `path` across `polygon`: between two boundary points, through the interior only.
/// A run along the boundary (an earlier cut), one that crosses itself and one that goes out where
/// it came in are no cuts. A closed path (its last point is its first) has no end: a run goes on
/// past that point. `eps`: the tolerance of the boundary.
pub(super) fn cut_runs(polygon: &[Point], path: &[Point], eps: f64) -> Vec<Run> {
    let mut events = Vec::new();
    for (index, &p) in path.iter().enumerate() {
        events.push(match on_boundary(polygon, p, eps) {
            Some(on) => Event::On(on, index as f64),
            None if is_inside(polygon, p) => Event::In(index),
            None => Event::Out,
        });
        if let Some(&next) = path.get(index + 1) {
            let on = crossings(polygon, p, next, eps);
            events.extend(on.into_iter().map(|(s, point)| Event::On(point, index as f64 + s)));
        }
    }
    if path.len() > 2 && path[0] == path[path.len() - 1] {
        // Start where the ring is not inside, and go round to that place again.
        let first = events.iter().position(|event| !matches!(event, Event::In(_))).unwrap_or(0);
        if first > 0 {
            events = [&events[first..], &events[1..first + 1]].concat();
        }
    }
    let mut runs = Vec::new();
    let mut start: Option<(BoundaryPoint, f64)> = None;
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
            Event::On(end, at) => {
                let from = start.filter(|(from, _)| distance(from.point, end.point) > eps);
                if let Some((from, from_at)) = from {
                    let middle = [(from.point[0] + end.point[0]) / 2.0, (from.point[1] + end.point[1]) / 2.0];
                    let through = !inner.is_empty()
                        || (is_inside(polygon, middle) && on_boundary(polygon, middle, eps).is_none());
                    let line: Vec<Point> =
                        [from.point].into_iter().chain(inner.iter().map(|&k| path[k])).chain([end.point]).collect();
                    if through && !crosses_itself(&line, eps) {
                        runs.push(Run { start: from, inner: inner.clone(), end, span: [from_at, at] });
                    }
                }
                if start.is_none() || from.is_some() || !inner.is_empty() {
                    start = Some((end, at));
                    inner.clear();
                }
            }
        }
    }
    runs
}
