//! The node tree of one material: the port of `_build_translated_material` in
//! `importer/translated.py` at the tag `last-material-builder`.
//!
//! [`Library::material_tree`] puts the stage groups of the variant, the Image Texture node
//! of each texture read, `SB To Principled <type>` and the Material Output in the tree, in the
//! order of that file, and gives each socket its link or its value.

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, SocketRef};
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{GraphInput, InputClass, LightingType, OpKind, ShaderGraph, ValueType};

use crate::builder::{group_node_name, Builder, Constant, Setting};
use crate::controls::{MaterialControls, NODE_NAME as CONTROLS_NODE};
use crate::emit::{label, sample_node, stage_groups, uv_layer};
use crate::far_texture::{uv_repeats, Levels, Repeats};
use crate::layout::arrange;
use crate::library::Library;
use crate::palette::{palette_node, palette_output, Palette};
use crate::plan::{plan_graph, Source};
use crate::print::is_print;
use crate::relief::DecalSurface;
use crate::translucent::is_picture_box;

/// The input that the scene's wear slider sets, by its name in the exporter's binding table.
pub const INSTANCE_WEAR: &str = "Instance Wear";
/// The input that is the glow of the object, by its name in the exporter's binding table.
const INSTANCE_GLOW: &str = "Instance Glow";
/// The object property with that glow (`PROP_INSTANCE_GLOW_RGB` in the add-on).
const INSTANCE_GLOW_PROPERTY: &str = "starbreaker_instance_glow_rgb";
/// The surface value that is not an input of the lighting group (`translucent.rs`).
const TRANSLUCENCY: &str = "translucency";
/// The other one: the share of the grass lighting.
const GRASS: &str = "grass";
/// The label of the lighting node of a [`compatibility_class`].
const COMPATIBILITY_LABEL: &str = "Compatibility graph, not a translation";
/// On an Image Texture node: its texture slot, and the control, the group and the two images of a pattern.
const PROP_TEXTURE_SLOT: &str = "starbreaker_texture_slot";
const PROP_PATTERN_CONTROL: &str = "starbreaker_pattern_control";
const PROP_PATTERN_GROUP: &str = "starbreaker_pattern_group";
const PROP_PATTERN_ON: &str = "starbreaker_pattern_on";
const PROP_PATTERN_OFF: &str = "starbreaker_pattern_off";

/// What one material gives to the graph of its variant.
#[derive(Debug, Clone, Copy)]
pub struct MaterialInputs<'a> {
    /// The value of each parameter and packed field: a number or three.
    pub values: &'a Map<String, Value>,
    /// The file of each texture input, relative to the `.blend` file (`//...`). `None`: an
    /// image with all channels 0.
    pub textures: &'a FxHashMap<&'a str, Option<String>>,
    /// The value of the scene's wear slider.
    pub instance_wear: f64,
    /// Far from the camera it reads smaller textures (`far_texture.rs`). The caller has called [`Library::add_smaller_textures`].
    pub shrinks_textures: bool,
    /// A thin sheet over another surface: it casts no shadow.
    pub casts_no_shadow: bool,
    /// The engine does not draw the back faces.
    pub cull_back: bool,
    /// `None`: no decal, or one that draws as any other surface.
    pub decal: Option<DecalSurface>,
    pub palette: Option<Palette<'a>>,
    /// The texture slot of each texture input that the character's face choices can fill.
    pub slots: &'a FxHashMap<&'a str, TextureSlot<'a>>,
    /// The face controls that reach the material.
    pub face: Option<&'a MaterialControls<'a>>,
}

/// A texture slot of a character's material (`slot_defaults` of its record).
#[derive(Debug, Clone)]
pub struct TextureSlot<'a> {
    pub name: &'a str,
    /// The file of its engine default, as in [`MaterialInputs::textures`].
    pub default: Option<String>,
}

/// Why a graph of this type is no translation of the game's shader (`COMPAT_LIGHTING_TYPES` in
/// `shader_graph_plan.py` at the tag `last-material-builder`). The material says so
/// (`starbreaker_translated_class`).
pub fn compatibility_class(graph: &ShaderGraph) -> Option<&'static str> {
    let hair = graph.outputs.lighting_type == LightingType::HairLobes;
    hair.then_some("compatibility: old Hair two-lobe, Blender hair lobes for Kajiya-Kay")
}

/// The name of the group that lights this type (`to_principled_name`).
pub fn lighting_group_name(lighting: LightingType, is_print: bool) -> String {
    let name = serde_json::to_value(lighting).expect("an enum of the contract is a text");
    let mut start = true;
    let title = name.as_str().unwrap_or_default().chars().map(|c| {
        let c = if start { c.to_ascii_uppercase() } else { c };
        start = c == '_';
        c
    });
    format!("SB To Principled {}{}", title.collect::<String>(), if is_print { " Print" } else { "" })
}

