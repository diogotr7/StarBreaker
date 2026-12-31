//! The materials of the two glow shaders of the game, `Ping` and `VFX_Transparent`: the port of the
//! add-on's `importer/glow_surfaces.py` at the tag `last-material-builder`, which has the source of
//! each rule and what is left out. Both draw no lit surface: the pixel is a light on top of the
//! picture behind it.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::MeshAttribute;

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::emit::{uv_layer, COLOR_ATTRIBUTE};
use crate::glow::GATED_LABEL;
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::surface::TextureFile;

/// The value that the shader declares for a parameter that a material does not author.
const PING_DECLARED: [(&str, f64); 8] = [
    ("IntersectionWeight", 1.0), ("IntersectionRingSoftening", 1.0), ("IntersectionRimSoftening", 4.0),
    ("RimWeight", 1.0), ("OuterRimPower", 3.0), ("InnerRimPower", 0.5), ("NoiseOctave0", 4.0), ("NoiseOctave1", 0.5),
];
const VFX_DECLARED: [(&str, f64); 10] = [
    ("CameraDistanceExponent", 1.0), ("DistFadeCloseStart", 0.0), ("DistFadeCloseEnd", 0.0),
    ("DistFadeFarStart", 99_999_999.0), ("DistFadeFarEnd", 99_999_999.0), ("DistanceFadeController", 0.0),
    ("EdgeFadeWidth", 1.0), ("EdgeFadeCurve", 0.0), ("Contrast", 1.0), ("StaticAlphaTileScale", 1.0),
];
const CLEAR: [f32; 4] = [1.0; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlowKind {
    Ping,
    /// `is_additive`: it hides nothing behind it.
    VfxTransparent { is_additive: bool },
}

impl GlowKind {
    /// The parameters that the shader reads, each with its declared value.
    pub fn parameters(self) -> &'static [(&'static str, f64)] {
        match self {
            Self::Ping => &PING_DECLARED,
            Self::VfxTransparent { .. } => &VFX_DECLARED,
        }
    }

    /// The texture slots that the shader reads.
    pub fn slots(self) -> &'static [&'static str] {
        match self {
            Self::Ping => &["TexSlot1", "TexSlot3", "TexSlot4", "TexSlot11"],
            Self::VfxTransparent { .. } => &["TexSlot1", "TexSlot3"],
        }
    }
}

/// What a record gives to a glow surface. An attribute that the material does not author is `None`.
#[derive(Debug, Clone)]
pub struct GlowSurface<'a> {
    pub kind: GlowKind,
    /// The value of each of [`GlowKind::parameters`].
    pub parameters: FxHashMap<&'static str, f64>,
    pub diffuse: Option<[f64; 3]>,
    pub specular: Option<[f64; 3]>,
    pub emissive: Option<[f64; 3]>,
    pub opacity: Option<f64>,
    pub glow: Option<f64>,
    /// Texture slot -> its file, with the colour space of a colour. A slot with no file is white.
    pub textures: FxHashMap<&'a str, TextureFile>,
    pub casts_no_shadow: bool,
    pub cull_back: bool,
}

impl GlowSurface<'_> {
    fn value(&self, name: &str) -> f64 {
        self.parameters[name]
    }

    /// `MatEmissiveColor.a`: the engine's `MaterialGlowToLinearGlow`.
    fn linear_glow(&self) -> f64 {
        400.0 * self.glow.unwrap_or(0.0).powi(2)
    }
}

impl Library {
    pub fn glow_surface_tree(&mut self, ptrs: &mut PtrAlloc, surface: &GlowSurface) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut body = Body { builder: Builder { ptrs: &mut *ptrs, tree: &mut tree }, library: &mut *self, surface };
        let (light, behind) = match surface.kind {
            GlowKind::Ping => (body.ping(), None),
            GlowKind::VfxTransparent { is_additive } => body.vfx_transparent(is_additive),
        };
        let builder = &mut body.builder;
        let gate = builder.emission_gate();
        let gated = builder.scaled(light.into(), gate.into(), GATED_LABEL);
        let emission = builder.add("ShaderNodeEmission");
        builder.link(gated, (emission, 0));
        builder.set_input((emission, 1), Constant::Float(1.0));
        let transparent = builder.add("ShaderNodeBsdfTransparent");
        match behind {
            Some(behind) => builder.link(behind, (transparent, 0)),
            None => builder.tree.set_input((transparent, 0), SocketValue::Color(CLEAR)).expect("the colour of a shader"),
        }
        let sum = builder.add("ShaderNodeAddShader");
        builder.link((emission, 0), (sum, 0));
        builder.link((transparent, 0), (sum, 1));
        self.surface_output(ptrs, &mut tree, (sum, 0), surface.casts_no_shadow, surface.cull_back);
        arrange(&mut tree);
        remove_unused(&mut tree);
        self.mark_used(&tree);
        tree
    }
}

