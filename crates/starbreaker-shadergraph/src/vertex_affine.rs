//! Prove affine UV expressions from the vertex DAG and bound uniforms.
//! The five coefficients are UV.x, UV.y, UV2.x, UV2.y and the offset.
//! Unsupported operations or unbound uniforms give no proof.
//!
//! A uniform that is not a matrix cell has a value here only if it is exactly
//! 0: the parameter is then off, as in the variant of the material. Another
//! value stays a live input of the graph, so it gives no proof. A product with
//! an exact 0 is 0, also if the other side has no proof: `Organic` scales the
//! UV by `lerp(1, <scale of the object>, WorldSpaceLayerTiling)` (WOR-4759).
//!
//! A matrix cell that `cell` names stays a symbol (a texture matrix that
//! the engine moves with time, WOR-1111): the proof then gives each
//! coefficient as a constant plus a sum of such cells times constants
//! ([`AffineCells`]). A product of two cells, or of a cell and a UV value
//! that a cell already scales, gives no proof.

use std::collections::BTreeMap;
use super::{AffineCells, Graph, Kind, NodeId, Op, ScalarOp, Stream, UniformValue, stream_of, matrix_cell};

/// The value of one node: the coefficients, and those of each symbolic cell.
#[derive(Clone)]
struct Value {
    base: [f32; 5],
    cells: BTreeMap<String, [f32; 5]>,
}

impl Value {
    fn constant(v: f32) -> Self {
        Value { base: [0.0, 0.0, 0.0, 0.0, v], cells: BTreeMap::new() }
    }

    fn map(&self, f: impl Fn(f32) -> f32) -> Self {
        Value { base: self.base.map(&f), cells: self.cells.iter().map(|(k, v)| (k.clone(), v.map(&f))).collect() }
    }

    fn add(&self, other: &Value, sign: f32) -> Self {
        let mut out = self.clone();
        for i in 0..5 { out.base[i] += sign * other.base[i] }
        for (k, v) in &other.cells {
            let c = out.cells.entry(k.clone()).or_insert([0.0; 5]);
            for i in 0..5 { c[i] += sign * v[i] }
        }
        out
    }

    /// No UV term, in the constant and in each cell.
    fn uv_free(&self) -> bool {
        self.base[..4].iter().chain(self.cells.values().flat_map(|v| &v[..4])).all(|v| *v == 0.0)
    }

    /// Exactly 0 for each UV value and each cell.
    fn is_zero(&self) -> bool {
        self.base.iter().chain(self.cells.values().flatten()).all(|v| *v == 0.0)
    }

    /// The product, if it stays affine in UV and in the cells. One side has
    /// no UV term; if both have cells, no proof.
    fn mul(&self, other: &Value) -> Option<Value> {
        let (scale, by) = if self.uv_free() { (self, other) } else if other.uv_free() { (other, self) } else { return None };
        if !scale.cells.is_empty() && !by.cells.is_empty() { return None }
        let mut out = by.map(|v| v * scale.base[4]);
        for (k, s) in &scale.cells {
            out.cells.insert(k.clone(), by.base.map(|v| v * s[4]));
        }
        Some(out)
    }
}

pub(super) fn uv_affine(
    graph: &Graph,
    root: NodeId,
    streams: &[(String, Stream)],
    uniform: UniformValue,
    cell: &dyn Fn(&str) -> bool,
) -> Option<AffineCells> {
    let mut values: BTreeMap<NodeId, Option<Value>> = BTreeMap::new();
    let mut constants: BTreeMap<NodeId, u32> = BTreeMap::new();
    for n in graph.live(&[root]) {
        let node = graph.node(n);
        // Fold only literals, explicitly supplied matrix cells and
        // parameters that are off. This proves material-only guards without
        // guessing any stream value.
        let bits = match &node.op {
            Op::Const(bits) => Some(*bits),
            Op::Leaf(name) if stream_of(streams, name).is_none() && matrix_cell(name).is_some() && !cell(name) => uniform(node.kind, name),
            Op::Leaf(name) if stream_of(streams, name).is_none() && matrix_cell(name).is_none() && node.kind == Kind::F => {
                uniform(node.kind, name).filter(|bits| f32::from_bits(*bits) == 0.0)
            }
            Op::Scalar(op) => node.args.iter().map(|a| constants.get(a).copied()).collect::<Option<Vec<_>>>().map(|a| op.fold(&a)),
            Op::Select => constants.get(&node.args[0]).and_then(|c| constants.get(&node.args[if *c != 0 { 1 } else { 2 }])).copied(),
            _ => None,
        };
        if let Some(bits) = bits { constants.insert(n, bits); }
        let get = |i: usize| values.get(&node.args[i]).cloned().flatten();
        let value = (|| {
            if node.kind != Kind::F { return None }
            if let Some(bits) = bits { return Some(Value::constant(f32::from_bits(bits))) }
            Some(match &node.op {
                Op::Const(bits) => Value::constant(f32::from_bits(*bits)),
                Op::Leaf(name) => match stream_of(streams, name) {
                    Some((_, stream, axis @ 0..2)) if matches!(stream, Stream::Uv | Stream::Uv2) => {
                        let mut v = Value::constant(0.0);
                        v.base[axis + if stream == Stream::Uv2 { 2 } else { 0 }] = 1.0;
                        v
                    },
                    Some(_) => return None,
                    None if matrix_cell(name).is_some() && cell(name) => {
                        Value { base: [0.0; 5], cells: BTreeMap::from([(name.clone(), [0.0, 0.0, 0.0, 0.0, 1.0])]) }
                    }
                    None if matrix_cell(name).is_some() => Value::constant(f32::from_bits(uniform(Kind::F, name)?)),
                    None => return None,
                },
                Op::Scalar(ScalarOp::Add | ScalarOp::Sub) => {
                    let (a, b) = (get(0)?, get(1)?);
                    a.add(&b, if node.op == Op::Scalar(ScalarOp::Add) { 1.0 } else { -1.0 })
                },
                Op::Select => get(if *constants.get(&node.args[0])? != 0 { 1 } else { 2 })?,
                Op::Scalar(ScalarOp::Neg) => get(0)?.map(|v| -v),
                Op::Scalar(ScalarOp::Mul | ScalarOp::Fma) => {
                    let sides = [get(0), get(1)];
                    let product = if sides.iter().flatten().any(Value::is_zero) {
                        Value::constant(0.0)
                    } else {
                        let [a, b] = sides;
                        a?.mul(&b?)?
                    };
                    if node.op == Op::Scalar(ScalarOp::Fma) { product.add(&get(2)?, 1.0) } else { product }
                },
                Op::Scalar(ScalarOp::Div) => {
                    let (a, b) = (get(0)?, get(1)?);
                    if !b.uv_free() || !b.cells.is_empty() || b.base[4] == 0.0 { return None }
                    a.map(|v| v / b.base[4])
                },
                _ => return None,
            })
        })().filter(|v| v.base.iter().chain(v.cells.values().flatten()).all(|c| c.is_finite()));
        values.insert(n, value);
    }
    let mut v = values.remove(&root).flatten()?;
    v.cells.retain(|_, c| c.iter().any(|x| *x != 0.0));
    let reads_uv = v.base[..4].iter().chain(v.cells.values().flat_map(|c| &c[..4])).any(|c| *c != 0.0);
    reads_uv.then_some(AffineCells { base: v.base, cells: v.cells })
}
