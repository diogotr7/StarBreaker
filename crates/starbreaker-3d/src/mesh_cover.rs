//! Triangles that lie under later triangles in the same plane, fully
//! (WOR-4314) or in part (WOR-4315).
//!
//! [`covered_triangles`] cuts the later triangles out of each triangle and
//! gives what is left ([`Cover`]), however the two surfaces are cut into
//! triangles: one later triangle or several together. The covering triangles
//! lie in the plane of the covered one, look the same way and move with it
//! ([`Triangle::motion`]). [`crate::mesh_dedup`] says why the later one is
//! the one the game shows, and which materials this may run on.
//!
//! "Same place" is within the rounding of the `f32` positions ([`rounding`]):
//! faces further apart than that are two surfaces, and faces that share no
//! more than an edge that wide do not cover each other.
//!
//! [`lies_on`] asks less: whether a face shares some area with a face under it
//! in the same plane ([`crate::reversed_faces`]).
//!
//! This module uses only `std`, so `rustc --test` can run it alone.

/// One triangle of a submesh.
#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub corners: [[f32; 3]; 3],
    /// Triangles move together when they have the same value.
    pub motion: u32,
}

/// How much of a triangle later triangles cover.
#[derive(Clone, Debug, PartialEq)]
pub enum Cover {
    Nothing,
    All,
    /// The triangles that are left, in the direction of the covered one. Each
    /// corner is its three weights on the corners of the covered triangle; a
    /// corner of that triangle itself has the weight 1 exactly.
    Part(Vec<[[f64; 3]; 3]>),
}

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V3) -> Option<V3> {
    let length = dot(a, a).sqrt();
    (length > 0.0 && length.is_finite()).then(|| a.map(|x| x / length))
}

/// A triangle's plane and its three outward edge directions in that plane.
struct Prism {
    corners: [V3; 3],
    normal: V3,
    outward: [V3; 3],
}

impl Prism {
    /// `None` for a triangle without area.
    fn new(corners: [[f32; 3]; 3]) -> Option<Self> {
        let c = corners.map(|p| p.map(f64::from));
        Self::in_plane(c, unit(cross(sub(c[1], c[0]), sub(c[2], c[0])))?)
    }

    /// `None` for a triangle with two corners in one place.
    fn in_plane(corners: [V3; 3], normal: V3) -> Option<Self> {
        let edge = |i: usize| unit(cross(sub(corners[(i + 1) % 3], corners[i]), normal));
        Some(Self { corners, normal, outward: [edge(0)?, edge(1)?, edge(2)?] })
    }

    /// `other`, which this plane carries, moved straight into this plane. The
    /// plane of a small triangle can be tilted by rounding, and distances from
    /// its edges are then too short.
    fn flatten(&self, other: &Prism) -> Option<Prism> {
        let onto = |p: V3| {
            let above = self.above_plane(p);
            [0, 1, 2].map(|k| p[k] - above * self.normal[k])
        };
        Self::in_plane(other.corners.map(onto), self.normal)
    }

    fn above_plane(&self, p: V3) -> f64 {
        dot(sub(p, self.corners[0]), self.normal)
    }

    fn outside_edge(&self, edge: usize, p: V3) -> f64 {
        dot(sub(p, self.corners[edge]), self.outward[edge])
    }

    /// Whether `p`, a point of this plane, is in the triangle.
    fn contains_in_plane(&self, p: V3, tolerance: f64) -> bool {
        (0..3).all(|e| self.outside_edge(e, p) <= tolerance)
    }

    /// Whether `other` lies in this plane and looks the same way.
    fn carries(&self, other: &Prism, tolerance: f64) -> bool {
        dot(self.normal, other.normal) > 0.0 && other.corners.iter().all(|&p| self.above_plane(p).abs() <= tolerance)
    }

    /// Whether every one of `points` is outside this triangle or on its rim.
    fn only_touches(&self, points: &[V3], tolerance: f64) -> bool {
        (0..3).any(|e| points.iter().all(|&p| self.outside_edge(e, p) >= -tolerance))
    }

