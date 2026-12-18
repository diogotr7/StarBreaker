//! Nearest-triangle search for the decal host split (`decal_host`).
//!
//! - [`TriangleTree`]: a bounding-volume tree over triangles. [`TriangleTree::nearest`]
//!   returns the triangle whose surface is closest to a point, as Blender's
//!   `BVHTree.find_nearest` does for the add-on's host search.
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
    fn empty_tree_has_no_nearest() {
        assert_eq!(TriangleTree::new(Vec::new()).nearest([0.0; 3]), None);
    }
}
