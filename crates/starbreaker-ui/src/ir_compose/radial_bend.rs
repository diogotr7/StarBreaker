//! Radial bend (`BuildingBlocks_RadialTransform`, curvature axis Z): draws a
//! bent node's subtree flat in its own unbent frame, then maps it onto an arc.
//!
//! Public (crate) surface:
//! - [`RadialArc`]: the bend geometry of one node (forward / inverse map).
//! - [`BendPlan`]: which active nodes are bend roots and which nodes they own.
//! - [`draw_bent_subtree`]: renders one bend root's subtree onto the target.
//!
//! The mapping (WOR-2030; rule from the WOR-2231 second opinion, fitted to the
//! RSI speedometer capture and the aiming-crosshair half circles). Local
//! `x in [0,W]`, `y in [0,L]` from the unbent rect's top left, pivot `(px,py)`,
//! anchored pivot point `A`, node rotation `Q` (`orientation + orientationOffset`):
//!
//! ```text
//! R = L / (2 pi m)          r = R + x          theta = (y - py L) / R
//! C = A - Q(px (R + W/2), 0)                   P = C + Q(r cos theta, r sin theta)
//! ```
//!
//! So the length sweeps `m x 360` degrees and the width is the radial band.
//! A child with `radialTransformChild.inheritShapeWarp: false` keeps its own
//! shape: its centre is mapped and it is turned by `Q + theta`.

use std::collections::{HashMap, HashSet};

use image::RgbaImage;
use tiny_skia::{BlendMode, Pixmap};

use super::engine_01::{blit_atlas_image_tinted_with_mode, render_node_passes, sample_bilinear_rgba};
use crate::bb_atlas::AtlasLibrary;
use crate::compose::ComposeContext;
use crate::error::UiError;
use crate::ui_ir::{UiIrDocument, UiIrNode};

/// The arc one bent node maps its unbent rect onto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RadialArc {
    /// Arc centre, target pixels.
    pub centre: [f32; 2],
    /// Signed radius of the strip's `x = 0` edge: `L / (2 pi m)`.
    pub radius: f32,
    pub width: f32,
    pub length: f32,
    pub pivot_y: f32,
    /// Node rotation `Q`, radians (clockwise on the y-down screen).
    pub rotation: f32,
}

fn rotate(v: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

impl RadialArc {
    /// The arc for a node with laid-out unbent rect `(x, y, w, h)`, pivot,
    /// rotation (degrees) and `transformMultiplier` `m`. `None` for `m = 0` or
    /// an empty rect.
    pub fn new(rect: [f32; 4], pivot: [f32; 2], rotation_deg: f32, m: f32) -> Option<Self> {
        let [x, y, width, length] = rect;
        if m == 0.0 || width <= 0.0 || length <= 0.0 {
            return None;
        }
        let radius = length / (std::f32::consts::TAU * m);
        let rotation = rotation_deg.to_radians();
        let anchor = [x + pivot[0] * width, y + pivot[1] * length];
        let offset = rotate([pivot[0] * (radius + width * 0.5), 0.0], rotation);
        Some(Self {
            centre: [anchor[0] - offset[0], anchor[1] - offset[1]],
            radius,
            width,
            length,
            pivot_y: pivot[1],
            rotation,
        })
    }

    /// Arc angle of local `y` (radians, before `Q`).
    pub fn theta(&self, y: f32) -> f32 {
        (y - self.pivot_y * self.length) / self.radius
    }

    /// Map local unbent `(x, y)` to a target point.
    pub fn forward(&self, x: f32, y: f32) -> [f32; 2] {
        let r = self.radius + x;
        let t = self.theta(y);
        let d = rotate([r * t.cos(), r * t.sin()], self.rotation);
        [self.centre[0] + d[0], self.centre[1] + d[1]]
    }

    /// Map a target point back to local unbent `(x, y)`; `None` off the strip.
    pub fn inverse(&self, px: f32, py: f32) -> Option<[f32; 2]> {
        let d = rotate([px - self.centre[0], py - self.centre[1]], -self.rotation);
        let rho = d[0].hypot(d[1]);
        let alpha = d[1].atan2(d[0]);
        // A negative radius puts the strip on the far side of the centre.
        let (r, base) = if self.radius > 0.0 {
            (rho, alpha)
        } else {
            (-rho, alpha - std::f32::consts::PI)
        };
        let x = r - self.radius;
        if !(0.0..=self.width).contains(&x) {
            return None;
        }
        let tau = std::f32::consts::TAU;
        [base, base - tau, base + tau]
            .into_iter()
            .map(|t| self.pivot_y * self.length + t * self.radius)
            .find(|y| (0.0..=self.length).contains(y))
            .map(|y| [x, y])
    }

    /// Bounding box of the bent strip (target pixels): `[x0, y0, x1, y1]`.
    fn bounds(&self) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let steps = 64;
        for i in 0..=steps {
            let y = self.length * i as f32 / steps as f32;
            for x in [0.0, self.width] {
                let p = self.forward(x, y);
                b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
            }
        }
        b
    }
}

