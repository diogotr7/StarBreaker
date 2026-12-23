//! What lies under and just over a POM decal face, for the decal host split
//! (`decal_host`).
//!
//! - [`host_under`]: the host triangle a decal part takes; [`surface_at`]: the
//!   host surface at one point.
//! - [`is_relief_only`], [`is_colour_decal`]: the two decal kinds of WOR-3323
//!   (`decal_paint`).

use super::decal_host_polygon::{cross, dot, length, scale, sub, Vec3};
use super::nearest_triangle::{closest_point_on_triangle, TriangleTree};
use super::MIN_DECAL_OFFSET_STRENGTH;
use crate::mtl::{ShaderFamily, SubMaterial, TextureSemanticRole};

/// True for a `MeshDecal` POM that carries only relief: the add-on's
/// `_mesh_decal_pom_is_control_only`, the decals with a multiply overlay to
/// fall back on. An Illum relief decal takes no host clone in the add-on.
pub(super) fn is_relief_only(sub: &SubMaterial) -> bool {
    let mask = sub.decoded_string_gen_mask();
    sub.shader_family() == ShaderFamily::MeshDecal
        && mask.has_parallax_occlusion_mapping
        && !mask.has_decal
        && !mask.has_stencil_map
        && !mask.tokens.iter().any(|token| token.eq_ignore_ascii_case("DECAL_OPACITY_MAP"))
        && !sub.semantic_texture_slots().iter().any(|texture| {
            matches!(
                texture.role,
                TextureSemanticRole::DecalSheet
                    | TextureSemanticRole::Opacity
                    | TextureSemanticRole::Stencil
                    | TextureSemanticRole::TintPaletteDecal
                    | TextureSemanticRole::RenderToTexture
            ) || ["TexSlot5", "TexSlot6", "TexSlot7", "TexSlot8"].iter().any(|slot| texture.slot.eq_ignore_ascii_case(slot))
        })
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
pub(super) fn surface_at(tree: &TriangleTree, triangles: &[[Vec3; 3]], point: Vec3, normal: Vec3, reach: f64) -> Option<(f64, usize)> {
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
pub(super) fn host_under(
    tree: &TriangleTree,
    triangles: &[[Vec3; 3]],
    centre: Vec3,
    normal: Vec3,
    reach: f64,
) -> Option<usize> {
    surface_at(tree, triangles, centre, normal, reach).map(|(_, index)| index).or_else(|| {
        tree.nearest(centre).filter(|&index| {
            let [a, b, c] = triangles[index];
            length(sub(closest_point_on_triangle(centre, a, b, c), centre)) <= reach
        })
    })
}
