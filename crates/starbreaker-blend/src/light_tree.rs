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
//! "Light clip box". A small crate-private graph builder (`Graph`) lays out
//! nodes, sockets and links. Node type numbers and Math / Vector Math operations
//! were read from a Blender 5.3.1 save.

use super::*;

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
/// `phys(d) * fade(d) * (t d / rb)^2`, `phys(d) = 1 / (1 + t max(d/rb - 1, 0))^2`,
/// `fade(d) = saturate((1 - d/R) / f)^2`. The last factor turns the far-field
/// lamp power `I / t^2` into the engine's `I / rb^2 * phys(d)` (WOR-1733), so
/// Cycles follows the engine for `d > rb` when the lamp's soft falloff is off
/// (`set_lamp_hard_falloff`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightWindow {
    /// `rb`: the bulb radius the engine's shader uses (`rb_gpu`, from
    /// `sizeParams.bulbRadius`; WOR-1733), in metres.
    pub bulb_radius_m: f32,
    /// `t`, `miscParams.attenuationTweak`.
    pub attenuation_tweak: f32,
    /// `R`, `sizeParams.lightRadius` in metres.
    pub radius_m: f32,
    /// `f`, the forced-fade fraction of `R` (rule section 1).
    pub fade_fraction: f32,
}

