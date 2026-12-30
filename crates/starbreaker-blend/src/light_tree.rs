//! Lamp shader node trees: the projector gobo and the Cycles light window.
//!
//! [`write_light_node_tree`] writes the embedded `ShaderNodeTree` of one lamp:
//! an Emission node into the Light Output, with the gobo image driving the
//! Emission colour ([`LightGobo`], looked up from the light's centre by
//! `light_tree_point.rs`, as the engine does) and the engine's distance window
//! ([`LightDistance`]: [`LightWindow`] for punctual lights, [`PlanarWindow`] for
//! area lights, with the Planar spot cone of `light_tree_cone.rs`) times the clip box ([`crate::LampClipBox`], built in
//! `light_tree_clip.rs`) driving the Emission strength. Rule:
//! `docs/engine-light-ambient-exposure-rule.md` section 2 "Cycles window" and
//! "Light clip box". The nodes go through the shared writer
//! ([`crate::node_tree`]); [`NodeTree::math`] is the Math node helper. Node type
//! numbers and Math / Vector Math operations were read from a Blender 5.3.1 save.

use super::*;
use crate::dna::Record;
use crate::node_tree::{NodeTree, SocketValue, NODE_DO_OUTPUT};

/// Projector texture that colours the lamp's emission.
pub struct LightGobo<'a> {
    pub image_ptr: u64,
    pub image_name: &'a str,
    pub image_filepath: &'a str,
    /// False when another lamp already wrote this Image datablock.
    pub write_image_block: bool,
    /// The lamp's full cone angle (radians, Blender `spot_size`): the projector
    /// frustum the gobo spans.
    pub spot_size: f32,
}

/// Star Engine distance terms for one Omni / SoftOmni / Projector light.
///
/// With `d` the distance from the lamp's centre (`light_tree_point.rs`
/// `centre_distance`, as the engine's `length(surfaceToLightCenterCR)`; not Ray
/// Length, which runs to the sampled bulb point, WOR-1611) the Emission strength is
/// `phys(d) * fade(d) * (d / (rb n))^2`, `phys(d) = 1 / (1 + t max(d/rb - 1, 0))^2`,
/// `fade(d) = saturate((1 - d/R) / f)^2`, `n` = [`LightWindow::reach_gain`]. The last
/// factor turns the lamp power `I n^2` into the engine's `I / rb^2 * phys(d)`
/// (WOR-1733), so Cycles follows the engine for `d > rb` when the lamp's soft
/// falloff is off (`set_lamp_hard_falloff`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightWindow {
    /// `rb`: the bulb radius the engine's shader uses (`rb_gpu`, from
    /// `sizeParams.bulbRadius`; WOR-1733), in metres.
    pub bulb_radius_m: f32,
    /// `t`, `miscParams.attenuationTweak`; 0 is a light with no falloff inside `R`.
    pub attenuation_tweak: f32,
    /// `R`, `sizeParams.lightRadius` in metres.
    pub radius_m: f32,
    /// `f`, the forced-fade fraction of `R` (rule section 1).
    pub fade_fraction: f32,
}

impl LightWindow {
    /// `n = (R/rb) sqrt(phys(R))`: the lamp power is `4 pi^2 I n^2`, the inverse-square
    /// light that equals the engine's (before the fade) at the light radius `R`. It is 1
    /// for `t = 1` and `R > rb`, and about `1 / t` for `R >> rb / t`. The far field
    /// `1 / t` itself does not exist for `t = 0` (WOR-4183).
    pub fn reach_gain(&self) -> f32 {
        let (x, t) = (self.radius_m / self.bulb_radius_m, self.attenuation_tweak);
        if x > 1.0 { 1.0 / (t + (1.0 - t) / x) } else { x }
    }

