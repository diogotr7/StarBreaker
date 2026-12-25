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
//!   it, within the lift. One with a solid surface or glass over it within the
//!   lift keeps its place, or it would come out through that surface; there a
//!   relief takes no host (`decal_paint`). A card with relief above it was moved
//!   over that relief before (`lamp_raise`), where there is room.

use std::collections::HashSet;

use super::decal_host::face_values;
use super::decal_paint::is_light;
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
    let others = faces_of(&[Layer::Relief, Layer::Cover]);
    let other_triangles = others.iter().map(|&face| corners(mesh, face)).collect::<Vec<_>>();
    let tree = TriangleTree::new(other_triangles.clone());

    let (mut over_relief, mut covered) = (HashSet::new(), HashSet::new());
    for ((lamp, triangle), &sheet) in lamps.iter().zip(&triangles).zip(&sheet_of) {
        let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
            [0, 1, 2].map(|axis| pick(pick(triangle[0][axis], triangle[1][axis]), triangle[2][axis]) + margin)
        };
        for index in tree.overlapping(edge(f64::min, -LARGE_HULL_DECAL_LIFT), edge(f64::max, LARGE_HULL_DECAL_LIFT)) {
            let face = others[index];
            if nodes[face] != lamp.node {
                continue;
            }
            // The heights of the other surface over the lamp.
            let Some((low, high)) = gap_range(triangle, &other_triangles[index], MIN_FACING) else {
                continue;
            };
            if layers[face] == Layer::Relief {
                if high <= TOUCH_GAP && high > -LARGE_HULL_DECAL_LIFT {
                    over_relief.insert(sheet);
                }
            } else if high > TOUCH_GAP && low < LARGE_HULL_DECAL_LIFT {
                covered.insert(sheet);
            }
        }
    }
    for (lamp, sheet) in lamps.iter().zip(&sheet_of) {
        lifted[lamp.face] = over_relief.contains(sheet) && !covered.contains(sheet);
    }
    lifted
}
