//! Ray casts, nearest points and overlaps against triangles, bit for bit as Blender's
//! `mathutils.bvhtree.BVHTree` made by `FromPolygons` with `epsilon=0` (Blender 5.1 and 5.3).
//!
//! The pass for relief decals over another object finds the host of a decal with such a tree. Many
//! hosts have coincident triangles, and then the host is the one that Blender's tree meets first.
//! So the tree layout, the order of the walk and every rounding are the same here, not only the
//! geometry.
//!
//! - [`BlenderBvh::from_triangles`]: `FromPolygons(points, triangles, all_triangles=True)`.
//! - [`BlenderBvh::from_polygons`]: `FromPolygons(points, polygons)`; the tessellator is a parameter.
//! - [`BlenderBvh::ray_cast_in`]: `ray_cast` for many rays side by side, faster, with the same results.
//! - [`BlenderBvh::ray_cast`], [`BlenderBvh::find_nearest`], [`BlenderBvh::find_nearest_range`],
//!   [`BlenderBvh::overlap`]: the Python methods of the same name.
//!
//! Python gives doubles and `mathutils` rounds each to float32, so all numbers here are `f32`: round
//! (`as f32`) at the call, not earlier. A tree is `Sync`; the queries can run on many threads.
//!
//! The submodule `tree` builds the tree and has the box tests, `geometry` has the triangle tests.

mod geometry;
#[cfg(test)]
mod tests;
mod tree;

use geometry::{
    ShearedRay, V3, dot, flat_axes, distance_squared, nearest_on_triangle, newell_normal, normalized,
    point_along, triangle_normal, triangles_cross,
};
use tree::{BoxRay, Node, Pending, Tree, boxes_meet, distance_squared_to_box, on_axes, wide_bounds};

/// The default `distance` of `ray_cast`. Do not use infinity: then, as in Blender, a triangle that the
/// ray misses is a hit at this distance.
pub const RAY_DISTANCE_MAX: f32 = f32::MAX;
/// The default `distance` of `find_nearest` and `find_nearest_range`: its square is still finite.
pub const NEAREST_DISTANCE_MAX: f32 = 1.844_674_3e19;

/// The most nodes in a [`Beam`]. Each of its rays tests them all.
const BEAM_NODES: usize = 16;

/// Where rays with one direction and one area start their walk, from [`BlenderBvh::beam`]: below the
/// branches that all of them would pass.
pub struct Beam {
    /// In the order in which a ray meets them in the walk from the root.
    nodes: Vec<u32>,
    #[cfg(debug_assertions)]
    direction: V3,
}

/// What a query found: the tuple `(position, normal, index, distance)` of the Python methods.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub location: [f32; 3],
    /// The normal of the triangle, or of the polygon it is a part of.
    pub normal: [f32; 3],
    /// Position of the triangle or polygon in the input.
    pub index: u32,
    pub distance: f32,
}

/// The polygons that the triangles are parts of.
struct Polygons {
    /// The polygon of each triangle.
    of_triangle: Vec<u32>,
    normals: Vec<V3>,
}

/// See the module documentation.
pub struct BlenderBvh {
    points: Vec<V3>,
    triangles: Vec<[u32; 3]>,
    /// None when the input was triangles.
    polygons: Option<Polygons>,
    tree: Tree,
}

impl BlenderBvh {
    /// `all_triangles=True`.
    ///
    /// # Panics
    /// When a corner is not in `points` (a `ValueError` in Python).
    pub fn from_triangles(points: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) -> Self {
        let tree = Tree::new(&points, &triangles);
        Self { points, triangles, polygons: None, tree }
    }

    /// `all_triangles=False`. A polygon with fewer than three corners is never found.
    ///
    /// `tessellate(flat corners, coords_sign)` is `BLI_polyfill_calc`: it gives the triangles of one
    /// polygon with more than three corners, as positions in that polygon. It is called with sign 1.
    /// The triangles stay in the order it gives.
    ///
    /// # Panics
    /// When a corner is not in `points`, or `tessellate` does not give two triangles fewer than the
    /// polygon has corners.
    pub fn from_polygons(
        points: Vec<[f32; 3]>,
        polygons: &[Vec<u32>],
        tessellate: impl Fn(&[[f32; 2]], i32) -> Vec<[u32; 3]>,
    ) -> Self {
        let mut triangles = Vec::new();
        let mut of_triangle = Vec::new();
        let mut normals = Vec::with_capacity(polygons.len());
        for (number, polygon) in (0u32..).zip(polygons) {
            let corners = polygon.iter().map(|&corner| points[corner as usize]);
            normals.push(match polygon[..] {
                [] | [_] | [_, _] => [0.0; 3],
                [a, b, c] => {
                    triangles.push([a, b, c]);
                    triangle_normal([a, b, c].map(|corner| points[corner as usize]))
                }
                _ => {
                    let normal = newell_normal(corners.clone());
                    let [across, up] = flat_axes(normal);
                    let flat: Vec<[f32; 2]> =
                        corners.map(|corner| [dot(across, corner), dot(up, corner)]).collect();
                    let parts = tessellate(&flat, 1);
                    assert_eq!(parts.len(), polygon.len() - 2, "triangles of polygon {number}");
                    triangles
                        .extend(parts.into_iter().map(|part| part.map(|corner| polygon[corner as usize])));
                    normal
                }
            });
            of_triangle.resize(triangles.len(), number);
        }
        let tree = Tree::new(&points, &triangles);
        Self { points, triangles, polygons: Some(Polygons { of_triangle, normals }), tree }
    }

