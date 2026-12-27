//! The box tree of [`super::BlenderBvh`]: the tree that Blender's `BLI_bvhtree_balance` makes of
//! triangles, with four children per branch and boxes on the x, y and z axes.
//!
//! Which leaves go below which branch depends only on the number of leaves ([`Shape`]). Each branch,
//! from the root down, partitions its leaves along the longest side of its box; the partition is not
//! stable, so the order of equal leaves comes from the exact steps in [`place_nth`]. That order
//! decides which of two coincident triangles a query meets first.
//!
//! Blender runs the branches of one level on several threads. Each branch reads and writes only its
//! own leaves and itself, so the threads do not change the result, neither there nor here.
//!
//! [`Tree`] keeps leaves and branches in two flat arrays; a node is a number (first the leaves, then
//! the branches). [`Pending`] is the stack of nodes for a depth-first walk.

use super::geometry::{V3, dot};

/// Children per branch (`PY_BVH_TREE_TYPE_DEFAULT`).
const WAYS: usize = 4;
/// From this number of leaves on, threads save more time than their start costs.
const THREADED_LEAVES: usize = 1 << 14;
const AXES: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Min and max on x, then on y, then on z.
pub(super) type Bounds = [f32; 6];

const NOTHING: Bounds = [f32::MAX, -f32::MAX, f32::MAX, -f32::MAX, f32::MAX, -f32::MAX];

