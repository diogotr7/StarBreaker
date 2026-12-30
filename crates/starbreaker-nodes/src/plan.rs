//! From a shader graph to its stages: the port of `plan_graph` in `runtime/shader_graph_plan.py` at
//! the tag `last-material-builder`, which has the reasons.
//!
//! A Blender node group has no image input, so each Image Texture node of a material
//! texture is in the tree of the material. [`plan_graph`] cuts the operations between them
//! into [`Stage`]s: stage `n` holds the operations that need the result of `n` chained
//! texture reads. Each stage is one node group. An operation goes into the latest stage
//! that all its users permit.
//!
//! The order of the sockets is a part of the result: the recorded groups in `tests/fixtures/` have
//! the same one.

use rustc_hash::{FxHashMap, FxHashSet};
use starbreaker_shadergraph::{Encoding, GraphInput, InputClass, MeshAttribute, Op, OpOutputs, Ref, Region, ShaderGraph, Signature, ValueType};

use crate::builder::Constant;

/// What a socket of a stage holds. Names are those of the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'g> {
    /// A parameter or packed field.
    Data(&'g str),
    /// A mesh attribute.
    Input(&'g str),
    /// `color` or `alpha` of a material texture read.
    Sample(&'g str, &'g str),
    /// The result of an operation.
    Op(&'g str, Option<&'g str>),
    /// The coordinate of a material texture read, in Blender's convention.
    Uv(&'g str),
    /// The footprint level of a `sample_level` read.
    Level(&'g str),
}

/// Where the tree of the material gets a value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source<'g> {
    Const(Constant),
    Data(&'g str),
    /// Output 0 (colour) or 1 (alpha) of the Image Texture node of this operation.
    Sample(&'g str, usize),
    /// An output of a stage.
    Stage(usize, usize),
    /// A UV layer, in Blender's convention.
    Uv(MeshAttribute),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StageInput<'g> {
    pub name: String,
    pub value_type: ValueType,
    pub key: Key<'g>,
    pub source: Source<'g>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StageOutput<'g> {
    pub name: String,
    pub value_type: ValueType,
    pub key: Key<'g>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stage<'g> {
    pub ops: Vec<&'g Op>,
    pub inputs: Vec<StageInput<'g>>,
    pub outputs: Vec<StageOutput<'g>>,
}

/// An Image Texture node in the tree of the material, or for a `sample_level` read the mip
/// group of its image (`mip.rs`) with its `level`.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialSample<'g> {
    pub op: &'g Op,
    pub uv: Source<'g>,
    pub level: Option<Source<'g>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan<'g> {
    pub stages: Vec<Stage<'g>>,
    pub samples: Vec<MaterialSample<'g>>,
    /// Each surface value of the graph by name, in the contract's order.
    pub outputs: Vec<(&'static str, Source<'g>)>,
}

/// A source whose stage has no number and no socket order yet.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pending<'g> {
    Ready(Source<'g>),
    Stage(usize, Key<'g>),
}

/// The tables of one graph.
struct Tables<'g> {
    inputs: FxHashMap<&'g str, &'g GraphInput>,
    ops: FxHashMap<&'g str, &'g Op>,
    regions: FxHashMap<&'g str, &'g Region>,
}

/// The sockets of the stages while they are found, in the order of the first use.
#[derive(Default)]
struct Sockets<'g> {
    inputs: FxHashMap<usize, Vec<(Key<'g>, Pending<'g>)>>,
    outputs: FxHashMap<usize, Vec<Key<'g>>>,
}

impl<'g> Sockets<'g> {
    fn export(&mut self, stage: usize, key: Key<'g>) -> Pending<'g> {
        let keys = self.outputs.entry(stage).or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
        Pending::Stage(stage, key)
    }

    fn need(&mut self, stage: usize, key: Key<'g>, pending: Pending<'g>) {
        let wanted = self.inputs.entry(stage).or_default();
        if !wanted.iter().any(|(k, _)| *k == key) {
            wanted.push((key, pending));
        }
    }
}

impl<'g> Tables<'g> {
    /// The operation reads a texture of the material (not of the engine).
    fn is_material_sample(&self, op: &Op) -> bool {
        op.op.is_sample() && self.texture(op).class == InputClass::Texture
    }

    fn texture(&self, op: &Op) -> &'g GraphInput {
        self.inputs[op.texture.as_deref().expect("a texture read names its texture")]
    }

    fn key_type(&self, key: Key<'g>) -> ValueType {
        match key {
            Key::Data(name) | Key::Input(name) => self.inputs[name].value_type.expect("a value input has a type"),
            Key::Uv(_) | Key::Sample(_, "color") => ValueType::Vector,
            Key::Sample(..) | Key::Level(_) => ValueType::Float,
            Key::Op(id, output) => self.result_type(self.ops[id], output),
        }
    }

    fn result_type(&self, op: &Op, output: Option<&str>) -> ValueType {
        let found = match op.op.signature() {
            Signature::Fixed(_, OpOutputs::One(value_type)) => Some(value_type),
            Signature::Fixed(_, OpOutputs::Named(types)) => types.iter().find(|(name, _)| Some(*name) == output).map(|(_, t)| *t),
            Signature::Call => {
                let region = self.regions[op.region.as_deref().expect("a call names its region")];
                region.outputs.iter().find(|o| Some(&*o.name) == output).map(|o| o.value_type)
            }
        };
        found.expect("a reference names a result of its operation")
    }

    fn key_name(&self, key: Key<'g>) -> String {
        let base = |id: &str| {
            let op = self.ops[id];
            op.label.as_ref().or(op.texture.as_ref()).unwrap_or(&op.id).clone()
        };
        match key {
            Key::Data(name) | Key::Input(name) => name.to_string(),
            Key::Uv(id) => format!("{} UV", base(id)),
            Key::Level(id) => format!("{} Level", base(id)),
            Key::Sample(id, output) | Key::Op(id, Some(output)) => format!("{} {}", base(id), title(output)),
            Key::Op(id, None) => base(id),
        }
    }
}

/// Python's `str.title`.
fn title(text: &str) -> String {
    let mut start = true;
    text.chars()
        .map(|c| {
            let c = if start { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
            start = !c.is_alphabetic();
            c
        })
        .collect()
}

/// The plan of a graph that the contract accepts and [`refusal`](crate::refusal) lets through.
pub fn plan_graph(graph: &ShaderGraph) -> Plan<'_> {
    let tables = Tables {
        inputs: graph.inputs.iter().map(|i| (&*i.name, i)).collect(),
        ops: graph.ops.iter().map(|o| (&*o.id, o)).collect(),
        regions: graph.regions.iter().map(|r| (&*r.name, r)).collect(),
    };
    let live = live_ops(graph, &tables);
    let (early, stage_of) = place(&live, &tables);

    let mut sockets = Sockets::default();
    let mut stage_ops: FxHashMap<usize, Vec<&Op>> = FxHashMap::default();
    let mut samples = Vec::new();
    for op in live {
        if tables.is_material_sample(op) {
            let uv = uv_source(op, &tables, &early, &stage_of, &mut sockets);
            let level = op.args.get(1).map(|level| match level {
                Ref::Float(value) => Pending::Ready(Source::Const(Constant::Float(*value))),
                level => stage_source(op, level, Key::Level(&op.id), &tables, &early, &stage_of, &mut sockets),
            });
            samples.push((op, uv, level));
            continue;
        }
        let stage = stage_of[&*op.id];
        stage_ops.entry(stage).or_default().push(op);
        for arg in &op.args {
            operand(arg, stage, &tables, &stage_of, &mut sockets);
        }
    }
    let outputs: Vec<_> = graph
        .outputs
        .values()
        .into_iter()
        .filter_map(|(name, _, value)| Some((name, tree_source(value?, &tables, &early, &stage_of, &mut sockets))))
        .collect();

    // A stage with no content is not made.
    let mut used: Vec<usize> = stage_ops.keys().chain(sockets.outputs.keys()).copied().collect();
    used.sort_unstable();
    used.dedup();
    let resolve = |pending| match pending {
        Pending::Ready(source) => source,
        Pending::Stage(stage, key) => {
            let number = used.iter().position(|s| *s == stage).expect("a stage with an output is made");
            let index = sockets.outputs[&stage].iter().position(|k| *k == key).expect("the stage gives the value");
            Source::Stage(number, index)
        }
    };
    let input_order: FxHashMap<&str, usize> = graph.inputs.iter().enumerate().map(|(i, item)| (&*item.name, i)).collect();
    let stages = used
        .iter()
        .map(|stage| {
            let mut wanted = sockets.inputs.get(stage).cloned().unwrap_or_default();
            // Material data first, in the order of the graph: the sockets that a user sees.
            wanted.sort_by_key(|(key, _)| if let Key::Data(name) = key { input_order[name] } else { usize::MAX });
            Stage {
                ops: stage_ops.get(stage).cloned().unwrap_or_default(),
                inputs: wanted
                    .into_iter()
                    .map(|(key, pending)| StageInput {
                        name: tables.key_name(key),
                        value_type: tables.key_type(key),
                        key,
                        source: resolve(pending),
                    })
                    .collect(),
                outputs: sockets
                    .outputs
                    .get(stage)
                    .into_iter()
                    .flatten()
                    .map(|key| StageOutput { name: tables.key_name(*key), value_type: tables.key_type(*key), key: *key })
                    .collect(),
            }
        })
        .collect();
    Plan {
        stages,
        samples: samples.into_iter().map(|(op, uv, level)| MaterialSample { op, uv: resolve(uv), level: level.map(resolve) }).collect(),
        outputs: outputs.into_iter().map(|(name, pending)| (name, resolve(pending))).collect(),
    }
}

/// The operations that a surface output needs, in the order of the graph.
fn live_ops<'g>(graph: &'g ShaderGraph, tables: &Tables<'g>) -> Vec<&'g Op> {
    fn id(arg: &Ref) -> Option<&str> {
        if let Ref::Op { op, .. } = arg { Some(op) } else { None }
    }
    let mut todo: Vec<&str> = graph.outputs.values().into_iter().filter_map(|(_, _, value)| id(value?)).collect();
    let mut live = FxHashSet::default();
    while let Some(op) = todo.pop() {
        if live.insert(op) {
            todo.extend(tables.ops[op].args.iter().filter_map(id));
        }
    }
    graph.ops.iter().filter(|op| live.contains(&*op.id)).collect()
}

/// For each operation the first stage that it can be in, and the stage that it is in.
/// For a material texture read it is the stage that makes its coordinate.
fn place<'g>(live: &[&'g Op], tables: &Tables<'g>) -> (FxHashMap<&'g str, usize>, FxHashMap<&'g str, usize>) {
    let mut early: FxHashMap<&str, usize> = FxHashMap::default();
    let mut users: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for op in live {
        let mut level = 0;
        for arg in &op.args {
            if let Ref::Op { op: source, .. } = arg {
                level = level.max(early[&**source] + usize::from(tables.is_material_sample(tables.ops[&**source])));
                users.entry(source).or_default().push(&op.id);
            }
        }
        early.insert(&op.id, level);
    }
    let mut stage_of: FxHashMap<&str, usize> = FxHashMap::default();
    for op in live.iter().rev() {
        let latest = users.get(&*op.id).into_iter().flatten().map(|user| stage_of[user]).min();
        let stage = latest.filter(|_| !tables.is_material_sample(op)).unwrap_or(early[&*op.id]);
        stage_of.insert(&op.id, stage);
    }
    (early, stage_of)
}

/// The sockets that `stage` needs for one operand of an operation in it.
fn operand<'g>(
    arg: &'g Ref, stage: usize, tables: &Tables<'g>, stage_of: &FxHashMap<&'g str, usize>, sockets: &mut Sockets<'g>,
) {
    match arg {
        Ref::Input { input } if tables.inputs[&**input].class.is_material_data() => {
            sockets.need(stage, Key::Data(input), Pending::Ready(Source::Data(input)));
        }
        Ref::Op { op, output } if tables.is_material_sample(tables.ops[&**op]) => {
            let output = output.as_deref().expect("a texture read has named results");
            sockets.need(stage, Key::Sample(op, output), sample_source(op, output));
        }
        Ref::Op { op, output } if stage_of[&**op] != stage => {
            let key = Key::Op(op, output.as_deref());
            let source = sockets.export(stage_of[&**op], key);
            sockets.need(stage, key, source);
        }
        _ => {}
    }
}

fn sample_source<'g>(op: &'g str, output: &'g str) -> Pending<'g> {
    Pending::Ready(Source::Sample(op, usize::from(output != "color")))
}

/// The source of the coordinate of a material texture read.
fn uv_source<'g>(
    op: &'g Op, tables: &Tables<'g>, early: &FxHashMap<&'g str, usize>, stage_of: &FxHashMap<&'g str, usize>, sockets: &mut Sockets<'g>,
) -> Pending<'g> {
    let uv = &op.args[0];
    if let Ref::Input { input } = uv
        && let Some(attribute @ (MeshAttribute::Uv | MeshAttribute::Uv2)) = tables.inputs[&**input].attribute
    {
        return Pending::Ready(Source::Uv(attribute));
    }
    stage_source(op, uv, Key::Uv(&op.id), tables, early, stage_of, sockets)
}