    /// The strength the node tree computes at distance `d` (reference for tests).
    pub fn strength(&self, d: f32) -> f32 {
        let (rb, t) = (self.bulb_radius_m, self.attenuation_tweak);
        let phys = 1.0 / (1.0 + t * (d / rb - 1.0).max(0.0)).powi(2);
        let fade = ((1.0 - d / self.radius_m) / self.fade_fraction).clamp(0.0, 1.0).powi(2);
        phys * fade * (d / (rb * self.reach_gain())).powi(2)
    }
}

/// Star Engine terms of a Planar (area) light: the forced fade,
/// `fade(d) = saturate((1 - d/R) / f)^2` (its power has no bulb term to cancel),
/// and the spot cone of its projector FOV ([`crate::PlanarCone`], WOR-2108).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanarWindow {
    /// `R`, `sizeParams.lightRadius` in metres.
    pub radius_m: f32,
    /// `f`, the forced-fade fraction of `R` (rule section 1).
    pub fade_fraction: f32,
    /// The spot cone; `None` for a light without a FOV.
    pub cone: Option<crate::PlanarCone>,
}

impl PlanarWindow {
    /// The strength the node tree computes at distance `d` (reference for tests).
    pub fn strength(&self, d: f32) -> f32 {
        ((1.0 - d / self.radius_m) / self.fade_fraction).clamp(0.0, 1.0).powi(2)
    }
}

/// The distance window of one lamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LightDistance {
    Punctual(LightWindow),
    Planar(PlanarWindow),
}

/// The nodes whose output is a factor that only the game has (`GAME_TERM_NODES` in the add-on, which has
/// a third one that it makes itself).
const GAME_TERM_NODES: [&str; 2] = [FADE_NODE, crate::light_tree_clip::CLIP_BOX_NODE];
const FADE_NODE: &str = "fade window";
const SH_NODE_OUTPUT_LIGHT: i16 = 126;
const SH_NODE_EMISSION: i16 = 140;
const SH_NODE_TEX_IMAGE: i16 = 143;
const SH_NODE_LIGHT_PATH: i16 = 142;
pub(crate) const SH_NODE_MATH: i16 = 115;
pub(crate) const MATH_MULTIPLY: i16 = 2;
const MATH_DIVIDE: i16 = 3;
const MATH_MAXIMUM: i16 = 13;
pub(crate) const MATH_MULTIPLY_ADD: i16 = 36;
const MATH_USE_CLAMP: i16 = 1;

impl NodeTree {
    /// A Math node `op(a, b, c)`; the inputs are constants until linked.
    pub(crate) fn math(&mut self, ptrs: &mut PtrAlloc, label: &str, op: i16, clamp: bool, x: f32, values: [f32; 3]) -> usize {
        let idx = self.node(
            ptrs,
            label,
            "ShaderNodeMath",
            SH_NODE_MATH,
            [x, -250.0],
            vec![
                ("Value", "Value", SocketValue::Float(values[0])),
                ("Value_001", "Value", SocketValue::Float(values[1])),
                ("Value_002", "Value", SocketValue::Float(values[2])),
            ],
            vec![("Value", "Value", SocketValue::Float(0.0))],
        );
        let node = self.node_mut(idx);
        node.custom1 = op;
        node.custom2 = if clamp { MATH_USE_CLAMP } else { 0 };
        idx
    }
}