    /// The first triangle on a ray, seen from either side. `direction` need not have length 1. A hit
    /// must be nearer than `distance`; of two hits at the same distance, the first one found stays.
    pub fn ray_cast(&self, origin: [f32; 3], direction: [f32; 3], distance: f32) -> Option<Hit> {
        self.ray_cast_along(origin, normalized(direction), distance)
    }

    /// `BLI_bvhtree_ray_cast`: [`Self::ray_cast`] for a `direction` that has length 1, taken as it is.
    pub(crate) fn ray_cast_along(&self, origin: [f32; 3], direction: [f32; 3], distance: f32) -> Option<Hit> {
        self.first_on_ray(&[self.tree.root()?], origin, direction, distance)
    }

    /// The beam of the rays along `direction` that stay between the points of `area`, from the origin
    /// to the largest distance: each such ray is inside the box around the points.
    ///
    /// A box around a triangle is inside the boxes of all branches above it, so a ray that meets the
    /// first one meets the others too. Thus nodes away from the area can be left out, and a walk can
    /// start below the root, without a change of what a ray meets or of the order.
    pub fn beam(&self, direction: [f32; 3], area: &[[f32; 3]]) -> Beam {
        let along = BoxRay::new([0.0; 3], normalized(direction)).direction;
        let bounds = wide_bounds(area);
        let meets = |node: &u32| boxes_meet(self.tree.bounds(*node), &bounds);
        let mut nodes: Vec<u32> = self.tree.root().into_iter().filter(meets).collect();
        loop {
            let mut below = Vec::with_capacity(BEAM_NODES);
            for &node in &nodes {
                match self.tree.node(node) {
                    Node::Leaf(_) => below.push(node),
                    Node::Branch(branch) if along[usize::from(branch.axis)] > 0.0 => {
                        below.extend(branch.children().iter().copied().filter(meets));
                    }
                    Node::Branch(branch) => below.extend(branch.children().iter().rev().copied().filter(meets)),
                }
            }
            if below.len() > BEAM_NODES || below == nodes {
                return Beam {
                    nodes,
                    #[cfg(debug_assertions)]
                    direction,
                };
            }
            nodes = below;
        }
    }

    /// [`Self::ray_cast`] for a ray of `beam`: with its direction, and in its area.
    pub fn ray_cast_in(&self, beam: &Beam, origin: [f32; 3], direction: [f32; 3], distance: f32) -> Option<Hit> {
        #[cfg(debug_assertions)]
        assert_eq!(direction, beam.direction, "a ray of another beam");
        self.first_on_ray(&beam.nodes, origin, normalized(direction), distance)
    }

    /// The walk of a ray from each of the `nodes`. `direction` has length 1.
    fn first_on_ray(&self, nodes: &[u32], origin: V3, direction: V3, distance: f32) -> Option<Hit> {
        let through_boxes = BoxRay::new(origin, direction);
        let through_triangles = ShearedRay::new(origin, direction);
        let mut limit = distance;
        let mut found = None;
        let mut pending = Pending::new();
        for &start in nodes {
            pending.start(start);
            while let Some(node) = pending.next() {
                if through_boxes.distance(self.tree.bounds(node), limit) >= limit {
                    continue;
                }
                match self.tree.node(node) {
                    Node::Branch(branch) => {
                        pending.add(branch, through_boxes.direction[usize::from(branch.axis)] > 0.0);
                    }
                    Node::Leaf(triangle) => {
                        let distance = through_triangles.distance(self.corners(triangle));
                        if distance >= 0.0 && distance < limit {
                            limit = distance;
                            found = Some(triangle);
                        }
                    }
                }
            }
        }
        found.map(|triangle| self.hit(triangle, point_along(origin, direction, limit), limit))
    }