/// True when the graph reads the wear slider.
pub fn uses_instance_wear(graph: &ShaderGraph) -> bool {
    graph.inputs.iter().any(is_instance_wear)
}

fn is_instance_wear(input: &GraphInput) -> bool {
    input.name == INSTANCE_WEAR && matches!(input.class, InputClass::Parameter | InputClass::PackedField)
}

/// True for an input whose value is on the object, not in the material.
fn is_instance_glow(input: &GraphInput) -> bool {
    input.name == INSTANCE_GLOW && input.class == InputClass::Parameter && input.value_type == Some(ValueType::Vector)
}

impl MaterialInputs<'_> {
    /// The constant for a parameter or packed field. `None`: the material has no value of its type.
    pub(crate) fn constant(&self, input: &GraphInput) -> Option<Constant> {
        if is_instance_wear(input) {
            return Some(Constant::Float(self.instance_wear));
        }
        let value = self.values.get(&input.name)?;
        match input.value_type? {
            ValueType::Float => value.as_f64().map(Constant::Float),
            ValueType::Vector => {
                let numbers: Option<Vec<f64>> = value.as_array()?.iter().map(Value::as_f64).collect();
                numbers?.try_into().ok().map(Constant::Vector)
            }
        }
    }

    /// The first input of the graph that this material has no value or file for.
    pub fn missing(&self, graph: &ShaderGraph) -> Option<String> {
        let missing = graph.inputs.iter().find(|input| match input.class {
            InputClass::Parameter | InputClass::PackedField => self.constant(input).is_none(),
            InputClass::Texture | InputClass::EngineTexture => !self.textures.contains_key(&*input.name),
            _ => false,
        });
        missing.map(|input| format!("input `{}` has no value", input.name)).or_else(|| {
            let mut entries = graph.inputs.iter().filter(|input| input.class == InputClass::PaletteEntry);
            match self.palette {
                Some(palette) => entries.find_map(|input| palette.missing(input)),
                None => entries.next().map(|input| format!("palette: input `{}`, and the material has no palette", input.name)),
            }
        })
    }
}

impl Library {
    /// The node tree of one material. The caller has asked [`refusal`](crate::refusal) and
    /// [`MaterialInputs::missing`], and has called [`Library::add_mips`].
    pub fn material_tree(&mut self, ptrs: &mut PtrAlloc, graph: &ShaderGraph, material: MaterialInputs) -> NodeTree {
        let mut tree = self.graph_tree(ptrs, graph, material);
        match material.decal {
            Some(DecalSurface::Painted) => self.painted_decal(ptrs, &mut tree),
            Some(DecalSurface::Relief { is_illum }) => self.relief_overlay(ptrs, &mut tree, is_illum),
            None => {}
        }
        self.mark_used(&tree);
        tree
    }

