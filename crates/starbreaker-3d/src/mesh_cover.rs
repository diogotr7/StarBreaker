//! Triangles that lie fully under later triangles in the same plane
//! (WOR-4314).
//!
//! [`covered_triangles`] marks each triangle whose whole area later triangles
//! cover, however the two surfaces are cut into triangles: one later triangle
//! or several together. The covering triangles lie in the plane of the
//! covered one, look the same way and move with it ([`Triangle::motion`]).
//! [`crate::mesh_dedup`] says why the later one is the one the game shows,
//! and which materials this may run on.
//!
//! The test cuts the later triangles out of the earlier one; it is covered
//! when nothing is left. "Same place" is within the rounding of the `f32`
//! positions ([`rounding`]): faces further apart than that are two surfaces.
//! A triangle that is covered only in part stays whole.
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
        let normal = unit(cross(sub(c[1], c[0]), sub(c[2], c[0])))?;
        let edge = |i: usize| unit(cross(sub(c[(i + 1) % 3], c[i]), normal));
        Some(Self { corners: c, normal, outward: [edge(0)?, edge(1)?, edge(2)?] })
    }

    fn above_plane(&self, p: V3) -> f64 {
        dot(sub(p, self.corners[0]), self.normal)
    }

    fn outside_edge(&self, edge: usize, p: V3) -> f64 {
        dot(sub(p, self.corners[edge]), self.outward[edge])
    }

    fn contains(&self, p: V3, tolerance: f64) -> bool {
        self.above_plane(p).abs() <= tolerance && (0..3).all(|e| self.outside_edge(e, p) <= tolerance)
    }

    /// Whether `other` lies in this plane and looks the same way.
    fn carries(&self, other: &Prism, tolerance: f64) -> bool {
        dot(self.normal, other.normal) > 0.0 && other.corners.iter().all(|&p| self.above_plane(p).abs() <= tolerance)
    }

    /// Whether the two triangles of one plane share some area: no edge of
    /// either has the other one outside it.
    fn overlaps(&self, other: &Prism, tolerance: f64) -> bool {
        let apart = |a: &Prism, b: &Prism| {
            (0..3).any(|e| b.corners.iter().all(|&p| a.outside_edge(e, p) >= -tolerance))
        };
        !apart(self, other) && !apart(other, self)
    }

    /// Append the parts of the convex polygon `piece` outside this triangle.
    fn cut_out(&self, mut piece: Vec<V3>, tolerance: f64, rest: &mut Vec<Vec<V3>>) {
        for edge in 0..3 {
            let distance: Vec<f64> = piece.iter().map(|&p| self.outside_edge(edge, p) - tolerance).collect();
            if distance.iter().all(|&d| d <= 0.0) {
                continue;
            }
            if distance.iter().all(|&d| d >= 0.0) {
                rest.push(piece);
                return;
            }
            let (mut outside, mut inside) = (Vec::new(), Vec::new());
            for i in 0..piece.len() {
                let j = (i + 1) % piece.len();
                let (p, q, dp, dq) = (piece[i], piece[j], distance[i], distance[j]);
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
            piece = inside;
        }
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

/// Mark the triangles that later, unmarked triangles cover (see the module
/// docs). A `None` neither covers nor is covered.
pub fn covered_triangles(triangles: &[Option<Triangle>]) -> Vec<bool> {
    let tolerance = rounding(triangles);
    let prisms: Vec<Option<Prism>> = triangles.iter().map(|t| t.and_then(|t| Prism::new(t.corners))).collect();
    let bounds: Vec<Bounds> = triangles.iter().map(|t| Bounds::of(t.iter().flat_map(|t| t.corners))).collect();
    let solid = (0..triangles.len() as u32).filter(|&t| prisms[t as usize].is_some()).collect();
    let tree = Tree::new(solid, &bounds);
    let mut covered = vec![false; triangles.len()];
    let mut stack = Vec::new();
    for t in (0..triangles.len()).rev() {
        let (Some(triangle), Some(prism)) = (&triangles[t], &prisms[t]) else { continue };
        // The later triangles that lie on this one.
        let cover = |other: usize| {
            let same_motion = triangles[other].is_some_and(|o| o.motion == triangle.motion);
            let on = |o: &&Prism| o.carries(prism, tolerance);
            if other > t && !covered[other] && same_motion { prisms[other].as_ref().filter(on) } else { None }
        };
        // Most triangles end here: nothing lies on their middle.
        let c = prism.corners;
        let middle = [0, 1, 2].map(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0);
        let near = |p: V3, by: f64| p.map(|x| x + by);
        if !tree.any(&mut stack, t, near(middle, -tolerance), near(middle, tolerance), |o| {
            cover(o).is_some_and(|o| o.contains(middle, tolerance))
        }) {
            continue;
        }
        let mut pieces = vec![c.to_vec()];
        let (min, max) = (bounds[t].min.map(f64::from), bounds[t].max.map(f64::from));
        covered[t] = tree.any(&mut stack, t, near(min, -tolerance), near(max, tolerance), |o| {
            if let Some(o) = cover(o) {
                let mut rest = Vec::new();
                for piece in pieces.drain(..) {
                    o.cut_out(piece, tolerance, &mut rest);
                }
                pieces = rest;
            }
            pieces.is_empty()
        });
    }
    covered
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

    fn covered(faces: &[Vec<[[f32; 3]; 3]>]) -> Vec<bool> {
        let triangles: Vec<_> = faces.concat().iter().map(|&corners| Some(Triangle { corners, motion: 0 })).collect();
        covered_triangles(&triangles)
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
    fn a_face_covered_in_part_stays() {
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
        assert_eq!(covered(&[patch.clone(), reversed]), [NO; 4]);
        let raised = plate.iter().map(|t| t.map(|[x, y, z]| [x, y, z + 1e-4])).collect();
        assert_eq!(covered(&[patch.clone(), raised]), [NO; 4]);
        let mut moving: Vec<_> =
            [patch, plate].concat().iter().map(|&corners| Some(Triangle { corners, motion: 0 })).collect();
        moving[2].as_mut().unwrap().motion = 1;
        assert_eq!(covered_triangles(&moving), [NO; 4]);
    }

    /// Triangles without area and left-out ones neither cover nor go.
    #[test]
    fn flat_and_absent_triangles_do_nothing() {
        let line = [[0.0; 3], [0.5; 3], [1.0; 3]];
        assert_eq!(covered(&[vec![line], vec![line]]), [NO; 2]);
        assert_eq!(covered_triangles(&[None, None]), [NO; 2]);
        assert!(covered_triangles(&[]).is_empty());
    }
}
