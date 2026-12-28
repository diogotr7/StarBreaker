//! The node group with the colours of one palette, and its node in a material.
//!
//! The port of `_ensure_palette_group` and `_palette_group_node` in the add-on's
//! `importer/palette.py` at the tag `last-material-builder`. All materials of one palette share the
//! group, so a paint change in Blender has one place to change. The group is found by its name,
//! `StarBreaker Palette <package> <scope>`.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, SocketRange, SocketSpec, SocketValue};
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{GraphInput, InputClass, PalettePart};

use crate::builder::{Builder, Setting};
use crate::library::{ImageKind, Library};
use crate::python_json::to_python_json;

/// The four colours of a palette. The output of the colour of each is the name, but `Glass Color`.
const CHANNELS: [&str; 4] = ["Primary", "Secondary", "Tertiary", "Glass"];
/// The stencil channels whose colour a palette has, in the order of the palette entries.
const DECALS: [&str; 3] = ["Red", "Green", "Blue"];
const DECAL_ADAPTOR_GROUP: &str = "SB_Tint_Decal_Adaptor";
/// The version of the group, a part of its signature.
const GROUP_VERSION: &str = "palette_group_v8";
const PROP_SIGNATURE: &str = "starbreaker_palette_signature";
const DECAL_UV: &str = "Decal UV";

/// The palette of a material.
#[derive(Debug, Clone, Copy)]
pub struct Palette<'a> {
    pub package: &'a str,
    /// The scope of the palette in the package (`starbreaker_palette_scope_map`).
    pub scope: &'a str,
    /// Its record in `palettes.json`.
    pub record: &'a Map<String, Value>,
    /// The path of its decal texture relative to the `.blend` file (`//...`), and the colour
    /// space that the file is in. `None`: the export has no such file.
    pub decal: Option<(&'a str, &'static str)>,
}

impl Palette<'_> {
    /// Why the palette has no value for a palette input of a graph (ported from `check_binding` in
    /// `shader_graph_plan.py` at the tag `last-material-builder`).
    pub(crate) fn missing(&self, input: &GraphInput) -> Option<String> {
        let Some((entry, part)) = entry(input) else {
            return Some(format!("palette input `{}` has no channel", input.name));
        };
        let value = match part {
            PalettePart::Diffuse => self.color(CHANNELS[entry]).is_some(),
            PalettePart::Glass => self.color("Glass").is_some(),
            PalettePart::Specular => self.specular(CHANNELS[entry]).is_some(),
            PalettePart::Gloss => self.gloss(CHANNELS[entry]).is_some(),
            PalettePart::Decal => self.decal_color(DECALS[entry]).is_some(),
        };
        (!value).then(|| format!("the palette has no value for `{}`", input.name))
    }

    fn color(&self, channel: &str) -> Option<[f32; 4]> {
        color(self.record.get(&channel.to_lowercase())?)
    }

    fn decal_color(&self, channel: &str) -> Option<[f32; 4]> {
        color(self.record.get("decal")?.get(channel.to_lowercase())?)
    }

    fn finish(&self, channel: &str, part: &str) -> Option<&Value> {
        self.record.get("finish")?.get(channel.to_lowercase())?.get(part)
    }

    fn specular(&self, channel: &str) -> Option<[f32; 4]> {
        color(self.finish(channel, "specular")?)
    }

    /// A fraction. An older export has other numbers here, which are no value.
    fn gloss(&self, channel: &str) -> Option<f32> {
        let gloss = self.finish(channel, "glossiness")?.as_f64()?;
        (0.0..=1.0).contains(&gloss).then_some(gloss as f32)
    }

    fn group_name(&self) -> String {
        format!("StarBreaker Palette {} {}", self.package, self.scope)
    }

    /// The text says what the group was made from.
    fn signature(&self) -> String {
        let record = to_python_json(&Value::Object(self.record.clone()));
        let digest: String = Sha256::digest(record).iter().map(|byte| format!("{byte:02x}")).collect();
        format!("{GROUP_VERSION}:{digest}")
    }
}

/// Three numbers of the record, as a colour with alpha 1.
fn color(value: &Value) -> Option<[f32; 4]> {
    let numbers: Option<Vec<f32>> = value.as_array()?.iter().map(|v| v.as_f64().map(|v| v as f32)).collect();
    let [r, g, b, ..] = numbers?[..] else { return None };
    Some([r, g, b, 1.0])
}