/// `std::min` of C++: `a` when neither is less.
fn min(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

/// `std::max` of C++: `a` when neither is less.
fn max(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

/// A point measured along each axis of the boxes.
pub(super) fn on_axes(point: V3) -> V3 {
    AXES.map(|axis| dot(point, axis))
}

#[derive(Clone, Copy)]
struct Leaf {
    bounds: Bounds,
    triangle: u32,
}

impl Leaf {
    fn new(triangle: u32, corners: [V3; 3]) -> Self {
        let mut bounds = NOTHING;
        for corner in corners {
            for (axis, value) in on_axes(corner).into_iter().enumerate() {
                bounds[2 * axis] = min(value, bounds[2 * axis]);
                bounds[2 * axis + 1] = max(value, bounds[2 * axis + 1]);
            }
        }
        for axis in 0..3 {
            // The least growth of a box; far from the origin it is lost in the rounding.
            bounds[2 * axis] -= f32::EPSILON;
            bounds[2 * axis + 1] += f32::EPSILON;
        }
        Self { bounds, triangle }
    }
}

pub(super) struct Branch {
    bounds: Bounds,
    children: [u32; WAYS],
    child_count: u8,
    /// The axis along which the children are in order.
    pub(super) axis: u8,
}

impl Branch {
    const EMPTY: Self = Self { bounds: NOTHING, children: [0; WAYS], child_count: 0, axis: 0 };

    pub(super) fn children(&self) -> &[u32] {
        &self.children[..usize::from(self.child_count)]
    }
}

pub(super) enum Node<'a> {
    /// The number of the triangle.
    Leaf(u32),
    Branch(&'a Branch),
}

pub(super) struct Tree {
    leaves: Vec<Leaf>,
    branches: Vec<Branch>,
}

impl Tree {
    pub(super) fn new(points: &[V3], triangles: &[[u32; 3]]) -> Self {
        let threads = if triangles.len() < THREADED_LEAVES {
            1
        } else {
            std::thread::available_parallelism().map_or(1, usize::from)
        };
        Self::with_threads(points, triangles, threads)
    }

    pub(super) fn with_threads(points: &[V3], triangles: &[[u32; 3]], threads: usize) -> Self {
        assert!(i32::try_from(triangles.len()).is_ok(), "too many triangles for a Blender BVH tree");
        let mut leaves: Vec<Leaf> = (0u32..)
            .zip(triangles)
            .map(|(number, corners)| Leaf::new(number, corners.map(|corner| points[corner as usize])))
            .collect();
        if leaves.is_empty() {
            return Self { leaves, branches: Vec::new() };
        }
        let mut branches = Vec::new();
        branches.resize_with(Shape::branch_count(leaves.len()), || Branch::EMPTY);
        if let [leaf] = leaves[..] {
            branches[0] = Branch {
                bounds: union(&leaves),
                children: [0; WAYS],
                child_count: 1,
                axis: (longest_side(&leaf.bounds) / 2) as u8,
            };
            return Self { leaves, branches };
        }
        let shape = Shape::new(leaves.len());
        let (mut first, mut size, mut depth) = (0, 1, 1);
        while first < branches.len() {
            let end = (first + size).min(branches.len());
            let level = Level { shape: &shape, depth, first_branch: first };
            level.split(&mut branches[first..end], &mut leaves, threads);
            (first, size, depth) = (first + size, size * WAYS, depth + 1);
        }
        Self { leaves, branches }
    }

    /// None for a tree without triangles: in Blender no query finds anything in it.
    pub(super) fn root(&self) -> Option<u32> {
        (!self.leaves.is_empty()).then_some(self.leaves.len() as u32)
    }

    pub(super) fn bounds(&self, node: u32) -> &Bounds {
        let node = node as usize;
        match self.leaves.get(node) {
            Some(leaf) => &leaf.bounds,
            None => &self.branches[node - self.leaves.len()].bounds,
        }
    }

    pub(super) fn node(&self, node: u32) -> Node<'_> {
        let node = node as usize;
        match self.leaves.get(node) {
            Some(leaf) => Node::Leaf(leaf.triangle),
            None => Node::Branch(&self.branches[node - self.leaves.len()]),
        }
    }
}

/// How the leaves are spread over the branches: every level is full but the last one, whose leaves
/// are all at the front.
struct Shape {
    leaf_count: usize,
    /// Leaves below one full branch of depth `d + 1` (the root has depth 1), down to 0.
    leaves_below: Vec<usize>,
    /// Number of leaves up to which the branches are full.
    full_leaves: usize,
}

impl Shape {
    fn branch_count(leaf_count: usize) -> usize {
        ((leaf_count + WAYS - 3) / (WAYS - 1)).max(1)
    }

    fn new(leaf_count: usize) -> Self {
        let mut below = 1;
        while below < leaf_count {
            below *= WAYS;
        }
        let mut leaves_below = vec![below];
        while below > 0 {
            below /= WAYS;
            leaves_below.push(below);
        }
        let deeper = leaf_count - leaves_below[1];
        Self { leaf_count, leaves_below, full_leaves: deeper + deeper.div_ceil(WAYS - 1) }
    }

    /// The first leaf below the branch `number` of the level `depth`.
    fn first_leaf(&self, depth: usize, number: usize) -> usize {
        let when_full = number * self.leaves_below[depth - 1];
        if when_full <= self.full_leaves {
            return when_full;
        }
        match self.leaves_below[depth] {
            0 => self.full_leaves,
            below => self.leaf_count - (WAYS.pow(depth as u32 - 1) - number) * below,
        }
    }
}

/// One level of branches while the tree is built.
#[derive(Clone, Copy)]
struct Level<'a> {
    shape: &'a Shape,
    depth: usize,
    /// Position of the first branch of the level.
    first_branch: usize,
}

impl Level<'_> {
    fn split(self, branches: &mut [Branch], leaves: &mut [Leaf], threads: usize) {
        if threads < 2 || branches.len() < 2 {
            return self.split_run(0, branches, leaves);
        }
        let run = branches.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let mut rest = leaves;
            for (index, branches) in branches.chunks_mut(run).enumerate() {
                let number = index * run;
                let own;
                (own, rest) = rest.split_at_mut(self.leaves_of(number, branches.len()).len());
                scope.spawn(move || self.split_run(number, branches, own));
            }
        });
    }

    /// The leaves below `count` branches from `number` on.
    fn leaves_of(self, number: usize, count: usize) -> std::ops::Range<usize> {
        self.shape.first_leaf(self.depth, number)..self.shape.first_leaf(self.depth, number + count)
    }

    /// Splits consecutive branches; `leaves` are the leaves below them.
    fn split_run(self, first: usize, branches: &mut [Branch], leaves: &mut [Leaf]) {
        let mut rest = leaves;
        for (number, branch) in (first..).zip(branches) {
            let own;
            (own, rest) = rest.split_at_mut(self.leaves_of(number, 1).len());
            *branch = self.split_branch(number, own);
        }
    }

    fn split_branch(self, number: usize, leaves: &mut [Leaf]) -> Branch {
        let bounds = union(leaves);
        let key = longest_side(&bounds);
        let mut branch = Branch { bounds, axis: (key / 2) as u8, ..Branch::EMPTY };

        let begin = self.shape.first_leaf(self.depth, number);
        let starts: [usize; WAYS + 1] =
            std::array::from_fn(|child| self.shape.first_leaf(self.depth + 1, number * WAYS + child));
        for pair in starts.windows(2).take(WAYS - 1) {
            let from = pair[0] - begin;
            if from >= leaves.len() {
                break;
            }
            place_nth(&mut leaves[from..], pair[1] - pair[0], key);
        }
        for (child, pair) in starts.windows(2).enumerate() {
            branch.children[child] = match pair[1] - pair[0] {
                0 => break,
                1 => pair[0] as u32,
                _ => (self.shape.leaf_count + (self.first_branch + number) * WAYS + 1 + child) as u32,
            };
            branch.child_count += 1;
        }
        branch
    }
}