/// An operand of a material texture read, from the stage before the read.
fn stage_source<'g>(
    op: &'g Op, value: &'g Ref, key: Key<'g>, tables: &Tables<'g>, early: &FxHashMap<&'g str, usize>, stage_of: &FxHashMap<&'g str, usize>,
    sockets: &mut Sockets<'g>,
) -> Pending<'g> {
    let stage = early[&*op.id];
    operand(value, stage, tables, stage_of, sockets);
    sockets.export(stage, key)
}

/// The source of a surface value: its user is in the tree of the material.
fn tree_source<'g>(
    value: &'g Ref, tables: &Tables<'g>, early: &FxHashMap<&'g str, usize>, stage_of: &FxHashMap<&'g str, usize>, sockets: &mut Sockets<'g>,
) -> Pending<'g> {
    match value {
        Ref::Float(value) => Pending::Ready(Source::Const(Constant::Float(*value))),
        Ref::Vector(value) => Pending::Ready(Source::Const(Constant::Vector(*value))),
        Ref::Input { input } if tables.inputs[&**input].class.is_material_data() => Pending::Ready(Source::Data(input)),
        Ref::Input { input } => sockets.export(0, Key::Input(input)),
        Ref::Op { op, output } if tables.is_material_sample(tables.ops[&**op]) => {
            let output = output.as_deref().expect("a texture read has named results");
            let source = sample_source(op, output);
            if tables.texture(tables.ops[&**op]).encoding != Some(Encoding::Signed) || output != "color" {
                return source;
            }
            // The decode is a node, so it is in a group.
            let (stage, key) = (early[&**op] + 1, Key::Sample(op, output));
            sockets.need(stage, key, source);
            sockets.export(stage, key)
        }
        Ref::Op { op, output } => sockets.export(stage_of[&**op], Key::Op(op, output.as_deref())),
        Ref::Socket { socket } => unreachable!("the contract has no socket {socket} at the top level"),
    }
}
