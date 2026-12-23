//! Triangle search for the decal host split (`decal_host`, `decal_host_split`).
//!
//! - [`TriangleTree`]: a bounding-volume tree over triangles. [`TriangleTree::nearest`]
//!   returns the triangle whose surface is closest to a point, as Blender's
//!   `BVHTree.find_nearest` does for the add-on's host search.
//!   [`TriangleTree::ray_hit`] returns the first triangle (and its distance) a ray meets within a
//!   reach, either side facing (`BVHTree.ray_cast`), that a filter accepts.
//!   [`TriangleTree::overlapping`] returns the triangles whose boxes meet a box.
//! - [`closest_point_on_triangle`]: the closest point of one triangle to a point.

/// Triangles in one leaf at most.
const LEAF_SIZE: usize = 4;

type Vec3 = [f64; 3];

#[derive(Clone, Copy)]
enum NodeKind {
    /// `order[start..start + count]` are the leaf's triangles.
    Leaf { start: usize, count: usize },
    Inner { left: usize, right: usize },
}

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    kind: NodeKind,
}

/// A bounding-volume tree over triangles (median split on the widest axis of the centroids).
pub(super) struct TriangleTree {
    triangles: Vec<[Vec3; 3]>,
    order: Vec<usize>,
    nodes: Vec<Node>,
}

impl TriangleTree {
    pub fn new(triangles: Vec<[Vec3; 3]>) -> Self {
        let mut tree = Self { order: (0..triangles.len()).collect(), triangles, nodes: Vec::new() };
        if !tree.triangles.is_empty() {
            tree.build(0, tree.order.len());
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize) -> usize {
        let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let (mut cmin, mut cmax) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &index in &self.order[start..end] {
            let tri = &self.triangles[index];
            let centroid = centroid(tri);
            for axis in 0..3 {
                for corner in tri {
                    min[axis] = min[axis].min(corner[axis]);
                    max[axis] = max[axis].max(corner[axis]);
                }
                cmin[axis] = cmin[axis].min(centroid[axis]);
                cmax[axis] = cmax[axis].max(centroid[axis]);
            }
        }
        let node = self.nodes.len();
        self.nodes.push(Node { min, max, kind: NodeKind::Leaf { start, count: end - start } });
        if end - start <= LEAF_SIZE {
            return node;
        }
        let axis = (0..3).max_by(|&a, &b| (cmax[a] - cmin[a]).total_cmp(&(cmax[b] - cmin[b]))).unwrap_or(0);
        let mid = start + (end - start) / 2;
        let triangles = &self.triangles;
        self.order[start..end]
            .select_nth_unstable_by(mid - start, |&a, &b| centroid(&triangles[a])[axis].total_cmp(&centroid(&triangles[b])[axis]));
        let left = self.build(start, mid);
        let right = self.build(mid, end);
        self.nodes[node].kind = NodeKind::Inner { left, right };
        node
    }

    /// The index (in the input order) of the triangle closest to `point`, or `None` when the
    /// tree is empty.
    pub fn nearest(&self, point: Vec3) -> Option<usize> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best: Option<(f64, usize)> = None;
        let mut stack = vec![0usize];
        while let Some(node_index) = stack.pop() {
            let node = self.nodes[node_index];
            if best.is_some_and(|(dist, _)| box_distance2(&node, point) > dist) {
                continue;
            }
            match node.kind {
                NodeKind::Leaf { start, count } => {
                    for &index in &self.order[start..start + count] {
                        let tri = &self.triangles[index];
                        let dist = distance2(closest_point_on_triangle(point, tri[0], tri[1], tri[2]), point);
                        let better = match best {
                            None => true,
                            Some((best_dist, best_index)) => dist < best_dist || (dist == best_dist && index < best_index),
                        };
                        if better {
                            best = Some((dist, index));
                        }
                    }
                }
                NodeKind::Inner { left, right } => {
                    // Visit the nearer box first: push it last.
                    let (near, far) = if box_distance2(&self.nodes[left], point) <= box_distance2(&self.nodes[right], point) {
                        (left, right)
                    } else {
                        (right, left)
                    };
                    stack.push(far);
                    stack.push(near);
                }
            }
        }
        best.map(|(_, index)| index)
    }

