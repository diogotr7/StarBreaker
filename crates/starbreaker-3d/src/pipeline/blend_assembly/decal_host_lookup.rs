//! What lies under and just over a POM decal face, for the decal host split
//! (`decal_host`).
//!
//! - [`host_under`]: the host triangle a decal part takes; [`surface_at`]: the
//!   host surface at one point.
//! - [`is_relief_only`], [`is_colour_decal`]: the two decal kinds of WOR-3323
//!   (`decal_paint`).

use super::decal_host_polygon::{add, cross, dot, length, scale, sub, Vec3};
use super::decal_paint::grid_weights;
use super::nearest_triangle::{closest_point_on_triangle, TriangleTree};
use super::{LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::SubMaterial;
use crate::shader_graph::relief_decal::is_relief_multiply;

/// True for a `MeshDecal` or Illum POM that carries only relief: the decals with
/// a multiply overlay to fall back on. One without parallax takes no host at all,
/// so it is not one of them.
pub(super) fn is_relief_only(sub: &SubMaterial) -> bool {
    is_relief_multiply(sub) && sub.decoded_string_gen_mask().has_parallax_occlusion_mapping
}

/// True for a decal that paints its own colour: any decal without parallax.
pub(super) fn is_colour_decal(sub: &SubMaterial) -> bool {
    sub.is_decal() && !sub.decoded_string_gen_mask().has_parallax_occlusion_mapping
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

/// The host surface a ray from `point` meets, and how far below the point it
/// is (negative: above). The first one down `normal`; or the one above when it
/// is nearer and the decal offset draws the decal over it (the add-on's
/// WOR-3163, WOR-3239); with nothing below, the first one above.
///
/// "Draws over it" uses the largest lift ([`LARGE_HULL_DECAL_LIFT`], WOR-3532):
/// scene objects with other lifts share the mesh file. Where an object has a
/// smaller lift, a surface between the two hides the decal, so its host there
/// does not show.
pub(super) fn surface_at(tree: &TriangleTree, triangles: &[[Vec3; 3]], point: Vec3, normal: Vec3, reach: f64) -> Option<(f64, usize)> {
    surface_within(tree, triangles, point, normal, reach, LARGE_HULL_DECAL_LIFT)
}

/// [`surface_at`] with the decal drawn `lift` over its stored place.
fn surface_within(
    tree: &TriangleTree,
    triangles: &[[Vec3; 3]],
    point: Vec3,
    normal: Vec3,
    reach: f64,
    lift: f64,
) -> Option<(f64, usize)> {
    let below = first_front(tree, triangles, point, normal, scale(normal, -1.0), reach);
    let reach_above = below.map_or(reach, |(depth, _)| depth.min(lift));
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
/// A surface above `centre` by more than the smallest lift can be a narrow part
/// that crosses the face. It is the host only when its `material` is the surface
/// of at least as much of the face (the triangles `part`) as that of the host
/// without it (WOR-3532).
pub(super) fn host_under(
    tree: &TriangleTree,
    triangles: &[[Vec3; 3]],
    centre: Vec3,
    normal: Vec3,
    reach: f64,
    part: &[[Vec3; 3]],
    material: impl Fn(usize) -> i32,
) -> Option<usize> {
    let area_on = |host: usize| {
        let on_host = |point: Vec3| {
            surface_at(tree, triangles, point, normal, reach).is_some_and(|(_, index)| material(index) == material(host))
        };
        let area = |[a, b, c]: &[Vec3; 3]| {
            let hits = grid_weights()
                .filter(|w| on_host(add(add(scale(*a, w[0]), scale(*b, w[1])), scale(*c, w[2]))))
                .count();
            length(cross(sub(*b, *a), sub(*c, *a))) * hits as f64
        };
        part.iter().map(area).sum::<f64>()
    };
    let hit = |lift: f64| surface_within(tree, triangles, centre, normal, reach, lift).map(|(_, index)| index);
    let (near, far) = (hit(MIN_DECAL_OFFSET_STRENGTH), hit(LARGE_HULL_DECAL_LIFT));
    let host = match (near, far) {
        (Some(near), Some(far)) if material(near) != material(far) && area_on(near) > area_on(far) => Some(near),
        _ => far,
    };
    host.or_else(|| {
        tree.nearest(centre).filter(|&index| {
            let [a, b, c] = triangles[index];
            length(sub(closest_point_on_triangle(centre, a, b, c), centre)) <= reach
        })
    })
}