fn union(leaves: &[Leaf]) -> Bounds {
    let mut bounds = NOTHING;
    for leaf in leaves {
        for axis in 0..3 {
            bounds[2 * axis] = min(leaf.bounds[2 * axis], bounds[2 * axis]);
            bounds[2 * axis + 1] = max(leaf.bounds[2 * axis + 1], bounds[2 * axis + 1]);
        }
    }
    bounds
}

/// The box around some points, larger by far more than the rounding of a ray between them.
pub(super) fn wide_bounds(points: &[V3]) -> Bounds {
    let mut bounds = NOTHING;
    for &point in points {
        for (axis, value) in on_axes(point).into_iter().enumerate() {
            bounds[2 * axis] = min(value, bounds[2 * axis]);
            bounds[2 * axis + 1] = max(value, bounds[2 * axis + 1]);
        }
    }
    let largest = bounds.iter().fold(0.0f32, |most, value| most.max(value.abs()));
    let margin = 1e-4 + 1e-5 * largest;
    std::array::from_fn(|place| if place % 2 == 0 { bounds[place] - margin } else { bounds[place] + margin })
}

/// The place of the max of the longest side in the bounds. That max is also the key by which the
/// leaves are sorted.
fn longest_side(bounds: &Bounds) -> usize {
    let [x, y, z] = [bounds[1] - bounds[0], bounds[3] - bounds[2], bounds[5] - bounds[4]];
    if x > y {
        if x > z { 1 } else { 5 }
    } else if y > z {
        3
    } else {
        5
    }
}

/// Moves the leaves so that none before `nth` has a larger key than one from `nth` on.
fn place_nth(leaves: &mut [Leaf], nth: usize, key: usize) {
    let (mut begin, mut end) = (0, leaves.len());
    while end - begin > 3 {
        let pivot = median(
            leaves[begin].bounds[key],
            leaves[(begin + end) / 2].bounds[key],
            leaves[end - 1].bounds[key],
        );
        let cut = partition(leaves, begin, end, pivot, key);
        if cut <= nth {
            begin = cut;
        } else {
            end = cut;
        }
    }
    for sorted in begin + 1..end {
        let mut place = sorted;
        while place > begin && leaves[place].bounds[key] < leaves[place - 1].bounds[key] {
            leaves.swap(place, place - 1);
            place -= 1;
        }
    }
}

/// The value between the two others. Blender takes the leaf, but reads only its key.
fn median(first: f32, middle: f32, last: f32) -> f32 {
    if middle < first {
        if last < middle {
            middle
        } else if last < first {
            last
        } else {
            first
        }
    } else if last < middle {
        if last < first { first } else { last }
    } else {
        middle
    }
}

/// Leaves with a smaller key than the pivot to the front, with a larger one to the back; both scans
/// stop at an equal key. Returns where the back begins.
fn partition(leaves: &mut [Leaf], begin: usize, end: usize, pivot: f32, key: usize) -> usize {
    let (mut low, mut high) = (begin, end);
    loop {
        while leaves[low].bounds[key] < pivot {
            low += 1;
        }
        high -= 1;
        while pivot < leaves[high].bounds[key] {
            high -= 1;
        }
        if low >= high {
            return low;
        }
        leaves.swap(low, high);
        low += 1;
    }
}

