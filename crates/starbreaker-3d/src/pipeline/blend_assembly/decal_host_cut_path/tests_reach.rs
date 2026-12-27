//! Tests of [`Reach`] (WOR-4159): the runs of a path are the same with and
//! without the crossings of the segments outside the box of the polygon.

use super::*;

const SQUARE: [Point; 4] = [[0.0, 0.0], [4.0, 0.0], [4.0, 2.0], [0.0, 2.0]];
const EPS: f64 = 1e-6;

/// The runs with every crossing looked for.
fn runs_of_all(polygon: &[Point], path: &[Option<Point>], eps: f64) -> Vec<Run> {
    runs_with(polygon, path, eps, |p, q| crossings(polygon, p, q, eps))
}

/// `points` turned by `angle` about the origin.
fn turned(points: &[Point], angle: f64) -> Vec<Point> {
    let (sin, cos) = angle.sin_cos();
    points.iter().map(|&[x, y]| [cos * x - sin * y, sin * x + cos * y]).collect()
}

#[test]
fn a_long_segment_over_the_whole_face_still_cuts() {
    // Both ends are far outside, and the segment crosses the face twice.
    for angle in [0.0, 0.3, 1.0, 2.5] {
        let polygon = turned(&SQUARE, angle);
        let long = turned(&[[-900.0, 1.0], [700.0, 1.0]], angle);
        assert!(!Reach::new(&polygon, EPS).misses(long[0], long[1]));
        let runs = cut_runs(&polygon, &[Some(long[0]), Some(long[1])], EPS);
        assert_eq!(runs.len(), 1, "angle {angle}");
        assert_eq!((runs[0].start.edge, runs[0].end.edge), (3, 1), "angle {angle}");
    }
}

#[test]
fn only_a_segment_beyond_one_side_misses() {
    let reach = Reach::new(&SQUARE, EPS);
    assert!(reach.misses([5.0, -1.0], [5.0, 3.0]), "right of the face");
    assert!(reach.misses([-900.0, 3.0], [900.0, 700.0]), "above the face");
    // Past a corner: beyond no single side, so it is left to the exact sum.
    assert!(!reach.misses([3.5, 3.0], [5.0, 1.0]));
    // Beside the face within the tolerance, and on its side.
    assert!(!reach.misses([4.0 + EPS, -1.0], [4.0 + EPS, 3.0]));
    assert!(!reach.misses([4.0, -1.0], [4.0, 3.0]));
    assert!(reach.misses([4.0 + 3.0 * EPS, -1.0], [4.0 + 3.0 * EPS, 3.0]));
}

#[test]
fn a_crossing_near_a_corner_is_kept() {
    // Across the corner (4, 2), at less and at more than the tolerance from it.
    for off in [0.5 * EPS, 10.0 * EPS, 0.01] {
        let path = [Some([4.0 - off - 1.0, 3.0]), Some([4.0 - off + 1.0, 1.0])];
        assert_eq!(cut_runs(&SQUARE, &path, EPS), runs_of_all(&SQUARE, &path, EPS), "{off} off");
        assert_eq!(cut_runs(&SQUARE, &path, EPS).len(), usize::from(off > EPS), "{off} off");
    }
}

#[test]
fn a_far_junction_path_and_a_light_border_keep_their_runs() {
    // A path joined through a junction in the face, with long far parts at both ends.
    let junction = [[-50.0, -40.0], [2.0, -30.0], [2.0, 1.0], [30.0, 1.0], [60.0, 40.0]].map(Some);
    let runs = cut_runs(&SQUARE, &junction, EPS);
    assert_eq!(runs, runs_of_all(&SQUARE, &junction, EPS));
    assert_eq!((runs.len(), &runs[0].inner[..]), (1, &[2][..]));
    // A closed light border over the right side: its seam is in the face, its far corners are not.
    let light = [[3.0, 0.5], [9.0, 0.5], [9.0, 1.5], [3.0, 1.5], [3.0, 0.5]].map(Some);
    let runs = cut_runs(&SQUARE, &light, EPS);
    assert_eq!(runs, runs_of_all(&SQUARE, &light, EPS));
    assert_eq!((runs.len(), &runs[0].inner[..]), (1, &[3, 0][..]));
}