    /// Whether the two triangles of one plane share some area: no edge of
    /// either has the other one outside it.
    fn overlaps(&self, other: &Prism, tolerance: f64) -> bool {
        !self.only_touches(&other.corners, tolerance) && !other.only_touches(&self.corners, tolerance)
    }

    /// Append the parts of the convex polygon `piece` outside this triangle:
    /// `piece` itself when the two do not overlap. Returns whether they do.
    fn cut_out(&self, piece: Vec<V3>, tolerance: f64, rest: &mut Vec<Vec<V3>>) -> bool {
        if piece.iter().all(|&p| self.contains_in_plane(p, tolerance)) {
            return true;
        }
        if self.only_touches(&piece, tolerance) {
            rest.push(piece);
            return false;
        }
        let before = rest.len();
        let mut left = piece.clone();
        for edge in 0..3 {
            let distance: Vec<f64> = left.iter().map(|&p| self.outside_edge(edge, p) - tolerance).collect();
            if distance.iter().all(|&d| d <= 0.0) {
                continue;
            }
            if distance.iter().all(|&d| d >= 0.0) {
                // Nothing of the piece is inside: take the cuts back.
                rest.truncate(before);
                rest.push(piece);
                return false;
            }
            let (mut outside, mut inside) = (Vec::new(), Vec::new());
            for i in 0..left.len() {
                let j = (i + 1) % left.len();
                let (p, q, dp, dq) = (left[i], left[j], distance[i], distance[j]);
                if dp >= 0.0 {
                    outside.push(p);
                }
                if dp <= 0.0 {
                    inside.push(p);
                }
                if dp * dq < 0.0 {
                    let t = dp / (dp - dq);
                    let cut = [0, 1, 2].map(|k| p[k] + (q[k] - p[k]) * t);
                    outside.push(cut);
                    inside.push(cut);
                }
            }
            rest.push(outside);
            left = inside;
        }
        true
    }

    /// The weights of `p`, a point of this triangle, on its corners.
    fn weights(&self, p: V3) -> [f64; 3] {
        if let Some(corner) = self.corners.iter().position(|&c| c == p) {
            return [0, 1, 2].map(|i| f64::from(u8::from(i == corner)));
        }
        // The edge across from corner `i` starts at the next corner.
        [1, 2, 0].map(|edge| self.outside_edge(edge, p) / self.outside_edge(edge, self.corners[(edge + 2) % 3]))
    }

    /// The convex polygons `pieces` of this triangle as triangles. Those no
    /// higher than `tolerance` are rounding, not surface, and go.
    fn fans(&self, pieces: &[Vec<V3>], tolerance: f64) -> Vec<[[f64; 3]; 3]> {
        let high = |t: &[V3; 3]| {
            let [a, b, c] = *t;
            let twice_area = dot(cross(sub(b, a), sub(c, a)), self.normal);
            let longest = [sub(b, a), sub(c, b), sub(a, c)].iter().map(|&e| dot(e, e).sqrt()).fold(0.0, f64::max);
            twice_area > tolerance * longest
        };
        let fan = |piece: &Vec<V3>| -> Vec<[V3; 3]> { piece[1..].windows(2).map(|w| [piece[0], w[0], w[1]]).collect() };
        pieces.iter().flat_map(fan).filter(high).map(|t| t.map(|p| self.weights(p))).collect()
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

impl Bounds {
    fn of(points: impl IntoIterator<Item = [f32; 3]>) -> Self {
        let mut b = Self { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3] };
        for p in points {
            for k in 0..3 {
                b.min[k] = b.min[k].min(p[k]);
                b.max[k] = b.max[k].max(p[k]);
            }
        }
        b
    }

    fn touches(&self, min: V3, max: V3) -> bool {
        (0..3).all(|k| f64::from(self.min[k]) <= max[k] && f64::from(self.max[k]) >= min[k])
    }
}

/// Binary tree of bounds over the triangles; a node's first child follows it.
struct Tree {
    order: Vec<u32>,
    nodes: Vec<Node>,
}

struct Node {
    bounds: Bounds,
    /// Range in `order`.
    start: u32,
    end: u32,
    /// Index of the second child; 0 for a leaf.
    second: u32,
    /// The last triangle of the range.
    last: u32,
}

const LEAF: usize = 4;

impl Tree {
    fn new(order: Vec<u32>, bounds: &[Bounds]) -> Self {
        let mut tree = Self { nodes: Vec::with_capacity(order.len()), order };
        if !tree.order.is_empty() {
            tree.split(0, tree.order.len(), bounds);
        }
        tree
    }