impl LightWindow {
    /// The strength the node tree computes at distance `d` (reference for tests).
    pub fn strength(&self, d: f32) -> f32 {
        let (rb, t) = (self.bulb_radius_m, self.attenuation_tweak);
        let phys = 1.0 / (1.0 + t * (d / rb - 1.0).max(0.0)).powi(2);
        let fade = ((1.0 - d / self.radius_m) / self.fade_fraction).clamp(0.0, 1.0).powi(2);
        phys * fade * (t * d / rb).powi(2)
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
const NODE_DO_OUTPUT: u32 = 0x40;

pub(crate) enum Kind {
    Float(f32),
    Color([f32; 4]),
    Vector([f32; 3]),
    Shader,
}

struct Socket {
    ptr: u64,
    default_ptr: u64,
    identifier: &'static str,
    name: &'static str,
    kind: Kind,
}

struct Node {
    ptr: u64,
    name: String,
    idname: &'static str,
    node_type: i16,
    custom1: i16,
    custom2: i16,
    flag: u32,
    id_ptr: u64,
    storage_ptr: u64,
    location: [f32; 2],
    inputs: Vec<Socket>,
    outputs: Vec<Socket>,
}

struct Link {
    ptr: u64,
    from: (usize, usize),
    to: (usize, usize),
}

#[derive(Default)]
pub(crate) struct Graph {
    nodes: Vec<Node>,
    links: Vec<Link>,
}

impl Graph {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn node(
        &mut self,
        ptrs: &mut PtrAlloc,
        name: &str,
        idname: &'static str,
        node_type: i16,
        location: [f32; 2],
        inputs: Vec<(&'static str, &'static str, Kind)>,
        outputs: Vec<(&'static str, &'static str, Kind)>,
    ) -> usize {
        let ptr = ptrs.alloc();
        let mut sockets = |specs: Vec<(&'static str, &'static str, Kind)>| {
            specs
                .into_iter()
                .map(|(identifier, name, kind)| Socket {
                    ptr: ptrs.alloc(),
                    default_ptr: if matches!(kind, Kind::Shader) { 0 } else { ptrs.alloc() },
                    identifier,
                    name,
                    kind,
                })
                .collect()
        };
        let inputs = sockets(inputs);
        let outputs = sockets(outputs);
        self.nodes.push(Node {
            ptr,
            name: name.to_string(),
            idname,
            node_type,
            custom1: 0,
            custom2: 0,
            flag: 0x0001_0002,
            id_ptr: 0,
            storage_ptr: 0,
            location,
            inputs,
            outputs,
        });
        self.nodes.len() - 1
    }

    /// A Math node `op(a, b, c)`; the inputs are constants until linked.
    pub(crate) fn math(&mut self, ptrs: &mut PtrAlloc, label: &str, op: i16, clamp: bool, x: f32, values: [f32; 3]) -> usize {
        let idx = self.node(
            ptrs,
            label,
            "ShaderNodeMath",
            SH_NODE_MATH,
            [x, -250.0],
            vec![
                ("Value", "Value", Kind::Float(values[0])),
                ("Value_001", "Value", Kind::Float(values[1])),
                ("Value_002", "Value", Kind::Float(values[2])),
            ],
            vec![("Value", "Value", Kind::Float(0.0))],
        );
        self.nodes[idx].custom1 = op;
        self.nodes[idx].custom2 = if clamp { MATH_USE_CLAMP } else { 0 };
        idx
    }

    /// Set the storage pointer of node `idx` (its storage block is written by the caller).
    pub(crate) fn set_storage(&mut self, idx: usize, storage_ptr: u64) {
        self.nodes[idx].storage_ptr = storage_ptr;
    }

    pub(crate) fn set_custom1(&mut self, idx: usize, custom1: i16) {
        self.nodes[idx].custom1 = custom1;
    }

    pub(crate) fn link(&mut self, ptrs: &mut PtrAlloc, from: (usize, usize), to: (usize, usize)) {
        self.links.push(Link { ptr: ptrs.alloc(), from, to });
    }

    fn write(&self, out: &mut Vec<u8>, lamp_ptr: u64, node_tree_ptr: u64) {
        let first_ptr = |v: &[u64]| v.first().copied().unwrap_or(0);
        let last_ptr = |v: &[u64]| v.last().copied().unwrap_or(0);
        let node_ptrs: Vec<u64> = self.nodes.iter().map(|n| n.ptr).collect();
        let link_ptrs: Vec<u64> = self.links.iter().map(|l| l.ptr).collect();

        let mut d = vec![0u8; BNODE_TREE_SIZE];
        write_id_name(&mut d, "NT", "Shader Nodetree");
        write_i16(&mut d, 298, 0x0400); // ID_FLAG_EMBEDDED_DATA
        write_ptr(&mut d, 416, lamp_ptr); // owner_id
        write_cstr_fixed(&mut d, 432, 64, "ShaderNodeTree");
        write_ptr(&mut d, 520, first_ptr(&node_ptrs));
        write_ptr(&mut d, 528, last_ptr(&node_ptrs));
        write_ptr(&mut d, 536, first_ptr(&link_ptrs));
        write_ptr(&mut d, 544, last_ptr(&link_ptrs));
        write_i32(&mut d, 552, 0); // NTREE_SHADER
        write_block(out, b"DATA", SDNA_IDX_BNODE_TREE, node_tree_ptr, 1, &d);

        for (i, node) in self.nodes.iter().enumerate() {
            let prev = if i == 0 { 0 } else { node_ptrs[i - 1] };
            let next = node_ptrs.get(i + 1).copied().unwrap_or(0);
            let in_ptrs: Vec<u64> = node.inputs.iter().map(|s| s.ptr).collect();
            let out_ptrs: Vec<u64> = node.outputs.iter().map(|s| s.ptr).collect();
            let mut b = vec![0u8; BNODE_SIZE];
            write_ptr(&mut b, 0x000, next);
            write_ptr(&mut b, 0x008, prev);
            write_ptr(&mut b, 0x010, first_ptr(&in_ptrs));
            write_ptr(&mut b, 0x018, last_ptr(&in_ptrs));
            write_ptr(&mut b, 0x020, first_ptr(&out_ptrs));
            write_ptr(&mut b, 0x028, last_ptr(&out_ptrs));
            write_cstr_fixed(&mut b, 0x030, 64, &node.name);
            write_i32(&mut b, 0x070, i as i32 + 1); // identifier, unique in the tree
            write_i32(&mut b, 0x074, node.flag as i32);
            write_cstr_fixed(&mut b, 0x078, 64, node.idname);
            write_i16(&mut b, 0x0c0, node.node_type);
            write_i16(&mut b, 0x0c4, node.custom1);
            write_i16(&mut b, 0x0c6, node.custom2);
            write_ptr(&mut b, 0x0d8, node.id_ptr);
            write_ptr(&mut b, 0x0e0, node.storage_ptr);
            write_f32(&mut b, 0x100, node.location[0]);
            write_f32(&mut b, 0x104, node.location[1]);
            write_f32(&mut b, 0x108, 140.0);
            write_f32(&mut b, 0x10c, 100.0);
            write_block(out, b"DATA", SDNA_IDX_BNODE, node.ptr, 1, &b);

            for (in_out, sockets) in [(1i16, &node.inputs), (2i16, &node.outputs)] {
                for (j, s) in sockets.iter().enumerate() {
                    let prev = if j == 0 { 0 } else { sockets[j - 1].ptr };
                    let next = sockets.get(j + 1).map(|n| n.ptr).unwrap_or(0);
                    let link = if in_out == 1 {
                        self.links.iter().find(|l| l.to == (i, j)).map(|l| l.ptr).unwrap_or(0)
                    } else {
                        0
                    };
                    let limit = if in_out == 1 { 1 } else { 4095 };
                    let (sock_type, flag, idname) = match s.kind {
                        Kind::Float(_) => (0, 0x0040, "NodeSocketFloat"),
                        Kind::Vector(_) => (1, 0x0044, "NodeSocketVector"),
                        Kind::Color(_) => (2, 0x0044, "NodeSocketColor"),
                        Kind::Shader => (3, 0x0044, "NodeSocketShader"),
                    };
                    write_block(out, b"DATA", SDNA_IDX_BNODE_SOCKET, s.ptr, 1,
                        &build_bnode_socket(next, prev, s.identifier, s.name, sock_type, flag, limit, in_out,
                            idname, s.default_ptr, link));
                    match s.kind {
                        Kind::Float(v) => {
                            let mut f = vec![0u8; BNSV_FLOAT_SIZE];
                            write_f32(&mut f, 4, v);
                            write_f32(&mut f, 8, f32::MIN);
                            write_f32(&mut f, 12, f32::MAX);
                            write_block(out, b"DATA", SDNA_IDX_BNSV_FLOAT, s.default_ptr, 1, &f);
                        }
                        Kind::Color(v) => write_color_default(out, s.default_ptr, v),
                        Kind::Vector(v) => write_vector_default(out, s.default_ptr, v),
                        Kind::Shader => {}
                    }
                }
            }
        }

        for (k, link) in self.links.iter().enumerate() {
            let prev = if k == 0 { 0 } else { link_ptrs[k - 1] };
            let next = link_ptrs.get(k + 1).copied().unwrap_or(0);
            let (from, to) = (&self.nodes[link.from.0], &self.nodes[link.to.0]);
            write_node_link(out, link.ptr, prev, next, from.ptr, to.ptr,
                from.outputs[link.from.1].ptr, to.inputs[link.to.1].ptr);
        }
    }
}

/// Write the embedded node tree of lamp `lamp_ptr`: Emission into Light Output,
/// the gobo image into the Emission colour, and the distance window times the
/// clip box into its strength. Each may be absent; with none the tree is a plain
/// emission.
pub fn write_light_node_tree(
    out: &mut Vec<u8>,
    lamp_ptr: u64,
    node_tree_ptr: u64,
    gobo: Option<&LightGobo<'_>>,
    distance: Option<&LightDistance>,
    clip_box: Option<&crate::LampClipBox>,
    ptrs: &mut PtrAlloc,
) {
    let mut g = Graph::default();
    let emission = g.node(
        ptrs,
        "Emission",
        "ShaderNodeEmission",
        SH_NODE_EMISSION,
        [-100.0, 0.0],
        vec![
            ("Color", "Color", Kind::Color([1.0, 1.0, 1.0, 1.0])),
            ("Strength", "Strength", Kind::Float(1.0)),
        ],
        vec![("Emission", "Emission", Kind::Shader)],
    );
    let output = g.node(
        ptrs,
        "Light Output",
        "ShaderNodeOutputLight",
        SH_NODE_OUTPUT_LIGHT,
        [100.0, 0.0],
        vec![("Surface", "Surface", Kind::Shader)],
        vec![],
    );
    g.nodes[output].flag |= NODE_DO_OUTPUT;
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
            vec![("Vector", "Vector", Kind::Vector([0.0; 3]))],
            vec![("Color", "Color", Kind::Color([0.0; 4])), ("Alpha", "Alpha", Kind::Float(0.0))],
        );
        let storage_ptr = ptrs.alloc();
        image_tile_ptr = ptrs.alloc();
        g.nodes[tex].id_ptr = gobo.image_ptr;
        g.nodes[tex].storage_ptr = storage_ptr;
        write_block(out, b"DATA", SDNA_IDX_NODE_TEX_IMAGE, storage_ptr, 1, &gobo_image_storage());
        g.link(ptrs, (tex, 0), (emission, 0));
        let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, out, ptrs));
        let uv = crate::light_tree_point::gobo_uv(&mut g, ptrs, point, gobo.spot_size);
        g.link(ptrs, uv, (tex, 0));
    }

    // Each factor of the Emission strength, as (node, output socket).
    let mut factors: Vec<(usize, usize)> = Vec::new();
    match distance {
        Some(LightDistance::Punctual(w)) => {
            let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, out, ptrs));
            let d = crate::light_tree_point::centre_distance(&mut g, ptrs, point);
            factors.push(punctual_window(&mut g, ptrs, w, d));
        }
        Some(LightDistance::Planar(w)) => {
            factors.push(planar_window(&mut g, ptrs, w));
            if let Some(cone) = &w.cone {
                let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, out, ptrs));
                factors.push(crate::light_tree_cone::cone_factor(&mut g, ptrs, point, cone));
            }
        }
        None => {}
    }
    if let Some(clip_box) = clip_box {
        let point = *point.get_or_insert_with(|| crate::light_tree_point::shaded_point_in_lamp(&mut g, out, ptrs));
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

    g.write(out, lamp_ptr, node_tree_ptr);
    if let Some(gobo) = gobo.filter(|gobo| gobo.write_image_block) {
        write_gobo_image(out, gobo.image_ptr, gobo.image_name, gobo.image_filepath, image_tile_ptr);
    }
}