/// SplitMix64, so the paths are the same in each run.
struct Random(u64);

impl Random {
    /// A value in 0.0..1.0.
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn within(&mut self, size: f64) -> f64 {
        (2.0 * self.unit() - 1.0) * size
    }

    fn below(&mut self, count: usize) -> usize {
        (self.unit() * count as f64) as usize
    }
}

/// A polygon about the origin, convex or not, some of its sides with a cut corner in the middle.
fn random_polygon(random: &mut Random) -> Vec<Point> {
    let corners = 3 + random.below(6);
    let mut polygon = Vec::new();
    let mut previous: Option<Point> = None;
    let first_angle = random.unit();
    for i in 0..corners {
        let angle = first_angle + std::f64::consts::TAU * i as f64 / corners as f64;
        let radius = 0.3 + random.unit();
        let corner = [radius * angle.cos(), radius * angle.sin()];
        if let Some(before) = previous.filter(|_| random.unit() < 0.3) {
            polygon.push([(before[0] + corner[0]) / 2.0, (before[1] + corner[1]) / 2.0]);
        }
        polygon.push(corner);
        previous = Some(corner);
    }
    polygon
}

/// A path point: far from the polygon, near it, at a corner (within a few
/// tolerances), or in line with a side, on it or far past its end.
fn random_point(random: &mut Random, polygon: &[Point], eps: f64) -> Option<Point> {
    let edge = random.below(polygon.len());
    let (a, b) = (polygon[edge], polygon[(edge + 1) % polygon.len()]);
    let kind = random.unit();
    if kind < 0.05 {
        None
    } else if kind < 0.3 {
        Some([random.within(1000.0), random.within(1000.0)])
    } else if kind < 0.6 {
        Some([random.within(2.0), random.within(2.0)])
    } else if kind < 0.75 {
        Some([a[0] + random.within(3.0 * eps), a[1] + random.within(3.0 * eps)])
    } else {
        let t = random.within(if kind < 0.9 { 2.0 } else { 500.0 });
        Some([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
    }
}

/// The old way (every crossing) and the new one on random paths. `crossings`
/// may report a point of a skipped segment only where the segment is in line
/// with a side (see [`Reach`]); such a point is outside the box too.
#[test]
fn random_paths_have_the_same_runs_without_the_skipped_crossings() {
    let mut random = Random(4159);
    let (mut skipped, mut with_runs) = (0, 0);
    for case in 0..20_000 {
        let polygon = random_polygon(&mut random);
        let eps = if case % 2 == 0 { 1e-4 } else { 1e-6 };
        let count = 2 + random.below(9);
        let mut path = (0..count).map(|_| random_point(&mut random, &polygon, eps)).collect::<Vec<_>>();
        if random.unit() < 0.5 {
            path.push(path[0]);
        }
        let runs = cut_runs(&polygon, &path, eps);
        assert_eq!(runs, runs_of_all(&polygon, &path, eps), "case {case}: {polygon:?} {path:?}");
        with_runs += usize::from(!runs.is_empty());
        let (reach, bare) = (Reach::new(&polygon, eps), Reach::new(&polygon, 0.0));
        for pair in path.windows(2) {
            let (Some(p), Some(q)) = (pair[0], pair[1]) else { continue };
            if reach.misses(p, q) {
                skipped += 1;
                let old = crossings(&polygon, p, q, eps);
                assert!(old.iter().all(|on| bare.misses(on.point, on.point)), "case {case}: {old:?}");
            }
        }
    }
    assert!(skipped > 10_000 && with_runs > 2_000, "{skipped} segments skipped, {with_runs} paths with runs");
}
