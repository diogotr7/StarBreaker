//! Radar plane collectors: read the authored radar spokes
//! ([`collect_radar_spokes`]), each part's vertex colour
//! ([`radar_part_colour`]) and the heading-tape ring with its `Headings`
//! list rotation and entries ([`collect_radar_heading_tape`]) from the compiled
//! IR nodes, for the hologram fetcher. Split out of `engine_02` (line cap).

use super::*;
use crate::compose::ComposeContext;
use crate::ui_ir::UiIrNode;

/// Collect the authored radar spokes (`Circle_Line_*`) from the compiled radar
/// plane: every Primitive node binding the `line_a` material. Geometry +
/// per-spoke colour are read straight from the IR node — `anchor`, authored
/// `sizing` width/height (Percent), `orientation.z`, and the resolved
/// `background` fill (cardinals `Accent1`, diagonals `Base`; alpha 0.1/0.2).
/// Returns the spoke list plus the brand-resolved spoke material path (the
/// fetcher reads its `Gradient`/`InnerAlpha`/`OuterAlpha`/`Glow` for the soft-glow
/// look). Nothing is invented — an empty list means no spoke nodes were loaded.
pub(crate) fn collect_radar_spokes<'a>(
    nodes: &'a [UiIrNode],
    ctx: &ComposeContext<'_>,
) -> (Vec<crate::pipeline::RadarSpokeInput>, Option<&'a str>) {
    let is_line_a = |n: &UiIrNode| {
        n.primitive_material
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("line_a"))
    };
    let spokes = nodes
        .iter()
        .filter(|n| is_line_a(n))
        .filter_map(|n| {
            let fill = radar_node_fill(n, ctx)?;
            Some(crate::pipeline::RadarSpokeInput {
                anchor: n.anchor,
                length_frac: ir_value_to_px(&n.authored_size[1]),
                width_frac: ir_value_to_px(&n.authored_size[0]),
                rotation_deg: n.rotation_deg.unwrap_or(0.0),
                colour: [fill[0], fill[1], fill[2]],
                alpha: fill[3],
            })
        })
        .collect();
    let material = nodes
        .iter()
        .find_map(|n| n.primitive_material.as_deref().filter(|m| m.to_ascii_lowercase().contains("line_a")));
    (spokes, material)
}

/// A radar part's resolved `background` fill (sRGB RGBA): the authored colour,
/// else its colour token × `background_fill_alpha`. The game draws each radar
/// part with this as its `UIMesh` vertex colour.
fn radar_node_fill(n: &UiIrNode, ctx: &ComposeContext<'_>) -> Option<[f32; 4]> {
    n.background_fill_colour.or_else(|| {
        n.background_fill_colour_token
            .as_deref()
            .and_then(|t| resolve_surface_colour_token(ctx, t))
            .map(|mut c| {
                c[3] *= n.background_fill_alpha.unwrap_or(1.0);
                c
            })
    })
}

/// The vertex colour of the radar part bound to a material whose path contains
/// `material` (`radial_grid`, `radial_idle`): its [`radar_node_fill`] with the
/// alpha × the node's own alpha. WOR-2210 replay (LIVE 4.10.201): the disc draws
/// with the `Circle_Radial_Grid` node's brand `Base`, not a fixed alpha of 1.
pub(crate) fn radar_part_colour(nodes: &[UiIrNode], ctx: &ComposeContext<'_>, material: &str) -> Option<[f32; 4]> {
    let n = nodes.iter().find(|n| {
        n.primitive_material
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains(material))
    })?;
    let mut c = radar_node_fill(n, ctx)?;
    c[3] *= n.alpha;
    Some(c)
}

/// The outer heading-tape ring (`HeadingTape`): the `headingtape` Primitive whose
/// atlas window is TILED around the ring (`UVSize.x > 1`) — the structural
/// discriminator vs the single-cell `NorthPoint`/readout glyphs that share the
/// material. Returns its brand-resolved material + authored UV window + fill alpha
/// (the brand `Base` ~0.3), all data. `None` when no tape is loaded.
pub(crate) fn collect_radar_heading_tape(nodes: &[UiIrNode]) -> Option<crate::pipeline::RadarHeadingTape<'_>> {
    nodes.iter().find_map(|n| {
        let material = n
            .primitive_material
            .as_deref()
            .filter(|m| m.to_ascii_lowercase().contains("headingtape"))?;
        let uv_start = n.primitive_uv_start?;
        let uv_size = n.primitive_uv_size?;
        let fill_alpha = n
            .background_fill_colour
            .map(|c| c[3])
            .or(n.background_fill_alpha)
            .unwrap_or(1.0);
        let list = n.parent_id.and_then(|pid| nodes.iter().find(|p| p.id == pid));
        // The list item (WOR-2267): the other Primitive under the same list with
        // a single atlas cell (`UVSize.x <= 1`). The list stamps it once per entry;
        // a cardinal-column entry shows the cardinal glyph.
        let cardinal_fill_alpha = n.parent_id.and_then(|pid| {
            nodes.iter().find_map(|item| {
                let cell = item.primitive_uv_size?;
                (item.id != n.id && item.parent_id == Some(pid) && cell[0].abs() <= 1.0)
                    .then_some(())?;
                let fill = item.background_fill_colour.map(|c| c[3]).or(item.background_fill_alpha)?;
                Some(fill * item.alpha)
            })
        });
        (uv_size[0].abs() > 1.0).then_some(crate::pipeline::RadarHeadingTape {
            material_path: material,
            uv_start,
            uv_size,
            fill_alpha,
            list_rotation_deg: list.and_then(|p| p.rotation_deg).unwrap_or(0.0),
            list_entries: list.and_then(|p| p.list_static_entries.as_deref()).unwrap_or(&[]),
            cardinal_fill_alpha,
        })
    })
}
