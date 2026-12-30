//! Where the corners of a decal mesh go when it lies above the surface (`shared_lifts`): faces that share an
//! edge stay together, so the lifted mesh has no gap that shows the bare surface (WOR-4391). Where that
//! cannot be, the sharpest edges open.
//!
//! Each face alone would move along its own normal. Two faces then come apart at the edge between them, more with
//! each step of height. So a point that they share goes to one place instead: the nearest one that is at least one
//! lift above the planes of all its faces ([`common_place`]). At an edge, and at the corner of a box, that is where
//! the lifted planes meet.
//!
//! The place is in units of the lift. So the meshes of all the projectors of an object have the same shape at other
//! heights, and a higher one is above a lower one at each point.

use std::collections::HashMap;
use std::ops::Range;

use crate::relief_hosts::arithmetic::{M3, P3, V3, np_cross, np_dot, np_inverse, np_norm, np_sub, row_times, wide};

/// The most that a shared point moves, in lifts. The planes of a sharp edge meet far out: the point stays nearer, and
/// the faces lie lower there.
const FARTHEST: f64 = 2.0;
/// The least height of a face at a shared point, in lifts. Faces that would lie lower do not all stay together: two of
/// them turn away from each other by more than 151 degrees, as the two sides of a sheet do, or they look all ways, as
/// the sides of a needle do at its tip.
const LOWEST: f64 = 0.5;

/// For each corner of the mesh, how far it moves for a lift of one metre in the world, in the space of the object.
/// Zero for the corners of faces not in `used`, and for faces with no area.
/// `own`: the positions of the vertices before the modifiers of the object, which say what is one point: a modifier can
/// open the object at an edge. `positions`: after them. `axes`: the rotation and scale of the object, by rows.
pub(super) fn shared_lifts(own: &[V3], positions: &[V3], corner_verts: &[u32], face_offsets: &[i32], used: &[usize], axes: &M3) -> Vec<P3> {
    let inverse = np_inverse(axes);
    let ranges = || used.iter().map(|&face| face_offsets[face] as usize..face_offsets[face + 1] as usize);
    // Vertices are split where the normals or the UVs change, so the place says what is one point. `+ 0.0`: one zero.
    let point = |corner: usize| own[corner_verts[corner] as usize].map(|c| (c + 0.0).to_bits());
    let next = |face: &Range<usize>, corner: usize| if corner + 1 == face.end { face.start } else { corner + 1 };

    let mut normals: Vec<Option<P3>> = vec![None; corner_verts.len()];
    // An edge from one point to another -> its first corner and the next one, for each face that has it.
    let mut edges: HashMap<[[u32; 3]; 2], Vec<[usize; 2]>> = HashMap::new();
    for face in ranges() {
        let points: Vec<P3> = face.clone().map(|corner| wide(positions[corner_verts[corner] as usize])).collect();
        normals[face.clone()].fill(world_normal(&points, &inverse));
        for corner in face.clone() {
            let ends = [corner, next(&face, corner)];
            edges.entry(ends.map(point)).or_default().push(ends);
        }
    }

    // How much two faces turn away from each other at an edge -> a corner of each that is at the same point.
    let mut neighbours: Vec<(f64, usize, usize)> = Vec::new();
    for (&[from, to], sides) in &edges {
        // The neighbour goes the other way along the edge. The back of a sheet has the same points, but its faces are
        // the neighbours of each other.
        for (&[a, b], &[c, d]) in sides.iter().flat_map(|side| edges.get(&[to, from]).into_iter().flatten().map(move |other| (side, other))) {
            // `a < c`: each pair comes up twice, once from each side.
            if from != to && a < c {
                // A face with no area goes with its neighbours, after the others.
                let turn = normals[a].zip(normals[c]).map_or(1.0, |(first, second)| -np_dot(first, second));
                neighbours.extend([(turn, a, d), (turn, b, c)]);
            }
        }
    }
    // The faces that turn least first: where not all the faces at a point can stay together, the sharpest edges open.
    neighbours.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    let mut groups = Groups { parents: (0..corner_verts.len()).collect(), normals: normals.iter().map(|normal| normal.iter().copied().collect()).collect() };
    for (_, a, b) in neighbours {
        groups.join(a, b);
    }
    let places: Vec<Option<P3>> = groups.normals.iter().map(|normals| if normals.is_empty() { None } else { common_place(normals) }).collect();

    let mut lifts = vec![[0.0; 3]; corner_verts.len()];
    for corner in ranges().flatten() {
        if let Some(place) = places[groups.root(corner)] {
            lifts[corner] = inverse.map(|row| np_dot(place, row));
        }
    }
    lifts
}