    /// The first triangle (either side) hit by the ray from `origin` along unit
    /// `direction` within `reach` for which `accept(index)` holds, as Blender's
    /// `BVHTree.ray_cast` with a distance; the ray goes on through a triangle
    /// `accept` turns down. A tie goes to the lower index.
    /// Returns (distance, index).
    pub fn ray_hit(&self, origin: Vec3, direction: Vec3, reach: f64, accept: impl Fn(usize) -> bool) -> Option<(f64, usize)> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best: Option<(f64, usize)> = None;
        let mut stack = vec![0usize];
        while let Some(node_index) = stack.pop() {
            let node = self.nodes[node_index];
            let limit = best.map_or(reach, |(t, _)| t);
            if !ray_meets_box(&node, origin, direction, limit) {
                continue;
            }
            match node.kind {
                NodeKind::Leaf { start, count } => {
                    for &index in self.order[start..start + count].iter().filter(|&&index| accept(index)) {
                        let Some(t) = ray_triangle(origin, direction, &self.triangles[index]) else {
                            continue;
                        };
                        let better = match best {
                            None => t <= reach,
                            Some((best_t, best_index)) => t < best_t || (t == best_t && index < best_index),
                        };
                        if better {
                            best = Some((t, index));
                        }
                    }
                }
                NodeKind::Inner { left, right } => {
                    stack.push(right);
                    stack.push(left);
                }
            }
        }
        best
    }

    /// The triangles whose bounding box meets the box `min..max`, in index order.
    pub fn overlapping(&self, min: Vec3, max: Vec3) -> Vec<usize> {
        let mut found = Vec::new();
        let mut stack = if self.nodes.is_empty() { Vec::new() } else { vec![0usize] };
        let meets = |lo: Vec3, hi: Vec3| (0..3).all(|axis| lo[axis] <= max[axis] && hi[axis] >= min[axis]);
        while let Some(node_index) = stack.pop() {
            let node = self.nodes[node_index];
            if !meets(node.min, node.max) {
                continue;
            }
            match node.kind {
                NodeKind::Leaf { start, count } => {
                    for &index in &self.order[start..start + count] {
                        let tri = &self.triangles[index];
                        let lo = [0, 1, 2].map(|axis| tri.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min));
                        let hi = [0, 1, 2].map(|axis| tri.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max));
                        if meets(lo, hi) {
                            found.push(index);
                        }
                    }
                }
                NodeKind::Inner { left, right } => {
                    stack.push(right);
                    stack.push(left);
                }
            }
        }
        found.sort_unstable();
        found
    }
}

