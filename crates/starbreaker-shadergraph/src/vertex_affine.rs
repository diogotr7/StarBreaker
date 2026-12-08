//! Prove static affine UV expressions from the vertex DAG and bound uniforms.
//! The five coefficients are UV.x, UV.y, UV2.x, UV2.y and the offset.
//! Unsupported operations or unbound uniforms give no proof.

use std::collections::BTreeMap;
use super::{Graph, Kind, NodeId, Op, ScalarOp, Stream, UniformValue, stream_of, matrix_cell};

pub(super) fn uv_affine(graph: &Graph, root: NodeId, streams: &[(String, Stream)], uniform: UniformValue) -> Option<[f32; 5]> {
    let mut values: BTreeMap<NodeId, Option<[f32; 5]>> = BTreeMap::new();
    let mut constants: BTreeMap<NodeId, u32> = BTreeMap::new();
    let constant = |v| [0.0, 0.0, 0.0, 0.0, v];
    for n in graph.live(&[root]) {
        let node = graph.node(n);
        // Fold only literals and explicitly supplied matrix cells. This
        // proves material-only guards without guessing any stream value.
        let bits = match &node.op {
            Op::Const(bits) => Some(*bits),
            Op::Leaf(name) if stream_of(streams, name).is_none() && matrix_cell(name).is_some() => uniform(node.kind, name),
            Op::Scalar(op) => node.args.iter().map(|a| constants.get(a).copied()).collect::<Option<Vec<_>>>().map(|a| op.fold(&a)),
            Op::Select => constants.get(&node.args[0]).and_then(|c| constants.get(&node.args[if *c != 0 { 1 } else { 2 }])).copied(),
            _ => None,
        };
        if let Some(bits) = bits { constants.insert(n, bits); }
        let get = |i: usize| values.get(&node.args[i]).copied().flatten();
        let value = (|| {
            if node.kind != Kind::F { return None }
            if let Some(bits) = bits { return Some(constant(f32::from_bits(bits))) }
            Some(match &node.op {
                Op::Const(bits) => constant(f32::from_bits(*bits)),
                Op::Leaf(name) => match stream_of(streams, name) {
                    Some((_, stream, axis @ 0..2)) if matches!(stream, Stream::Uv | Stream::Uv2) => {
                        let mut v = [0.0; 5];
                        v[axis + if stream == Stream::Uv2 { 2 } else { 0 }] = 1.0;
                        v
                    },
                    Some(_) => return None,
                    None if matrix_cell(name).is_some() => constant(f32::from_bits(uniform(Kind::F, name)?)),
                    None => return None,
                },
                Op::Scalar(ScalarOp::Add | ScalarOp::Sub) => {
                    let (a, b) = (get(0)?, get(1)?);
                    let sign = if node.op == Op::Scalar(ScalarOp::Add) { 1.0 } else { -1.0 };
                    std::array::from_fn(|i| a[i] + sign * b[i])
                },
                Op::Select => get(if *constants.get(&node.args[0])? != 0 { 1 } else { 2 })?,
                Op::Scalar(ScalarOp::Neg) => get(0)?.map(|v| -v),
                Op::Scalar(ScalarOp::Mul | ScalarOp::Fma) => {
                    let (a, b) = (get(0)?, get(1)?);
                    let product = if a[..4].iter().all(|v| *v == 0.0) { b.map(|v| v * a[4]) }
                    else if b[..4].iter().all(|v| *v == 0.0) { a.map(|v| v * b[4]) }
                    else { return None };
                    if node.op == Op::Scalar(ScalarOp::Fma) {
                        let c = get(2)?;
                        std::array::from_fn(|i| product[i] + c[i])
                    } else { product }
                },
                Op::Scalar(ScalarOp::Div) => {
                    let (a, b) = (get(0)?, get(1)?);
                    if b[..4].iter().any(|v| *v != 0.0) || b[4] == 0.0 { return None }
                    a.map(|v| v / b[4])
                },
                _ => return None,
            })
        })().filter(|v| v.iter().all(|c| c.is_finite()));
        values.insert(n, value);
    }
    values.remove(&root).flatten().filter(|v| v[..4].iter().any(|c| *c != 0.0))
}
