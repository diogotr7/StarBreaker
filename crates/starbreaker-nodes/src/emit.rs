//! The node groups of a plan: the port of `importer/graph_emit.py` at the tag
//! `last-material-builder`, which has the reasons.
//!
//! [`stage_groups`] gives the stage groups of a variant and makes the ones that the
//! [`Library`] does not have, with the region groups in them. [`Body`] adds the nodes of
//! one group in the order of that file: Blender numbers nodes of one type in the order they are
//! made, and the numbers are in their names. `attributes` has the mesh attributes, with the mesh
//! steps in `steps` and the pixel derivatives in `pixel`; `view` has the camera and scene inputs; `object_value` the values of the instance;
//! `operations` names the settings of the math nodes; `axes` leaves no component unread. `parity`
//! compares all of it with what that file made, and `scene_unit` reads it in a scene that is not in metres.

mod attributes;
mod axes;
mod object_value;
mod operations;
#[cfg(test)]
mod parity;
mod pixel;
#[cfg(test)]
mod scene_unit;
mod steps;
mod view;

pub use attributes::{BOX_AXIS_ATTRIBUTES, BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE, COLOR_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE, UNPACKED_COLOR_ATTRIBUTE, VERTEX_COLOR};
pub(crate) use object_value::object_value;
pub use object_value::object_value_attribute;
pub(crate) use pixel::pixel_angle;
pub use view::View;

use operations::{math_operation, vector_operation};
use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue, SOCK_HIDDEN};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::{Encoding, GraphInput, InputClass, MeshAttribute, Op, OpKind, OpOutputs, Ref, Region, ShaderGraph, Signature, ValueType};

use crate::builder::{group_node_name, Builder, Constant, Operand, Setting};
use crate::layout::arrange;
use crate::library::Library;
use crate::names::{group_marks, region_group_name, region_key, stage_names};
use crate::plan::{Key, Plan, Stage};

/// Game coordinate (V down) <-> Blender coordinate (V up): `v * scale + offset`.
const V_FLIP: [[f64; 3]; 2] = [[1.0, -1.0, 1.0], [0.0, 1.0, 0.0]];
/// The decode of a `signed` texture.
const SIGNED: [[f64; 3]; 2] = [[2.0; 3], [-1.0; 3]];
/// `sizeof(bNode.label)` without the NUL. Blender cuts a longer one.
const LABEL_BYTES: usize = 63;
const GEOMETRY: &str = "ShaderNodeNewGeometry";
const CAMERA: &str = "ShaderNodeCameraData";

/// The exporter writes the UV layers with these names.
pub fn uv_layer(attribute: MeshAttribute) -> &'static str {
    if attribute == MeshAttribute::Uv2 { "UVMap.001" } else { "UVMap" }
}

/// A label as Blender keeps it.
pub fn label(text: &str) -> String {
    text[..text.floor_char_boundary(LABEL_BYTES)].to_string()
}

/// The indices in the library of the stage groups. `textures`: as in [`MaterialInputs`](crate::MaterialInputs).
pub fn stage_groups<'g>(
    library: &mut Library, ptrs: &mut PtrAlloc, graph: &'g ShaderGraph, plan: &Plan<'g>, textures: &FxHashMap<&'g str, Option<String>>,
) -> Vec<usize> {
    if let Some(groups) = library.variants.get(&graph.variant_key) {
        return groups.clone();
    }
    let names = stage_names(&graph.family, &graph.variant_key, plan.stages.len(), |name| library.is_taken(name, &graph.variant_key));
    let inputs: FxHashMap<&'g str, &'g GraphInput> = graph.inputs.iter().map(|input| (&*input.name, input)).collect();
    let ops: FxHashMap<&'g str, &'g Op> = graph.ops.iter().map(|op| (&*op.id, op)).collect();
    let mut emitter = Emitter { library, ptrs, inputs, textures, regions: FxHashMap::default() };
    for region in &graph.regions {
        let key = region_key(&graph.family, region, &graph.inputs);
        let name = region_group_name(&graph.family, &key, &region.name);
        let index = emitter.library.group(&name).unwrap_or_else(|| {
            let sockets_in: Vec<_> = region.inputs.iter().map(|s| (&*s.name, s.value_type)).collect();
            let sockets_out: Vec<_> = region.outputs.iter().map(|s| (&*s.name, s.value_type)).collect();
            emitter.group(&name, &key, &sockets_in, &sockets_out, |body| body.region(region))
        });
        emitter.regions.insert(&region.name, (region, index));
    }
    let groups: Vec<usize> = names
        .iter()
        .zip(&plan.stages)
        .map(|(name, stage)| {
            let sockets_in: Vec<_> = stage.inputs.iter().map(|s| (&*s.name, s.value_type)).collect();
            let sockets_out: Vec<_> = stage.outputs.iter().map(|s| (&*s.name, s.value_type)).collect();
            emitter.group(name, &graph.variant_key, &sockets_in, &sockets_out, |body| body.stage(stage, &ops))
        })
        .collect();
    library.variants.insert(graph.variant_key.clone(), groups.clone());
    groups
}

