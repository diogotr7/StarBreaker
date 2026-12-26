//! Triangulation of a 2D polygon, bit-exact with Blender's `BLI_polyfill_calc`
//! (`polyfill_2d.cc`, 5.1 and 5.3).
//!
//! The method is ear clipping: cut off one convex corner that has no other
//! corner inside, until three corners are left. What fixes the result:
//!
//! - the search for the next ear starts two corners past the last one and turns
//!   back at a corner that is not convex, so a round polygon does not become a fan;
//! - a first pass takes convex ears, a second one corners on a straight line;
//! - the corners that can block an ear (not convex) are in a 2D tree. The tree
//!   is ported node by node, with its removals: it prunes by exact boxes and tests
//!   with rounded areas, so a plain loop over all corners can find a blocker that
//!   the tree does not.
//!
//! [`polyfill`] is the only entry point.

type V2 = [f32; 2];

const UNSET: u32 = u32::MAX;

/// Turn direction at a corner, in the order of Blender's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Concave,
    Straight,
    Convex,
}

/// Turn at `b` on the way `a`, `b`, `c` (`span_tri_v2_sign`).
fn turn(a: V2, b: V2, c: V2) -> Turn {
    let to_b = [b[0] - c[0], b[1] - c[1]];
    let to_a = [a[0] - c[0], a[1] - c[1]];
    let area = (to_b[0] * to_a[1]) - (to_a[0] * to_b[1]);
    if area > 0.0 {
        Turn::Convex
    } else if area == 0.0 {
        Turn::Straight
    } else {
        Turn::Concave
    }
}

/// Inside test of one triangle with its edge vectors computed once.
struct Inside {
    edge: [V2; 3],
    offset: [f32; 3],
}

impl Inside {
    fn new(corners: [V2; 3]) -> Self {
        let edge = [0, 1, 2].map(|i| {
            let (from, to) = (corners[i], corners[(i + 1) % 3]);
            [to[0] - from[0], to[1] - from[1]]
        });
        let offset = [0, 1, 2].map(|i| (edge[i][0] * corners[i][1]) - (corners[i][0] * edge[i][1]));
        Self { edge, offset }
    }

    fn contains(&self, p: V2) -> bool {
        // The border counts as inside. The sum is not symmetric: keep the order.
        [1, 2, 0].into_iter().all(|i| (self.edge[i][1] * p[0]) - (self.edge[i][0] * p[1]) + self.offset[i] >= 0.0)
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    neg: u32,
    pos: u32,
    parent: u32,
    corner: u32,
    axis: usize,
    removed: bool,
}

/// 2D tree of the corners that are not convex at the start.
struct Tree<'a> {
    coords: &'a [V2],
    nodes: Vec<Node>,
    root: u32,
    /// Corner to node; `UNSET` for a corner that is not (or no longer) in the tree.
    node_of: Vec<u32>,
}

/// The triangle that a tree query tests.
struct Query {
    corners: [u32; 3],
    inside: Inside,
    center: V2,
    low: V2,
    high: V2,
}

/// `std::min({a, b, c})`; a NaN after the first value is skipped.
fn min3(a: f32, b: f32, c: f32) -> f32 {
    let ab = if b < a { b } else { a };
    if c < ab { c } else { ab }
}

fn max3(a: f32, b: f32, c: f32) -> f32 {
    let ab = if a < b { b } else { a };
    if ab < c { c } else { ab }
}

impl<'a> Tree<'a> {
    fn new(coords: &'a [V2], corners: impl Iterator<Item = u32>) -> Self {
        let nodes: Vec<Node> = corners
            .map(|corner| Node { neg: UNSET, pos: UNSET, parent: UNSET, corner, axis: 0, removed: false })
            .collect();
        let mut tree = Self { coords, nodes, root: UNSET, node_of: vec![UNSET; coords.len()] };
        tree.root = tree.balance(0, tree.nodes.len(), 0);
        for i in 0..tree.nodes.len() {
            let Node { neg, pos, corner, .. } = tree.nodes[i];
            for child in [neg, pos] {
                if child != UNSET {
                    tree.nodes[child as usize].parent = i as u32;
                }
            }
            tree.node_of[corner as usize] = i as u32;
        }
        tree
    }