/// Whether the ray meets the node's box within `limit` (slab test).
fn ray_meets_box(node: &Node, origin: Vec3, direction: Vec3, limit: f64) -> bool {
    let (mut near, mut far) = (0.0f64, limit);
    for axis in 0..3 {
        if direction[axis] == 0.0 {
            if origin[axis] < node.min[axis] || origin[axis] > node.max[axis] {
                return false;
            }
            continue;
        }
        let (a, b) = ((node.min[axis] - origin[axis]) / direction[axis], (node.max[axis] - origin[axis]) / direction[axis]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
        if near > far {
            return false;
        }
    }
    true
}

/// The distance along the ray to the triangle (either side), or `None` (Möller-Trumbore).
fn ray_triangle(origin: Vec3, direction: Vec3, tri: &[Vec3; 3]) -> Option<f64> {
    let (e1, e2) = (sub(tri[1], tri[0]), sub(tri[2], tri[0]));
    let p = cross(direction, e2);
    let det = dot(e1, p);
    if det == 0.0 {
        return None;
    }
    let s = sub(origin, tri[0]);
    let u = dot(s, p) / det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(direction, q) / det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = dot(e2, q) / det;
    (t >= 0.0).then_some(t)
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn centroid(tri: &[Vec3; 3]) -> Vec3 {
    [0, 1, 2].map(|axis| (tri[0][axis] + tri[1][axis] + tri[2][axis]) / 3.0)
}

fn box_distance2(node: &Node, point: Vec3) -> f64 {
    (0..3)
        .map(|axis| {
            let d = (node.min[axis] - point[axis]).max(0.0).max(point[axis] - node.max[axis]);
            d * d
        })
        .sum()
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn distance2(a: Vec3, b: Vec3) -> f64 {
    let d = sub(a, b);
    dot(d, d)
}

fn along(a: Vec3, ab: Vec3, t: f64) -> Vec3 {
    [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t]
}

/// The point of triangle `abc` closest to `p` (Ericson, "Real-Time Collision Detection", 5.1.5).
pub(super) fn closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return along(a, ab, d1 / (d1 - d3));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return along(a, ac, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return along(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = va + vb + vc;
    if denom == 0.0 {
        // Degenerate (zero-area) triangle: its nearest vertex.
        return [a, b, c].into_iter().min_by(|x, y| distance2(*x, p).total_cmp(&distance2(*y, p))).unwrap_or(a);
    }
    let (v, w) = (vb / denom, vc / denom);
    [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute_nearest(triangles: &[[Vec3; 3]], p: Vec3) -> usize {
        let dist = |t: &[Vec3; 3]| distance2(closest_point_on_triangle(p, t[0], t[1], t[2]), p);
        (0..triangles.len()).min_by(|&a, &b| dist(&triangles[a]).total_cmp(&dist(&triangles[b])).then(a.cmp(&b))).unwrap()
    }

    #[test]
    fn closest_point_regions() {
        let (a, b, c) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert!(distance2(closest_point_on_triangle([0.2, 0.2, 5.0], a, b, c), [0.2, 0.2, 0.0]) < 1e-24);
        assert_eq!(closest_point_on_triangle([-1.0, -1.0, 0.0], a, b, c), a);
        assert_eq!(closest_point_on_triangle([0.5, -1.0, 0.0], a, b, c), [0.5, 0.0, 0.0]);
        assert_eq!(closest_point_on_triangle([2.0, 2.0, 0.0], a, b, c), [0.5, 0.5, 0.0]);
    }

    #[test]
    fn tree_matches_brute_force() {
        // A grid of small triangles at different heights, queried at scattered points.
        let mut triangles = Vec::new();
        for i in 0..20 {
            for j in 0..15 {
                let (x, y, z) = (i as f64, j as f64, ((i * 7 + j * 3) % 5) as f64 * 0.1);
                triangles.push([[x, y, z], [x + 1.0, y, z], [x, y + 1.0, z + 0.05]]);
            }
        }
        let tree = TriangleTree::new(triangles.clone());
        for k in 0..200 {
            let p = [(k * 37 % 230) as f64 * 0.1 - 1.0, (k * 53 % 170) as f64 * 0.1 - 1.0, (k % 9) as f64 * 0.2 - 0.4];
            assert_eq!(tree.nearest(p), Some(brute_nearest(&triangles, p)), "query {p:?}");
        }
    }

    #[test]
    fn ray_takes_the_first_hit_within_reach() {
        let floor = |z: f64| [[0.0, 0.0, z], [2.0, 0.0, z], [0.0, 2.0, z]];
        let tree = TriangleTree::new(vec![floor(-1.0), floor(0.0), floor(0.5)]);
        assert_eq!(tree.ray_hit([0.5, 0.5, 0.2], [0.0, 0.0, -1.0], 2.0, |_| true).map(|(_, i)| i), Some(1));
        assert_eq!(tree.ray_hit([0.5, 0.5, 0.2], [0.0, 0.0, 1.0], 2.0, |_| true).map(|(_, i)| i), Some(2));
        assert_eq!(tree.ray_hit([0.5, 0.5, 0.2], [0.0, 0.0, -1.0], 0.1, |_| true).map(|(_, i)| i), None);
        assert_eq!(tree.ray_hit([3.0, 3.0, 0.2], [0.0, 0.0, -1.0], 2.0, |_| true).map(|(_, i)| i), None);
    }

    #[test]
    fn ray_matches_brute_force() {
        let mut triangles = Vec::new();
        for i in 0..20 {
            for j in 0..15 {
                let (x, y, z) = (i as f64, j as f64, ((i * 7 + j * 3) % 5) as f64 * 0.1);
                triangles.push([[x, y, z], [x + 1.0, y, z], [x, y + 1.0, z + 0.05]]);
            }
        }
        let tree = TriangleTree::new(triangles.clone());
        for k in 0..200 {
            let p = [(k * 37 % 230) as f64 * 0.1 - 1.0, (k * 53 % 170) as f64 * 0.1 - 1.0, 2.0];
            let brute = (0..triangles.len())
                .filter_map(|i| ray_triangle(p, [0.0, 0.0, -1.0], &triangles[i]).map(|t| (t, i)))
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                .map(|(_, i)| i);
            assert_eq!(tree.ray_hit(p, [0.0, 0.0, -1.0], 10.0, |_| true).map(|(_, i)| i), brute, "query {p:?}");
        }
    }

    #[test]
    fn overlap_finds_the_boxes_that_meet() {
        let tri = |x: f64| [[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0]];
        let tree = TriangleTree::new((0..10).map(|i| tri(i as f64 * 2.0)).collect());
        assert_eq!(tree.overlapping([2.5, 0.5, -1.0], [4.0, 0.6, 1.0]), vec![1, 2]);
        assert!(tree.overlapping([0.0, 2.0, 0.0], [20.0, 3.0, 0.0]).is_empty());
    }

    #[test]
    fn empty_tree_has_no_nearest() {
        assert_eq!(TriangleTree::new(Vec::new()).nearest([0.0; 3]), None);
    }
}