/// What all groups of one variant share.
struct Emitter<'a, 'g> {
    library: &'a mut Library,
    ptrs: &'a mut PtrAlloc,
    inputs: FxHashMap<&'g str, &'g GraphInput>,
    textures: &'a FxHashMap<&'g str, Option<String>>,
    /// Region -> the region and its group.
    regions: FxHashMap<&'g str, (&'g Region, usize)>,
}

impl<'g> Emitter<'_, 'g> {
    fn group<'n>(
        &mut self, name: &str, key: &str, inputs: &[(&'n str, ValueType)], outputs: &[(&'n str, ValueType)], fill: impl FnOnce(&mut Body<'_, 'g>),
    ) -> usize {
        let zeros = |sockets: &[(&'n str, ValueType)]| -> Vec<(&'n str, SocketValue)> {
            sockets.iter().map(|&(name, value_type)| (name, zero(value_type))).collect()
        };
        let mut group = NodeGroup::new(self.ptrs, name, &zeros(inputs), &zeros(outputs));
        let input = group.input_node(self.ptrs, [0.0; 2]);
        let output = group.output_node(self.ptrs, [0.0; 2]);
        let mut body = Body {
            builder: Builder { ptrs: self.ptrs, tree: &mut group.tree },
            library: self.library,
            inputs: &self.inputs,
            textures: self.textures,
            regions: &self.regions,
            group_input: input,
            group_output: output,
            sockets: FxHashMap::default(),
            results: FxHashMap::default(),
            attributes: Vec::new(),
            views: Vec::new(),
            world_steps: Vec::new(),
            step_sign: None,
            pixel_frame: None,
            shared: FxHashMap::default(),
        };
        fill(&mut body);
        // Show only the sockets in use.
        let linked: Vec<usize> = group.tree.links().filter(|((node, _), _)| *node == input).map(|((_, socket), _)| socket).collect();
        group.tree.node_mut(input).flag_sockets(|_| 0, |socket| if linked.contains(&socket) { 0 } else { SOCK_HIDDEN });
        axes::read_used_axes(self.ptrs, &mut group.tree);
        arrange(&mut group.tree);
        group.set_properties(self.ptrs, group_marks(key));
        self.library.insert(group, Some(key))
    }
}

fn zero(value_type: ValueType) -> SocketValue {
    match value_type {
        ValueType::Float => SocketValue::Float(0.0),
        ValueType::Vector => SocketValue::Vector([0.0; 3]),
    }
}

fn number(value: f64) -> Operand {
    Operand::Constant(Constant::Float(value))
}