    /// Order `len` nodes from `start` around their median (quick select on
    /// `axis`), then each half on the other axis. Returns the median node.
    fn balance(&mut self, start: usize, len: usize, axis: usize) -> u32 {
        if len == 0 {
            return UNSET;
        }
        if len == 1 {
            return start as u32;
        }
        let median = start + len / 2;
        let (mut low, mut high) = (start, start + len - 1);
        while high > low {
            let pivot = self.value(high, axis);
            let (mut i, mut j) = (low, high);
            loop {
                while self.value(i, axis) < pivot {
                    i += 1;
                }
                j -= 1;
                while self.value(j, axis) > pivot && j > low {
                    j -= 1;
                }
                if i >= j {
                    break;
                }
                self.nodes.swap(i, j);
                i += 1;
            }
            self.nodes.swap(i, high);
            if i >= median {
                high = i - 1;
            }
            if i <= median {
                low = i + 1;
            }
        }
        self.nodes[median].axis = axis;
        let neg = self.balance(start, median - start, 1 - axis);
        let pos = self.balance(median + 1, start + len - (median + 1), 1 - axis);
        self.nodes[median].neg = neg;
        self.nodes[median].pos = pos;
        median as u32
    }

    fn value(&self, node: usize, axis: usize) -> f32 {
        self.coords[self.nodes[node].corner as usize][axis]
    }

    /// Take a corner out: its node stays as a branch while it has two children,
    /// and goes when it has one or none (as do removed nodes above it).
    fn remove(&mut self, corner: u32) {
        let mut index = self.node_of[corner as usize];
        if index == UNSET {
            return;
        }
        self.node_of[corner as usize] = UNSET;
        self.nodes[index as usize].removed = true;
        loop {
            let Node { neg, pos, parent, .. } = self.nodes[index as usize];
            if parent == UNSET || (neg != UNSET && pos != UNSET) {
                return;
            }
            let child = if neg == UNSET { pos } else { neg };
            let above = &mut self.nodes[parent as usize];
            if above.neg == index {
                above.neg = child;
            } else {
                above.pos = child;
            }
            let go_on = above.removed;
            if child != UNSET {
                self.nodes[child as usize].parent = parent;
            }
            if !go_on {
                return;
            }
            index = parent;
        }
    }

    /// A corner of the tree inside the triangle (not one of its own corners).
    fn blocker(&self, corners: [u32; 3]) -> Option<u32> {
        let [a, b, c] = corners.map(|corner| self.coords[corner as usize]);
        let query = Query {
            corners,
            inside: Inside::new([a, b, c]),
            center: [(a[0] + b[0] + c[0]) * (1.0 / 3.0), (a[1] + b[1] + c[1]) * (1.0 / 3.0)],
            low: [min3(a[0], b[0], c[0]), min3(a[1], b[1], c[1])],
            high: [max3(a[0], b[0], c[0]), max3(a[1], b[1], c[1])],
        };
        self.search(&query, self.root)
    }

    fn search(&self, query: &Query, index: u32) -> Option<u32> {
        let node = &self.nodes[index as usize];
        let at = self.coords[node.corner as usize];
        if !node.removed && query.inside.contains(at) && !query.corners.contains(&node.corner) {
            return Some(node.corner);
        }
        let axis = node.axis;
        let neg = || {
            let visit = node.neg != UNSET && at[axis] >= query.low[axis];
            if visit { self.search(query, node.neg) } else { None }
        };
        let pos = || {
            let visit = node.pos != UNSET && at[axis] <= query.high[axis];
            if visit { self.search(query, node.pos) } else { None }
        };
        if query.center[axis] > at[axis] { pos().or_else(neg) } else { neg().or_else(pos) }
    }

    /// Whether this one corner is (still) in the tree and blocks the triangle.
    fn blocks(&self, corners: [u32; 3], corner: u32) -> bool {
        self.node_of[corner as usize] != UNSET
            && !corners.contains(&corner)
            && Inside::new(corners.map(|c| self.coords[c as usize])).contains(self.coords[corner as usize])
    }
}

/// One corner of the polygon that is left, in a ring.
#[derive(Debug, Clone, Copy)]
struct Corner {
    next: usize,
    prev: usize,
    index: u32,
    turn: Turn,
    /// The ear changed since `last_blocker` was found.
    changed: bool,
    last_blocker: u32,
}

struct Fill<'a> {
    coords: &'a [V2],
    ring: Vec<Corner>,
    first: usize,
    left: usize,
    /// Corners left that are not convex.
    bent: usize,
    tree: Option<Tree<'a>>,
}

impl<'a> Fill<'a> {
    fn new(coords: &'a [V2], reverse: bool) -> Self {
        let len = coords.len();
        let corner = |i: usize| (if reverse { len - 1 - i } else { i }) as u32;
        let ring: Vec<Corner> = (0..len)
            .map(|i| {
                let (prev, next) = ((i + len - 1) % len, (i + 1) % len);
                let [a, b, c] = [prev, i, next].map(|k| coords[corner(k) as usize]);
                let turn = turn(a, b, c);
                Corner { next, prev, index: corner(i), turn, changed: false, last_blocker: UNSET }
            })
            .collect();
        let bent = ring.iter().filter(|c| c.turn != Turn::Convex).count();
        let tree = (bent > 0)
            .then(|| Tree::new(coords, ring.iter().filter(|c| c.turn != Turn::Convex).map(|c| c.index)));
        Self { coords, ring, first: 0, left: len, bent, tree }
    }