/// The nodes one bend root owns, in draw order.
#[derive(Debug, Default)]
struct BentSubtree {
    /// Root plus descendants that follow the shape warp.
    warped: Vec<u32>,
    /// One group per `inheritShapeWarp: false` child: that child's subtree.
    rigid: Vec<Vec<u32>>,
}

/// The bend roots of a draw order and the nodes they draw.
#[derive(Debug, Default)]
pub(crate) struct BendPlan {
    roots: HashMap<u32, BentSubtree>,
    members: HashSet<u32>,
}

impl BendPlan {
    /// Find the outermost active bend roots in `draw_order` (nested bends draw
    /// flat inside their outer bend).
    pub fn new(document: &UiIrDocument, draw_order: &[&UiIrNode]) -> Self {
        let by_id: HashMap<u32, &UiIrNode> = document.nodes.iter().map(|n| (n.id, n)).collect();
        let bends = |n: &UiIrNode| n.radial.is_some_and(|r| r.transform_multiplier != 0.0);
        // (bend root, rigid-group root) for each node under a bend.
        let parent = |n: &UiIrNode| n.parent_id.and_then(|p| by_id.get(&p).copied());
        let owner = |node: &UiIrNode| -> Option<(u32, Option<u32>)> {
            // Outermost bending ancestor (or self).
            let mut root = None;
            let mut cur = Some(node);
            while let Some(n) = cur {
                if bends(n) {
                    root = Some(n.id);
                }
                cur = parent(n);
            }
            let root = root?;
            // Topmost `inheritShapeWarp: false` node strictly below the root.
            let mut rigid = None;
            let mut cur = Some(node);
            while let Some(n) = cur.filter(|n| n.id != root) {
                if n.radial.is_some_and(|r| !r.inherit_shape_warp) {
                    rigid = Some(n.id);
                }
                cur = parent(n);
            }
            Some((root, rigid))
        };
        let mut plan = Self::default();
        let mut rigid_index: HashMap<(u32, u32), usize> = HashMap::new();
        for node in draw_order {
            let Some((root, rigid)) = owner(node) else { continue };
            plan.members.insert(node.id);
            let entry = plan.roots.entry(root).or_default();
            match rigid {
                None => entry.warped.push(node.id),
                Some(group) => {
                    let idx = *rigid_index.entry((root, group)).or_insert_with(|| {
                        entry.rigid.push(Vec::new());
                        entry.rigid.len() - 1
                    });
                    entry.rigid[idx].push(node.id);
                }
            }
        }
        plan
    }

    pub fn is_member(&self, id: u32) -> bool {
        self.members.contains(&id)
    }

    /// The bend root a draw-order node triggers: the first member of each
    /// subtree in draw order draws the whole subtree.
    fn first_member_root(&self, id: u32) -> Option<u32> {
        self.roots.iter().find_map(|(root, s)| {
            let first = s.warped.first().copied().or_else(|| s.rigid.first()?.first().copied());
            (first == Some(id)).then_some(*root)
        })
    }
}

/// Draw `node`'s bent subtree if `node` is the first member of one in draw
/// order. Returns whether `node` belongs to a bend (and so must not be drawn
/// flat).
pub(crate) fn draw_if_bent(
    node: &UiIrNode,
    plan: &BendPlan,
    document: &UiIrDocument,
    ctx: &ComposeContext<'_>,
    atlas: &AtlasLibrary<'_>,
    pixmap: &mut Pixmap,
) -> Result<bool, UiError> {
    if !plan.is_member(node.id) {
        return Ok(false);
    }
    if let Some(root) = plan.first_member_root(node.id) {
        draw_bent_subtree(root, plan, document, ctx, atlas, pixmap)?;
    }
    Ok(true)
}

