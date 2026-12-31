//! Smaller textures far from the camera, for a material with [`MaterialInputs::shrinks_textures`](crate::MaterialInputs): Blender
//! reads the full image at any distance. A rock that takes snow by the slope of its small bumps then mixes snow and rock in each
//! far pixel, and is grey where that of the game is white (WOR-4856).
//!
//! [`uv_repeats`] finds how often each texture repeats on the UV set, from the graph and the values of the material.
//! [`Library::texture_level_group`] gives the level of a texture that repeats one time, for `mip.rs`. It reads the active
//! camera, its lens and the size of the picture, so a moved camera needs no new export.
//!
//! The rule: `level = log2(size * pixel * sqrt(uv_density) * repeats)`, so that one texel is as large as one pixel. `pixel` is the
//! length of one pixel of the picture on the surface, in the metres of the model. This is what the graphics card of the game does: the
//! shader reads with no bias (`Sample` in `Organic`) and with `r_TexAnisotropy` 16, which takes the short side of the pixel. The game
//! loads one size more than that (`r_texturesStreamingMinLodBias` -1 and a factor of 1.1547, WOR-4923), so what it loads is not
//! what limits the picture.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::tidy::eval::{evaluate, GraphInputs, Val};
use starbreaker_shadergraph::{GraphInput, InputClass, MeshAttribute, OpKind, Ref, ShaderGraph, ValueType};

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::emit::{object_value, pixel_angle};
use crate::layout::arrange;
use crate::library::Library;
use crate::material::MaterialInputs;

/// The point attribute that the exporter writes: UV area on one square metre of the submesh.
pub const UV_DENSITY_ATTRIBUTE: &str = "starbreaker_uv_density";
/// Blender's logarithm of 0 is 0, so a pixel of no size (no camera, or a mesh with no density) has this one: the full image.
const NO_PIXEL: f64 = 1e-30;
/// The change of the UV set between the points that [`uv_repeats`] compares.
const UV_STEP: f32 = 1.0 / 1024.0;
/// Two scales are the same up to this. The evaluator has 32-bit numbers, and a step of [`UV_STEP`] keeps 13 bits of them.
const RATIO_ERROR: f64 = 1.0 / 1024.0;

/// How often a texture repeats on a UV square, as a length: the root of the change of area.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Repeats<'g> {
    /// For an object that has 1 for each value of `by`.
    scale: f64,
    /// The values of the object that it is multiplied by: a large rock repeats its layers more often.
    by: Vec<&'g GraphInput>,
}

/// Texture read -> its repeats. Not in it: a read with a level of its own (`sample_level`), one that the UV set does not move over an
/// area, such as one in a colour table, and one that a value of the object changes in another way than by a multiplication.
pub(crate) fn uv_repeats<'g>(graph: &'g ShaderGraph, material: &MaterialInputs) -> FxHashMap<&'g str, Repeats<'g>> {
    let inputs: FxHashMap<&str, &GraphInput> = graph.inputs.iter().map(|input| (&*input.name, input)).collect();
    let scales = |doubled: Option<&str>| -> Option<Vec<f64>> {
        let read_at = |uv: [f32; 2]| {
            let mut probe = Probe { inputs: &inputs, material, doubled, uv, reads: Vec::new() };
            evaluate(graph, &mut probe).ok().map(|_| probe.reads)
        };
        let (start, along_u, along_v) = (read_at([0.0, 0.0])?, read_at([UV_STEP, 0.0])?, read_at([0.0, UV_STEP])?);
        Some(start.into_iter().zip(along_u).zip(along_v).map(|((start, u), v)| {
            let step = |to: [f32; 3]| [0, 1].map(|axis| f64::from((to[axis] - start[axis]) / UV_STEP));
            let ([ux, uy], [vx, vy]) = (step(u), step(v));
            (ux * vy - uy * vx).abs().sqrt()
        }).collect())
    };
    let Some(plain) = scales(None) else { return FxHashMap::default() }; // `refusal` has refused the graph
    let objects = graph.inputs.iter().filter(|input| input.class == InputClass::ObjectValue);
    let objects: Vec<_> = objects.filter_map(|input| Some((input, scales(Some(&input.name))?))).collect();
    // The evaluator does the operations in their order. Only a texture of the engine can be read in a region.
    let is_material = |name: &str| inputs[name].class == InputClass::Texture;
    let reads = graph.ops.iter().filter(|op| op.texture.as_deref().is_some_and(is_material));
    // `Probe` has seen each read, so one with a level of its own (`sample_level`) goes out only after the pairs are made.
    let samples = reads.zip(plain).enumerate().filter(|(_, (op, _))| op.op == OpKind::Sample);
    samples.filter(|(_, (_, scale))| *scale > 0.0 && scale.is_finite()).filter_map(|(index, (op, scale))| {
        let mut repeats = Repeats { scale, by: Vec::new() };
        for (input, doubled) in &objects {
            let is = |factor: f64| (doubled[index] / scale - factor).abs() < RATIO_ERROR;
            match input.default {
                _ if is(1.0) => {}
                Some(Ref::Float(default)) if default > 0.0 && is(2.0) => {
                    repeats.scale /= default;
                    repeats.by.push(*input);
                }
                _ => return None,
            }
        }
        Some((&*op.id, repeats))
    }).collect()
}