/// The unit normal in the world. `None` for a face with no area: its normal is only the rounding of its points.
fn world_normal(points: &[P3], inverse: &M3) -> Option<P3> {
    let sides = || (0..points.len()).map(|i| np_sub(points[(i + 1) % points.len()], points[i]));
    // Newell's normal, from the first point: twice the area.
    let normal = (1..points.len() - 1).fold([0.0; 3], |sum: P3, i| {
        let part = np_cross(np_sub(points[i], points[0]), np_sub(points[i + 1], points[0]));
        std::array::from_fn(|axis| sum[axis] + part[axis])
    });
    let largest = points.iter().flatten().fold(0.0f64, |most, c| most.max(c.abs()));
    let rounding = largest * f64::from(f32::EPSILON) * sides().map(np_norm).sum::<f64>();
    if np_norm(normal) <= rounding {
        return None;
    }
    let normal = row_times(normal, inverse);
    let length = np_norm(normal);
    (length > 0.0).then(|| normal.map(|c| c / length))
}

/// The nearest place at least 1 above each of the planes with these unit normals, but not farther than [`FARTHEST`].
/// `None` when it would be lower than [`LOWEST`] above one of them.
fn common_place(normals: &[P3]) -> Option<P3> {
    // That place is in the direction of the point of the hull of the normals that is nearest to zero. The distance
    // of that point is the height above the lowest planes for each unit of the way.
    let nearest = nearest_of_hull(normals);
    let height = np_norm(nearest);
    (height * FARTHEST >= LOWEST).then(|| nearest.map(|c| c / height * (1.0 / height).min(FARTHEST)))
}

/// The point nearest to zero in the hull of the points. Zero when zero is in it.
fn nearest_of_hull(points: &[P3]) -> P3 {
    const ROUNDING: f64 = 1e-9;
    let mut corners = vec![points[0]];
    let mut nearest = points[0];
    loop {
        let next = *points.iter().min_by(|a, b| np_dot(**a, nearest).total_cmp(&np_dot(**b, nearest))).expect("a point");
        if np_dot(next, nearest) >= np_dot(nearest, nearest) - ROUNDING {
            return nearest;
        }
        corners.push(next);
        let (closer, of) = nearest_of_few(&corners);
        if np_norm(closer) >= np_norm(nearest) {
            // With zero inside, the hull goes on beyond the plane through zero. If it does not, the step is only too
            // small for the numbers: the normals of a regular tip lie almost on one circle.
            return if np_dot(next, nearest) > 0.0 { nearest } else { [0.0; 3] };
        }
        (nearest, corners) = (closer, of);
    }
}

/// The point nearest to zero on the corners, sides and triangles between at most 4 points, and the points that it is
/// between.
fn nearest_of_few(points: &[P3]) -> (P3, Vec<P3>) {
    let mut best = (points[0], vec![points[0]]);
    let mut take = |place: P3, of: &[P3]| {
        if np_norm(place) < np_norm(best.0) {
            best = (place, of.to_vec());
        }
    };
    for (i, &a) in points.iter().enumerate() {
        take(a, &[a]);
        for (k, &b) in points.iter().enumerate().skip(i + 1) {
            let side = np_sub(b, a);
            let part = -np_dot(a, side) / np_dot(side, side);
            if part > 0.0 && part < 1.0 {
                take(std::array::from_fn(|axis| a[axis] + part * side[axis]), &[a, b]);
            }
            for &c in &points[k + 1..] {
                let normal = np_cross(side, np_sub(c, a));
                let place = normal.map(|n| n * np_dot(a, normal) / np_dot(normal, normal));
                let is_inside = [[a, b], [b, c], [c, a]].iter().all(|&[from, to]| np_dot(np_cross(np_sub(to, from), np_sub(place, from)), normal) > 0.0);
                if is_inside {
                    take(place, &[a, b, c]);
                }
            }
        }
    }
    best
}

/// The corners that stay together.
struct Groups {
    /// As a tree: corner -> one before it, or itself.
    parents: Vec<usize>,
    /// At the root of each group: the normals of its faces. They have a [`common_place`].
    normals: Vec<Vec<P3>>,
}

impl Groups {
    fn root(&mut self, mut corner: usize) -> usize {
        while self.parents[corner] != corner {
            self.parents[corner] = self.parents[self.parents[corner]];
            corner = self.parents[corner];
        }
        corner
    }

    /// Not when all the faces of the two groups together have no place.
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        let both = [&self.normals[a][..], &self.normals[b][..]].concat();
        if a != b && (both.is_empty() || common_place(&both).is_some()) {
            self.parents[a.max(b)] = a.min(b);
            self.normals[a.max(b)] = Vec::new();
            self.normals[a.min(b)] = both;
        }
    }
}
