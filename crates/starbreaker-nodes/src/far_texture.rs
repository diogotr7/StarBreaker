//! Smaller textures far from the camera, for a material with [`MaterialInputs::shrinks_textures`](crate::MaterialInputs): Blender
//! reads the full image at any distance. A rock that takes snow by the slope of its small bumps then mixes snow and rock in each
//! far pixel, and is grey where that of the game is white (WOR-4856).
//!
//! [`uv_scales`] finds how often each texture repeats on the UV set, from the graph and the values of the material.
//! [`Library::texture_level_group`] gives the level of a texture that repeats one time, for `mip.rs`. It reads the active
//! camera, its lens and the size of the picture, so a moved camera needs no new export.
//!
//! The rule is that of the game's texture streamer (WOR-4923), with no rounding, so that the size changes smoothly:
//! `level = log2(size * pixel * sqrt(uv_density) * repeats * 1.1547) - 1`. `pixel` is the length of one pixel of the picture on
//! the surface, in the metres of the model. The game takes one distance for the whole object, where this has that of the point.
//! On its graphics card the game goes on to smaller sizes by the pixel too.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::tidy::eval::{evaluate, GraphInputs, Val};
use starbreaker_shadergraph::{GraphInput, InputClass, MeshAttribute, OpKind, ShaderGraph, ValueType};

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::emit::pixel_angle;
use crate::layout::arrange;
use crate::library::Library;
use crate::material::MaterialInputs;

/// The point attribute that the exporter writes: UV area on one square metre of the submesh.
pub const UV_DENSITY_ATTRIBUTE: &str = "starbreaker_uv_density";
/// Two numbers of the streamer. They are in the program, not in the game data (5.0.205.33738, WOR-4923): a factor on the size of a
/// pixel, and `r_texturesStreamingMinLodBias`, the level that it may add while the graphics card has memory.
const PIXEL_FACTOR: f64 = 1.1547;
const LEVEL_BIAS: f64 = -1.0;
/// Blender's logarithm of 0 is 0, so a pixel of no size (no camera, or a mesh with no density) has this one: the full image.
const NO_PIXEL: f64 = 1e-30;
/// The change of the UV set between the points that [`uv_scales`] compares.
const UV_STEP: f32 = 1.0 / 1024.0;

/// Texture read -> how often the texture repeats on a UV square, as a length: the root of the change of area. A read that the UV set does not
/// move over an area, such as one in a colour table, is not in it.
pub(crate) fn uv_scales<'g>(graph: &'g ShaderGraph, material: &MaterialInputs) -> FxHashMap<&'g str, f64> {
    let inputs: FxHashMap<&str, &GraphInput> = graph.inputs.iter().map(|input| (&*input.name, input)).collect();
    let read_at = |uv: [f32; 2]| {
        let mut probe = Probe { inputs: &inputs, material, uv, reads: Vec::new() };
        evaluate(graph, &mut probe).map(|_| probe.reads)
    };
    let [Ok(start), Ok(along_u), Ok(along_v)] = [[0.0, 0.0], [UV_STEP, 0.0], [0.0, UV_STEP]].map(read_at) else {
        return FxHashMap::default(); // `refusal` has refused the graph
    };
    // The evaluator does the operations in their order. Only a texture of the engine can be read in a region.
    let is_material = |name: &str| inputs[name].class == InputClass::Texture;
    let samples = graph.ops.iter().filter(|op| op.op == OpKind::Sample && op.texture.as_deref().is_some_and(is_material));
    let places = start.into_iter().zip(along_u).zip(along_v);
    samples.zip(places).filter_map(|(op, ((start, u), v))| {
        let step = |to: [f32; 3]| [0, 1].map(|axis| f64::from((to[axis] - start[axis]) / UV_STEP));
        let ([ux, uy], [vx, vy]) = (step(u), step(v));
        let scale = (ux * vy - uy * vx).abs().sqrt();
        (scale > 0.0 && scale.is_finite()).then_some((&*op.id, scale))
    }).collect()
}

/// The inputs of a graph at one point of the UV set. All else that is not in the material is 0.
struct Probe<'a> {
    inputs: &'a FxHashMap<&'a str, &'a GraphInput>,
    material: &'a MaterialInputs<'a>,
    uv: [f32; 2],
    /// Where the graph has read the textures of the material.
    reads: Vec<[f32; 3]>,
}