/// The nodes of one group (a region or a stage) while it is made.
struct Body<'a, 'g> {
    builder: Builder<'a>,
    library: &'a mut Library,
    inputs: &'a FxHashMap<&'g str, &'g GraphInput>,
    textures: &'a FxHashMap<&'g str, Option<String>>,
    regions: &'a FxHashMap<&'g str, (&'g Region, usize)>,
    group_input: usize,
    group_output: usize,
    /// Region input or material data -> socket of the Group Input node.
    sockets: FxHashMap<&'g str, SocketRef>,
    /// (operation, result) -> socket.
    results: FxHashMap<(&'g str, Option<&'g str>), SocketRef>,
    attributes: Vec<(MeshAttribute, SocketRef)>,
    views: Vec<(View, SocketRef)>,
    /// The steps of the position in world axes, and the sign of the y steps.
    world_steps: Vec<(MeshAttribute, SocketRef)>,
    step_sign: Option<SocketRef>,
    pixel_frame: Option<pixel::Frame>,
    /// Nodes that a group has one time, by type.
    shared: FxHashMap<&'static str, usize>,
}

impl<'g> Body<'_, 'g> {
    fn region(&mut self, region: &'g Region) {
        for (index, socket) in region.inputs.iter().enumerate() {
            self.sockets.insert(&socket.name, (self.group_input, index));
        }
        region.ops.iter().for_each(|op| self.operation(op));
        for (index, output) in region.outputs.iter().enumerate() {
            let value = self.socket(&output.value);
            self.builder.link(value, (self.group_output, index));
        }
    }

    fn stage(&mut self, stage: &Stage<'g>, ops: &FxHashMap<&'g str, &'g Op>) {
        for (index, input) in stage.inputs.iter().enumerate() {
            let socket = (self.group_input, index);
            match input.key {
                Key::Data(name) | Key::Input(name) => _ = self.sockets.insert(name, socket),
                Key::Sample(op, output) => {
                    let signed = output == "color" && self.texture(ops[op]).encoding == Some(Encoding::Signed);
                    let value = if signed { self.signed(socket) } else { socket };
                    self.results.insert((op, Some(output)), value);
                }
                Key::Op(op, output) => _ = self.results.insert((op, output), socket),
                Key::Uv(op) | Key::Level(op) => unreachable!("the operands of {op} are only outputs"),
            }
        }
        stage.ops.iter().for_each(|op| self.operation(op));
        for (index, output) in stage.outputs.iter().enumerate() {
            let value = match output.key {
                Key::Uv(op) => self.blender_uv(&ops[op].args[0]),
                Key::Level(op) => self.socket(&ops[op].args[1]),
                Key::Input(name) | Key::Data(name) => self.input(name),
                Key::Sample(op, output) => self.results[&(op, Some(output))],
                Key::Op(op, output) => self.results[&(op, output)],
            };
            self.builder.link(value, (self.group_output, index));
        }
    }

    // -- references --------------------------------------------------------------

