//! The material of a surface whose shader has no graph: the port of `_build_principled_material` in
//! the add-on's `importer/builders.py`. The game's sky, water, beams, particles and planets get it.
//!
//! [`Library::surface_tree`] reads a [`HandMadeSurface`]. [`Library::surface_output`] and
//! [`Builder::emission_gate`] are also for the other materials.

use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{group_node_name, Builder, Constant, Setting};
use crate::glow::{GATED_LABEL, GATE_LABEL};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::palette::{channel_output, palette_node, Palette};

pub(crate) const SHADOWLESS_GROUP: &str = "StarBreaker Runtime Shadowless Wrapper";
const SHADOWLESS_LABEL: &str = "StarBreaker Shadowless";
const BACKFACE_CULL_GROUP: &str = "StarBreaker Runtime Backface Cull";
const BACKFACE_CULL_LABEL: &str = "StarBreaker Backface Cull";
const ROUGHNESS_GROUP: &str = "StarBreaker Runtime DDNA Roughness";
const ROUGHNESS_LABEL: &str = "StarBreaker DDNA Roughness";
/// The scene property that is 1 in Game match (`SCENE_GAME_MATCH_FLAG_PROP`).
const GAME_MATCH_FLAG: &str = "starbreaker_game_match";
/// The add-on's own values, for what the record does not say.
const NO_ROUGHNESS: f64 = 0.45;
const NO_HEIGHT: f64 = 0.02;
const EMISSION_STRENGTH: f64 = 2.0;
const WHITE: SocketValue = SocketValue::Color([1.0; 4]);

/// The file of a texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureFile {
    /// Relative to the `.blend` file (`//...`).
    pub path: String,
    /// Blender's name of the colour space.
    pub color_space: &'static str,
}

impl TextureFile {
    /// A file whose texels are no colour.
    pub fn data(path: String) -> Self {
        Self { path, color_space: "Non-Color" }
    }
}

/// The source of the roughness.
#[derive(Debug, Clone)]
pub enum Roughness {
    /// Green of this file.
    Green(TextureFile),
    /// Alpha of this file is the smoothness.
    Smoothness(TextureFile),
}

/// The source of the opacity.
#[derive(Debug, Clone)]
pub enum Alpha {
    /// The colour output of this file.
    Color(TextureFile),
    /// The alpha of this file.
    Alpha(TextureFile),
}

/// What a record gives to the surface.
#[derive(Debug, Clone, Default)]
pub struct HandMadeSurface<'a> {
    pub base_color: Option<TextureFile>,
    /// The palette, and the name of its channel that tints the surface.
    pub tint: Option<(Palette<'a>, &'a str)>,
    pub alpha: Option<Alpha>,
    pub roughness: Option<Roughness>,
    pub normal: Option<TextureFile>,
    /// The surface has a relief, with its height texture.
    pub relief: Option<Option<TextureFile>>,
    /// The surface glows in its own colour.
    pub glows: bool,
    pub casts_no_shadow: bool,
    pub cull_back: bool,
}

/// The Image Texture nodes of a tree: one for each file and colour space.
#[derive(Default)]
struct Textures(Vec<(TextureFile, usize)>);

impl Textures {
    fn node(&mut self, library: &mut Library, builder: &mut Builder, file: &TextureFile) -> usize {
        if let Some((_, node)) = self.0.iter().find(|(made, _)| made == file) {
            return *node;
        }
        let node = library.texture_node(builder, file, ImageKind::Color);
        self.0.push((file.clone(), node));
        node
    }
}

impl Library {
    /// An Image Texture node that reads `file`.
    pub(crate) fn texture_node(&mut self, builder: &mut Builder, file: &TextureFile, kind: ImageKind) -> usize {
        let node = builder.add("ShaderNodeTexImage");
        builder.tree.node_mut(node).id_ptr = self.image_file(builder.ptrs, &file.path, file.color_space, kind);
        node
    }