/// Render one bend root's subtree flat, then map it onto its arc.
pub(crate) fn draw_bent_subtree(
    root_id: u32,
    plan: &BendPlan,
    document: &UiIrDocument,
    ctx: &ComposeContext<'_>,
    atlas: &AtlasLibrary<'_>,
    pixmap: &mut Pixmap,
) -> Result<(), UiError> {
    let Some(subtree) = plan.roots.get(&root_id) else { return Ok(()) };
    let Some(root) = document.nodes.iter().find(|n| n.id == root_id) else { return Ok(()) };
    let m = root.radial.map_or(0.0, |r| r.transform_multiplier);
    let rect = root.computed_rect;
    let Some(arc) = RadialArc::new(
        [rect.x, rect.y, rect.w, rect.h],
        root.pivot,
        root.rotation_deg.unwrap_or(0.0),
        m,
    ) else {
        return Ok(());
    };
    // The root's own rotation is the arc's `Q`; draw it unrotated.
    let flat_root = UiIrNode { rotation_deg: None, ..root.clone() };
    let resolve = |ids: &[u32]| -> Vec<&UiIrNode> {
        ids.iter()
            .filter_map(|id| {
                if *id == root_id {
                    Some(&flat_root)
                } else {
                    document.nodes.iter().find(|n| n.id == *id)
                }
            })
            .collect()
    };

    let flat = render_flat(&resolve(&subtree.warped), document, ctx, atlas, pixmap)?;
    let warped = warp_image(&flat, pixmap.width(), pixmap.height(), arc.bounds(), |tx, ty| {
        arc.inverse(tx, ty).map(|[x, y]| [rect.x + x, rect.y + y])
    });
    blit_warped(pixmap, warped);

    for group in &subtree.rigid {
        let nodes = resolve(group);
        let Some(group_root) = nodes.first().copied() else { continue };
        let g = group_root.computed_rect;
        let centre = [g.x + g.w * 0.5, g.y + g.h * 0.5];
        let local = [centre[0] - rect.x, centre[1] - rect.y];
        let placed = arc.forward(local[0], local[1]);
        let turn = arc.rotation + arc.theta(local[1]);
        let flat = render_flat(&nodes, document, ctx, atlas, pixmap)?;
        let half = 0.5 * g.w.hypot(g.h);
        let bounds = [placed[0] - half, placed[1] - half, placed[0] + half, placed[1] + half];
        let warped = warp_image(&flat, pixmap.width(), pixmap.height(), bounds, |tx, ty| {
            let d = rotate([tx - placed[0], ty - placed[1]], -turn);
            Some([centre[0] + d[0], centre[1] + d[1]])
        });
        blit_warped(pixmap, warped);
    }
    Ok(())
}

fn render_flat(
    nodes: &[&UiIrNode],
    document: &UiIrDocument,
    ctx: &ComposeContext<'_>,
    atlas: &AtlasLibrary<'_>,
    target: &Pixmap,
) -> Result<RgbaImage, UiError> {
    let layer = Pixmap::new(target.width(), target.height())
        .ok_or_else(|| UiError::RenderError("pixmap allocation failed".into()))?;
    render_node_passes(layer, nodes, document, ctx, atlas, &BendPlan::default())
}