    fn texture(&self, op: &Op) -> &'g GraphInput {
        self.inputs[op.texture.as_deref().expect("a texture read names its texture")]
    }

    fn operand(&mut self, value: &'g Ref) -> Operand {
        match value {
            Ref::Float(value) => Operand::Constant(Constant::Float(*value)),
            Ref::Vector(value) => Operand::Constant(Constant::Vector(*value)),
            Ref::Socket { socket } => self.sockets[&**socket].into(),
            Ref::Op { op, output } => self.results[&(&**op, output.as_deref())].into(),
            Ref::Input { input } => self.input(input).into(),
        }
    }

    /// The socket of a graph input: material data comes through the Group Input node.
    fn input(&mut self, name: &'g str) -> SocketRef {
        if let Some(socket) = self.sockets.get(name) {
            return *socket;
        }
        let input = self.inputs[name];
        if input.class == InputClass::ObjectValue {
            let socket = object_value(&mut self.builder, input);
            self.sockets.insert(name, socket);
            return socket;
        }
        match View::of(input) {
            Some(view) => self.view(view),
            None => self.attribute(input.attribute.expect("`refusal` lets only inputs with a source through")),
        }
    }

    /// As [`Body::operand`], but a constant becomes a node (for a place that needs a link).
    fn socket(&mut self, value: &'g Ref) -> SocketRef {
        match self.operand(value) {
            Operand::Socket(socket) => socket,
            Operand::Constant(Constant::Vector(value)) => {
                let node = self.builder.add("ShaderNodeCombineXYZ");
                for (index, component) in value.into_iter().enumerate() {
                    self.builder.set_input((node, index), Constant::Float(component));
                }
                (node, 0)
            }
            Operand::Constant(Constant::Float(value)) => {
                let node = self.builder.add("ShaderNodeValue");
                self.builder.tree.set_output((node, 0), SocketValue::Float(value as f32));
                (node, 0)
            }
        }
    }

    fn connect(&mut self, value: Operand, socket: SocketRef) {
        self.builder.connect(value, socket);
    }

    // -- nodes ---------------------------------------------------------------------

    fn node(&mut self, idname: &str, text: &str) -> usize {
        self.builder.labelled(idname, text)
    }

    /// The one node of this type in the group.
    fn once(&mut self, idname: &'static str) -> usize {
        if let Some(node) = self.shared.get(idname) {
            return *node;
        }
        let node = self.builder.add(idname);
        self.shared.insert(idname, node);
        node
    }

    fn math_node(&mut self, operation: &str, operands: usize, text: &str) -> usize {
        self.builder.math(operation, operands, text)
    }

    fn math(&mut self, operation: &str, operands: &[Operand], text: &str) -> SocketRef {
        let node = self.math_node(operation, operands.len(), text);
        for (index, operand) in operands.iter().enumerate() {
            self.connect(*operand, (node, index));
        }
        (node, 0)
    }

    fn vector_node(&mut self, operation: &str, operands: usize, text: &str) -> usize {
        let node = self.node("ShaderNodeVectorMath", text);
        self.builder.set(node, "operation", Setting::Text(operation));
        match operation {
            "SCALE" => self.builder.use_sockets(node, &[0, 3], &[0]),
            "DOT_PRODUCT" => self.builder.use_sockets(node, &[0, 1], &[1]),
            "LENGTH" => self.builder.use_sockets(node, &[0], &[1]),
            _ => self.builder.use_sockets(node, &[0, 1, 2][..operands], &[0]),
        }
        node
    }

    fn scaled(&mut self, vector: SocketRef, factor: SocketRef, text: &str) -> SocketRef {
        let node = self.vector_node("SCALE", 2, text);
        self.builder.link(vector, (node, 0));
        self.builder.link(factor, (node, 3));
        (node, 0)
    }

    fn dot(&mut self, a: SocketRef, b: SocketRef, text: &str) -> SocketRef {
        let node = self.vector_node("DOT_PRODUCT", 2, text);
        self.builder.link(a, (node, 0));
        self.builder.link(b, (node, 1));
        (node, 1)
    }

    /// A Vector Transform node for a direction.
    fn transform_node(&mut self, text: &str, from: &str, to: &str) -> usize {
        let node = self.node("ShaderNodeVectorTransform", text);
        self.builder.set(node, "vector_type", Setting::Text("VECTOR"));
        self.builder.set(node, "convert_from", Setting::Text(from));
        self.builder.set(node, "convert_to", Setting::Text(to));
        node
    }

    fn attribute_node(&mut self, text: &str, attribute_type: &str, name: &str) -> usize {
        let node = self.node("ShaderNodeAttribute", text);
        self.builder.set(node, "attribute_type", Setting::Text(attribute_type));
        self.builder.set(node, "attribute_name", Setting::Text(name));
        node
    }

    fn shared_output(&mut self, idname: &'static str, identifier: &str) -> SocketRef {
        let node = self.once(idname);
        self.builder.output(node, identifier)
    }

    /// `vector * factor + offset`.
    fn multiply_add(&mut self, vector: SocketRef, [factor, offset]: [[f64; 3]; 2], text: &str) -> SocketRef {
        let node = self.vector_node("MULTIPLY_ADD", 3, text);
        self.builder.link(vector, (node, 0));
        self.builder.set_input((node, 1), Constant::Vector(factor));
        self.builder.set_input((node, 2), Constant::Vector(offset));
        (node, 0)
    }

    fn signed(&mut self, color: SocketRef) -> SocketRef {
        self.multiply_add(color, SIGNED, "Signed")
    }

    /// A Mix node of numbers: factor input 0, values 2 and 3.
    fn mix_node(&mut self, text: &str) -> usize {
        let node = self.node("ShaderNodeMix", text);
        self.builder.set(node, "data_type", Setting::Text("FLOAT"));
        self.builder.set(node, "clamp_factor", Setting::Bool(false));
        self.builder.use_sockets(node, &[0, 2, 3], &[0]);
        node
    }

    fn uv_map(&mut self, attribute: MeshAttribute) -> SocketRef {
        let layer = uv_layer(attribute);
        if let Some(node) = self.shared.get(layer) {
            return (*node, 0);
        }
        let node = self.builder.add("ShaderNodeUVMap");
        self.builder.set(node, "uv_map", Setting::Text(layer));
        self.shared.insert(layer, node);
        (node, 0)
    }

    /// The coordinate of a texture read, for the Vector input of an Image Texture node.
    fn blender_uv(&mut self, uv: &'g Ref) -> SocketRef {
        if let Ref::Input { input } = uv
            && let Some(attribute @ (MeshAttribute::Uv | MeshAttribute::Uv2)) = self.inputs[&**input].attribute
        {
            return self.uv_map(attribute);
        }
        let uv = self.socket(uv);
        self.multiply_add(uv, V_FLIP, "V up")
    }

    // -- operations ------------------------------------------------------------------

    fn operation(&mut self, op: &'g Op) {
        let text = op.label.as_deref().unwrap_or_default();
        match op.op {
            OpKind::Call => return self.call(op, text),
            OpKind::Sample | OpKind::SampleLevel => return self.sample(op, text),
            // The time is a Value node, not a part of a vector.
            OpKind::Separate if self.reads_time_buffer(&op.args[0]) => {
                let time = self.view(View::Time);
                self.results.insert((&op.id, Some("x")), time);
                return;
            }
            _ => {}
        }
        // The node, the input of each operand and the first result.
        let (node, inputs, output): (usize, &[usize], usize) = match op.op {
            OpKind::Clamp => (self.node("ShaderNodeClamp", text), &[0, 1, 2], 0),
            OpKind::Combine => (self.node("ShaderNodeCombineXYZ", text), &[0, 1, 2], 0),
            OpKind::Separate => (self.node("ShaderNodeSeparateXYZ", text), &[0], 0),
            OpKind::Mix => (self.mix_node(text), &[2, 3, 0], 0),
            OpKind::Vmix => {
                let node = self.node("ShaderNodeMix", text);
                self.builder.set(node, "data_type", Setting::Text("VECTOR"));
                self.builder.set(node, "factor_mode", Setting::Text("NON_UNIFORM"));
                self.builder.set(node, "clamp_factor", Setting::Bool(false));
                self.builder.use_sockets(node, &[1, 4, 5], &[1]);
                (node, &[4, 5, 1], 1)
            }
            OpKind::Smoothstep => {
                let node = self.node("ShaderNodeMapRange", text);
                self.builder.set(node, "interpolation_type", Setting::Text("SMOOTHSTEP"));
                self.builder.set_input((node, 3), Constant::Float(0.0));
                self.builder.set_input((node, 4), Constant::Float(1.0));
                (node, &[1, 2, 0], 0)
            }
            OpKind::Scale => (self.vector_node("SCALE", 2, text), &[0, 3], 0),
            OpKind::Dot => (self.vector_node("DOT_PRODUCT", 2, text), &[0, 1], 1),
            kind => match (math_operation(kind), vector_operation(kind)) {
                (Some(operation), _) => (self.math_node(operation, op.args.len(), text), &[0, 1, 2], 0),
                (_, Some(operation)) => (self.vector_node(operation, op.args.len(), text), &[0, 1, 2], 0),
                _ => unreachable!("`refusal` does not let {kind:?} through"),
            },
        };
        for (arg, input) in op.args.iter().zip(inputs) {
            let value = self.operand(arg);
            self.connect(value, (node, *input));
        }
        match op.op.signature() {
            Signature::Fixed(_, OpOutputs::Named(results)) => {
                for (index, (name, _)) in results.iter().enumerate() {
                    self.results.insert((&op.id, Some(name)), (node, index));
                }
            }
            _ => _ = self.results.insert((&op.id, None), (node, output)),
        }
    }

    fn reads_time_buffer(&self, arg: &Ref) -> bool {
        matches!(arg, Ref::Input { input } if View::of(self.inputs[&**input]) == Some(View::TimeBuffer))
    }

    fn call(&mut self, op: &'g Op, text: &str) {
        let (region, index) = self.regions[op.region.as_deref().expect("a call names its region")];
        let group = &self.library.groups[index];
        let node = self.builder.tree.group_node(self.builder.ptrs, group_node_name(), group, [0.0; 2]);
        self.builder.tree.node_mut(node).label = label(text);
        for (index, arg) in op.args.iter().enumerate() {
            let value = self.operand(arg);
            self.connect(value, (node, index));
        }
        for (index, output) in region.outputs.iter().enumerate() {
            self.results.insert((&op.id, Some(&output.name)), (node, index));
        }
    }

    fn sample(&mut self, op: &'g Op, text: &str) {
        let texture = self.texture(op);
        let node = sample_node(&mut self.builder, self.library, op, texture, self.textures[&*texture.name].as_deref());
        self.builder.tree.node_mut(node).label = label(text);
        let uv = self.blender_uv(&op.args[0]);
        self.builder.link(uv, (node, 0));
        if let Some(level) = op.args.get(1) {
            let level = self.operand(level);
            self.connect(level, (node, 1));
        }
        let color = if texture.encoding == Some(Encoding::Signed) { self.signed((node, 0)) } else { (node, 0) };
        self.results.insert((&op.id, Some("color")), color);
        self.results.insert((&op.id, Some("alpha")), (node, 1));
    }
}

