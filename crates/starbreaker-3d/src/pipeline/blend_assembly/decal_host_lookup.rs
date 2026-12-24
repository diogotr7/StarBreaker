//! What lies under and just over a POM decal face, for the decal host split
//! (`decal_host`).
//!
//! - [`host_under`]: the host triangle a decal part takes; [`surface_at`]: the
//!   host surface at one point.
//! - [`is_colour_decal`]: the decals that can be painted markings (`decal_paint`,
//!   WOR-3323); the relief decals over them are those of `is_relief_multiply`.

use std::collections::BTreeMap;

use super::decal_host_polygon::{add, cross, dot, length, scale, sub, Vec3};
use super::decal_paint::grid_weights;
use super::nearest_triangle::{closest_point_on_triangle, TriangleTree};
use super::{LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::SubMaterial;
use crate::shader_graph::relief_decal::is_relief_multiply;

/// True for a decal that paints its own colour: any decal without parallax that
/// is not a relief decal (WOR-3538).
pub(super) fn is_colour_decal(sub: &SubMaterial) -> bool {
    sub.is_decal() && !sub.decoded_string_gen_mask().has_parallax_occlusion_mapping && !is_relief_multiply(sub)
}

/// The first triangle along `direction` within `reach` that faces `normal`,
/// and its distance. One that faces away is the back of a surface, which the
/// decal cannot blend over: the ray goes on through it (WOR-2659).
fn first_front(
    tree: &TriangleTree,
    triangles: &[[Vec3; 3]],
    point: Vec3,
    normal: Vec3,
    direction: Vec3,
    reach: f64,
) -> Option<(f64, usize)> {
    tree.ray_hit(point, direction, reach, |index| {
        let [a, b, c] = triangles[index];
        dot(cross(sub(b, a), sub(c, a)), normal) > 0.0
    })
}

/// The host surface that shows at `point`, and how far below the point it is
/// (negative: above). The top one that the decal offset draws the decal over (the
/// add-on's WOR-3163, WOR-3239): an opaque copy of a surface under that one hides
/// it (WOR-3636). Else the first one down `normal`; with nothing below, the first
/// one above.
///
/// "Draws over it" uses the largest lift ([`LARGE_HULL_DECAL_LIFT`], WOR-3532):
/// scene objects with other lifts share the mesh file. Where an object has a
/// smaller lift, a surface between the two hides the decal, so its host there
/// does not show.
pub(super) fn surface_at(tree: &TriangleTree, triangles: &[[Vec3; 3]], point: Vec3, normal: Vec3, reach: f64) -> Option<(f64, usize)> {
    let lift = LARGE_HULL_DECAL_LIFT;
    first_front(tree, triangles, add(point, scale(normal, lift)), normal, scale(normal, -1.0), lift + reach)
        .map(|(depth, index)| (depth - lift, index))
        .or_else(|| first_front(tree, triangles, point, normal, normal, reach).map(|(height, index)| (-height, index)))
}

/// As [`surface_at`], but the surface nearest `point`, and above it only within
/// the smallest lift: the one the decal was made for.
fn nearest_surface(tree: &TriangleTree, triangles: &[[Vec3; 3]], point: Vec3, normal: Vec3, reach: f64) -> Option<(f64, usize)> {
    let below = first_front(tree, triangles, point, normal, scale(normal, -1.0), reach);
    let reach_above = below.map_or(reach, |(depth, _)| depth.min(MIN_DECAL_OFFSET_STRENGTH));
    first_front(tree, triangles, point, normal, normal, reach_above)
        .filter(|&(height, _)| below.is_none_or(|(depth, _)| height < depth))
        .map(|(height, index)| (-height, index))
        .or(below)
}

/// The host triangle of a decal face (the add-on's `_first_host`, WOR-2488):
/// the surface at `centre` (see [`surface_at`]), no further than `reach` (the
/// face's own size, as the border cut). A face that no ray meets takes the
/// triangle nearest `centre`, no further than `reach` either: a farther one is
/// another part of the ship (WOR-3172).
///
/// That surface can be a narrow part that crosses the face over the one the decal
/// was made for ([`nearest_surface`]). It is the host only when its `material` is
/// the surface of at least as much of the face (the triangles `part`) as that of
/// the nearest one (WOR-3532).
///
/// A host farther below `centre` than the largest lift is not under the decal
/// there: the paint can curve away over the centre, or leave a gap. Then the host
/// is the surface of the largest share of the face, at the point nearest `centre`.
/// Only points where that surface is within the lift count: a surface the decal
/// does not lie on, such as a part of the frame, does not replace it (WOR-3553).
pub(super) fn host_under(
    tree: &TriangleTree,
    triangles: &[[Vec3; 3]],
    centre: Vec3,
    normal: Vec3,
    reach: f64,
    part: &[[Vec3; 3]],
    material: impl Fn(usize) -> i32,
) -> Option<usize> {
    // Per host material: its share of the face, and its triangle at the point nearest
    // `centre`, from the points where the surface is no more than `limit` from the face.
    let shares = |limit: f64| {
        let mut shares: BTreeMap<i32, (f64, f64, usize)> = BTreeMap::new();
        for &[a, b, c] in part {
            let area = length(cross(sub(b, a), sub(c, a)));
            for w in grid_weights() {
                let point = add(add(scale(a, w[0]), scale(b, w[1])), scale(c, w[2]));
                let hit = surface_at(tree, triangles, point, normal, reach);
                let Some((_, index)) = hit.filter(|(depth, _)| depth.abs() <= limit) else { continue };
                let distance = length(sub(point, centre));
                let share = shares.entry(material(index)).or_insert((0.0, distance, index));
                share.0 += area;
                if distance < share.1 {
                    (share.1, share.2) = (distance, index);
                }
            }
        }
        shares
    };
    let (near, far) =
        (nearest_surface(tree, triangles, centre, normal, reach), surface_at(tree, triangles, centre, normal, reach));
    let host = match (near, far) {
        (Some(near), Some(far)) if material(near.1) != material(far.1) => {
            let shares = shares(f64::INFINITY);
            let area_on = |host: usize| shares.get(&material(host)).map_or(0.0, |share| share.0);
            Some(if area_on(near.1) > area_on(far.1) { near } else { far })
        }
        _ => far,
    };
    let host = host.map(|(depth, index)| {
        if depth <= LARGE_HULL_DECAL_LIFT {
            return index;
        }
        let own = shares(f64::INFINITY).get(&material(index)).map_or(0.0, |share| share.0);
        shares(LARGE_HULL_DECAL_LIFT).values().filter(|share| share.0 > own).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(index, |share| share.2)
    });
    host.or_else(|| {
        tree.nearest(centre).filter(|&index| {
            let [a, b, c] = triangles[index];
            length(sub(closest_point_on_triangle(centre, a, b, c), centre)) <= reach
        })
    })
}
