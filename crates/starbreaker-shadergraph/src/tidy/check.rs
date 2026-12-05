//! The tidy graph against the scalar graph on pseudo-random inputs.
//!
//! [`check`] computes the surface values two times for each seed: with
//! [`Graph::evaluate`] on the scalar graph, and with [`evaluate`] on the
//! contract file. Both get their inputs from [`RandomInputs`] with the same
//! seed. [`Report`] says where they differ.
//!
//! Leaves of the scalar graph that the bindings give to one input (and one
//! component) are one value of the shader: the vertex shader fills them
//! with the same value, for example the depth two times. The scalar graph
//! reads them all as the leaf that the tidy graph reads.
//!
//! Known differences and invalid intrinsic domains are not counted:
//!
//! - The level of a texture read. The contract has no level (Blender selects
//!   it), so both sides read without one.
//! - A value that is not a finite number. The scalar graph follows IEEE
//!   arithmetic. A Blender node does not: `x / 0` is 0 and the root of a
//!   negative is 0. A trial where the two sides differ and the scalar graph
//!   has such a value is set aside, and the next seed takes its place.
//! - `SmoothStep` with unordered or equal edges is undefined in SPIR-V.
//!   A trial where the two sides differ and such an edge pair occurs is set
//!   aside, even if every value is finite.

use std::collections::HashMap;

use super::eval::{GraphInputs, Val, evaluate, flat_node_count};
use super::{Bindings, Surface};
use crate::difftest::RandomInputs;
use crate::graph::{Graph, Inputs, Kind, NodeId, Op, TexMode, TexRead};
use crate::{Error, ShaderGraph, ValueType};

/// Trials set aside for each trial asked for, before [`check`] stops.
pub const MAX_SET_ASIDE: u64 = 10;

/// The result of [`check`] for one variant.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Trials asked for.
    pub trials: usize,
    /// Trials that count: equal, or different with all values defined.
    pub compared: usize,
    /// Trials set aside: the sides differ and a value is not finite or a
    /// `SmoothStep` has unordered edges.
    pub set_aside: usize,
    /// One line for each compared trial that differs.
    pub mismatches: Vec<String>,
    /// The largest relative error of a trial that passed.
    pub worst_error: f32,
    /// Live nodes of the scalar graph, without constants and texture channels.
    pub scalar_nodes: usize,
    /// Nodes that the renderer sees for the tidy graph ([`flat_node_count`]).
    pub tidy_nodes: usize,
}

impl Report {
    /// True if no compared trial differs and every trial asked for was compared.
    pub fn equal(&self) -> bool {
        self.mismatches.is_empty() && self.trials > 0 && self.compared == self.trials
    }
}

/// Reads textures with no level, so that both sides ask for the same texel.
struct NoLevel<'a>(&'a mut dyn Inputs);

/// A texel fetch is not a filtered sample: [`check`] refuses one before it
/// reads. The reads pass makes a fetch of an image of known size a plain read
/// (WOR-899), and the tidy pass refuses the other fetches, so an export
/// graph has none here.
fn no_level(read: &TexRead) -> TexRead {
    TexRead { mode: TexMode::Auto, coords: 2, ..read.clone() }
}

impl Inputs for NoLevel<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        self.0.leaf(kind, name)
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], _extra: Option<f32>) -> [f32; 4] {
        self.0.texture(&no_level(read), coords, None)
    }
}

/// Each leaf of the scalar graph as the leaf of its input that the tidy graph reads.
struct Aliased<'a> {
    inner: &'a mut dyn Inputs,
    to: &'a HashMap<&'a str, &'a str>,
}

impl Inputs for Aliased<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        self.inner.leaf(kind, self.to.get(name).copied().unwrap_or(name))
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
        self.inner.texture(read, coords, extra)
    }
}

/// The inputs of the contract graph from the inputs of the scalar graph.
struct Bound<'a> {
    inner: &'a mut dyn Inputs,
    /// Contract input to the leaf (name, kind) of each component; a float input uses component 0.
    leaves: &'a HashMap<&'a str, [Option<(&'a str, Kind)>; 3]>,
    reads: &'a HashMap<&'a str, TexRead>,
}

impl Bound<'_> {
    fn component(&mut self, name: &str, c: usize) -> f32 {
        match self.leaves.get(name).and_then(|l| l[c]) {
            // A boolean is 1 or 0 on both sides.
            Some((leaf, Kind::B)) => self.inner.leaf(Kind::B, leaf) as f32,
            Some((leaf, kind)) => f32::from_bits(self.inner.leaf(kind, leaf)),
            // The scalar graph does not read this component.
            None => 0.0,
        }
    }
}

impl GraphInputs for Bound<'_> {
    fn value(&mut self, name: &str, value_type: ValueType) -> Val {
        match value_type {
            ValueType::Float => Val::F(self.component(name, 0)),
            ValueType::Vector => Val::V(std::array::from_fn(|c| self.component(name, c))),
        }
    }

    fn sample(&mut self, name: &str, uv: [f32; 3]) -> [f32; 4] {
        match self.reads.get(name) {
            Some(read) => self.inner.texture(read, &uv[..2], None),
            None => [0.0; 4],
        }
    }
}

