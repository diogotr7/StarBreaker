//! The mip group of an image, which a `sample_level` read uses, and any read of a material that is seen from far away
//! (`far_texture.rs`): the port of
//! `importer/graph_emit_mip.py` at the tag `last-material-builder`, which has the reasons.
//!
//! [`Library::add_mips`] makes the packed mip images and the groups that a graph needs.
//! `mip_chain` has the pixels.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeGroup, SocketValue};
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{GraphInput, InputClass, OpKind, ShaderGraph};

use crate::builder::{Builder, Constant, Setting};
use crate::far_texture::uv_repeats;
use crate::layout::arrange;
use crate::library::Library;
use crate::material::MaterialInputs;
use crate::mip_chain::{mip_pngs, read_png};

const PROP_MIP_SOURCE: &str = "starbreaker_mip_source";
const PROP_MIP_LEVEL: &str = "starbreaker_mip_level";
const PROP_MIP_SIZE: &str = "starbreaker_mip_size";
const PROP_MIP_VERSION: &str = "starbreaker_mip_version";
/// The version of the group.
const MIP_GROUP_VERSION: i32 = 2;

impl Library {
    /// Make the mip group of each texture that `graph` reads at a level. `textures` as in
    /// [`MaterialInputs`](crate::MaterialInputs); `read` gives the file of a texture input.
    /// `Err`: a file that the exporter cannot make mips of. Then the library has nothing new.
    pub fn add_mips(
        &mut self, ptrs: &mut PtrAlloc, graph: &ShaderGraph, textures: &FxHashMap<&str, Option<String>>, read: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<(), String> {
        let ops = graph.regions.iter().flat_map(|region| &region.ops).chain(&graph.ops);
        let names: Vec<_> = ops.filter(|op| op.op == OpKind::SampleLevel).filter_map(|op| op.texture.as_deref()).collect();
        let mut images = Vec::new();
        for input in graph.inputs.iter().filter(|input| names.contains(&&*input.name)) {
            let path = textures[&*input.name].as_deref().ok_or_else(|| format!("mip images: texture `{}` has no image", input.name))?;
            if self.has_mips(path, input) {
                continue;
            }
            let file = read(&input.name).ok_or_else(|| format!("mip images: texture `{}` cannot be read", input.name))?;
            images.push((path, input, read_png(&file).map_err(|error| format!("mip images: texture `{}`: {error}", input.name))?));
        }
        for (path, input, image) in images {
            if !self.has_mips(path, input) {
                self.make_mips(ptrs, path, input, &image);
            }
        }
        Ok(())
    }

    /// Make the mip group of each texture that a material with [`MaterialInputs::shrinks_textures`] reads. `read` as in
    /// [`Library::add_mips`]. Gives why a texture has none: the material then reads its full image at any distance.
    pub fn add_smaller_textures(
        &mut self, ptrs: &mut PtrAlloc, graph: &ShaderGraph, material: &MaterialInputs, read: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Vec<String> {
        let repeats = uv_repeats(graph, material);
        let (shrunk, full): (Vec<_>, Vec<_>) = graph.ops.iter().filter(|op| op.op == OpKind::Sample).partition(|op| repeats.contains_key(&*op.id));
        let [shrunk, full] = [shrunk, full].map(|ops| ops.into_iter().filter_map(|op| op.texture.as_deref()).collect::<Vec<_>>());
        let mut refused = Vec::new();
        for input in graph.inputs.iter().filter(|input| input.class == InputClass::Texture) {
            if full.contains(&&*input.name) {
                refused.push(format!("texture `{}`: how often it repeats on the UV set is not known", input.name));
            }
            if !shrunk.contains(&&*input.name) {
                continue;
            }
            let Some(path) = material.textures[&*input.name].as_deref().filter(|path| !self.has_mips(path, input)) else { continue };
            match read(&input.name).ok_or_else(|| "it cannot be read".to_string()).and_then(|file| read_png(&file)) {
                Ok(image) => self.make_mips(ptrs, path, input, &image),
                Err(error) => refused.push(format!("texture `{}`: {error}", input.name)),
            }
        }
        refused
    }

    /// The mip group of the image that `input` reads, if it has one.
    pub(crate) fn find_mips(&self, path: &str, input: &GraphInput) -> Option<usize> {
        self.mip_groups.get(&self.find_image(path, input)?).copied()
    }

    fn has_mips(&self, path: &str, input: &GraphInput) -> bool {
        self.find_mips(path, input).is_some()
    }

    /// The mip group of the image that `input` reads. The caller has called [`Library::add_mips`].
    pub(crate) fn mip_group(&self, path: &str, input: &GraphInput) -> usize {
        self.find_mips(path, input).expect("`add_mips` made the group")
    }

    fn make_mips(&mut self, ptrs: &mut PtrAlloc, path: &str, input: &GraphInput, pixels: &image::RgbaImage) {
        let source = self.image(ptrs, Some(path), input);
        let name = self.images.iter().find(|image| image.ptr == source).expect("the image is in the library").name.clone();
        let size = IdPropValue::IntArray(vec![pixels.width() as i32, pixels.height() as i32]);
        let mut levels = vec![source];
        for (index, file) in mip_pngs(pixels).into_iter().enumerate() {
            let level = index as i32 + 1;
            let properties = vec![
                (PROP_MIP_SOURCE.into(), IdPropValue::String(name.clone())),
                (PROP_MIP_LEVEL.into(), IdPropValue::Int(level)),
                (PROP_MIP_SIZE.into(), size.clone()),
            ];
            levels.push(self.packed_image(ptrs, format!("{name} mip{level}"), file, input, properties));
        }
        let mut group = mip_group(ptrs, &format!("SB Mip {name}"), &levels, pixels.width());
        let properties = vec![
            (PROP_MIP_SOURCE.into(), IdPropValue::String(name)),
            (PROP_MIP_SIZE.into(), size),
            (PROP_MIP_VERSION.into(), IdPropValue::Int(MIP_GROUP_VERSION)),
        ];
        group.set_properties(ptrs, properties);
        let index = self.insert(group, None);
        self.mip_groups.insert(source, index);
    }
}

/// The nodes in a fixed order, which gives their names. `levels`: the image of each level.
///
/// Cycles runs the nodes in this order, and each result has a place on its stack until the last node that reads it. So an image comes just
/// before its mix, the smallest first: then an image of any size needs the same few places (WOR-5028). The mix is one of colours, as the
/// images are: a link between two types is a node that runs after all others, and all images wait for it.
fn mip_group(ptrs: &mut PtrAlloc, name: &str, levels: &[u64], width: u32) -> NodeGroup {
    let (vector, float) = (SocketValue::Vector([0.0; 3]), SocketValue::Float(0.0));
    let mut group = NodeGroup::new(ptrs, name, &[("UV", vector), ("Level", float)], &[("Color", vector), ("Alpha", float)]);
    let input = group.input_node(ptrs, [0.0; 2]);
    let output = group.output_node(ptrs, [0.0; 2]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let read = |builder: &mut Builder, level: usize| {
        let read = builder.add("ShaderNodeTexImage");
        let node = builder.tree.node_mut(read);
        node.id_ptr = levels[level];
        node.label = format!("Level {level}");
        builder.link((input, 0), (read, 0));
        read
    };
    let math = |builder: &mut Builder, operation, clamp| {
        let node = builder.math(operation, 2, "");
        builder.set(node, "use_clamp", Setting::Bool(clamp));
        node
    };
    let last = levels.len().checked_sub(1).expect("an image has level 0");
    let offset = (last > 0).then(|| {
        let offset = math(&mut builder, "ADD", false);
        builder.tree.node_mut(offset).label = "Image level".into();
        builder.link((input, 1), (offset, 0));
        builder.set_input((offset, 1), Constant::Float(f64::from(width).log2()));
        offset
    });
    let smallest = read(&mut builder, last);
    let (mut color, mut alpha) = ((smallest, 0), (smallest, 1));
    for (level, offset) in (0..last).rev().zip(offset.into_iter().cycle()) {
        // clamp(L - level, 0, 1): the weight of the levels above this one.
        let fraction = math(&mut builder, "SUBTRACT", true);
        builder.link((offset, 0), (fraction, 0));
        builder.set_input((fraction, 1), Constant::Float(level as f64));
        let image = read(&mut builder, level);
        let mut mix = |data_type, [first, second, result]: [usize; 3], below, above| {
            let node = builder.add("ShaderNodeMix");
            builder.set(node, "data_type", Setting::Text(data_type));
            builder.set(node, "clamp_factor", Setting::Bool(false));
            builder.use_sockets(node, &[0, first, second], &[result]);
            builder.link((fraction, 0), (node, 0));
            builder.link(below, (node, first));
            builder.link(above, (node, second));
            (node, result)
        };
        color = mix("RGBA", [6, 7, 2], (image, 0), color);
        alpha = mix("FLOAT", [2, 3, 0], (image, 1), alpha);
    }
    builder.link(color, (output, 0));
    builder.link(alpha, (output, 1));
    arrange(&mut group.tree);
    group
}