/// The inputs of a graph at one point of the UV set. All else that is not in the material and not a value of the object is 0.
struct Probe<'a> {
    inputs: &'a FxHashMap<&'a str, &'a GraphInput>,
    material: &'a MaterialInputs<'a>,
    /// The value of the object that is two times its default, or 1 where that is 0. The others have their default.
    doubled: Option<&'a str>,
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
        if input.class == InputClass::ObjectValue {
            let value = |default: f64| match self.doubled == Some(name) {
                true if default == 0.0 => 1.0,
                true => 2.0 * default as f32,
                false => default as f32,
            };
            return match input.default {
                Some(Ref::Float(default)) => Val::F(value(default)),
                Some(Ref::Vector(default)) => Val::V(default.map(value)),
                _ => unreachable!("the contract has a default for each value of the object"),
            };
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
        let pixel = builder.number("MAXIMUM", &[socket(pixel), number(NO_PIXEL)], "Pixel Size, UV");
        let level = builder.number("LOGARITHM", &[socket(pixel), number(2.0)], "Level");
        builder.link(level, (output, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

/// The levels of the textures of one material: one node for each number of repeats.
#[derive(Debug, Default)]
pub(crate) struct Levels<'g> {
    /// The level of a texture that repeats one time, times these values of the object.
    bases: Vec<(Vec<&'g GraphInput>, SocketRef)>,
    made: Vec<(Repeats<'g>, SocketRef)>,
}

impl<'g> Levels<'g> {
    /// The level of a texture with these repeats. `base` adds the node of [`Library::texture_level_group`].
    pub fn of(&mut self, builder: &mut Builder, repeats: &Repeats<'g>, base: impl FnOnce(&mut Builder) -> SocketRef) -> SocketRef {
        if let Some((_, level)) = self.made.iter().find(|(made, _)| made == repeats) {
            return *level;
        }
        if self.bases.is_empty() {
            self.bases.push((Vec::new(), base(builder)));
        }
        let made = self.bases.iter().find(|(by, _)| *by == repeats.by).map(|(_, level)| *level);
        let level = made.unwrap_or_else(|| {
            let level = repeats.by.iter().fold(self.bases[0].1, |level, input| {
                let value = object_value(builder, input);
                let more = builder.number("LOGARITHM", &[value.into(), 2.0.into()], "Levels of the object");
                builder.number("ADD", &[level.into(), more.into()], "Levels of the object")
            });
            self.bases.push((repeats.by.clone(), level));
            level
        });
        let level = builder.number("ADD", &[level.into(), repeats.scale.log2().into()], "Texture Level");
        self.made.push((repeats.clone(), level));
        level
    }
}

#[cfg(test)]
mod tests;