    fn split(&mut self, start: usize, end: usize, bounds: &[Bounds]) {
        let part = &mut self.order[start..end];
        let all = Bounds::of(part.iter().flat_map(|&t| [bounds[t as usize].min, bounds[t as usize].max]));
        let node = self.nodes.len();
        let last = part.iter().copied().max().unwrap_or(0);
        self.nodes.push(Node { bounds: all, start: start as u32, end: end as u32, second: 0, last });
        if end - start <= LEAF {
            return;
        }
        let size = [0, 1, 2].map(|k| all.max[k] - all.min[k]);
        let axis = if size[0] >= size[1] && size[0] >= size[2] { 0 } else if size[1] >= size[2] { 1 } else { 2 };
        let middle = |t: &u32| bounds[*t as usize].min[axis] + bounds[*t as usize].max[axis];
        let half = part.len() / 2;
        part.select_nth_unstable_by(half, |a, b| middle(a).total_cmp(&middle(b)));
        self.split(start, start + half, bounds);
        self.nodes[node].second = self.nodes.len() as u32;
        self.split(start + half, end, bounds);
    }

    /// Whether `found` holds for a triangle after `after`, in a leaf that
    /// touches the box. `stack` is scratch space.
    fn any(&self, stack: &mut Vec<u32>, after: usize, min: V3, max: V3, mut found: impl FnMut(usize) -> bool) -> bool {
        stack.clear();
        stack.push(0);
        while let Some(at) = stack.pop() {
            let Some(node) = self.nodes.get(at as usize) else { continue };
            if node.last as usize <= after || !node.bounds.touches(min, max) {
                continue;
            }
            if node.second != 0 {
                stack.extend([node.second, at + 1]);
            } else if self.order[node.start as usize..node.end as usize].iter().any(|&t| found(t as usize)) {
                return true;
            }
        }
        false
    }
}

/// How far rounding can move a decoded position: the file's integers become
/// `f32` through a scale and an offset (two rounded steps) in each of the two
/// surfaces, so four steps of the largest coordinate.
fn rounding(triangles: &[Option<Triangle>]) -> f64 {
    let largest = triangles.iter().flatten().flat_map(|t| t.corners).flatten().fold(0.0f32, |m, x| m.max(x.abs()));
    4.0 * f64::from(f32::EPSILON) * f64::from(largest)
}

/// How much of each triangle later triangles cover (see the module docs). A
/// `None` neither covers nor is covered.
pub fn covered_triangles(triangles: &[Option<Triangle>]) -> Vec<Cover> {
    let tolerance = rounding(triangles);
    let prisms: Vec<Option<Prism>> = triangles.iter().map(|t| t.and_then(|t| Prism::new(t.corners))).collect();
    let bounds: Vec<Bounds> = triangles.iter().map(|t| Bounds::of(t.iter().flat_map(|t| t.corners))).collect();
    let solid = (0..triangles.len() as u32).filter(|&t| prisms[t as usize].is_some()).collect();
    let tree = Tree::new(solid, &bounds);
    let mut covers = vec![Cover::Nothing; triangles.len()];
    let mut stack = Vec::new();
    for t in (0..triangles.len()).rev() {
        let (Some(triangle), Some(prism)) = (&triangles[t], &prisms[t]) else { continue };
        let min = bounds[t].min.map(|x| f64::from(x) - tolerance);
        let max = bounds[t].max.map(|x| f64::from(x) + tolerance);
        let mut pieces = Vec::new();
        let mut cut = false;
        let gone = tree.any(&mut stack, t, min, max, |o| {
            // Most neighbours end here: they are before this one, in another
            // plane or on its rim. A later triangle that is itself cut still
            // counts whole: what covers it covers this one there too.
            let (Some(later), Some(other)) = (&triangles[o], &prisms[o]) else { return false };
            if o <= t
                || later.motion != triangle.motion
                || !bounds[o].touches(min, max)
                || prism.only_touches(&other.corners, tolerance)
            {
                return false;
            }
            // Either plane will do: that of a small triangle is less exact.
            let flat;
            let other = if other.carries(prism, tolerance) {
                other
            } else if prism.carries(other, tolerance) {
                flat = prism.flatten(other);
                let Some(flat) = &flat else { return false };
                flat
            } else {
                return false;
            };
            if !cut {
                pieces = vec![prism.corners.to_vec()];
            }
            let mut rest = Vec::new();
            for piece in pieces.drain(..) {
                cut |= other.cut_out(piece, tolerance, &mut rest);
            }
            pieces = rest;
            pieces.is_empty()
        });
        if cut {
            let left = if gone { Vec::new() } else { prism.fans(&pieces, tolerance) };
            covers[t] = if left.is_empty() { Cover::All } else { Cover::Part(left) };
        }
    }
    covers
}

/// For each of `faces`: whether it shares some area with one of `under` that
/// lies in its plane, looks the same way and moves with it. Corners up to `step`
/// off the plane count as in it (the step of the file's positions).
pub fn lies_on(faces: &[Triangle], under: &[Triangle], step: f32) -> Vec<bool> {
    // One list, faces first: the tree holds only the triangles after them.
    let all: Vec<Option<Triangle>> = faces.iter().chain(under).copied().map(Some).collect();
    let tolerance = rounding(&all).max(f64::from(step));
    let prisms: Vec<Option<Prism>> = all.iter().map(|t| t.and_then(|t| Prism::new(t.corners))).collect();
    let bounds: Vec<Bounds> = all.iter().map(|t| Bounds::of(t.iter().flat_map(|t| t.corners))).collect();
    let solid = (faces.len() as u32..all.len() as u32).filter(|&t| prisms[t as usize].is_some()).collect();
    let tree = Tree::new(solid, &bounds);
    let mut stack = Vec::new();
    (0..faces.len())
        .map(|t| {
            let Some(face) = &prisms[t] else { return false };
            let min = bounds[t].min.map(|x| f64::from(x) - tolerance);
            let max = bounds[t].max.map(|x| f64::from(x) + tolerance);
            tree.any(&mut stack, t, min, max, |o| {
                // Either plane will do: that of a small triangle is less exact.
                under[o - faces.len()].motion == faces[t].motion
                    && prisms[o].as_ref().is_some_and(|o| {
                        (o.carries(face, tolerance) || face.carries(o, tolerance)) && o.overlaps(face, tolerance)
                    })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rectangle in a tilted plane, as two triangles that share the
    /// diagonal from its first corner.
    fn rectangle(x: [f32; 2], y: [f32; 2]) -> Vec<[[f32; 3]; 3]> {
        let p = |x: f32, y: f32| [x, y, 0.5 * x + 3.0];
        let [a, b, c, d] = [p(x[0], y[0]), p(x[1], y[0]), p(x[1], y[1]), p(x[0], y[1])];
        vec![[a, b, c], [a, c, d]]
    }

    fn covers(faces: &[[[f32; 3]; 3]]) -> Vec<Cover> {
        let triangles: Vec<_> = faces.iter().map(|&corners| Some(Triangle { corners, motion: 0 })).collect();
        covered_triangles(&triangles)
    }

    /// Whether each face is covered fully.
    fn covered(faces: &[Vec<[[f32; 3]; 3]>]) -> Vec<bool> {
        covers(&faces.concat()).iter().map(|c| *c == Cover::All).collect()
    }

    /// The triangles that are left of `faces`, as places.
    fn left(faces: &[[[f32; 3]; 3]]) -> Vec<[V3; 3]> {
        let place = |face: &[[f32; 3]; 3], w: [f64; 3]| [0, 1, 2].map(|k| (0..3).map(|c| w[c] * f64::from(face[c][k])).sum());
        faces
            .iter()
            .zip(covers(faces))
            .flat_map(|(face, cover)| match cover {
                Cover::Nothing => vec![face.map(|p| p.map(f64::from))],
                Cover::All => Vec::new(),
                Cover::Part(parts) => parts.iter().map(|t| t.map(|w| place(face, w))).collect(),
            })
            .collect()
    }

    fn area_vector(t: &[V3; 3]) -> V3 {
        cross(sub(t[1], t[0]), sub(t[2], t[0])).map(|x| x / 2.0)
    }

    fn area(faces: &[[V3; 3]]) -> f64 {
        faces.iter().map(|t| dot(area_vector(t), area_vector(t)).sqrt()).sum()
    }

    const YES: bool = true;
    const NO: bool = false;

    #[test]
    fn several_later_triangles_cover_one_together() {
        let (patch, plate) = (rectangle([0.3, 0.7], [0.2, 0.9]), rectangle([0.0, 1.0], [0.0, 1.0]));
        assert_eq!(covered(&[patch.clone(), plate.clone()]), [YES, YES, NO, NO]);
        // The earlier face is the hidden one: a patch after its plate stays.
        assert_eq!(covered(&[plate, patch]), [NO; 4]);
    }

    #[test]
    fn a_face_covered_in_part_is_not_covered() {
        let plate = rectangle([0.0, 1.0], [0.0, 1.0]);
        for patch in [rectangle([0.5, 1.001], [0.2, 0.9]), rectangle([-0.3, 1.3], [0.4, 0.6])] {
            assert_eq!(covered(&[patch, plate.clone()]), [NO; 4]);
        }
        // A plate with a slit of 1 mm under the patch.
        let slit = [rectangle([0.0, 0.5], [0.0, 1.0]), rectangle([0.501, 1.0], [0.0, 1.0])].concat();
        assert_eq!(covered(&[rectangle([0.3, 0.7], [0.2, 0.9]), slit]), [NO; 6]);
    }

    #[test]
    fn another_plane_direction_or_motion_does_not_cover() {
        let (patch, plate) = (rectangle([0.3, 0.7], [0.2, 0.9]), rectangle([0.0, 1.0], [0.0, 1.0]));
        let reversed = plate.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert_eq!(covers(&[patch.clone(), reversed].concat()), vec![Cover::Nothing; 4]);
        let raised = plate.iter().map(|t| t.map(|[x, y, z]| [x, y, z + 1e-4])).collect();
        assert_eq!(covers(&[patch.clone(), raised].concat()), vec![Cover::Nothing; 4]);
        let mut moving: Vec<_> =
            [patch, plate].concat().iter().map(|&corners| Some(Triangle { corners, motion: 0 })).collect();
        moving[2..].iter_mut().for_each(|t| t.as_mut().unwrap().motion = 1);
        assert_eq!(covered_triangles(&moving), vec![Cover::Nothing; 4]);
    }

    /// Triangles without area and left-out ones neither cover nor go.
    #[test]
    fn flat_and_absent_triangles_do_nothing() {
        let line = [[0.0; 3], [0.5; 3], [1.0; 3]];
        assert_eq!(covers(&[line, line]), vec![Cover::Nothing; 2]);
        assert_eq!(covered_triangles(&[None, None]), vec![Cover::Nothing; 2]);
        assert!(covered_triangles(&[]).is_empty());
    }

    /// WOR-4315: what is left of the faces covers the same surface once.
    #[test]
    fn a_face_covered_in_part_loses_only_that_part() {
        let plate = rectangle([0.0, 1.0], [0.0, 1.0]);
        // Over a corner, over an edge, across the whole plate, in its middle.
        for (x, y) in [([0.5, 1.5], [0.6, 1.4]), ([0.2, 0.6], [-0.5, 0.3]), ([-0.3, 1.3], [0.4, 0.6]), ([0.3, 0.7], [0.2, 0.9])] {
            let faces = [plate.clone(), rectangle(x, y)].concat();
            let left = left(&faces);
            let whole = |f: &[[[f32; 3]; 3]]| area(&f.iter().map(|t| t.map(|p| p.map(f64::from))).collect::<Vec<_>>());
            let shared = f64::from((x[1].min(1.0) - x[0].max(0.0)) * (y[1].min(1.0) - y[0].max(0.0))) * 1.25f64.sqrt();
            assert!((area(&left) - (whole(&faces) - shared)).abs() < 1e-4, "{x:?} {y:?}: {}", area(&left));
            // Every part looks the way of the faces.
            let normal = Prism::new(faces[0]).unwrap().normal;
            assert!(left.iter().all(|t| dot(area_vector(t), normal) > 0.0));
            // Nothing is left to cut.
            let again: Vec<_> = left.iter().map(|t| t.map(|p| p.map(|x| x as f32))).collect();
            assert_eq!(covers(&again), vec![Cover::Nothing; again.len()]);
        }
    }

    /// WOR-4398: a small later face on a big one. Its own plane is less exact
    /// far away, so only its corners lie in the plane of the big one.
    #[test]
    fn a_small_later_face_cuts_a_big_one() {
        let big = [[0.0, 0.0, 1.0], [100.0, 0.0, 1.0], [0.0, 100.0, 1.0]];
        let small = [[10.0, 10.0, 1.0], [10.1, 10.0, 1.00001], [10.0, 10.1, 1.0]];
        let [b, s] = [big, small].map(|t| Prism::new(t).unwrap());
        let tolerance = rounding(&[big, small].map(|corners| Some(Triangle { corners, motion: 0 })));
        assert!(b.carries(&s, tolerance) && !s.carries(&b, tolerance));
        assert!((area(&left(&[big, small])) - 5000.0).abs() < 1e-3);
        assert!(matches!(covers(&[big, small])[..], [Cover::Part(_), Cover::Nothing]));
    }

    /// WOR-4398: rounding can tilt the plane of a sliver far away from that of
    /// the face it lies on. The cut is no wider than the sliver there and the tolerance.
    #[test]
    fn a_tilted_sliver_does_not_cut_a_wide_slit() {
        let big = [[0.0, 0.0, 1.0], [100.0, 0.0, 1.0], [0.0, 100.0, 1.0]];
        // 14 m long, less than 1e-6 wide seen from above, 4e-5 high.
        let sliver = [[0.0, 0.0, 1.0], [10.0, 10.0, 1.0], [5.0, 5.000001, 1.00004]];
        let tolerance = rounding(&[big, sliver].map(|corners| Some(Triangle { corners, motion: 0 })));
        let gone = 5000.0 - area(&left(&[big, sliver]));
        // The tolerance on both sides runs on past the sharp tips, so the
        // length is that of the big face (71 m) at most.
        assert!(gone < 71.0 * (1e-6 + 2.0 * tolerance), "{gone}");
    }

    /// Faces of one flat surface share edges and corners, also where a corner
    /// lies on another face's edge.
    #[test]
    fn faces_that_touch_stay_whole() {
        let surface = [
            rectangle([0.0, 1.0], [0.0, 1.0]),
            rectangle([1.0, 2.0], [0.0, 0.3]),
            rectangle([1.0, 2.0], [0.3, 1.0]),
            rectangle([1.0, 2.0], [1.0, 1.7]),
        ]
        .concat();
        assert_eq!(covers(&surface), vec![Cover::Nothing; 8]);
        // One corner on the diagonal's middle, from the side.
        let p = |x: f32, y: f32| [x, y, 0.5 * x + 3.0];
        let faces = [[p(0.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)], [p(0.5, 0.5), p(0.5, 0.0), p(1.0, 0.0)]];
        assert_eq!(covers(&faces), vec![Cover::Nothing; 2]);
    }

    /// A later face away from a piece does not cut it: a big face under a
    /// grid of small ones is left in a number of parts that grows with the
    /// grid, not with its square.
    #[test]
    fn many_small_faces_leave_few_parts() {
        let side = 24;
        let at = |i: usize| (i as f32 + 0.25) / side as f32;
        let tile = |i: usize| rectangle([at(i % side), at(i % side) + 0.02], [at(i / side), at(i / side) + 0.02]);
        let grid: Vec<_> = (0..side * side).flat_map(tile).collect();
        let faces = [vec![rectangle([0.0, 1.0], [0.0, 1.0])[0]], grid].concat();
        let Cover::Part(parts) = &covers(&faces)[0] else { panic!("covered in part") };
        assert!(parts.len() < 20 * side * side, "{}", parts.len());
    }
}