    /// The point of the surface nearest to `origin` and nearer than `distance`. Of two triangles at
    /// the same distance, the first one found stays.
    pub fn find_nearest(&self, origin: [f32; 3], distance: f32) -> Option<Hit> {
        let on_box_axes = on_axes(origin);
        let mut limit = distance * distance;
        let mut found = None;
        let mut pending = Pending::new();
        pending.start(self.tree.root()?);
        while let Some(node) = pending.next() {
            if distance_squared_to_box(on_box_axes, self.tree.bounds(node)) >= limit {
                continue;
            }
            match self.tree.node(node) {
                Node::Branch(branch) => {
                    let axis = usize::from(branch.axis);
                    let first_child = self.tree.bounds(branch.children()[0]);
                    pending.add(branch, on_box_axes[axis] <= first_child[2 * axis + 1]);
                }
                Node::Leaf(triangle) => {
                    let nearest = nearest_on_triangle(origin, self.corners(triangle));
                    let squared = distance_squared(origin, nearest);
                    if squared < limit {
                        limit = squared;
                        found = Some((triangle, nearest));
                    }
                }
            }
        }
        found.map(|(triangle, nearest)| self.hit(triangle, nearest, limit.sqrt()))
    }

    /// For every triangle nearer to `origin` than `distance`, its nearest point. The order is that of
    /// the tree, as in Python, not that of the distance. A polygon can be there once per triangle.
    pub fn find_nearest_range(&self, origin: [f32; 3], distance: f32) -> Vec<Hit> {
        let limit = distance * distance;
        let mut hits = Vec::new();
        let Some(root) = self.tree.root() else { return hits };
        let mut pending = Pending::new();
        pending.start(root);
        while let Some(node) = pending.next() {
            let is_near = distance_squared_to_box(origin, self.tree.bounds(node)) < limit;
            match self.tree.node(node) {
                Node::Branch(branch) if is_near => pending.add(branch, true),
                Node::Leaf(triangle) if is_near => {
                    let nearest = nearest_on_triangle(origin, self.corners(triangle));
                    let squared = distance_squared(origin, nearest);
                    if squared < limit {
                        hits.push(self.hit(triangle, nearest, squared.sqrt()));
                    }
                }
                _ => {}
            }
        }
        hits
    }

    /// The pairs (index here, index in `other`) of triangles or polygons that cross. Coplanar ones do
    /// not count, nor do ones that only have a point of their edges in common.
    ///
    /// The pairs are the same as in Python, each once, but not in the same order: here they are
    /// sorted, there the order depends on the tree and on the threads.
    ///
    /// # Panics
    /// When `other` is this tree: Blender then has a rule for shared corners that is not here.
    pub fn overlap(&self, other: &Self) -> Vec<(u32, u32)> {
        assert!(!std::ptr::eq(self, other), "the overlap of a tree with itself is not supported");
        let mut pairs = Vec::new();
        if let (Some(a), Some(b)) = (self.tree.root(), other.tree.root()) {
            self.add_overlaps(a, other, b, &mut pairs);
        }
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }

    fn add_overlaps(&self, node: u32, other: &Self, other_node: u32, pairs: &mut Vec<(u32, u32)>) {
        if !boxes_meet(self.tree.bounds(node), other.tree.bounds(other_node)) {
            return;
        }
        match (self.tree.node(node), other.tree.node(other_node)) {
            (Node::Branch(branch), _) => {
                for &child in branch.children() {
                    self.add_overlaps(child, other, other_node, pairs);
                }
            }
            (Node::Leaf(_), Node::Branch(branch)) => {
                for &child in branch.children() {
                    self.add_overlaps(node, other, child, pairs);
                }
            }
            (Node::Leaf(a), Node::Leaf(b)) => {
                if triangles_cross(self.corners(a), other.corners(b)) {
                    pairs.push((self.input_index(a), other.input_index(b)));
                }
            }
        }
    }

    fn corners(&self, triangle: u32) -> [V3; 3] {
        self.triangles[triangle as usize].map(|corner| self.points[corner as usize])
    }

    fn input_index(&self, triangle: u32) -> u32 {
        self.polygons.as_ref().map_or(triangle, |polygons| polygons.of_triangle[triangle as usize])
    }

    fn hit(&self, triangle: u32, location: V3, distance: f32) -> Hit {
        let index = self.input_index(triangle);
        let normal = match &self.polygons {
            Some(polygons) => polygons.normals[index as usize],
            None => triangle_normal(self.corners(triangle)),
        };
        Hit { location, normal, index, distance }
    }
}