/// Compare `tidy` with the part of `graph` below `surface` on `trials` seeds.
/// A value passes when its relative error is at most `tolerance` (absolute
/// below 1). An error of the evaluator is returned.
pub fn check(graph: &Graph, surface: &Surface, bindings: &Bindings, tidy: &ShaderGraph, trials: u64, tolerance: f32) -> Result<Report, Error> {
    let roots = surface.roots();
    let live = graph.live(&roots);
    let (mut leaves, mut reads) = (HashMap::new(), HashMap::new());
    for &n in &live {
        let node = graph.node(n);
        match &node.op {
            Op::Leaf(name) => {
                if let Some(binding) = bindings.leaves.get(name) {
                    let slot: &mut [Option<(&str, Kind)>; 3] = leaves.entry(binding.input.as_str()).or_default();
                    slot[binding.component.unwrap_or(0).min(2) as usize] = Some((name.as_str(), node.kind));
                }
            }
            Op::Tex(read) if read.mode == TexMode::Fetch => {
                return Err(Error::Unsupported(format!("texture {} is read by a texel fetch", read.image)));
            }
            Op::Tex(read) => {
                if let Some(binding) = bindings.textures.get(&read.image) {
                    reads.entry(binding.input.as_str()).or_insert_with(|| no_level(read));
                }
            }
            _ => {}
        }
    }
    // The leaf that stands for each (input, component): the one in `leaves`.
    let mut to = HashMap::new();
    for &n in &live {
        if let Op::Leaf(name) = &graph.node(n).op
            && let Some(binding) = bindings.leaves.get(name)
            && let Some((one, _)) = leaves[binding.input.as_str()][binding.component.unwrap_or(0).min(2) as usize]
        {
            to.insert(name.as_str(), one);
        }
    }
    let floats: Vec<NodeId> = live.iter().copied().filter(|&n| graph.node(n).kind == Kind::F).collect();
    let wanted: Vec<NodeId> = roots.iter().chain(&floats).copied().collect();
    let float_positions: HashMap<NodeId, usize> = floats.iter().enumerate().map(|(i, &n)| (n, roots.len() + i)).collect();
    // GLSL.std.450 SmoothStep is undefined for edge0 >= edge1. Its
    // intermediate division can be non-finite even when its final clamp
    // is finite; inspect the operands rather than the intrinsic result.
    // Like a non-finite value, such a trial is set aside only if the two
    // sides differ: equal values are still a valid comparison.
    let smooth_edges: Vec<(usize, usize)> = floats.iter().filter_map(|&n| {
        let node = graph.node(n);
        (node.op == Op::Scalar(crate::graph::ScalarOp::SmoothStep))
            .then(|| (float_positions[&node.args[0]], float_positions[&node.args[1]]))
    }).collect();
    let counted = |n: &&NodeId| !matches!(graph.node(**n).op, Op::Const(_) | Op::TexChannel(_));
    let mut report = Report {
        trials: trials as usize,
        scalar_nodes: live.iter().filter(counted).count(),
        tidy_nodes: flat_node_count(tidy)?,
        ..Report::default()
    };
    for seed in 0.. {
        if report.compared as u64 == trials || report.set_aside as u64 == trials * MAX_SET_ASIDE {
            break;
        }
        let values = graph.evaluate(&wanted, &mut NoLevel(&mut Aliased { inner: &mut RandomInputs { seed }, to: &to }));
        let undefined = smooth_edges.iter().any(|&(a, b)| !(f32::from_bits(values[a]) < f32::from_bits(values[b])));
        let defined = !undefined && values[roots.len()..].iter().all(|&v| f32::from_bits(v).is_finite());
        let want: Vec<f32> = roots
            .iter()
            .zip(&values)
            .map(|(&r, &v)| if graph.node(r).kind == Kind::F { f32::from_bits(v) } else { v as f32 })
            .collect();
        let mut random = RandomInputs { seed };
        let (names, got): (Vec<String>, Vec<f32>) = evaluate(tidy, &mut Bound { inner: &mut random, leaves: &leaves, reads: &reads })?
            .into_iter()
            .flat_map(|(name, v)| match v {
                Val::F(x) => vec![(name.to_string(), x)],
                Val::V(v) => v.iter().map(|&x| (name.to_string(), x)).collect(),
            })
            .unzip();
        if got.len() != want.len() {
            return Err(Error::Malformed(format!("the tidy graph has {} surface scalars, the scalar graph {}", got.len(), want.len())));
        }
        let error = |(w, g): (&f32, &f32)| if w == g { 0.0 } else { (w - g).abs() / w.abs().max(1.0) };
        let worst = want.iter().zip(&got).map(error).fold(0.0f32, |a, e| if e <= a { a } else { e });
        // `!(worst <= tolerance)` also catches a value that is not a number.
        if worst <= tolerance {
            report.compared += 1;
            report.worst_error = report.worst_error.max(worst);
        } else if !defined {
            report.set_aside += 1;
        } else {
            report.compared += 1;
            let at = want.iter().zip(&got).position(|p| !(error(p) <= tolerance)).unwrap_or(0);
            report.mismatches.push(format!("seed {seed}: surface scalar {at} ({}) is {}, scalar graph {}", names[at], got[at], want[at]));
        }
    }
    Ok(report)
}