/// Write the embedded node tree of lamp `lamp_ptr`: Emission into Light Output,
/// the gobo image into the Emission colour, and the distance window times the
/// clip box into its strength. Each may be absent; with none the tree is a plain
/// emission.
///
/// `mute_game_terms`: the lamp is in the Realistic lighting mode, where the forced fade and the clip box
/// do nothing (`runtime/lamp_game_terms.py` in the add-on). Gives the number of links that are muted.
pub fn write_light_node_tree(
    out: &mut Vec<u8>,
    lamp_ptr: u64,
    node_tree_ptr: u64,
    gobo: Option<&LightGobo<'_>>,
    distance: Option<&LightDistance>,
    clip_box: Option<&crate::LampClipBox>,
    mute_game_terms: bool,
    ptrs: &mut PtrAlloc,
) -> usize {
    let mut g = NodeTree::default();
    let emission = g.node(
        ptrs,
        "Emission",
        "ShaderNodeEmission",
        SH_NODE_EMISSION,
        [-100.0, 0.0],
        vec![
            ("Color", "Color", SocketValue::Color([1.0, 1.0, 1.0, 1.0])),
            ("Strength", "Strength", SocketValue::Float(1.0)),
        ],
        vec![("Emission", "Emission", SocketValue::Shader)],
    );
    let output = g.node(
        ptrs,
        "Light Output",
        "ShaderNodeOutputLight",
        SH_NODE_OUTPUT_LIGHT,
        [100.0, 0.0],
        vec![("Surface", "Surface", SocketValue::Shader)],
        vec![],
    );
    g.node_mut(output).flag |= NODE_DO_OUTPUT;
    g.link(ptrs, (emission, 0), (output, 0));

    // The shaded point in the lamp's frame, shared by the gobo and the clip box.
    let mut point: Option<(usize, usize)> = None;
    let mut image_tile_ptr = 0;
    if let Some(gobo) = gobo {
        let tex = g.node(
            ptrs,
            "Image Texture",
            "ShaderNodeTexImage",
            SH_NODE_TEX_IMAGE,
            [-300.0, 0.0],
            vec![("Vector", "Vector", SocketValue::Vector([0.0; 3]))],
            vec![("Color", "Color", SocketValue::Color([0.0; 4])), ("Alpha", "Alpha", SocketValue::Float(0.0))],
        );
        g.set_storage(ptrs, tex, Record::from_bytes("NodeTexImage", image_texture_storage()));
        g.node_mut(tex).id_ptr = gobo.image_ptr;
        image_tile_ptr = ptrs.alloc();
        g.link(ptrs, (tex, 0), (emission, 0));
        let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, ptrs));
        let uv = crate::light_tree_point::gobo_uv(&mut g, ptrs, point, gobo.spot_size);
        g.link(ptrs, uv, (tex, 0));
    }

    // Each factor of the Emission strength, as (node, output socket).
    let mut factors: Vec<(usize, usize)> = Vec::new();
    match distance {
        Some(LightDistance::Punctual(w)) => {
            let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, ptrs));
            let d = crate::light_tree_point::centre_distance(&mut g, ptrs, point);
            factors.push(punctual_window(&mut g, ptrs, w, d));
        }
        Some(LightDistance::Planar(w)) => {
            factors.push(planar_window(&mut g, ptrs, w));
            if let Some(cone) = &w.cone {
                let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, ptrs));
                factors.push(crate::light_tree_cone::cone_factor(&mut g, ptrs, point, cone));
            }
        }
        None => {}
    }
    if let Some(clip_box) = clip_box {
        let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, ptrs));
        factors.push(crate::light_tree_clip::clip_box_factor(&mut g, ptrs, point, clip_box));
    }
    let strength = factors.into_iter().reduce(|acc, next| {
        let product = g.math(ptrs, "window box", MATH_MULTIPLY, false, -100.0, [0.0; 3]);
        g.link(ptrs, acc, (product, 0));
        g.link(ptrs, next, (product, 1));
        (product, 0)
    });
    if let Some(strength) = strength {
        g.link(ptrs, strength, (emission, 1));
    }

    let muted = if mute_game_terms { GAME_TERM_NODES.iter().map(|name| g.mute_links_from(name, 1.0)).sum() } else { 0 };
    g.write_embedded(out, lamp_ptr, node_tree_ptr).expect("a lamp tree is fixed: its names fit and its links are valid");
    if let Some(gobo) = gobo.filter(|gobo| gobo.write_image_block) {
        write_gobo_image(out, gobo.image_ptr, gobo.image_name, gobo.image_filepath, image_tile_ptr);
    }
    muted
}