/// The nodes that a depth-first walk still has to visit. A walk that tests a node when it takes it
/// from here sees the same state as a recursion that tests it on entry.
pub(super) struct Pending {
    nodes: [u32; Self::CAPACITY],
    count: usize,
}

impl Pending {
    /// Each level leaves at most `WAYS - 1` nodes behind, and `i32::MAX` leaves need 16 levels.
    const CAPACITY: usize = 16 * (WAYS - 1) + 1;

    pub(super) fn new() -> Self {
        Self { nodes: [0; Self::CAPACITY], count: 0 }
    }

    /// A walk that is at its end goes on at another node.
    pub(super) fn start(&mut self, root: u32) {
        debug_assert_eq!(self.count, 0, "the walk is not at its end");
        self.nodes[0] = root;
        self.count = 1;
    }

    pub(super) fn next(&mut self) -> Option<u32> {
        self.count = self.count.checked_sub(1)?;
        Some(self.nodes[self.count])
    }

    /// The children are visited next, in their order or from the last to the first.
    pub(super) fn add(&mut self, branch: &Branch, in_order: bool) {
        let children = branch.children();
        let end = self.count + children.len();
        let free = &mut self.nodes[self.count..end];
        free.copy_from_slice(children);
        if in_order {
            free.reverse();
        }
        self.count = end;
    }
}

/// Squared distance of a point to a box, 0 inside it (`calc_nearest_point_squared`).
pub(super) fn distance_squared_to_box(point: V3, bounds: &Bounds) -> f32 {
    let nearest: V3 =
        std::array::from_fn(|axis| min(bounds[2 * axis + 1], max(bounds[2 * axis], point[axis])));
    super::geometry::distance_squared(point, nearest)
}

/// Whether two boxes have a point in common (`tree_overlap_test`).
pub(super) fn boxes_meet(a: &Bounds, b: &Bounds) -> bool {
    (0..3).all(|axis| !(a[2 * axis] > b[2 * axis + 1] || b[2 * axis] > a[2 * axis + 1]))
}

/// A ray made ready for the box test.
pub(super) struct BoxRay {
    origin: V3,
    /// The direction; a part near zero is zero.
    pub(super) direction: V3,
    inverse: V3,
    /// For each axis, the place of the side of a box that the ray meets first, and of the other one.
    sides: [[usize; 2]; 3],
}

impl BoxRay {
    pub(super) fn new(origin: V3, direction: V3) -> Self {
        let direction = on_axes(direction).map(|part| if part.abs() < f32::EPSILON { 0.0 } else { part });
        let inverse = direction.map(|part| if part == 0.0 { f32::MAX } else { 1.0 / part });
        let sides = std::array::from_fn(|axis| {
            let far_first = usize::from(inverse[axis] < 0.0);
            [2 * axis + far_first, 2 * axis + 1 - far_first]
        });
        Self { origin, direction, inverse, sides }
    }

    /// Distance to the box, or `f32::MAX` when the ray does not meet it within `limit`
    /// (`fast_ray_nearest_hit`). It can be negative.
    pub(super) fn distance(&self, bounds: &Bounds, limit: f32) -> f32 {
        let at = |axis: usize, side: usize| {
            (bounds[self.sides[axis][side]] - self.origin[axis]) * self.inverse[axis]
        };
        let (near_x, far_x) = (at(0, 0), at(0, 1));
        let (near_y, far_y) = (at(1, 0), at(1, 1));
        let (near_z, far_z) = (at(2, 0), at(2, 1));
        if (near_x > far_y || far_x < near_y || near_x > far_z || far_x < near_z)
            || (near_y > far_z || far_y < near_z)
            || (far_x < 0.0 || far_y < 0.0 || far_z < 0.0)
            || (near_x > limit || near_y > limit || near_z > limit)
        {
            return f32::MAX;
        }
        let near = if near_x > near_y { near_x } else { near_y };
        if near > near_z { near } else { near_z }
    }
}