impl GraphInputs for Probe<'_> {
    fn value(&mut self, name: &str, value_type: ValueType) -> Val {
        let input = self.inputs[name];
        if input.class == InputClass::MeshAttribute && input.attribute == Some(MeshAttribute::Uv) {
            return Val::V([self.uv[0], self.uv[1], 0.0]);
        }
        let is_of_material = matches!(input.class, InputClass::Parameter | InputClass::PackedField);
        match (is_of_material.then(|| self.material.constant(input)).flatten(), value_type) {
            (Some(Constant::Float(value)), _) => Val::F(value as f32),
            (Some(Constant::Vector(value)), _) => Val::V(value.map(|part| part as f32)),
            (_, ValueType::Float) => Val::F(0.0),
            (_, ValueType::Vector) => Val::V([0.0; 3]),
        }
    }

    fn sample(&mut self, name: &str, uv: [f32; 3]) -> [f32; 4] {
        if self.inputs[name].class == InputClass::Texture {
            self.reads.push(uv);
        }
        [0.5; 4]
    }
}

impl Library {
    /// The group with the level of a texture that repeats one time on the UV set, relative to a texture one texel wide.
    pub(crate) fn texture_level_group(&mut self, ptrs: &mut PtrAlloc) -> usize {
        const NAME: &str = "SB Texture Level";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let mut group = NodeGroup::new(ptrs, NAME, &[], &[("Level", SocketValue::Float(0.0))]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let socket = Operand::Socket;
        let number = |value| Operand::Constant(Constant::Float(value));

        let camera = builder.add("ShaderNodeCameraData");
        let distance = builder.output(camera, "View Distance");
        let [perspective, orthographic] = pixel_angle(&mut builder, 0);
        let pixel = builder.number("MULTIPLY_ADD", &[socket(distance), socket(perspective), socket(orthographic)], "Pixel Size");
        // The instance has the size of the object and the unit of the scene.
        let own = builder.labelled("ShaderNodeVectorTransform", "Object Units");
        for (name, value) in [("vector_type", "VECTOR"), ("convert_from", "WORLD"), ("convert_to", "OBJECT")] {
            builder.set(own, name, Setting::Text(value));
        }
        builder.set_input((own, 0), Constant::Vector([0.0, 0.0, 1.0]));
        let length = builder.labelled("ShaderNodeVectorMath", "Object Units");
        builder.set(length, "operation", Setting::Text("LENGTH"));
        builder.use_sockets(length, &[0], &[1]);
        builder.link((own, 0), (length, 0));
        let pixel = builder.number("MULTIPLY", &[socket(pixel), socket((length, 1))], "Pixel Size, metres of the model");
        let density = builder.labelled("ShaderNodeAttribute", "UV Density");
        builder.set(density, "attribute_type", Setting::Text("GEOMETRY"));
        builder.set(density, "attribute_name", Setting::Text(UV_DENSITY_ATTRIBUTE));
        let density = builder.output(density, "Fac");
        let sheets = builder.number("SQRT", &[socket(density)], "UV On One Metre");
        let pixel = builder.number("MULTIPLY", &[socket(pixel), socket(sheets)], "Pixel Size, UV");
        let pixel = builder.number("MULTIPLY", &[socket(pixel), number(PIXEL_FACTOR)], "Pixel Size, UV");
        let pixel = builder.number("MAXIMUM", &[socket(pixel), number(NO_PIXEL)], "Pixel Size, UV");
        let level = builder.number("LOGARITHM", &[socket(pixel), number(2.0)], "Level");
        let level = builder.number("ADD", &[socket(level), number(LEVEL_BIAS)], "Level");
        builder.link(level, (output, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

/// The levels of the textures of one material: one node for each number of repeats.
#[derive(Debug, Default)]
pub(crate) struct Levels {
    base: Option<SocketRef>,
    made: Vec<(f64, SocketRef)>,
}

impl Levels {
    /// The level of a texture that repeats `scale` times. `base` adds the node of [`Library::texture_level_group`].
    pub fn of(&mut self, builder: &mut Builder, scale: f64, base: impl FnOnce(&mut Builder) -> SocketRef) -> SocketRef {
        if let Some((_, level)) = self.made.iter().find(|(made, _)| *made == scale) {
            return *level;
        }
        let base = *self.base.get_or_insert_with(|| base(builder));
        let level = builder.number("ADD", &[base.into(), scale.log2().into()], "Texture Level");
        self.made.push((scale, level));
        level
    }
}

#[cfg(test)]
mod tests;