/// The place in [`CHANNELS`] and [`DECALS`] that a palette input reads, and its part.
fn entry(input: &GraphInput) -> Option<(usize, PalettePart)> {
    let entry = usize::try_from(input.entry?).ok()?.checked_sub(1)?;
    (input.class == InputClass::PaletteEntry && entry < DECALS.len()).then_some((entry, input.part?))
}

/// The output of the group that gives a palette input (`palette_output`).
fn output_name(input: &GraphInput) -> Option<String> {
    let (entry, part) = entry(input)?;
    Some(match part {
        PalettePart::Diffuse => CHANNELS[entry].to_string(),
        PalettePart::Specular => specular_output(CHANNELS[entry]),
        PalettePart::Gloss => gloss_output(CHANNELS[entry]),
        PalettePart::Decal => decal_output(DECALS[entry]),
        PalettePart::Glass => color_output("Glass"),
    })
}

/// The output of the palette node with the colour of a channel, by its name in a material record
/// (`_palette_color_socket`).
pub(crate) fn channel_output(tree: &NodeTree, node: usize, channel: &str) -> usize {
    let known = CHANNELS.into_iter().find(|known| known.to_lowercase() == channel);
    output(tree, node, &color_output(known.unwrap_or(CHANNELS[0])))
}

fn color_output(channel: &str) -> String {
    if channel == "Glass" { "Glass Color".into() } else { channel.into() }
}

fn specular_output(channel: &str) -> String {
    format!("{channel} SpecColor")
}

fn gloss_output(channel: &str) -> String {
    format!("{channel} Glossiness")
}

fn decal_output(channel: &str) -> String {
    format!("Decal {channel}")
}

impl Library {
    /// The group of the palette, made at its first use.
    pub(crate) fn palette(&mut self, ptrs: &mut PtrAlloc, palette: &Palette) -> usize {
        self.group(&palette.group_name()).unwrap_or_else(|| {
            let group = self.palette_group(ptrs, palette);
            self.insert(group, None)
        })
    }

    fn palette_group(&mut self, ptrs: &mut PtrAlloc, palette: &Palette) -> NodeGroup {
        let mut outputs = vec![("Decal Color".to_string(), BLACK), ("Decal Alpha".to_string(), SocketValue::Float(0.0))];
        outputs.extend(DECALS.map(|channel| (decal_output(channel), BLACK)));
        for channel in CHANNELS {
            outputs.push((color_output(channel), BLACK));
            outputs.push((specular_output(channel), BLACK));
            outputs.push((gloss_output(channel), SocketValue::Float(0.0)));
        }
        // The outputs are made before the input, and the identifiers count in that order.
        let outputs: Vec<_> = outputs.into_iter().enumerate().map(|(uid, (name, value))| interface_socket(uid, name, value)).collect();
        let input = interface_socket(outputs.len(), DECAL_UV.into(), SocketValue::Vector([0.0; 3]));
        let mut group = NodeGroup::with_sockets(ptrs, &palette.group_name(), vec![input], outputs);

        let source = group.input_node(ptrs, [-900.0, -120.0]);
        let target = group.output_node(ptrs, [520.0, -120.0]);
        let mut body = PaletteBody { builder: Builder { ptrs, tree: &mut group.tree }, target };
        if let Some((path, color_space)) = palette.decal {
            body.decal(self, palette, source, path, color_space);
        }
        let mut y = 240.0;
        for channel in CHANNELS {
            body.color(&color_output(channel), palette.color(channel), y);
            body.color(&specular_output(channel), palette.specular(channel), y - 120.0);
            body.value(&gloss_output(channel), palette.gloss(channel), y - 240.0);
            y -= 380.0;
        }
        for (index, channel) in DECALS.into_iter().enumerate() {
            body.color(&decal_output(channel), palette.decal_color(channel), -1280.0 - 120.0 * index as f32);
        }
        group.set_properties(ptrs, vec![(PROP_SIGNATURE.to_string(), IdPropValue::String(palette.signature()))]);
        group
    }
}

const BLACK: SocketValue = SocketValue::Color([0.0, 0.0, 0.0, 1.0]);

fn interface_socket(uid: usize, name: String, value: SocketValue) -> SocketSpec {
    let no_limits = SocketRange { subtype: 0, min: f32::MIN, max: f32::MAX };
    let range = matches!(value, SocketValue::Float(_) | SocketValue::Vector(_)).then_some(no_limits);
    SocketSpec { identifier: format!("Socket_{uid}").into(), name: name.into(), value, idname: None, range, flag: 0 }
}

