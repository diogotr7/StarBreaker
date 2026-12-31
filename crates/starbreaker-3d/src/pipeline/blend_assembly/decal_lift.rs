//! How far the decal offset modifier lifts the decals of each object in `scene.blend`: [`DecalLifts`].
//!
//! The hull of a vehicle has one lift, by its length ([`hull_decal_lift`]). All else has 1 mm. An object of a
//! character has less: 1 mm is a visible step on a magazine. The add-on puts the same limit on each item that it
//! links (`limit_template_decal_offset` in `runtime/decal_offset.py`, WOR-2310), so an item has the same lift in a
//! fresh export and after an outfit change (WOR-4073).

use std::collections::HashMap;

use super::{LinkedMeshInstance, LinkedMeshRef, LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};

/// Clears the paint over the print of the Razor, up to 1.48 mm (WOR-3691).
pub(super) const SMALL_HULL_DECAL_LIFT: f64 = 0.002;
/// A vehicle shorter than this (metres) gets the small lift: on a bike 5 mm is
/// up to 21 px of a 4K picture, and its decals float beside the hull.
const SMALL_HULL_MAX_LENGTH: f32 = 16.0;
/// The limits of an object of a character (metres), as `DECAL_OFFSET_TEMPLATE_CAP` and
/// `limit_template_decal_offset` in the add-on: this part of its thinnest side, between these two.
const ITEM_LIFT_PER_THICKNESS: f64 = 0.005;
const ITEM_LIFT_RANGE: (f64, f64) = (0.00001, 0.0005);

/// The decal lift for the hull of a vehicle of this length. An unknown length
/// (no vehicle, or no authored box) keeps the large lift, which hides no decal.
pub(super) fn hull_decal_lift(vehicle_length: Option<f32>) -> f64 {
    match vehicle_length {
        Some(length) if length < SMALL_HULL_MAX_LENGTH => SMALL_HULL_DECAL_LIFT,
        _ => LARGE_HULL_DECAL_LIFT,
    }
}

/// Whether a material file (or its sidecar) is one of the outside of a ship: under `/ships/`, with no `_int_`.
pub(super) fn is_hull_material(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("/ships/") && !lower.contains("_int_")
}

/// The most that the decals of an object of a character go up. `size`: the box of its mesh.
pub(super) fn item_lift_limit(size: [f32; 3], scale: [f32; 3]) -> f64 {
    // As `Object.dimensions` of Blender. A flat side does not count.
    let sides = size.iter().zip(scale).map(|(side, scale)| side * scale.abs());
    let thinnest = sides.filter(|side| *side > 0.0).min_by(f32::total_cmp);
    let (least, most) = ITEM_LIFT_RANGE;
    thinnest.map_or(most, |side| (f64::from(side) * ITEM_LIFT_PER_THICKNESS).clamp(least, most))
}

/// The decal lift of each object of a package.
pub(super) struct DecalLifts {
    hull: f64,
    /// The largest lift of an object, by its mesh asset in lower case and its name there. Empty: no character.
    limits: HashMap<(String, String), f64>,
}

impl DecalLifts {
    /// A ship, a room or an item on its own.
    pub(super) fn of_hull(hull: f64) -> Self {
        Self { hull, limits: HashMap::new() }
    }

    /// A character with these objects.
    pub(super) fn of_character(refs_by_asset: &HashMap<String, Vec<LinkedMeshRef>>) -> Self {
        let limit = |mesh_ref: &LinkedMeshRef| item_lift_limit(mesh_ref.size, mesh_ref.object_scale);
        let limits = refs_by_asset.iter().flat_map(|(asset, refs)| {
            refs.iter().map(move |mesh_ref| ((asset.to_ascii_lowercase(), mesh_ref.object_name.clone()), limit(mesh_ref)))
        });
        Self { hull: LARGE_HULL_DECAL_LIFT, limits: limits.collect() }
    }

    /// The strength of the modifier on this object (metres): the lift of the hull for the outside of a ship (a
    /// material file under `/ships/` with no `_int_`), else 1 mm, and no more than the limit of the object.
    pub(super) fn strength(&self, instance: &LinkedMeshInstance) -> f64 {
        let is_hull = !instance.is_interior && instance.material_sidecar.as_deref().is_some_and(is_hull_material);
        let lift = if is_hull { self.hull } else { MIN_DECAL_OFFSET_STRENGTH };
        let limit = self.limits.get(&(instance.mesh_asset.to_ascii_lowercase(), instance.source_object_name.clone()));
        limit.map_or(lift, |limit| lift.min(*limit))
    }
}
