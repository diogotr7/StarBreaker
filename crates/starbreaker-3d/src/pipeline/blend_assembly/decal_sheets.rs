//! Decal sheets of different materials that lie in one plane.
//!
//! The game draws the decals of a mesh one after the other over the surface, so
//! two sheets in one plane never hide each other. Cycles traces them as
//! surfaces: where two sheets touch or cross, a ray can lose the visible one
//! behind one that a paint has switched off (WOR-3556).
//!
//! - [`sheet_steps`]: how many steps ([`SHEET_STEP_WEIGHT`]) each decal face
//!   goes below the full lift. A sheet is a connected set of decal faces of one
//!   material and goes down as a whole, so it stays flat. In a pair, the sheet
//!   of the later submaterial stays on top.
//! - [`DecalFace`]: one decal face with its submaterial, node and lift class.

use std::collections::HashMap;

use super::decal_host_polygon::{add, cross, dot, length, newell_normal, plane_basis, scale, sub, Vec3};
use super::nearest_triangle::TriangleTree;
use crate::types::Mesh;

/// Group weight between two sheets of one plane: a tenth of the lift, so
/// 0.1 mm at the smallest lift of a scene instance (1 mm).
pub(super) const SHEET_STEP_WEIGHT: f32 = 0.1;
/// Two sheets lie in one plane when no gap between them is larger (metres).
/// Below the smallest step (0.1 mm), so one step always parts them.
const MAX_PLANE_GAP: f64 = 8e-5;
/// Sheets nearer than this touch (metres); an authored gap above it already
/// parts them, and their order stays as authored.
pub(super) const TOUCH_GAP: f64 = 1e-5;
/// The smallest cosine between the normals of two faces of one plane.
pub(super) const MIN_FACING: f64 = 0.99;
/// Faces overlap when they share more than this part of the smaller face:
/// neighbours that only meet at an edge do not.
const MIN_OVERLAP: f64 = 0.01;

/// A decal face that can lie in one plane with another.
pub(super) struct DecalFace {
    /// Triangle index in the mesh.
    pub face: usize,
    /// Submaterial index: the draw order.
    pub material: usize,
    /// The node whose space the face is in.
    pub node: u16,
    /// Whether it has the small lift of a plain decal. Faces of two lift
    /// classes are already apart.
    pub plain: bool,
}

/// The steps each face goes below its lift, for faces with at least one.
pub(super) fn sheet_steps(mesh: &Mesh, faces: &[DecalFace]) -> HashMap<usize, u32> {
    let triangles: Vec<[Vec3; 3]> = faces.iter().map(|face| corners(mesh, face.face)).collect();
    let sheets = sheets(faces, &triangles);
    // Smallest and largest gap of each pair (lower sheet, upper sheet).
    let mut gaps: HashMap<(usize, usize), (f64, f64)> = HashMap::new();
    let tree = TriangleTree::new(triangles.clone());
    for (a, triangle) in triangles.iter().enumerate() {
        let min = [0, 1, 2].map(|axis| triangle.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min) - MAX_PLANE_GAP);
        let max = [0, 1, 2].map(|axis| triangle.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max) + MAX_PLANE_GAP);
        for b in tree.overlapping(min, max) {
            let (lower, upper) = (&faces[a], &faces[b]);
            if lower.material >= upper.material || lower.node != upper.node || lower.plain != upper.plain {
                continue;
            }
            if let Some((low, high)) = gap_range(triangle, &triangles[b], MIN_FACING).filter(|gap| gap.0 >= -MAX_PLANE_GAP && gap.1 <= MAX_PLANE_GAP) {
                let gap = gaps.entry((sheets[a], sheets[b])).or_insert((low, high));
                *gap = (gap.0.min(low), gap.1.max(high));
            }
        }
    }
    let mut above: HashMap<usize, Vec<usize>> = HashMap::new();
    for ((lower, upper), (low, high)) in gaps {
        if low <= TOUCH_GAP && high >= -TOUCH_GAP {
            above.entry(lower).or_default().push(upper);
        }
    }
    // From the last submaterial down, so every sheet above has its steps.
    let mut lower: Vec<usize> = above.keys().copied().collect();
    lower.sort_unstable_by_key(|&sheet| std::cmp::Reverse((faces[sheet].material, sheet)));
    let mut steps: HashMap<usize, u32> = HashMap::new();
    for sheet in lower {
        let highest = above[&sheet].iter().map(|upper| steps.get(upper).copied().unwrap_or(0)).max();
        steps.insert(sheet, highest.map_or(0, |step| step + 1));
    }
    faces.iter().zip(&sheets).filter_map(|(face, sheet)| Some((face.face, *steps.get(sheet)?))).collect()
}