    /// Whether the corner is an ear that a pass for `accept` takes.
    fn is_ear(&mut self, at: usize, accept: Turn) -> bool {
        if self.bent == 0 {
            return true;
        }
        let corner = self.ring[at];
        if corner.turn != accept {
            return false;
        }
        let Some(tree) = &self.tree else { return true };
        let triangle = [corner.index, self.ring[corner.next].index, self.ring[corner.prev].index];
        if corner.last_blocker != UNSET {
            if !corner.changed {
                if tree.node_of[corner.last_blocker as usize] != UNSET {
                    return false;
                }
            } else if tree.blocks(triangle, corner.last_blocker) {
                self.ring[at].changed = false;
                return false;
            }
        }
        match tree.blocker(triangle) {
            Some(blocker) => {
                self.ring[at].last_blocker = blocker;
                self.ring[at].changed = false;
                false
            }
            None => true,
        }
    }

    fn find_ear(&mut self, start: usize, backwards: bool) -> usize {
        for accept in [Turn::Convex, Turn::Straight] {
            let mut at = start;
            for _ in 0..self.left {
                if self.is_ear(at, accept) {
                    return at;
                }
                at = if backwards { self.ring[at].prev } else { self.ring[at].next };
            }
        }
        // No ear (a degenerate polygon): any corner that is not concave.
        let mut at = start;
        for _ in 0..self.left {
            if self.ring[at].turn != Turn::Concave {
                return at;
            }
            at = self.ring[at].next;
        }
        at
    }

    fn drop_from_tree(&mut self, at: usize) {
        let index = self.ring[at].index;
        if let Some(tree) = &mut self.tree {
            tree.remove(index);
        }
    }

    /// Compute the turn of a neighbour of a cut ear again, unless it was convex.
    fn update_turn(&mut self, at: usize) {
        if self.ring[at].turn == Turn::Convex {
            return;
        }
        let Corner { prev, next, index, .. } = self.ring[at];
        let [a, b, c] = [self.ring[prev].index, index, self.ring[next].index].map(|i| self.coords[i as usize]);
        self.ring[at].turn = turn(a, b, c);
        if self.ring[at].turn == Turn::Convex {
            self.bent -= 1;
            self.drop_from_tree(at);
        }
    }

    fn run(mut self) -> Vec<[u32; 3]> {
        let mut triangles = Vec::with_capacity(self.left - 2);
        let (mut start, mut backwards) = (self.first, false);
        while self.left > 3 {
            let ear = self.find_ear(start, backwards);
            let Corner { prev, next, index, turn, .. } = self.ring[ear];
            if turn != Turn::Convex {
                self.bent -= 1;
            }
            triangles.push([self.ring[prev].index, index, self.ring[next].index]);
            self.drop_from_tree(ear);
            self.ring[next].prev = prev;
            self.ring[prev].next = next;
            if self.first == ear {
                self.first = next;
            }
            self.left -= 1;
            self.ring[prev].changed = true;
            self.ring[next].changed = true;
            self.update_turn(prev);
            self.update_turn(next);
            start = if backwards { self.ring[prev].prev } else { self.ring[next].next };
            if self.ring[start].turn != Turn::Convex {
                start = if backwards { self.ring[start].prev } else { self.ring[start].next };
                backwards = !backwards;
            }
        }
        let a = self.first;
        let b = self.ring[a].next;
        let c = self.ring[b].next;
        triangles.push([a, b, c].map(|i| self.ring[i].index));
        triangles
    }
}

/// `cross_poly_v2`: twice the signed area.
fn cross_polygon(coords: &[V2]) -> f32 {
    let mut prev = coords[coords.len() - 1];
    let mut sum = 0.0f32;
    for &cur in coords {
        sum += (prev[0] - cur[0]) * (cur[1] + prev[1]);
        prev = cur;
    }
    sum
}

/// `BLI_polyfill_calc`: the `n - 2` triangles of a polygon, as corner indices.
/// `sign` is Blender's `coords_sign`: 1 for a clockwise polygon (the mesh code
/// projects a face so), -1 for a counter-clockwise one, 0 to find it out. A
/// polygon of fewer than three corners has no triangle.
pub fn polyfill(coords: &[[f32; 2]], sign: i32) -> Vec<[u32; 3]> {
    if coords.len() < 3 {
        return Vec::new();
    }
    let sign = if sign == 0 { if cross_polygon(coords) <= 0.0 { 1 } else { -1 } } else { sign };
    Fill::new(coords, sign != 1).run()
}