/// `phys(d) fade(d) (t d / rb)^2` of a punctual light, `d` = the centre distance `path`.
fn punctual_window(g: &mut Graph, ptrs: &mut PtrAlloc, w: &LightWindow, path: (usize, usize)) -> (usize, usize) {
    let (rb, t, r, f) = (w.bulb_radius_m, w.attenuation_tweak, w.radius_m, w.fade_fraction);
    // g = t d/rb / (1 + t max(d/rb - 1, 0)); h = saturate((1 - d/R) / f); strength = (g h)^2
    let td = g.math(ptrs, "t d / rb", MATH_MULTIPLY, false, -1300.0, [0.0, t / rb, 0.0]);
    let x1 = g.math(ptrs, "d / rb - 1", MATH_MULTIPLY_ADD, false, -1300.0, [0.0, 1.0 / rb, -1.0]);
    let x1p = g.math(ptrs, "max(d / rb - 1, 0)", MATH_MAXIMUM, false, -1100.0, [0.0, 0.0, 0.0]);
    let den = g.math(ptrs, "1 + t max(..)", MATH_MULTIPLY_ADD, false, -900.0, [0.0, t, 1.0]);
    let gain = g.math(ptrs, "phys gain", MATH_DIVIDE, false, -700.0, [0.0, 1.0, 0.0]);
    let fade = g.math(ptrs, "fade window", MATH_MULTIPLY_ADD, true, -1100.0, [0.0, -1.0 / (r * f), 1.0 / f]);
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
fn planar_window(g: &mut Graph, ptrs: &mut PtrAlloc, w: &PlanarWindow) -> (usize, usize) {
    let (r, f) = (w.radius_m, w.fade_fraction);
    let path = light_path(g, ptrs);
    let fade = g.math(ptrs, "fade window", MATH_MULTIPLY_ADD, true, -1100.0, [0.0, -1.0 / (r * f), 1.0 / f]);
    let sq = g.math(ptrs, "squared", MATH_MULTIPLY, false, -900.0, [0.0, 0.0, 0.0]);
    g.link(ptrs, (path, 0), (fade, 0));
    g.link(ptrs, (fade, 0), (sq, 0));
    g.link(ptrs, (fade, 0), (sq, 1));
    (sq, 0)
}

/// A Light Path node with its Ray Length output only (socket 0).
pub(crate) fn light_path(g: &mut Graph, ptrs: &mut PtrAlloc) -> usize {
    g.node(
        ptrs,
        "Light Path",
        "ShaderNodeLightPath",
        SH_NODE_LIGHT_PATH,
        [-1500.0, -250.0],
        vec![],
        vec![("Ray Length", "Ray Length", Kind::Float(0.0))],
    )
}
