//! Which lamps get the lift of the decals (WOR-3725, WOR-3831).
//!
//! The game draws a glow card (a light that blends) after the relief decals, so
//! a relief under it stays under it. Here the decal offset lifts the relief but
//! not the card, so the opaque copy of the hull that a relief draws came out
//! over the card. Such a card gets the full lift too: the two keep their order,
//! and the relief around the glow stays.
//!
//! An opaque light hides the decals under it in the game. A decal that draws its own
//! surface ([`draws_own_surface`]) is opaque here too, so its lift alone would put it
//! over a light that lies less than the lift above it: such a light goes up as well
//! (WOR-3831). Relief is no reason to lift an opaque light: over a light it takes no
//! host (`decal_paint`) and only multiplies.
//!
//! - [`lifted_lamps`]: the faces of those lights. A card (a connected sheet) goes
//!   up as a whole, and only where it must: relief of its own object lies under
//!   it, within the lift. One with a solid surface or glass over a good part of it
//!   ([`covered_sheets`]) within the lift keeps its place, or it would come out through that surface; there a
//!   relief takes no host (`decal_paint`). A card with relief above it was moved
//!   over that relief before (`lamp_raise`), where there is room.

use std::collections::{HashMap, HashSet};

use glam::DAffine3;

use super::decal_host::face_values;
use super::decal_host_polygon::{add, cross, dot, length, newell_normal, scale, sub, Vec3};
use super::decal_paint::{grid_weights, is_light, placed_corners};
use super::decal_sheets::{gap_range, sheets, DecalFace, MIN_FACING, TOUCH_GAP};
use super::nearest_triangle::TriangleTree;
use super::LARGE_HULL_DECAL_LIFT;
use crate::mtl::{MtlFile, SubMaterial};
use crate::shader_graph::relief_decal::{draws_own_surface, is_relief_multiply};
use crate::types::Mesh;

/// The submaterial index a lifted lamp has among the decal sheets: past every
/// decal, because the game draws it after them.
pub(super) const LAMP_SHEET: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
pub(super) enum Layer {
    /// A light that blends.
    Lamp,
    /// An opaque light. It covers a lamp that blends, as a [`Layer::Cover`] does.
    SolidLamp,
    Relief,
    /// A decal with its own opaque surface.
    Mark,
    /// Any other surface that is drawn and is no decal.
    Cover,
    Other,
}

pub(super) fn layer(sub: &SubMaterial) -> Layer {
    if is_relief_multiply(sub) {
        Layer::Relief
    } else if draws_own_surface(sub) && !sub.should_hide() {
        Layer::Mark
    } else if sub.is_decal() || sub.should_hide() {
        Layer::Other
    } else if is_light(sub) {
        if sub.draws_blended() { Layer::Lamp } else { Layer::SolidLamp }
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

/// Whether each face of `mesh` is a lamp that the decal offset lifts. `nodes`: the
/// object of each face; `places`: the place of each object in the asset, `None` for one
/// space. Relief, and a cover of a lamp that blends, count only in the object of the
/// lamp. A mark with its own surface, and a cover of an opaque lamp, count in each.
pub(super) fn lifted_lamps(
    mesh: &Mesh,
    materials: &Option<MtlFile>,
    nodes: &[u16],
    places: Option<&[Option<DAffine3>]>,
) -> Vec<bool> {
    let layers = face_values(mesh, materials, Layer::Other, layer);
    let mut lifted = vec![false; layers.len()];
    let has = |wanted: Layer| layers.contains(&wanted);
    // What a lamp of this layer goes up with.
    let goes_with = |lamp: Layer, under: Layer| under == Layer::Mark || lamp == Layer::Lamp && under == Layer::Relief;
    if ![Layer::Lamp, Layer::SolidLamp].iter().any(|&lamp| has(lamp) && [Layer::Relief, Layer::Mark].iter().any(|&under| has(under) && goes_with(lamp, under))) {
        return lifted;
    }
    // The faces of some layers that have a place, with their corners in the asset.
    let placed = |wanted: &[Layer]| {
        (0..layers.len())
            .filter(|&face| wanted.contains(&layers[face]))
            .filter_map(|face| Some((face, placed_corners(mesh, face, nodes[face], places)?)))
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let (lamp_faces, triangles) = placed(&[Layer::Lamp, Layer::SolidLamp]);
    let lamps = lamp_faces
        .iter()
        .map(|&face| DecalFace { face, material: LAMP_SHEET - usize::from(layers[face] == Layer::SolidLamp), node: nodes[face], plain: false })
        .collect::<Vec<_>>();
    let sheet_of = sheets(&lamps, &triangles);
    let (unders, under_triangles) = placed(&[Layer::Relief, Layer::Mark]);
    let tree = TriangleTree::new(under_triangles.clone());

    let mut over_decal = HashSet::new();
    for ((lamp, triangle), &sheet) in lamps.iter().zip(&triangles).zip(&sheet_of) {
        let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
            [0, 1, 2].map(|axis| pick(pick(triangle[0][axis], triangle[1][axis]), triangle[2][axis]) + margin)
        };
        for index in tree.overlapping(edge(f64::min, -LARGE_HULL_DECAL_LIFT), edge(f64::max, LARGE_HULL_DECAL_LIFT)) {
            let under = unders[index];
            // The largest height of the decal over the lamp.
            if goes_with(layers[lamp.face], layers[under])
                && (nodes[under] == lamp.node || layers[under] == Layer::Mark)
                && gap_range(triangle, &under_triangles[index], MIN_FACING)
                    .is_some_and(|(_, high)| high <= TOUCH_GAP && high > -LARGE_HULL_DECAL_LIFT)
            {
                over_decal.insert(sheet);
            }
        }
    }
    if over_decal.is_empty() {
        return lifted;
    }
    let (cover_faces, covers) = placed(&[Layer::Cover, Layer::SolidLamp]);
    let covered = covered_sheets(
        triangles.iter().copied().zip(sheet_of.iter().copied()),
        &TriangleTree::new(covers.clone()),
        &covers,
        |_| LARGE_HULL_DECAL_LIFT,
        MIN_FACING,
        |lamp, cover| {
            let (lamp, cover) = (lamps[lamp].face, cover_faces[cover]);
            match layers[lamp] {
                Layer::SolidLamp => layers[cover] == Layer::Cover,
                _ => nodes[cover] == nodes[lamp],
            }
        },
    );
    for (lamp, sheet) in lamps.iter().zip(&sheet_of) {
        lifted[lamp.face] = over_decal.contains(sheet) && !covered.contains(sheet);
    }
    lifted
}