pub(super) fn corners(mesh: &Mesh, face: usize) -> [Vec3; 3] {
    [0, 1, 2].map(|corner| mesh.positions[mesh.indices[face * 3 + corner] as usize].map(f64::from))
}

/// The sheet of each face, named by one of its faces. Faces of one material and
/// node join where they share a corner position (a UV seam splits the vertex,
/// not the sheet).
pub(super) fn sheets(faces: &[DecalFace], triangles: &[[Vec3; 3]]) -> Vec<usize> {
    fn root(parent: &mut [usize], mut face: usize) -> usize {
        while parent[face] != face {
            parent[face] = parent[parent[face]];
            face = parent[face];
        }
        face
    }
    let mut parent: Vec<usize> = (0..faces.len()).collect();
    let mut at_corner = HashMap::new();
    for (index, (face, triangle)) in faces.iter().zip(triangles).enumerate() {
        for corner in triangle {
            // + 0.0 turns -0.0 into 0.0
            let key = (face.material, face.node, corner.map(|x| (x + 0.0).to_bits()));
            let other = *at_corner.entry(key).or_insert(index);
            let (a, b) = (root(&mut parent, index), root(&mut parent, other));
            parent[a] = b;
        }
    }
    (0..faces.len()).map(|face| root(&mut parent, face)).collect()
}

/// The smallest and largest height of `upper` over `lower`, along the normal of
/// `lower`, where the two triangles overlap. `None` when they do not overlap or
/// the cosine between their normals is not over `min_facing`.
pub(super) fn gap_range(lower: &[Vec3; 3], upper: &[Vec3; 3], min_facing: f64) -> Option<(f64, f64)> {
    let normal = newell_normal(lower);
    if dot(normal, newell_normal(upper)) <= min_facing {
        return None;
    }
    let (u, v) = plane_basis(normal);
    let flat = |p: Vec3| {
        let d = sub(p, lower[0]);
        [dot(d, u), dot(d, v), dot(d, normal)]
    };
    let clip = lower.map(flat);
    // Clip `upper` by the edges of `lower`; the height follows as the third axis.
    let mut polygon = upper.map(flat).to_vec();
    for edge in 0..3 {
        let (from, to) = (clip[edge], clip[(edge + 1) % 3]);
        let inside = |p: Vec3| (to[0] - from[0]) * (p[1] - from[1]) - (to[1] - from[1]) * (p[0] - from[0]);
        let mut kept = Vec::with_capacity(polygon.len() + 1);
        for (index, &p) in polygon.iter().enumerate() {
            let q = polygon[(index + 1) % polygon.len()];
            let (side_p, side_q) = (inside(p), inside(q));
            if side_p >= 0.0 {
                kept.push(p);
            }
            if (side_p > 0.0 && side_q < 0.0) || (side_p < 0.0 && side_q > 0.0) {
                kept.push(add(p, scale(sub(q, p), side_p / (side_p - side_q))));
            }
        }
        polygon = kept;
    }
    let area = |t: &[Vec3; 3]| length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) / 2.0;
    let shared: f64 = (2..polygon.len())
        .map(|i| {
            let (a, b) = (sub(polygon[i - 1], polygon[0]), sub(polygon[i], polygon[0]));
            (a[0] * b[1] - a[1] * b[0]) / 2.0
        })
        .sum();
    if shared <= MIN_OVERLAP * area(lower).min(area(upper)) {
        return None;
    }
    Some(polygon.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| (low.min(p[2]), high.max(p[2]))))
}
