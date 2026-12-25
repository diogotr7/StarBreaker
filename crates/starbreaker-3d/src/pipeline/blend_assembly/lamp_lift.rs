//! Which lamps that blend get the lift of the decals (WOR-3725).
//!
//! The game draws a glow card (a light that blends) after the relief decals, so
//! a relief under it stays under it. Here the decal offset lifts the relief but
//! not the card, so the opaque copy of the hull that a relief draws came out
//! over the card. Such a card gets the full lift too: the two keep their order,
//! and the relief around the glow stays.
//!
//! - [`lifted_lamps`]: the faces of those cards. A card (a connected sheet) goes
//!   up as a whole, and only where it must: relief of its own object lies under
//!   it, within the lift. One with a solid surface or glass over a good part of it
//!   ([`covered_sheets`]) within the lift keeps its place, or it would come out through that surface; there a
//!   relief takes no host (`decal_paint`). A card with relief above it was moved
//!   over that relief before (`lamp_raise`), where there is room.

use std::collections::{HashMap, HashSet};

use super::decal_host::face_values;
use super::decal_host_polygon::{add, cross, dot, length, newell_normal, scale, sub, Vec3};
use super::decal_paint::{grid_weights, is_light};
use super::decal_sheets::{corners, gap_range, sheets, DecalFace, MIN_FACING, TOUCH_GAP};
use super::nearest_triangle::TriangleTree;
use super::LARGE_HULL_DECAL_LIFT;
use crate::mtl::{MtlFile, SubMaterial};
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::types::Mesh;

/// The submaterial index a lifted lamp has among the decal sheets: past every
/// decal, because the game draws it after them.
pub(super) const LAMP_SHEET: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Layer {
    Lamp,
    Relief,
    /// Any other surface that is drawn and is no decal.
    Cover,
    Other,
}

pub(super) fn layer(sub: &SubMaterial) -> Layer {
    if is_relief_multiply(sub) {
        Layer::Relief
    } else if sub.is_decal() || sub.should_hide() {
        Layer::Other
    } else if is_light(sub) && sub.draws_blended() {
        Layer::Lamp
    } else {
        Layer::Cover
    }
}

/// A card is covered from this share of its area. A corner of a flat card can dip
/// into a curved hull, and is no reason to leave the card. Measured on 22 ships: at
/// most 0.17 on the lamps of the Hyun and the Syulen, 0.40 or more under a real
/// cover (the strobes of the Aurora, the debris of the Pulse).
const MIN_COVERED_SHARE: f64 = 0.25;

/// The sheets with one of `covers` (in `tree`) over them, up to `clear(sheet)`
/// metres above, on at least [`MIN_COVERED_SHARE`] of their area. `lamps`: each
/// triangle with its sheet. `counts(lamp, cover)`: whether the cover counts for it;
/// one whose normal has a cosine to that of the lamp of `min_facing` or less does not.
pub(super) fn covered_sheets(
    lamps: impl Iterator<Item = ([Vec3; 3], usize)>,
    tree: &TriangleTree,
    covers: &[[Vec3; 3]],
    clear: impl Fn(usize) -> f64,
    min_facing: f64,
    counts: impl Fn(usize, usize) -> bool,
) -> HashSet<usize> {
    let mut areas: HashMap<usize, (f64, f64)> = HashMap::new();
    for (lamp, (triangle, sheet)) in lamps.enumerate() {
        let normal = newell_normal(&triangle);
        let over = |weights: [f64; 3]| {
            let point = (0..3).fold(scale(normal, TOUCH_GAP), |sum, k| add(sum, scale(triangle[k], weights[k])));
            tree.ray_hit(point, normal, clear(sheet), |index| {
                counts(lamp, index) && dot(normal, newell_normal(&covers[index])) > min_facing
            })
            .is_some()
        };
        let (samples, hits) = grid_weights().fold((0u32, 0u32), |(n, hits), weights| (n + 1, hits + u32::from(over(weights))));
        let area = length(cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0])));
        let sums = areas.entry(sheet).or_insert((0.0, 0.0));
        *sums = (sums.0 + area * f64::from(hits) / f64::from(samples), sums.1 + area);
    }
    areas.into_iter().filter(|(_, (covered, all))| *covered >= MIN_COVERED_SHARE * all).map(|(sheet, _)| sheet).collect()
}

/// Whether each face of `mesh` is a lamp that the decal offset lifts. `nodes`:
/// the object of each face; only faces of one object count for each other.
pub(super) fn lifted_lamps(mesh: &Mesh, materials: &Option<MtlFile>, nodes: &[u16]) -> Vec<bool> {
    let layers = face_values(mesh, materials, Layer::Other, layer);
    let mut lifted = vec![false; layers.len()];
    if !layers.contains(&Layer::Lamp) || !layers.contains(&Layer::Relief) {
        return lifted;
    }
    let faces_of = |wanted: &[Layer]| (0..layers.len()).filter(|&face| wanted.contains(&layers[face])).collect::<Vec<_>>();
    let lamps = faces_of(&[Layer::Lamp])
        .into_iter()
        .map(|face| DecalFace { face, material: LAMP_SHEET, node: nodes[face], plain: false })
        .collect::<Vec<_>>();
    let triangles = lamps.iter().map(|lamp| corners(mesh, lamp.face)).collect::<Vec<_>>();
    let sheet_of = sheets(&lamps, &triangles);
    let reliefs = faces_of(&[Layer::Relief]);
    let relief_triangles = reliefs.iter().map(|&face| corners(mesh, face)).collect::<Vec<_>>();
    let tree = TriangleTree::new(relief_triangles.clone());

    let mut over_relief = HashSet::new();
    for ((lamp, triangle), &sheet) in lamps.iter().zip(&triangles).zip(&sheet_of) {
        let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
            [0, 1, 2].map(|axis| pick(pick(triangle[0][axis], triangle[1][axis]), triangle[2][axis]) + margin)
        };
        for index in tree.overlapping(edge(f64::min, -LARGE_HULL_DECAL_LIFT), edge(f64::max, LARGE_HULL_DECAL_LIFT)) {
            // The largest height of the relief over the lamp.
            let relief = &relief_triangles[index];
            if nodes[reliefs[index]] == lamp.node
                && gap_range(triangle, relief, MIN_FACING).is_some_and(|(_, high)| high <= TOUCH_GAP && high > -LARGE_HULL_DECAL_LIFT)
            {
                over_relief.insert(sheet);
            }
        }
    }
    if over_relief.is_empty() {
        return lifted;
    }
    let cover_faces = faces_of(&[Layer::Cover]);
    let covers = cover_faces.iter().map(|&face| corners(mesh, face)).collect::<Vec<_>>();
    let covered = covered_sheets(
        triangles.iter().copied().zip(sheet_of.iter().copied()),
        &TriangleTree::new(covers.clone()),
        &covers,
        |_| LARGE_HULL_DECAL_LIFT,
        MIN_FACING,
        |lamp, cover| nodes[cover_faces[cover]] == lamps[lamp].node,
    );
    for (lamp, sheet) in lamps.iter().zip(&sheet_of) {
        lifted[lamp.face] = over_relief.contains(sheet) && !covered.contains(sheet);
    }
    lifted
}
