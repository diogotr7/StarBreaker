//! Keep a value that the vertex shader makes from the words of the object as
//! that calculation ([`ObjectExpr`], WOR-4833).
//!
//! In the build for many instances the vertex shader of `Vegetation` makes the
//! season and the health of a plant from the season at the camera, the
//! parameters of the material and two words of the instance. All points of an
//! object have the same value, so the pixel shader can make it: the variant
//! puts the calculation in place of the pixel input, with the leaf names of the
//! vertex shader. The rules of the table then give each leaf its value, as for
//! a leaf that the pixel shader reads itself.
//!
//! [`of_object`] takes a value that changes with the bits of a word that are a
//! value of the object (`Table::object_word_bits`), and reads no vertex stream
//! and no texture. The other bits of such a word are no value of the object:
//! the highest byte of `matInfo.y` is the zone of the instance, which each
//! rotation of the vertex shader reads.

use super::{Stream, TOLERANCE, leaf_name, stream_of};
use crate::difftest::RandomInputs;
use crate::graph::{Graph, Inputs, Kind, Node, NodeId, Op, TexRead};

/// The trials of a comparison of two calculations.
const TRIALS: u64 = 64;

/// A calculation: the nodes of a graph, operands first, the result last. The
/// operands of a node are places in this list.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectExpr {
    nodes: Vec<Node>,
}

impl ObjectExpr {
    /// The calculation in `out`.
    pub fn emit(&self, out: &mut Graph) -> NodeId {
        let mut ids: Vec<NodeId> = Vec::new();
        for node in &self.nodes {
            let args: Vec<NodeId> = node.args.iter().map(|&a| ids[a as usize]).collect();
            ids.push(match &node.op {
                Op::Const(bits) => out.constant(node.kind, *bits),
                Op::Leaf(name) => out.leaf(node.kind, name),
                Op::Field { leaf, shift, width } => out.bit_field(leaf, *shift, *width),
                Op::Select => out.select(args[0], args[1], args[2]),
                Op::Scalar(op) => out.op(*op, &args),
                Op::Tex(_) | Op::TexChannel(_) | Op::Deriv(_) => unreachable!("`of_object` takes no texture and no derivative"),
            });
        }
        *ids.last().expect("a calculation has a result")
    }

    /// True if the two give the same values: two vertex shaders can make one
    /// value with other instructions.
    pub fn agrees(&self, other: &Self) -> bool {
        let mut graph = Graph::new();
        let roots = [self.emit(&mut graph), other.emit(&mut graph)];
        roots[0] == roots[1]
            || (0..TRIALS).all(|seed| {
                let [a, b] = graph.evaluate(&roots, &mut RandomInputs { seed })[..] else { unreachable!("two roots") };
                let (x, y) = (f32::from_bits(a), f32::from_bits(b));
                a == b || (x - y).abs() < TOLERANCE || x.is_nan() && y.is_nan()
            })
    }
}

/// The bits of a leaf that are a value of the object; 0 for a leaf with none.
pub type ObjectBits<'a> = &'a dyn Fn(&str) -> u32;

/// Random inputs, with the bits of the object the other way round if `other`.
struct Turned<'a> {
    random: RandomInputs,
    bits: ObjectBits<'a>,
    other: bool,
}

impl Inputs for Turned<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        self.random.leaf(kind, name) ^ if self.other { (self.bits)(name) } else { 0 }
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        unreachable!("`of_object` takes no texture")
    }
}

/// The value at `root` as a calculation, if it changes with the bits `bits`,
/// and reads no vertex stream and no texture.
pub(super) fn of_object(graph: &Graph, root: NodeId, streams: &[(String, Stream)], bits: ObjectBits) -> Option<ObjectExpr> {
    let live = graph.live(&[root]);
    let leaves = || live.iter().filter_map(|&n| leaf_name(graph, n));
    let other = |n: &NodeId| matches!(graph.node(*n).op, Op::Tex(_) | Op::TexChannel(_) | Op::Deriv(_));
    if !leaves().any(|leaf| bits(leaf) != 0) || leaves().any(|leaf| stream_of(streams, leaf).is_some()) || live.iter().any(other) {
        return None;
    }
    let value = |seed, other| graph.evaluate(&[root], &mut Turned { random: RandomInputs { seed }, bits, other });
    if (0..TRIALS).all(|seed| value(seed, false) == value(seed, true)) {
        return None;
    }
    let place = |a: &NodeId| live.binary_search(a).expect("an operand is live") as NodeId;
    let nodes = live.iter().map(|&n| graph.node(n)).map(|n| Node { args: n.args.iter().map(place).collect(), ..n.clone() });
    Some(ObjectExpr { nodes: nodes.collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Kind, ScalarOp};

    /// `camera + range * (byte / 255 - 0.5)`, with the byte and the camera
    /// from words of the engine, or another value.
    fn graph(half: f32, position: bool) -> (Graph, NodeId) {
        let mut g = Graph::new();
        let word = g.leaf(Kind::F, "INST.info");
        let word = g.op(ScalarOp::F2Bits, &[word]);
        let (eight, mask, scale, half) = (g.int(8), g.int(255), g.float(1.0 / 255.0), g.float(-half));
        let byte = g.op(ScalarOp::Shr, &[word, eight]);
        let byte = g.op(ScalarOp::BAnd, &[byte, mask]);
        let byte = g.op(ScalarOp::U2F, &[byte]);
        let part = g.op(ScalarOp::Mul, &[byte, scale]);
        let part = g.op(ScalarOp::Add, &[part, half]);
        let range = g.leaf(Kind::F, "MAT.range");
        let camera = g.leaf(Kind::F, if position { "in.var.POSITION.x" } else { "VIEW.season" });
        let root = g.op(ScalarOp::Fma, &[range, part, camera]);
        (g, root)
    }

    fn taken((g, root): &(Graph, NodeId), word: &str, bits: u32) -> Option<ObjectExpr> {
        of_object(g, *root, &[("in.var.POSITION".to_owned(), Stream::Position)], &|leaf| if leaf == word { bits } else { 0 })
    }

    #[test]
    fn a_value_of_the_words_of_the_object_stays_a_calculation() {
        let season = graph(0.5, false);
        let expr = taken(&season, "INST.info", 0xff00).unwrap();
        let mut out = Graph::new();
        let root = expr.emit(&mut out);
        for seed in 0..8 {
            let value = |g: &Graph, root| g.evaluate(&[root], &mut RandomInputs { seed });
            assert_eq!(value(&out, root), value(&season.0, season.1));
        }
        assert!(expr.agrees(&expr) && !expr.agrees(&taken(&graph(0.25, false), "INST.info", 0xff00).unwrap()));
    }

    #[test]
    fn a_value_of_the_mesh_or_with_no_word_of_the_object_is_none() {
        assert_eq!(taken(&graph(0.5, true), "INST.info", 0xff00), None);
        assert_eq!(taken(&graph(0.5, false), "INST.other", 0xff00), None);
        // The value reads the word, but not the bits of the object.
        assert_eq!(taken(&graph(0.5, false), "INST.info", 0xff), None);
    }
}
