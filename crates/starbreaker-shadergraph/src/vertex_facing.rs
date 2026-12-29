//! Prove that a vertex value is a function of the view angle alone, and keep
//! that function ([`FacingExpr`], WOR-4065).
//!
//! The view angle is the facing value: the cosine between the normal of the
//! mesh and the direction to the camera, `dot(normal, camera - point)` over
//! the distance. The graph has both as `view` inputs (`view_tangent`,
//! component 2, and `view_distance`), so it computes the function for each
//! shaded point. The game computes it for each vertex and interpolates the
//! result; the two are equal at the vertices.
//!
//! [`facing`] walks the vertex graph from its inputs up. A node that reads a
//! vertex stream is the facing value if it is equal to it (or to its
//! negative) on all probes. All above it must be scalar operations on such
//! nodes, on constants, and on uniforms that the caller has a value for: a
//! uniform with no value, a texture or another use of a vertex stream gives
//! no proof. The first such node counts, never one that is made from it: the
//! absolute value is equal to the facing value on probes that all face the
//! camera, and is not the facing value.

use std::collections::BTreeMap;

use super::{Graph, Kind, NodeId, Op, Probe, Stream, TOLERANCE, UniformValue, dot, length, stream_of};
use crate::bind::{VIEW_DISTANCE, VIEW_NORMAL};
use crate::graph::{Inputs, ScalarOp, TexRead};

/// The leaf of the facing value in a [`FacingExpr`].
const FACING: &str = "facing";

/// Points of a comparison of two functions ([`FacingExpr::agrees`]). Odd, so
/// that no sample is at a cosine of 0, where a step at the angle 1 (the
/// default of `OpacityMaxAngle`: no fade) has its only other value.
const SAMPLES: usize = 257;

/// A float function of the facing value: the live nodes of a scalar graph,
/// operands first, the result last. Its only leaf is the facing value.
#[derive(Debug, Clone, PartialEq)]
pub struct FacingExpr {
    graph: Vec<(Op, Kind, Vec<usize>)>,
}

impl FacingExpr {
    fn new(graph: &Graph, root: NodeId) -> Self {
        let live = graph.live(&[root]);
        let index: BTreeMap<NodeId, usize> = live.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let node = |&n: &NodeId| {
            let node = graph.node(n);
            (node.op.clone(), node.kind, node.args.iter().map(|a| index[a]).collect())
        };
        FacingExpr { graph: live.iter().map(node).collect() }
    }

    /// The function in `out`, with `facing` as the facing value.
    fn build(&self, out: &mut Graph, facing: NodeId) -> NodeId {
        let mut ids: Vec<NodeId> = Vec::new();
        for (op, kind, args) in &self.graph {
            let args: Vec<NodeId> = args.iter().map(|&a| ids[a]).collect();
            ids.push(match op {
                Op::Const(bits) => out.constant(*kind, *bits),
                Op::Select => out.select(args[0], args[1], args[2]),
                Op::Scalar(op) => out.op(*op, &args),
                // `facing` makes no other node: the leaf is the facing value.
                _ => facing,
            });
        }
        *ids.last().expect("a function has a result")
    }

    /// The function in `out`, of the `view` inputs of the graph.
    pub fn emit(&self, out: &mut Graph) -> NodeId {
        let normal = out.leaf(Kind::F, VIEW_NORMAL);
        let distance = out.leaf(Kind::F, VIEW_DISTANCE);
        let facing = out.op(ScalarOp::Div, &[normal, distance]);
        self.build(out, facing)
    }

    /// The values over the whole range of the facing value, -1 to 1.
    fn samples(&self) -> Vec<f32> {
        struct At(f32);
        impl Inputs for At {
            fn leaf(&mut self, _: Kind, _: &str) -> u32 {
                self.0.to_bits()
            }
            fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
                unreachable!("a function of the facing value reads no texture")
            }
        }
        let mut graph = Graph::new();
        let facing = graph.leaf(Kind::F, FACING);
        let root = self.build(&mut graph, facing);
        (0..SAMPLES)
            .map(|i| (2 * i) as f32 / SAMPLES as f32 - 1.0)
            .map(|cosine| f32::from_bits(graph.evaluate(&[root], &mut At(cosine))[0]))
            .collect()
    }

    /// True if the two functions have the same values: two vertex shaders
    /// can make one function from other instructions.
    pub fn agrees(&self, other: &Self) -> bool {
        self == other || self.samples().iter().zip(other.samples()).all(|(a, b)| (a - b).abs() < SAME)
    }

    /// True if the value changes with the facing value.
    fn varies(&self) -> bool {
        let samples = self.samples();
        samples.iter().any(|v| (v - samples[0]).abs() >= SAME)
    }
}

/// Two results of one function differ by less than this through the order of
/// the float operations.
const SAME: f32 = 1e-5;

/// The value at `root` as a function of the facing value, if it is one (see
/// the module text) and changes with it.
pub(super) fn facing(
    graph: &Graph,
    root: NodeId,
    streams: &[(String, Stream)],
    probes: &[Probe],
    uniform: UniformValue,
) -> Option<FacingExpr> {
    if graph.const_bits(root).is_some() {
        return None;
    }
    let live = graph.live(&[root]);
    // The values of each node on each probe, to find the facing value.
    let runs: Vec<Vec<u32>> =
        probes.iter().map(|probe| graph.evaluate(&live, &mut super::ProbeInputs { probe, streams, uniform })).collect();
    let cosines: Vec<f32> = probes.iter().map(|p| -dot(p.normal, p.position) / length(p.position)).collect();
    let sign_of = |i: usize| {
        [1.0f32, -1.0].into_iter().find(|sign| {
            runs.iter().zip(&cosines).all(|(run, cosine)| (f32::from_bits(run[i]) - sign * cosine).abs() < TOLERANCE)
        })
    };
    let mut out = Graph::new();
    let mut made: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for (i, &n) in live.iter().enumerate() {
        let node = graph.node(n);
        let args: Option<Vec<NodeId>> = node.args.iter().map(|a| made.get(a).copied()).collect();
        let new = match (&node.op, args) {
            (Op::Const(bits), _) => Some(out.constant(node.kind, *bits)),
            (Op::Leaf(name), _) if stream_of(streams, name).is_none() => uniform(node.kind, name).map(|bits| out.constant(node.kind, bits)),
            (Op::Select, Some(args)) => Some(out.select(args[0], args[1], args[2])),
            (Op::Scalar(op), Some(args)) => Some(out.op(*op, &args)),
            (Op::Scalar(_) | Op::Select, None) if node.kind == Kind::F => sign_of(i).map(|sign| {
                let facing = out.leaf(Kind::F, FACING);
                if sign < 0.0 { out.op(ScalarOp::Neg, &[facing]) } else { facing }
            }),
            _ => None,
        };
        if let Some(new) = new {
            made.insert(n, new);
        }
    }
    let expr = FacingExpr::new(&out, *made.get(&root)?);
    expr.varies().then_some(expr)
}