/// Remove the nodes that reach no output (`_sweep_unreachable_nodes`).
fn remove_unused(tree: &mut NodeTree) {
    let mut used: Vec<bool> = tree.nodes().iter().map(|node| node.idname() == "ShaderNodeOutputMaterial").collect();
    let mut todo: Vec<usize> = (0..used.len()).filter(|node| used[*node]).collect();
    while let Some(node) = todo.pop() {
        for ((from, _), _) in tree.links().filter(|(_, (to, _))| *to == node) {
            if !std::mem::replace(&mut used[from], true) {
                todo.push(from);
            }
        }
    }
    (0..used.len()).rev().filter(|node| !used[*node]).for_each(|node| tree.remove(node));
}

/// The tree while it is made. Blender numbers the nodes of a type as they are made, so they are made
/// in a fixed order, also those that a surface with no such texture does not use.
struct Body<'a, 's> {
    builder: Builder<'a>,
    library: &'a mut Library,
    surface: &'s GlowSurface<'s>,
}

impl<'s> Body<'_, 's> {
    fn file(&self, slot: &str) -> Option<&'s TextureFile> {
        self.surface.textures.get(slot)
    }

    /// An Image Texture node of its own for each read.
    fn texture(&mut self, file: &TextureFile, is_color: bool, at: SocketRef) -> usize {
        let data = TextureFile::data(file.path.clone());
        let node = self.library.texture_node(&mut self.builder, if is_color { file } else { &data }, ImageKind::PackedAlpha);
        self.builder.link(at, (node, 0));
        node
    }

    fn uv(&mut self) -> SocketRef {
        let node = self.builder.add("ShaderNodeUVMap");
        self.builder.set(node, "uv_map", Setting::Text(uv_layer(MeshAttribute::Uv)));
        (node, 0)
    }

    fn number(&mut self, operation: &str, operands: &[Operand], text: &str) -> SocketRef {
        self.builder.number(operation, operands, text)
    }

    fn vector(&mut self, operation: &str, operands: &[Operand], text: &str) -> SocketRef {
        self.builder.vector(operation, operands, text)
    }

    /// A number node whose result is between 0 and 1.
    fn clamped(&mut self, operation: &str, operands: &[Operand]) -> SocketRef {
        let result = self.number(operation, operands, "");
        self.builder.set(result.0, "use_clamp", Setting::Bool(true));
        result
    }

    fn combined(&mut self, parts: &[Operand]) -> SocketRef {
        let node = self.builder.add("ShaderNodeCombineXYZ");
        parts.iter().enumerate().for_each(|(index, part)| self.builder.connect(*part, (node, index)));
        (node, 0)
    }

    fn channels(&mut self, color: SocketRef) -> usize {
        let node = self.builder.add("ShaderNodeSeparateColor");
        self.builder.link(color, (node, 0));
        node
    }

    fn smoothstep(&mut self, value: SocketRef, start: f64, end: f64) -> SocketRef {
        let node = self.builder.add("ShaderNodeMapRange");
        self.builder.set(node, "data_type", Setting::Text("FLOAT"));
        self.builder.set(node, "interpolation_type", Setting::Text("SMOOTHSTEP"));
        self.builder.link(value, (node, 0));
        for (index, value) in [start, end, 0.0, 1.0].into_iter().enumerate() {
            self.builder.set_input((node, index + 1), Constant::Float(value));
        }
        (node, 0)
    }

    /// `abs(dot(N, V))`.
    fn facing(&mut self) -> SocketRef {
        let geometry = self.builder.add("ShaderNodeNewGeometry");
        let dot = self.builder.add("ShaderNodeVectorMath");
        self.builder.set(dot, "operation", Setting::Text("DOT_PRODUCT"));
        self.builder.use_sockets(dot, &[0, 1], &[1]);
        for (index, name) in ["Normal", "Incoming"].into_iter().enumerate() {
            let from = self.builder.output(geometry, name);
            self.builder.link(from, (dot, index));
        }
        self.number("ABSOLUTE", &[(dot, 1).into()], "Facing")
    }

    /// `PingPS`: a ring gradient and a rim gradient, each times its own noise.
    fn ping(&mut self) -> SocketRef {
        let surface = self.surface;
        let (edge, uv) = (self.ping_edge(), self.uv());
        let ring = self.ping_part(uv, ["TexSlot1", "TexSlot3"], "Diffuse", surface.diffuse.unwrap_or([1.0; 3]), 0.0.into());
        let rim = self.ping_part(uv, ["TexSlot4", "TexSlot11"], "Specular", surface.specular.unwrap_or([0.04; 3]), edge.into());
        let strength = surface.linear_glow().max(1.0) * surface.opacity.unwrap_or(1.0).min(0.99);
        let emissive = surface.emissive.unwrap_or_default().map(|channel| strength * channel);
        let sum = self.vector("ADD", &[ring.into(), rim.into()], "");
        self.vector("MULTIPLY", &[sum.into(), emissive.into()], "Emissive")
    }

    /// `ComputeRim`, with the surface behind out of reach (`ComputeDepthIntersection`).
    fn ping_edge(&mut self) -> SocketRef {
        let [intersection, softening, weight, outer, inner] =
            ["IntersectionWeight", "IntersectionRimSoftening", "RimWeight", "OuterRimPower", "InnerRimPower"].map(|name| self.surface.value(name));
        let depth = intersection / softening.max(1.0).powi(2);
        let facing = self.facing();
        let away = self.number("SUBTRACT", &[1.0.into(), facing.into()], "");
        let outer = self.number("POWER", &[away.into(), outer.into()], "");
        let inner = self.number("POWER", &[facing.into(), inner.into()], "");
        let sum = self.number("MULTIPLY_ADD", &[outer.into(), (10.0 * weight).into(), inner.into()], "");
        self.number("MULTIPLY", &[sum.into(), (0.1 * weight * depth).into()], "Rim")
    }

    /// The gradient at `position`, times the tint and the noise.
    fn ping_part(&mut self, uv: SocketRef, [noise, gradient]: [&str; 2], name: &str, tint: [f64; 3], position: Operand) -> SocketRef {
        let mut color: Operand = tint.into();
        let at = self.combined(&[position]);
        if let Some(file) = self.file(gradient) {
            let texture = self.texture(file, true, at);
            self.builder.set(texture, "extension", Setting::Text("EXTEND"));
            color = self.vector("MULTIPLY", &[(texture, 0).into(), color], name).into();
        }
        // A white texture gives 1 for each of the three reads.
        let strength = self.ping_noise(uv, self.file(noise)).map_or(3.0.into(), Operand::from);
        self.builder.scaled(color, strength, "")
    }

    fn ping_noise(&mut self, uv: SocketRef, file: Option<&TextureFile>) -> Option<SocketRef> {
        let small = [self.surface.value("NoiseOctave0"), self.surface.value("NoiseOctave1")];
        let large = [4.0 * small[0], 2.0 * small[1]];
        let mut total: Option<SocketRef> = None;
        for (scale, offset) in [(small, [0.2, 0.7]), (large, [0.4, 0.2]), (small, [0.2, 0.7])] {
            // The game's V runs down the image, Blender's runs up.
            let start = [offset[0], 1.0 - scale[1] - offset[1], 0.0];
            let mut at = self.vector("MULTIPLY_ADD", &[uv.into(), [scale[0], scale[1], 0.0].into(), start.into()], "");
            if let Some(total) = total {
                let shift = [0.05, -0.05].map(|factor| self.number("MULTIPLY", &[total.into(), factor.into()], "").into());
                let shift = self.combined(&shift);
                at = self.vector("ADD", &[at.into(), shift.into()], "");
            }
            let texture = self.texture(file?, false, at);
            let red = self.channels((texture, 0));
            let sharp = self.clamped("MULTIPLY_ADD", &[(red, 0).into(), 2.0.into(), (-1.0).into()]);
            let sharp = self.number("POWER", &[sharp.into(), 8.0.into()], "");
            total = Some(total.map_or(sharp, |total| self.number("ADD", &[sharp.into(), total.into()], "Noise")));
        }
        total
    }

    /// `VfxTransparentPS`: the light (colour times alpha), and what stays of the picture behind it
    /// (`None`: all of it).
    fn vfx_transparent(&mut self, is_additive: bool) -> (SocketRef, Option<SocketRef>) {
        let surface = self.surface;
        let value = |name: &str| surface.value(name);
        let (uv, mut factors) = (self.uv(), Vec::new());
        let mut color: Operand = [1.0; 3].into();
        if let Some(file) = self.file("TexSlot1") {
            let texture = self.texture(file, true, uv);
            color = (texture, 0).into();
            factors.push((texture, 1));
        }
        let tile = value("StaticAlphaTileScale");
        let at = self.vector("MULTIPLY_ADD", &[uv.into(), [tile, tile, 0.0].into(), [0.0, 1.0 - tile, 0.0].into()], "");
        if let Some(file) = self.file("TexSlot3") {
            factors.push((self.texture(file, false, at), 1));
        }

        // GetDistanceFadeCloseFactor, GetDistanceFadeFarFactor. A band of no length fades nothing.
        let [close_start, close_end, far_start, far_end] = ["DistFadeCloseStart", "DistFadeCloseEnd", "DistFadeFarStart", "DistFadeFarEnd"]
            .map(|name| value(name).powf(value("CameraDistanceExponent")));
        let falloff = 10f64.powf(value("DistanceFadeController"));
        let (has_close, has_far) = (close_end > 0.0, far_end > far_start);
        if has_close || has_far {
            let camera = self.builder.add("ShaderNodeCameraData");
            let distance = self.builder.output(camera, "View Distance");
            let distance = self.library.in_meters(&mut self.builder, distance);
            if has_close {
                let near = self.smoothstep(distance, close_start, close_start + close_end);
                factors.push(self.number("POWER", &[near.into(), falloff.into()], "Close Fade"));
            }
            if has_far {
                let far = self.smoothstep(distance, far_start, far_end);
                let near = self.number("SUBTRACT", &[1.0.into(), far.into()], "");
                factors.push(self.number("POWER", &[near.into(), falloff.into()], "Far Fade"));
            }
        }

        let facing = self.facing();
        let edge = self.clamped("DIVIDE", &[facing.into(), value("EdgeFadeWidth").into()]);
        let mut alpha = self.number("POWER", &[edge.into(), 2f64.powf(value("EdgeFadeCurve")).into()], "Edge Fade");
        for factor in factors {
            alpha = self.number("MULTIPLY", &[alpha.into(), factor.into()], "");
        }
        let contrast = value("Contrast");
        if contrast != 1.0 {
            alpha = self.number("POWER", &[alpha.into(), contrast.into()], "Contrast");
            // White stays white.
            if let Operand::Socket(texture) = color {
                let channels = self.channels(texture);
                let powers = [0, 1, 2].map(|channel| self.number("POWER", &[(channels, channel).into(), contrast.into()], "").into());
                color = self.combined(&powers).into();
            }
        }
        // The vertex shader multiplies the opacity of the material (MatDifColor.a) in twice.
        let vertex = self.builder.add("ShaderNodeVertexColor");
        self.builder.set(vertex, "layer_name", Setting::Text(COLOR_ATTRIBUTE));
        let vertex = self.builder.output(vertex, "Alpha");
        let opacity = self.number("MULTIPLY", &[vertex.into(), surface.opacity.unwrap_or(1.0).powi(2).into()], "Opacity");
        alpha = self.number("MULTIPLY", &[alpha.into(), opacity.into()], "");

        let bright = surface.diffuse.unwrap_or([1.0; 3]).map(|channel| channel * (1.0 + surface.linear_glow()));
        let bright = self.vector("MULTIPLY", &[color, bright.into()], "Diffuse and Glow");
        let light = self.builder.scaled(bright.into(), alpha.into(), "");
        let behind = (!is_additive).then(|| {
            let stays = self.number("SUBTRACT", &[1.0.into(), alpha.into()], "Background");
            self.combined(&[stays.into(); 3])
        });
        (light, behind)
    }
}