    /// The tree of [`Library::material_tree`], before it is known what of it a material uses.
    pub(crate) fn graph_tree(&mut self, ptrs: &mut PtrAlloc, graph: &ShaderGraph, material: MaterialInputs) -> NodeTree {
        let plan = plan_graph(graph);
        let groups = stage_groups(self, ptrs, graph, &plan, material.textures);
        let lighting = self.fixed(ptrs, &lighting_group_name(graph.outputs.lighting_type, is_print(graph, material.values)));

        let mut inputs: FxHashMap<&str, &GraphInput> = FxHashMap::default();
        inputs.extend(graph.inputs.iter().map(|input| (&*input.name, input)));
        let is_palette = |source: Source| matches!(source, Source::Data(name) if inputs[name].class == InputClass::PaletteEntry);
        let sources = plan.stages.iter().flat_map(|stage| &stage.inputs).map(|input| input.source);
        let reads_palette = sources.chain(plan.samples.iter().map(|s| s.uv)).chain(plan.outputs.iter().map(|(_, s)| *s)).any(is_palette);
        let palette = material.palette.filter(|_| reads_palette).map(|palette| self.palette(ptrs, &palette));

        let controls = material.face.map(|face| self.controls_group(ptrs, face.all));

        // Texture read -> how often it repeats on the UV set, and its mip group.
        let mut smaller: FxHashMap<&str, (Repeats, usize)> = FxHashMap::default();
        if material.shrinks_textures {
            let mut repeats = uv_repeats(graph, &material);
            smaller.extend(plan.samples.iter().filter_map(|sample| {
                let texture = inputs[sample.op.texture.as_deref()?];
                let group = self.find_mips(material.textures[&*texture.name].as_deref()?, texture)?;
                Some((&*sample.op.id, (repeats.remove(&*sample.op.id)?, group)))
            }));
        }
        let level_group = (!smaller.is_empty()).then(|| self.texture_level_group(ptrs));
        let mut levels = Levels::default();

        let mut tree = NodeTree::default();
        let builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let mut body = MaterialBody {
            builder,
            material,
            inputs,
            controls: controls.map(|group| (group, None)),
            stages: Vec::new(),
            samples: FxHashMap::default(),
            uv_maps: Vec::new(),
            palette_group: palette.map(|group| self.groups[group].clone()),
            palette_node: None,
            glow: None,
        };
        for group in groups {
            let node = body.group_node(self, group);
            body.stages.push(node);
        }
        for sample in &plan.samples {
            let texture = body.inputs[sample.op.texture.as_deref().expect("a texture read names its texture")];
            let node = match smaller.get(&*sample.op.id) {
                Some((_, group)) => body.group_node(self, *group),
                None => sample_node(&mut body.builder, self, sample.op, texture, material.textures[&*texture.name].as_deref()),
            };
            body.builder.tree.node_mut(node).label = label(sample.op.label.as_ref().unwrap_or(&texture.name));
            body.samples.insert(&sample.op.id, node);
            // The mip group of an image has no mark: another image would not make its levels again.
            if sample.op.op == OpKind::Sample && !smaller.contains_key(&*sample.op.id) {
                body.mark_texture_slot(self, node, texture);
            }
        }
        for (number, stage) in plan.stages.iter().enumerate() {
            for (index, input) in stage.inputs.iter().enumerate() {
                body.connect(self, input.source, (body.stages[number], index));
            }
        }
        for sample in &plan.samples {
            let node = body.samples[&*sample.op.id];
            body.connect(self, sample.uv, (node, 0));
            if let Some(level) = sample.level {
                body.connect(self, level, (node, 1));
            }
            if let (Some((repeats, _)), Some(group)) = (smaller.get(&*sample.op.id), level_group) {
                let level = levels.of(&mut body.builder, repeats, |builder| {
                    (builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[group], [0.0; 2]), 0)
                });
                body.builder.link(level, (node, 1));
            }
        }
        let lighting = body.group_node(self, lighting);
        if compatibility_class(graph).is_some() {
            body.builder.tree.node_mut(lighting).label = COMPATIBILITY_LABEL.into();
        }
        let (mut sheet, mut blade) = (None, None);
        for (name, source) in &plan.outputs {
            if *name == TRANSLUCENCY {
                let colour = body.builder.vector_math("MULTIPLY", 2, "Albedo x Translucency");
                body.connect(self, *source, (colour, 1));
                sheet = Some(colour);
                continue;
            }
            if *name == GRASS {
                let trace = body.builder.math("MULTIPLY", 2, "Trace x Grass");
                body.connect(self, *source, (trace, 1));
                blade = Some(trace);
                continue;
            }
            // The group has one input for each surface value: `hair_tangent` is `Hair Tangent`.
            let is_input = |socket: &str| socket.to_lowercase().replace(' ', "_") == *name;
            let index = body.builder.tree.node_ref(lighting).inputs().position(|socket| is_input(&socket.name));
            body.connect(self, *source, (lighting, index.unwrap_or_else(|| panic!("the lighting group has no input for `{name}`"))));
        }
        let on_box = is_picture_box(graph);
        if on_box && sheet.is_none() && blade.is_none() {
            let trace = body.builder.math("MULTIPLY", 2, "Trace");
            body.builder.set_input((trace, 1), Constant::Float(1.0));
            blade = Some(trace);
        }
        let shader = sheet.map_or((lighting, 0), |colour| body.builder.light_through_sheet(lighting, colour));
        let shader = blade.map_or(shader, |trace| body.builder.light_from_both_sides(shader, lighting, trace));
        self.surface_output(ptrs, &mut tree, shader, material.casts_no_shadow, material.cull_back || on_box);
        arrange(&mut tree);
        tree
    }
}

/// The tree of a material while it is made.
struct MaterialBody<'a, 'g> {
    builder: Builder<'a>,
    material: MaterialInputs<'a>,
    inputs: FxHashMap<&'g str, &'g GraphInput>,
    /// The controls group of the character, and its node when an input has used it.
    controls: Option<(usize, Option<usize>)>,
    /// The group node of each stage.
    stages: Vec<usize>,
    /// Texture read -> its Image Texture node.
    samples: FxHashMap<&'g str, usize>,
    /// UV layer -> its UV Map node.
    uv_maps: Vec<(&'static str, usize)>,
    /// The group of the palette, when the tree reads it, and its node after the first read.
    palette_group: Option<NodeGroup>,
    palette_node: Option<usize>,
    /// The Attribute node that reads the glow of the object.
    glow: Option<usize>,
}

impl MaterialBody<'_, '_> {
    fn group_node(&mut self, library: &Library, group: usize) -> usize {
        self.builder.tree.group_node(self.builder.ptrs, group_node_name(), &library.groups[group], [0.0; 2])
    }