    /// A node of the fixed group with this name.
    fn fixed_node(&mut self, builder: &mut Builder, group: &str, label: &str) -> usize {
        let group = self.fixed(builder.ptrs, group);
        let node = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[group], [0.0; 2]);
        builder.tree.node_mut(node).label = label.into();
        node
    }

    /// Put `surface` on the active output (`_wire_surface_shader_to_output`).
    pub(crate) fn surface_output(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, mut surface: SocketRef, casts_no_shadow: bool, cull_back: bool) {
        let mut builder = Builder { ptrs, tree };
        let output = builder.add("ShaderNodeOutputMaterial");
        builder.tree.node_mut(output).flag |= NODE_DO_OUTPUT;
        for (is_used, group, label) in [(casts_no_shadow, SHADOWLESS_GROUP, SHADOWLESS_LABEL), (cull_back, BACKFACE_CULL_GROUP, BACKFACE_CULL_LABEL)] {
            if is_used {
                let wrapper = self.fixed_node(&mut builder, group, label);
                builder.link(surface, (wrapper, 0));
                surface = (wrapper, 0);
            }
        }
        builder.link(surface, (output, 0));
    }

    /// The tree of a surface with no graph.
    pub fn surface_tree(&mut self, ptrs: &mut PtrAlloc, surface: &HandMadeSurface) -> NodeTree {
        let palette = surface.tint.map(|(palette, channel)| (self.palette(ptrs, &palette), palette, channel));
        let (mut tree, mut textures) = (NodeTree::default(), Textures::default());
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let principled = builder.labelled("ShaderNodeBsdfPrincipled", "StarBreaker Surface");

        let picture = surface.base_color.as_ref().map(|file| (textures.node(self, &mut builder, file), 0));
        let tint = palette.map(|(group, palette, channel)| {
            let node = palette_node(&mut builder, &self.groups[group], &palette);
            (node, channel_output(builder.tree, node, channel))
        });
        let color = match (picture, tint) {
            (Some(picture), Some(tint)) => Some(builder.tinted(picture, tint)),
            (picture, tint) => picture.or(tint),
        };
        if let Some(color) = color {
            let input = builder.input(principled, "Base Color");
            builder.link(color, input);
        }

        if let Some(alpha) = &surface.alpha {
            let (file, output) = match alpha {
                Alpha::Color(file) => (file, "Color"),
                Alpha::Alpha(file) => (file, "Alpha"),
            };
            let node = textures.node(self, &mut builder, file);
            let (from, input) = (builder.output(node, output), builder.input(principled, "Alpha"));
            builder.link(from, input);
        }

        let input = builder.input(principled, "Roughness");
        match &surface.roughness {
            Some(Roughness::Green(file)) => {
                let node = textures.node(self, &mut builder, file);
                builder.tree.node_mut(node).label = "METALLIC ROUGHNESS".into();
                let channels = builder.add("ShaderNodeSeparateColor");
                builder.link((node, 0), (channels, 0));
                let green = builder.output(channels, "Green");
                builder.link(green, input);
            }
            Some(Roughness::Smoothness(file)) => {
                let node = textures.node(self, &mut builder, file);
                let smoothness = builder.output(node, "Alpha");
                let group = self.fixed_node(&mut builder, ROUGHNESS_GROUP, ROUGHNESS_LABEL);
                builder.link(smoothness, (group, 0));
                builder.link((group, 0), input);
            }
            None => builder.set_input(input, Constant::Float(NO_ROUGHNESS)),
        }

        let normal = surface.normal.as_ref().map(|file| {
            let node = textures.node(self, &mut builder, file);
            builder.game_normal((node, 0))
        });
        let relief = surface.relief.as_ref().map(|height| {
            let bump = builder.add("ShaderNodeBump");
            let (height_input, normal_input) = (builder.input(bump, "Height"), builder.input(bump, "Normal"));
            builder.set_input(height_input, Constant::Float(NO_HEIGHT));
            if let Some(file) = height {
                let node = textures.node(self, &mut builder, file);
                builder.link((node, 0), height_input);
            }
            if let Some(normal) = normal {
                builder.link(normal, normal_input);
            }
            (bump, 0)
        });
        if let Some(normal) = relief.or(normal) {
            let input = builder.input(principled, "Normal");
            builder.link(normal, input);
        }

        if surface.glows {
            if let Some(color) = color {
                let gate = builder.emission_gate();
                let gated = builder.scaled(color.into(), gate.into(), GATED_LABEL);
                let input = builder.input(principled, "Emission Color");
                builder.link(gated, input);
            }
            let input = builder.input(principled, "Emission Strength");
            builder.set_input(input, Constant::Float(EMISSION_STRENGTH));
        }

        self.surface_output(ptrs, &mut tree, (principled, 0), surface.casts_no_shadow, surface.cull_back);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }
}