/// The inside of the group while it is made.
struct PaletteBody<'a> {
    builder: Builder<'a>,
    /// The Group Output node.
    target: usize,
}

impl PaletteBody<'_> {
    /// The decal texture in the colours of the palette.
    fn decal(&mut self, library: &mut Library, palette: &Palette, source: usize, path: &str, color_space: &'static str) {
        let adaptor = library.fixed(self.builder.ptrs, DECAL_ADAPTOR_GROUP);
        let texture = self.builder.add("ShaderNodeTexImage");
        let image = library.image_file(self.builder.ptrs, path, color_space, ImageKind::Color);
        let node = self.builder.tree.node_mut(texture);
        (node.id_ptr, node.location) = (image, [-900.0, -520.0]);
        self.builder.link((source, 0), (texture, 0));

        let converter = self.builder.tree.group_node(self.builder.ptrs, "DecalConverter", &library.groups[adaptor], [-420.0, -420.0]);
        for channel in DECALS {
            let tint = input(self.builder.tree, converter, &format!("Decal {channel} Tint"));
            let color = palette.decal_color(channel).unwrap_or([1.0; 4]);
            self.builder.tree.set_input((converter, tint), SocketValue::Color(color)).expect("the tint is a colour");
        }
        let image = input(self.builder.tree, converter, "Image");
        self.builder.link((texture, 0), (converter, image));
        for name in ["Color", "Alpha"] {
            let from = output(self.builder.tree, converter, name);
            let to = input(self.builder.tree, self.target, &format!("Decal {name}"));
            self.builder.link((converter, from), (self.target, to));
        }
    }

    /// The package has no value: no node. The output stays, so a paint change keeps the links.
    fn color(&mut self, name: &str, value: Option<[f32; 4]>, y: f32) {
        if let Some(value) = value {
            self.constant("ShaderNodeRGB", name, SocketValue::Color(value), y);
        }
    }

    fn value(&mut self, name: &str, value: Option<f32>, y: f32) {
        if let Some(value) = value {
            self.constant("ShaderNodeValue", name, SocketValue::Float(value), y);
        }
    }

    fn constant(&mut self, idname: &str, name: &str, value: SocketValue, y: f32) {
        let node = self.builder.add(idname);
        let made = self.builder.tree.node_mut(node);
        (made.label, made.location) = (name.to_string(), [120.0, y]);
        self.builder.tree.set_output((node, 0), value);
        let to = input(self.builder.tree, self.target, name);
        self.builder.link((node, 0), (self.target, to));
    }
}

/// The node of the palette in a material, with the UV map of its decal.
pub(crate) fn palette_node(builder: &mut Builder, group: &NodeGroup, palette: &Palette) -> usize {
    let name = format!("STARBREAKER_PALETTE_{}", palette.scope.to_uppercase());
    let node = builder.tree.group_node(builder.ptrs, &name, group, [0.0; 2]);
    builder.tree.node_mut(node).label = "StarBreaker Palette".into();
    let uv = builder.add_as("ShaderNodeUVMap", "STARBREAKER_PALETTE_DECAL_UV");
    builder.set(uv, "uv_map", Setting::Text("UVMap"));
    builder.tree.node_mut(uv).label = "StarBreaker Palette Decal UV".into();
    let decal_uv = input(builder.tree, node, DECAL_UV);
    builder.link((uv, 0), (node, decal_uv));
    node
}

/// The output of the palette node that gives `input`.
pub(crate) fn palette_output(tree: &NodeTree, node: usize, input: &GraphInput) -> usize {
    let name = output_name(input).unwrap_or_else(|| panic!("palette input `{}` has no channel", input.name));
    output(tree, node, &name)
}

fn input(tree: &NodeTree, node: usize, name: &str) -> usize {
    let found = tree.node_ref(node).inputs().position(|socket| socket.name == name);
    found.unwrap_or_else(|| panic!("the palette nodes have no input {name}"))
}

fn output(tree: &NodeTree, node: usize, name: &str) -> usize {
    let found = tree.node_ref(node).outputs().position(|socket| socket.name == name);
    found.unwrap_or_else(|| panic!("the palette nodes have no output {name}"))
}