    fn glow_node(&mut self) -> usize {
        let node = self.builder.add("ShaderNodeAttribute");
        self.builder.set(node, "attribute_type", Setting::Text("OBJECT"));
        self.builder.set(node, "attribute_name", Setting::Text(INSTANCE_GLOW_PROPERTY));
        self.builder.tree.node_mut(node).label = INSTANCE_GLOW.into();
        node
    }

    /// The control that gives the value of the input.
    fn control(&self, name: &str) -> Option<&str> {
        let input = self.inputs[name];
        self.material.face.filter(|_| input.class == InputClass::Parameter && !is_instance_wear(input))?.value(name)
    }

    fn control_socket(&mut self, library: &Library, input: &str) -> SocketRef {
        let (group, node) = self.controls.expect("a material with controls has their group");
        let node = node.unwrap_or_else(|| {
            let node = self.group_node(library, group);
            self.builder.tree.rename(node, CONTROLS_NODE);
            self.builder.tree.node_mut(node).label = CONTROLS_NODE.into();
            self.controls = Some((group, Some(node)));
            node
        });
        let id = self.control(input).expect("the caller has asked");
        let output = library.groups[group].outputs().position(|socket| socket.name == id);
        (node, output.expect("the group has an output for each value"))
    }

    /// Mark the Image Texture node of a texture slot. With a pattern control it also has the two
    /// images that the control switches, and shows the one of its state.
    fn mark_texture_slot(&mut self, library: &mut Library, node: usize, texture: &GraphInput) {
        let Some(slot) = self.material.slots.get(&*texture.name) else { return };
        let mut properties = vec![(PROP_TEXTURE_SLOT, slot.name.to_string())];
        if let (Some(face), Some(default)) = (self.material.face, &slot.default)
            && let Some((control, on)) = face.pattern(slot.name)
        {
            let image_on = self.builder.tree.node_ref(node).id_ptr;
            let image_off = library.image(self.builder.ptrs, Some(default), texture);
            properties.extend([
                (PROP_PATTERN_CONTROL, control.to_string()),
                (PROP_PATTERN_GROUP, face.all.group_name()),
                (PROP_PATTERN_ON, library.keep_image(image_on)),
                (PROP_PATTERN_OFF, library.keep_image(image_off)),
            ]);
            self.builder.tree.node_mut(node).id_ptr = if on { image_on } else { image_off };
        }
        let properties = properties.into_iter().map(|(name, value)| (name.to_string(), IdPropValue::String(value))).collect();
        self.builder.tree.node_mut(node).set_properties(self.builder.ptrs, properties);
    }

    fn connect(&mut self, library: &Library, source: Source, socket: SocketRef) {
        let from = match source {
            Source::Const(value) => return self.builder.set_input(socket, value),
            Source::Data(name) if self.control(name).is_some() => self.control_socket(library, name),
            Source::Data(name) if self.inputs[name].class == InputClass::PaletteEntry => {
                let node = self.palette_node.unwrap_or_else(|| {
                    let (group, palette) = self.palette_group.as_ref().zip(self.material.palette).expect("`missing` asks for the palette");
                    palette_node(&mut self.builder, group, &palette)
                });
                self.palette_node = Some(node);
                (node, palette_output(self.builder.tree, node, self.inputs[name]))
            }
            Source::Data(name) if is_instance_glow(self.inputs[name]) => {
                let node = self.glow.unwrap_or_else(|| self.glow_node());
                self.glow = Some(node);
                self.builder.output(node, "Vector")
            }
            Source::Data(name) => {
                let value = self.material.constant(self.inputs[name]).unwrap_or_else(|| panic!("the material has no value for `{name}`"));
                return self.builder.set_input(socket, value);
            }
            Source::Sample(op, output) => (self.samples[op], output),
            Source::Stage(stage, output) => (self.stages[stage], output),
            Source::Uv(attribute) => {
                let layer = uv_layer(attribute);
                let made = self.uv_maps.iter().find(|(name, _)| *name == layer).map(|(_, node)| *node);
                let node = made.unwrap_or_else(|| {
                    let node = self.builder.add("ShaderNodeUVMap");
                    self.builder.set(node, "uv_map", Setting::Text(layer));
                    self.uv_maps.push((layer, node));
                    node
                });
                (node, 0)
            }
        };
        self.builder.link(from, socket);
    }
}