impl Builder<'_> {
    /// `picture` times `tint`.
    fn tinted(&mut self, picture: SocketRef, tint: SocketRef) -> SocketRef {
        let mix = self.add("ShaderNodeMixRGB");
        self.set(mix, "blend_type", Setting::Text("MULTIPLY"));
        self.set_input((mix, 0), Constant::Float(1.0));
        self.tree.set_input((mix, 1), WHITE).expect("an input of a colour mix is a colour");
        self.link(picture, (mix, 1));
        self.link(tint, (mix, 2));
        (mix, 0)
    }

    /// The normal that `color`, a normal map of the game, gives (`importer/game_normal.py`).
    fn game_normal(&mut self, color: SocketRef) -> SocketRef {
        let split = self.labelled("ShaderNodeSeparateColor", "Game normal colour");
        self.link(color, (split, 0));
        let flip = self.number("SUBTRACT", &[1.0.into(), (split, 0).into()], "1 - red");
        let combine = self.labelled("ShaderNodeCombineColor", "Game normal -> Blender");
        for (channel, from) in [(split, 1), flip, (split, 2)].into_iter().enumerate() {
            self.link(from, (combine, channel));
        }
        let map = self.add("ShaderNodeNormalMap");
        let input = self.input(map, "Color");
        self.link((combine, 0), input);
        (map, 0)
    }

    /// 0 for the rays that do not see a glow in Game match, else 1 (`emission_gate`).
    pub(crate) fn emission_gate(&mut self) -> SocketRef {
        let path = self.add("ShaderNodeLightPath");
        let flag = self.labelled("ShaderNodeAttribute", "Game Match");
        self.set(flag, "attribute_type", Setting::Text("VIEW_LAYER"));
        self.set(flag, "attribute_name", Setting::Text(GAME_MATCH_FLAG));
        // The diffuse and glossy bounces of the ray, for each of its two readers.
        let [of_reflected, of_glass] = [(), ()].map(|()| {
            let [diffuse, glossy] = ["Diffuse Depth", "Glossy Depth"].map(|name| self.output(path, name));
            self.number("ADD", &[diffuse.into(), glossy.into()], "")
        });
        // A ray of this kind with fewer than `limit` bounces.
        let near = |builder: &mut Self, kind: &str, bounces: SocketRef, limit: f64, text: &str| {
            let kind = builder.output(path, kind);
            let is_near = builder.number("LESS_THAN", &[bounces.into(), limit.into()], "");
            builder.number("MULTIPLY", &[kind.into(), is_near.into()], text)
        };
        let through_glass = near(self, "Is Transmission Ray", of_glass, 0.5, "View Through Glass");
        let reflected = near(self, "Is Glossy Ray", of_reflected, 1.5, "First Reflection");
        let (camera, game_match) = (self.output(path, "Is Camera Ray"), self.output(flag, "Fac"));
        let seen = self.number("MAXIMUM", &[camera.into(), through_glass.into()], "");
        let seen = self.number("MAXIMUM", &[seen.into(), reflected.into()], "");
        let realistic = self.number("SUBTRACT", &[1.0.into(), game_match.into()], "Realistic");
        self.number("MAXIMUM", &[seen.into(), realistic.into()], GATE_LABEL)
    }
}