/// `phys(d) fade(d) (d / (rb n))^2` of a punctual light, `d` = the centre distance `path`.
fn punctual_window(g: &mut NodeTree, ptrs: &mut PtrAlloc, w: &LightWindow, path: (usize, usize)) -> (usize, usize) {
    let (rb, t, r, f) = (w.bulb_radius_m, w.attenuation_tweak, w.radius_m, w.fade_fraction);
    let near = 1.0 / (rb * w.reach_gain());
    // g = d/(rb n) / (1 + t max(d/rb - 1, 0)); h = saturate((1 - d/R) / f); strength = (g h)^2
    let td = g.math(ptrs, "d / (rb n)", MATH_MULTIPLY, false, -1300.0, [0.0, near, 0.0]);
    let x1 = g.math(ptrs, "d / rb - 1", MATH_MULTIPLY_ADD, false, -1300.0, [0.0, 1.0 / rb, -1.0]);
    let x1p = g.math(ptrs, "max(d / rb - 1, 0)", MATH_MAXIMUM, false, -1100.0, [0.0, 0.0, 0.0]);
    let den = g.math(ptrs, "1 + t max(..)", MATH_MULTIPLY_ADD, false, -900.0, [0.0, t, 1.0]);
    let gain = g.math(ptrs, "phys gain", MATH_DIVIDE, false, -700.0, [0.0, 1.0, 0.0]);
    let fade = g.math(ptrs, FADE_NODE, MATH_MULTIPLY_ADD, true, -1100.0, [0.0, -1.0 / (r * f), 1.0 / f]);
    let prod = g.math(ptrs, "gain fade", MATH_MULTIPLY, false, -500.0, [0.0, 0.0, 0.0]);
    let sq = g.math(ptrs, "squared", MATH_MULTIPLY, false, -300.0, [0.0, 0.0, 0.0]);
    g.link(ptrs, path, (td, 0));
    g.link(ptrs, path, (x1, 0));
    g.link(ptrs, (x1, 0), (x1p, 0));
    g.link(ptrs, (x1p, 0), (den, 0));
    g.link(ptrs, (td, 0), (gain, 0));
    g.link(ptrs, (den, 0), (gain, 1));
    g.link(ptrs, path, (fade, 0));
    g.link(ptrs, (gain, 0), (prod, 0));
    g.link(ptrs, (fade, 0), (prod, 1));
    g.link(ptrs, (prod, 0), (sq, 0));
    g.link(ptrs, (prod, 0), (sq, 1));
    (sq, 0)
}

/// `saturate((1 - d/R) / f)^2` of a Planar light, `d` = Ray Length.
fn planar_window(g: &mut NodeTree, ptrs: &mut PtrAlloc, w: &PlanarWindow) -> (usize, usize) {
    let (r, f) = (w.radius_m, w.fade_fraction);
    let path = light_path(g, ptrs);
    let fade = g.math(ptrs, FADE_NODE, MATH_MULTIPLY_ADD, true, -1100.0, [0.0, -1.0 / (r * f), 1.0 / f]);
    let sq = g.math(ptrs, "squared", MATH_MULTIPLY, false, -900.0, [0.0, 0.0, 0.0]);
    g.link(ptrs, (path, 0), (fade, 0));
    g.link(ptrs, (fade, 0), (sq, 0));
    g.link(ptrs, (fade, 0), (sq, 1));
    (sq, 0)
}

/// A Light Path node with its Ray Length output only (socket 0).
pub(crate) fn light_path(g: &mut NodeTree, ptrs: &mut PtrAlloc) -> usize {
    g.node(
        ptrs,
        "Light Path",
        "ShaderNodeLightPath",
        SH_NODE_LIGHT_PATH,
        [-1500.0, -250.0],
        vec![],
        vec![("Ray Length", "Ray Length", SocketValue::Float(0.0))],
    )
}