/// Resample `src` into the target-space box `bounds` through `inverse`
/// (target pixel centre -> `src` point). Returns the image and its origin.
fn warp_image(
    src: &RgbaImage,
    target_w: u32,
    target_h: u32,
    bounds: [f32; 4],
    inverse: impl Fn(f32, f32) -> Option<[f32; 2]>,
) -> Option<(RgbaImage, i32, i32)> {
    let x0 = (bounds[0].floor() as i32).max(0);
    let y0 = (bounds[1].floor() as i32).max(0);
    let x1 = (bounds[2].ceil() as i32 + 1).min(target_w as i32);
    let y1 = (bounds[3].ceil() as i32 + 1).min(target_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut out = RgbaImage::new((x1 - x0) as u32, (y1 - y0) as u32);
    for (ox, oy, px) in out.enumerate_pixels_mut() {
        let tx = (x0 + ox as i32) as f32 + 0.5;
        let ty = (y0 + oy as i32) as f32 + 0.5;
        if let Some([sx, sy]) = inverse(tx, ty)
            && let Some(sample) = sample_bilinear_rgba(src, sx - 0.5, sy - 0.5)
        {
            *px = sample;
        }
    }
    Some((out, x0, y0))
}

fn blit_warped(pixmap: &mut Pixmap, warped: Option<(RgbaImage, i32, i32)>) {
    if let Some((img, x, y)) = warped {
        blit_atlas_image_tinted_with_mode(pixmap, &img, x, y, [1.0; 4], 1.0, BlendMode::SourceOver);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The RSI speedometer strip (`base_VelocityMarker`, canvas 1920x3396):
    /// unbent rect 931.36,1339.98 57.28x716.04, pivot 0.5/0.5, rotation -90,
    /// m 0.505. The game capture puts the ring centre at about (960, 1822)
    /// with radii ~226..283 and a ~182 degree sweep opening downward.
    fn speedometer() -> RadialArc {
        RadialArc::new([931.36, 1339.98, 57.28, 716.04], [0.5, 0.5], -90.0, 0.505).unwrap()
    }

    #[test]
    fn speedometer_arc_matches_capture() {
        let arc = speedometer();
        assert!((arc.centre[0] - 960.0).abs() < 0.1, "{:?}", arc.centre);
        assert!((arc.centre[1] - 1825.15).abs() < 0.5, "{:?}", arc.centre);
        assert!((arc.radius - 225.67).abs() < 0.1, "{}", arc.radius);
        // Midpoint of the length: straight up from the centre.
        let mid = arc.forward(0.0, 358.02);
        assert!((mid[0] - 960.0).abs() < 0.1 && (mid[1] - (arc.centre[1] - 225.67)).abs() < 0.2);
        // Start (y = 0) at the left end, a little below the centre line; end at the right.
        let start = arc.forward(0.0, 0.0);
        let end = arc.forward(0.0, 716.04);
        assert!(start[0] < 740.0 && (start[1] - arc.centre[1]).abs() < 5.0, "{start:?}");
        assert!(end[0] > 1180.0 && (end[1] - arc.centre[1]).abs() < 5.0, "{end:?}");
    }

    /// A bent strip renders on its arc, not as the straight rect (WOR-2030:
    /// the RSI speedometer drew a vertical bar where the game draws a half ring).
    #[test]
    fn render_draws_bent_strip_on_its_arc() {
        use crate::bb_atlas::AssetFetcher;
        use crate::ui_ir::{UiIrRadial, UiIrRect};

        struct NoAssets;
        impl AssetFetcher for NoAssets {
            fn fetch_image_bytes(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }

        let mut document: UiIrDocument = serde_json::from_str(include_str!(
            "../../tests/fixtures/ui_ir/expected_testroot_ir.json"
        ))
        .expect("golden fixture should parse");
        // Half ring (m 0.5) of inner radius 30, width 10, pivot at its centre,
        // turned -90 so it opens downward. Anchored pivot A = (100, 50).
        let radius = 30.0_f32;
        let length = std::f32::consts::PI * radius;
        let base = document.nodes[0].clone();
        document.nodes = vec![UiIrNode {
            id: 1,
            parent_id: None,
            children: Vec::new(),
            node_type: "display_widget".to_string(),
            name: "bent_strip".to_string(),
            is_active: true,
            layer: 0,
            alpha: 1.0,
            pivot: [0.5, 0.5],
            rotation_deg: Some(-90.0),
            radial: Some(UiIrRadial { transform_multiplier: 0.5, inherit_shape_warp: true }),
            clip_rect: None,
            computed_rect: UiIrRect { x: 95.0, y: 50.0 - length * 0.5, w: 10.0, h: length },
            background_fill_colour: Some([0.0, 1.0, 0.0, 1.0]),
            background_fill_alpha: None,
            background_fill_colour_token: None,
            border: None,
            polygon: None,
            asset_ref: None,
            custom_shape: None,
            text_payload: None,
            secondary_text_payload: None,
            text_style: None,
            meter_progress: None,
            ..base
        }];

        let fetcher = NoAssets;
        let atlas = AtlasLibrary::new(&fetcher, Some("drak"));
        let style = crate::test_palettes::brand_style("s_drak_hud");
        let defaults = crate::defaults::DefaultValueRegistry::with_well_known_path_defaults();
        let assets = crate::swf_assets::SwfAssetLibrary::new(vec![
            b'F', b'W', b'S', 6, 21, 0, 0, 0, 0x00, 0x18, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ])
        .expect("minimal swf should parse");
        let ctx = ComposeContext { style: &style, defaults: &defaults, assets: &assets, hologram_fetcher: None };
        let img = super::super::render_ui_ir_document(&document, &ctx, &atlas).expect("render");

        // C = A - Q(0.5 (R + W/2), 0) = (100, 67.5); the band is r 30..40.
        let green = |x: u32, y: u32| {
            let p = img.get_pixel(x, y).0;
            p[1] > 200 && p[0] < 60
        };
        assert!(green(100, 32), "arc top (r 35 above the centre)");
        assert!(green(65, 66), "arc left end (r 35 left of the centre)");
        assert!(green(135, 66), "arc right end");
        assert!(!green(100, 90), "no straight bar below the centre");
        assert!(!green(100, 67), "nothing at the centre");
    }

    #[test]
    fn inverse_round_trips_and_rejects_off_strip() {
        for arc in [
            speedometer(),
            RadialArc::new([0.0, 0.0, 10.0, 314.159], [0.0, 0.5], 90.0, 0.5).unwrap(),
            RadialArc::new([5.0, 7.0, 12.0, 200.0], [0.3, 0.2], 30.0, -0.275).unwrap(),
        ] {
            for (x, y) in [(0.5, 1.0), (arc.width * 0.5, arc.length * 0.5), (arc.width - 0.5, arc.length - 1.0)] {
                let p = arc.forward(x, y);
                let back = arc.inverse(p[0], p[1]).expect("on strip");
                assert!((back[0] - x).abs() < 0.05 && (back[1] - y).abs() < 0.05, "{arc:?} {x},{y} -> {back:?}");
            }
            assert!(arc.inverse(arc.centre[0], arc.centre[1]).is_none());
        }
    }
}