/// The node of a texture read: an Image Texture node, or the mip group of the image for a
/// `sample_level`. `path` as in [`Library::image`]. Output 0 is the colour and output 1 the alpha of both.
pub fn sample_node(builder: &mut Builder, library: &mut Library, op: &Op, texture: &GraphInput, path: Option<&str>) -> usize {
    if op.op == OpKind::SampleLevel {
        let path = path.expect("`add_mips` refuses a read of no image");
        let group = &library.groups[library.mip_group(path, texture)];
        return builder.tree.group_node(builder.ptrs, group_node_name(), group, [0.0; 2]);
    }
    let node = builder.add("ShaderNodeTexImage");
    builder.tree.node_mut(node).id_ptr = library.image(builder.ptrs, path, texture);
    node
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The sockets (inputs, outputs) that the operation of a Math or Vector Math node uses.
    pub fn operations(idname: &str, operation: &str) -> Option<(Vec<usize>, Vec<usize>)> {
        let math = idname == "ShaderNodeMath";
        let kind = OpKind::ALL.iter().find(|kind| {
            let name = if math { math_operation(**kind) } else { vector_operation(**kind) };
            name == Some(operation)
        })?;
        let Signature::Fixed(args, _) = kind.signature() else { return None };
        let mut ptrs = PtrAlloc::new(0x1000);
        let mut group = NodeGroup::new(&mut ptrs, "test", &[], &[]);
        let (inputs, textures, regions) = Default::default();
        let mut body = Body {
            builder: Builder { ptrs: &mut ptrs, tree: &mut group.tree },
            library: &mut Library::default(),
            inputs: &inputs,
            textures: &textures,
            regions: &regions,
            group_input: 0,
            group_output: 0,
            sockets: FxHashMap::default(),
            results: FxHashMap::default(),
            attributes: Vec::new(),
            views: Vec::new(),
            world_steps: Vec::new(),
            step_sign: None,
            pixel_frame: None,
            shared: FxHashMap::default(),
        };
        let node = if math { body.math_node(operation, args.len(), "") } else { body.vector_node(operation, args.len(), "") };
        let used = |flags: Vec<i16>| (0..flags.len()).filter(|i| flags[*i] == 0).collect();
        let node = group.tree.node_ref(node);
        Some((used(node.inputs().map(|s| s.flag).collect()), used(node.outputs().map(|s| s.flag).collect())))
    }
}
