//! Prove affine UV expressions from the vertex DAG and bound uniforms.
//! The five coefficients are UV.x, UV.y, UV2.x, UV2.y and the offset.
//! Unsupported operations or unbound uniforms give no proof.
//!
//! A uniform that is not a matrix cell has a value here only if it is exactly
//! 0: the parameter is then off, as in the variant of the material. Another
//! value stays a live input of the graph, so it gives no proof. A mix with the
//! factor 0 is its first side, also if the other side has no proof: `Organic`
//! scales the UV by `lerp(1, <scale of the object>, WorldSpaceLayerTiling)`
//! (WOR-4759). With another factor the proof needs the scale: the length of a
//! row of the matrix of the object is the symbol [`OBJECT_SIZE`], if `cell`
//! takes it (WOR-4758).
//!
//! A matrix cell that `cell` names stays a symbol (a texture matrix that
//! the engine moves with time, WOR-1111): the proof then gives each
//! coefficient as a constant plus a sum of such cells times constants
//! ([`AffineCells`]). A product of two cells, or of a cell and a UV value
//! that a cell already scales, gives no proof.

use std::collections::BTreeMap;
use super::{AffineCells, Graph, Inputs, Kind, NodeId, Op, ScalarOp, Stream, TexRead, UniformValue, stream_of, matrix_cell};

/// The symbol of the uniform scale of the object, and the leaf of the variant
/// that reads it as a value of the object (`object_values` of the table).
pub const OBJECT_SIZE: &str = "object.size";
/// The matrix from the mesh to the world, in each instance buffer of the
/// shader include `FXConstantDefs`.
const OBJECT_MATRIX: &str = ".matWorld";

/// True if `n` is the length of one row of the matrix of the object. The form
/// of the sum of squares differs between compilers, so numbers decide.
fn is_object_size(graph: &Graph, n: NodeId) -> bool {
    if graph.node(n).op != Op::Scalar(ScalarOp::Sqrt) { return false }
    let mut cells = Vec::new();
    for x in graph.live(&[n]) {
        match &graph.node(x).op {
            Op::Leaf(name) => cells.push(name.as_str()),
            Op::Const(_) | Op::Scalar(ScalarOp::Add | ScalarOp::Mul | ScalarOp::Fma | ScalarOp::Sqrt) => {}
            _ => return false,
        }
    }
    cells.sort_unstable();
    let row = |cell: &str| cell.rsplit_once('.').map(|(row, _)| row.to_owned());
    let Some(first) = cells.first().and_then(|cell| row(cell)) else { return false };
    let is_matrix = first.rsplit_once('[').is_some_and(|(matrix, _)| matrix.ends_with(OBJECT_MATRIX));
    if !is_matrix || cells != ["x", "y", "z"].map(|c| format!("{first}.{c}")) { return false }
    struct Row([f32; 3]);
    impl Inputs for Row {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            matrix_cell(name).map_or(0.0, |(_, column)| self.0[column]).to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] { [0.0; 4] }
    }
    let lengths = [([2.0, 3.0, 6.0], 7.0), ([-4.0, 4.0, 7.0], 9.0), ([0.0, 0.0, -1.5], 1.5), ([8.0, -9.0, 12.0], 17.0)];
    lengths.into_iter().all(|(values, length)| f32::from_bits(graph.evaluate(&[n], &mut Row(values))[0]) == length)
}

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
        // Before the fold: a caller can give the matrix values.
        if cell(OBJECT_SIZE) && is_object_size(graph, n) {
            values.insert(n, Some(Value { base: [0.0; 5], cells: BTreeMap::from([(OBJECT_SIZE.to_owned(), [0.0, 0.0, 0.0, 0.0, 1.0])]) }));
            continue;
        }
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
                    let product = get(0)?.mul(&get(1)?)?;
                    if node.op == Op::Scalar(ScalarOp::Fma) { product.add(&get(2)?, 1.0) } else { product }
                },
                Op::Scalar(ScalarOp::Mix) if constants.get(&node.args[2]).is_some_and(|t| f32::from_bits(*t) == 0.0) => get(0)?,
                Op::Scalar(ScalarOp::Mix) => {
                    // The size of the object by a parameter of the material: its value is part of the proof.
                    let (a, b) = (get(0)?, get(1)?);
                    if !a.cells.contains_key(OBJECT_SIZE) && !b.cells.contains_key(OBJECT_SIZE) { return None }
                    let factor = match (&graph.node(node.args[2]).op, constants.get(&node.args[2])) {
                        (_, Some(bits)) => f32::from_bits(*bits),
                        (Op::Leaf(name), None) if stream_of(streams, name).is_none() => f32::from_bits(uniform(Kind::F, name)?),
                        _ => return None,
                    };
                    a.map(|v| v * (1.0 - factor)).add(&b.map(|v| v * factor), 1.0)
                }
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
