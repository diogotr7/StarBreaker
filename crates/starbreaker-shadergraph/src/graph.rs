//! Scalar expression graph with sharing and constant folding.
//!
//! Every [`Node`] is one scalar: a float, a 32-bit integer or a boolean
//! ([`Kind`]). [`Graph`] shares equal nodes, folds constants when a node is
//! made, and applies a small set of identities (`x * 1`, a select on a
//! constant, ...). A texture read is one [`Op::Tex`] node plus one
//! [`Op::TexChannel`] node for each channel. A bit field of an integer input
//! becomes a named [`Op::Field`]: the shader's unpack code is the packing rule.
//! The size of a texture is an integer [`Op::Leaf`] with the name
//! `size(<image>).x` (`crate::module::size_name`).
//! [`Graph::evaluate`] computes roots for concrete [`Inputs`].
//! [`Graph::import`] composes live nodes from another compiled pass.

mod import;

use std::collections::HashMap;

pub use crate::fold::ScalarOp;
use crate::unproven::is_unproven;

/// Index of a node in its graph. Operands always have a lower index.
pub type NodeId = u32;

/// What a node's value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 32-bit float.
    F,
    /// 32-bit integer; operations decide if it is signed.
    I,
    /// Boolean.
    B,
    /// The four channels of a texture read. Only [`Op::TexChannel`] reads it.
    Tex,
}

/// How a texture read selects its detail level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TexMode {
    /// By the renderer (implicit level, or explicit gradients, which are dropped).
    Auto,
    /// Explicit level: the operand after the coordinates.
    Lod,
    /// Level bias: the operand after the coordinates.
    Bias,
    /// The implicit level made explicit (WOR-2664): the operand after the
    /// coordinates is the level relative to a texture one texel wide. The
    /// level of an image is that operand plus `log2` of the image's width.
    Footprint,
    /// One texel with no filter (a texel fetch). The coordinates and the
    /// level after them are integers, in texels. There is no sampler.
    Fetch,
}

/// A texture read: which image and sampler variable, and how.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TexRead {
    pub image: String,
    pub sampler: String,
    pub mode: TexMode,
    /// Number of coordinate operands.
    pub coords: u8,
}

/// Which screen derivative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Deriv {
    Dx,
    Dy,
    Width,
}

/// The operation of a node.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Op {
    /// A constant, by its 32 bits (a boolean is 0 or 1).
    Const(u32),
    /// A named input scalar, for example `Material.Wear` or `TEXCOORD0.x`.
    Leaf(String),
    /// Bits `shift .. shift + width` of the integer input `leaf`.
    Field { leaf: String, shift: u32, width: u32 },
    /// A texture read. Operands: the coordinates, then the level or bias.
    Tex(TexRead),
    /// One channel (0 to 3) of the texture read operand.
    TexChannel(u8),
    /// `operand 0 ? operand 1 : operand 2`.
    Select,
    /// A screen derivative of the operand.
    Deriv(Deriv),
    Scalar(ScalarOp),
}

/// One node: operation, result kind and operands.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Node {
    pub op: Op,
    pub kind: Kind,
    pub args: Vec<NodeId>,
}

/// Concrete input values for [`Graph::evaluate`] and for the interpreter.
pub trait Inputs {
    /// The 32 bits of the input scalar `name` (a boolean is 0 or 1).
    fn leaf(&mut self, kind: Kind, name: &str) -> u32;
    /// The four channels of a texture read. `extra` is the level or the bias.
    /// For [`TexMode::Fetch`], the integer texel position and level arrive as
    /// floats of the same value.
    fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4];
}

/// The value both readers give a screen derivative when they evaluate one
/// pixel: a single pixel has no neighbours to difference against.
pub const TEST_DERIVATIVE: f32 = 1.0 / 1024.0;

const CANONICAL_NAN: u32 = 0x7FC0_0000;

/// A hash-consed scalar graph.
#[derive(Debug, Default)]
pub struct Graph {
    nodes: Vec<Node>,
    index: HashMap<Node, NodeId>,
    /// For each node: it reads an unproven leaf ([`crate::unproven`]).
    unproven: Vec<bool>,
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of nodes, live or not.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, n: NodeId) -> &Node {
        &self.nodes[n as usize]
    }

    fn intern(&mut self, op: Op, kind: Kind, args: Vec<NodeId>) -> NodeId {
        let node = Node { op, kind, args };
        if let Some(&n) = self.index.get(&node) {
            return n;
        }
        let n = self.nodes.len() as NodeId;
        let leaf = match &node.op {
            Op::Leaf(name) | Op::Field { leaf: name, .. } => is_unproven(name),
            _ => false,
        };
        self.unproven.push(leaf || node.args.iter().any(|&a| self.reads_unproven(a)));
        self.nodes.push(node.clone());
        self.index.insert(node, n);
        n
    }

    /// True if `n` depends on an unproven leaf ([`crate::unproven`]).
    pub fn reads_unproven(&self, n: NodeId) -> bool {
        self.unproven[n as usize]
    }

    /// A constant from its bits. Float NaNs become one NaN, and -0 becomes 0.
    pub fn constant(&mut self, kind: Kind, bits: u32) -> NodeId {
        let bits = match kind {
            Kind::F if f32::from_bits(bits).is_nan() => CANONICAL_NAN,
            Kind::F if bits == 0x8000_0000 => 0,
            Kind::B => (bits != 0) as u32,
            _ => bits,
        };
        self.intern(Op::Const(bits), kind, Vec::new())
    }

    pub fn float(&mut self, v: f32) -> NodeId {
        self.constant(Kind::F, v.to_bits())
    }

    pub fn int(&mut self, v: u32) -> NodeId {
        self.constant(Kind::I, v)
    }

    pub fn boolean(&mut self, v: bool) -> NodeId {
        self.constant(Kind::B, v as u32)
    }

    pub fn leaf(&mut self, kind: Kind, name: &str) -> NodeId {
        self.intern(Op::Leaf(name.to_owned()), kind, Vec::new())
    }

    /// Bits `shift .. shift + width` of the integer input `leaf`, as the node
    /// that a shift and a mask of that input fold to.
    pub fn bit_field(&mut self, leaf: &str, shift: u32, width: u32) -> NodeId {
        self.intern(Op::Field { leaf: leaf.to_owned(), shift, width }, Kind::I, Vec::new())
    }

    /// The bits of a constant node, else `None`.
    pub fn const_bits(&self, n: NodeId) -> Option<u32> {
        match self.node(n).op {
            Op::Const(bits) => Some(bits),
            _ => None,
        }
    }

    /// A texture read node.
    pub fn tex(&mut self, read: TexRead, coords: &[NodeId], extra: Option<NodeId>) -> NodeId {
        let args = coords.iter().copied().chain(extra).collect();
        self.intern(Op::Tex(read), Kind::Tex, args)
    }

    pub fn tex_channel(&mut self, tex: NodeId, channel: u8) -> NodeId {
        self.intern(Op::TexChannel(channel), Kind::F, vec![tex])
    }

    pub fn deriv(&mut self, which: Deriv, x: NodeId) -> NodeId {
        self.intern(Op::Deriv(which), Kind::F, vec![x])
    }

    /// `c ? a : b`.
    pub fn select(&mut self, c: NodeId, a: NodeId, b: NodeId) -> NodeId {
        if a == b {
            return a;
        }
        if let Some(cv) = self.const_bits(c) {
            return if cv != 0 { a } else { b };
        }
        let kind = self.node(a).kind;
        if kind == Kind::B {
            match (self.const_bits(a), self.const_bits(b)) {
                (Some(1), Some(0)) => return c,
                (Some(0), Some(1)) => return self.op(ScalarOp::LNot, &[c]),
                _ => {}
            }
        }
        self.intern(Op::Select, kind, vec![c, a, b])
    }

    /// `n` where the boolean `c` is known to be `value`: each select on `c`
    /// (or on its logical not) takes its branch, so what only the other
    /// branch reads is dropped. Where `c` is `value`, the result has the
    /// value of `n`.
    pub fn assume(&mut self, n: NodeId, c: NodeId, value: bool) -> NodeId {
        self.assume_in(n, c, value, &mut HashMap::new())
    }

    fn assume_in(&mut self, n: NodeId, c: NodeId, value: bool, memo: &mut HashMap<NodeId, NodeId>) -> NodeId {
        if let Some(&done) = memo.get(&n) {
            return done;
        }
        let node = self.node(n).clone();
        let known = |g: &Self, x: NodeId| match &g.node(x).op {
            _ if x == c => Some(value),
            Op::Scalar(ScalarOp::LNot) if g.node(x).args[0] == c => Some(!value),
            _ => None,
        };
        let out = if node.args.is_empty() {
            n
        } else if let (Op::Select, Some(taken)) = (&node.op, known(self, node.args[0])) {
            self.assume_in(node.args[if taken { 1 } else { 2 }], c, value, memo)
        } else {
            let args: Vec<NodeId> = node.args.iter().map(|&x| self.assume_in(x, c, value, memo)).collect();
            match node.op {
                _ if args == node.args => n,
                Op::Select => self.select(args[0], args[1], args[2]),
                Op::Scalar(op) => self.op(op, &args),
                op => self.intern(op, node.kind, args),
            }
        };
        memo.insert(n, out);
        out
    }

    /// True if `n` is a select between constants, or between such selects.
    /// `top`: a constant alone is not a choice.
    fn constant_choice(&self, n: NodeId, top: bool) -> bool {
        let node = self.node(n);
        match node.op {
            Op::Const(_) => !top,
            Op::Select => self.constant_choice(node.args[1], false) && self.constant_choice(node.args[2], false),
            _ => false,
        }
    }

    /// True if `n` is an "or" of choices between constants ([`Self::constant_choice`]).
    fn flag_word(&self, n: NodeId) -> bool {
        let node = self.node(n);
        match node.op {
            Op::Scalar(ScalarOp::BOr) => node.args.iter().all(|&a| self.flag_word(a)),
            _ => self.constant_choice(n, false),
        }
    }

    /// `n` ([`Self::constant_choice`]) with each constant `k` replaced by
    /// the constant `result(k)` of kind `kind`.
    fn for_each_choice(&mut self, n: NodeId, result: &mut dyn FnMut(u32) -> u32, kind: Kind) -> NodeId {
        let node = self.node(n);
        match node.op {
            Op::Const(bits) => self.constant(kind, result(bits)),
            _ => {
                let (cond, k1, k2) = (node.args[0], node.args[1], node.args[2]);
                let r1 = self.for_each_choice(k1, result, kind);
                let r2 = self.for_each_choice(k2, result, kind);
                self.select(cond, r1, r2)
            }
        }
    }

    /// One scalar operation, folded and simplified where the result is known.
    pub fn op(&mut self, op: ScalarOp, a: &[NodeId]) -> NodeId {
        use ScalarOp::*;
        let kind = op.kind();
        let cv: Vec<Option<u32>> = a.iter().map(|&x| self.const_bits(x)).collect();
        if cv.iter().all(Option::is_some) {
            let v: Vec<u32> = cv.iter().flatten().copied().collect();
            return self.constant(kind, op.fold(&v));
        }
        // An operation on `select(c, k1, k2)` and constants has two known
        // results: it becomes a select of the two. `k1` and `k2` can be such
        // a select too.
        for i in 0..a.len() {
            if cv.iter().enumerate().any(|(j, c)| j != i && c.is_none()) || !self.constant_choice(a[i], true) {
                continue;
            }
            let mut v: Vec<u32> = cv.iter().map(|c| c.unwrap_or(0)).collect();
            return self.for_each_choice(a[i], &mut |bits| {
                v[i] = bits;
                op.fold(&v)
            }, kind);
        }
        // A word of flags (`c ? 4 : 0` or-ed together) that the shader tests
        // with a mask: each flag is its condition again. `(x | y) & m` is
        // `(x & m) | (y & m)`, and `(x | y) != 0` is `x != 0 || y != 0`.
        let join = match op {
            BAnd => Some(BOr),
            INe if cv.contains(&Some(0)) => Some(LOr),
            IEq if cv.contains(&Some(0)) => Some(LAnd),
            _ => None,
        };
        if let (Some(join), Some(at)) = (join, cv.iter().position(Option::is_some)) {
            let (constant, word) = (a[at], a[1 - at]);
            if self.node(word).op == Op::Scalar(BOr) && self.flag_word(word) {
                let parts = self.node(word).args.clone();
                let (x, y) = (self.op(op, &[parts[0], constant]), self.op(op, &[parts[1], constant]));
                return self.op(join, &[x, y]);
            }
        }
        // The identities below take an operand as a finite number (`x * 0` is
        // 0). That is not proven for this one, so it stays in the graph: only
        // a branch that is not taken drops it.
        if kind == Kind::F && a.iter().any(|&x| self.reads_unproven(x)) {
            return self.intern(Op::Scalar(op), kind, a.to_vec());
        }
        let fc = |i: usize| cv.get(i).copied().flatten().map(f32::from_bits);
        let (c0, c1) = (cv[0], cv.get(1).copied().flatten());
        match op {
            Mul if fc(0) == Some(1.0) => return a[1],
            Mul if fc(1) == Some(1.0) => return a[0],
            Mul if fc(0) == Some(0.0) || fc(1) == Some(0.0) => return self.float(0.0),
            Add if fc(0) == Some(0.0) => return a[1],
            Add | Sub if fc(1) == Some(0.0) => return a[0],
            Sub if fc(0) == Some(0.0) => return self.op(Neg, &[a[1]]),
            Div | Pow if fc(1) == Some(1.0) => return a[0],
            // As for a product with 0: the other operand is taken as a
            // finite number that is not 0.
            Div if fc(0) == Some(0.0) => return self.float(0.0),
            // `x / 0` is an infinity with the sign of `x`, so a clamp of it
            // is one of the two limits. (The division node gives 0 there.)
            Clamp if cv[1].is_some() && cv[2].is_some() => {
                let value = self.node(a[0]);
                let parts = (value.op == Op::Scalar(Div)).then(|| (value.args[0], value.args[1]));
                if let Some((x, _)) = parts.filter(|(_, d)| self.const_bits(*d) == Some(0.0f32.to_bits())) {
                    let zero = self.float(0.0);
                    let positive = self.op(FGt, &[x, zero]);
                    return self.select(positive, a[2], a[1]);
                }
            }
            // An infinite constant (`log2(0)`, a blur level of a glass with
            // no blur): the other operand is taken as a finite number, as for
            // a product with 0. Blender has no infinite constant.
            Add | Sub | Min | Max if fc(0).or(fc(1)).is_some_and(f32::is_infinite) => {
                let (at, inf) = if fc(0).is_some_and(f32::is_infinite) { (0, fc(0)) } else { (1, fc(1)) };
                let inf = inf.unwrap_or_default();
                let other = a[1 - at];
                return match op {
                    Add => a[at],
                    Sub if at == 0 => a[0],
                    Sub => self.float(-inf),
                    Min if inf > 0.0 => other,
                    Max if inf < 0.0 => other,
                    _ => a[at],
                };
            }
            Mix if fc(2) == Some(0.0) => return a[0],
            Mix if fc(2) == Some(1.0) => return a[1],
            // Both ends are the same value: `a + (a - a) * t` is `a`. As for
            // a product with 0, `t` is taken as a finite number.
            Mix if a[0] == a[1] => return a[0],
            LAnd | LOr if a[0] == a[1] => return a[0],
            LAnd | LOr => {
                // One operand is a constant: the result is it or the other operand.
                let absorbing = (op == LOr) as u32;
                for (c, other) in [(c0, a[1]), (c1, a[0])] {
                    if let Some(c) = c {
                        return if c == absorbing { self.boolean(op == LOr) } else { other };
                    }
                }
            }
            BOr if c0 == Some(0) => return a[1],
            BOr if c1 == Some(0) => return a[0],
            LNot if self.node(a[0]).op == Op::Scalar(LNot) => return self.node(a[0]).args[0],
            // `fract(x)` is 0 or more, or not a number: it is never below a
            // limit of 0 or less (an ordered comparison is false for "not a number").
            FLt if fc(1).is_some_and(|limit| limit <= 0.0) && self.node(a[0]).op == Op::Scalar(Fract) => {
                return self.boolean(false);
            }
            FGt if fc(0).is_some_and(|limit| limit <= 0.0) && self.node(a[1]).op == Op::Scalar(Fract) => {
                return self.boolean(false);
            }
            BAnd | Shr | Half => {
                if let Some(n) = self.field(op, a, &cv) {
                    return n;
                }
            }
            _ => {}
        }
        let mut args = a.to_vec();
        if op.commutative() {
            args.sort_unstable();
        }
        self.intern(Op::Scalar(op), kind, args)
    }

    /// A shift or mask of an integer input is a named bit field of it.
    fn field(&mut self, op: ScalarOp, a: &[NodeId], cv: &[Option<u32>]) -> Option<NodeId> {
        let (x, c) = match (cv[0], cv.get(1).copied().flatten()) {
            (Some(c), None) if op == ScalarOp::BAnd => (a[1], Some(c)),
            (_, c) => (a[0], c),
        };
        let source = self.node(x).clone();
        // A word that the shader chooses at run time from input words (an
        // array read with a run-time index): the field of each word, chosen.
        if source.op == Op::Select && source.kind == Kind::I && self.word_choice(x) {
            let branch = |g: &mut Self, w: NodeId| {
                let args: Vec<NodeId> = a.iter().map(|&n| if n == x { w } else { n }).collect();
                g.op(op, &args)
            };
            let (t, f) = (branch(self, source.args[1]), branch(self, source.args[2]));
            return Some(self.select(source.args[0], t, f));
        }
        let make = |g: &mut Self, leaf: &str, shift: u32, width: u32| {
            g.intern(Op::Field { leaf: leaf.to_owned(), shift, width }, Kind::I, Vec::new())
        };
        match (op, &source.op, c) {
            (ScalarOp::Shr, Op::Leaf(name), Some(c)) if source.kind == Kind::I && c < 32 => {
                Some(make(self, name, c, 32 - c))
            }
            (ScalarOp::BAnd, _, Some(c)) if c & c.wrapping_add(1) == 0 => {
                let bits = 32 - c.leading_zeros();
                match &source.op {
                    Op::Leaf(name) if source.kind == Kind::I => Some(make(self, name, 0, bits)),
                    Op::Field { leaf, shift, width } => Some(make(self, leaf, *shift, bits.min(*width))),
                    _ => None,
                }
            }
            // One run of bits above bit 0 (a flag): the field, shifted back
            // into place. Then only those bits are a value of the material.
            (ScalarOp::BAnd, Op::Leaf(name), Some(c)) if source.kind == Kind::I && c != 0 => {
                let low = c.trailing_zeros();
                let run = c >> low;
                if run & run.wrapping_add(1) != 0 {
                    return None;
                }
                let field = make(self, name, low, 32 - run.leading_zeros());
                let low = self.int(low);
                Some(self.op(ScalarOp::Shl, &[field, low]))
            }
            (ScalarOp::Half, Op::Leaf(name), _) if source.kind == Kind::I => {
                let low = make(self, name, 0, 16);
                Some(self.intern(Op::Scalar(ScalarOp::Half), Kind::F, vec![low]))
            }
            _ => None,
        }
    }

    /// `n` is an integer input word or a field of one, or a select of such.
    fn word_choice(&self, n: NodeId) -> bool {
        let node = self.node(n);
        match node.op {
            Op::Leaf(_) => node.kind == Kind::I,
            Op::Field { .. } => true,
            Op::Select => self.word_choice(node.args[1]) && self.word_choice(node.args[2]),
            _ => false,
        }
    }

    /// The nodes that `roots` depend on, in rising order.
    pub fn live(&self, roots: &[NodeId]) -> Vec<NodeId> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = roots.to_vec();
        while let Some(n) = stack.pop() {
            if !std::mem::replace(&mut seen[n as usize], true) {
                stack.extend(&self.node(n).args);
            }
        }
        (0..self.nodes.len() as NodeId).filter(|&n| seen[n as usize]).collect()
    }

    /// The 32-bit values of `roots` for concrete inputs.
    pub fn evaluate(&self, roots: &[NodeId], inputs: &mut dyn Inputs) -> Vec<u32> {
        let mut val = vec![0u32; self.nodes.len()];
        let mut texels: HashMap<NodeId, [f32; 4]> = HashMap::new();
        for n in self.live(roots) {
            let node = self.node(n);
            let a = &node.args;
            val[n as usize] = match &node.op {
                Op::Const(bits) => *bits,
                Op::Leaf(name) => inputs.leaf(node.kind, name),
                Op::Field { leaf, shift, width } => {
                    let mask = if *width >= 32 { u32::MAX } else { (1 << width) - 1 };
                    (inputs.leaf(Kind::I, leaf) >> shift) & mask
                }
                Op::Tex(read) => {
                    // An integer operand (a texel fetch) is passed by its value.
                    let number = |&x: &NodeId| match self.node(x).kind {
                        Kind::I => val[x as usize] as i32 as f32,
                        _ => f32::from_bits(val[x as usize]),
                    };
                    let f: Vec<f32> = a.iter().map(number).collect();
                    let (coords, extra) = f.split_at(read.coords as usize);
                    texels.insert(n, inputs.texture(read, coords, extra.first().copied()));
                    0
                }
                Op::TexChannel(c) => texels[&a[0]][*c as usize].to_bits(),
                Op::Select => val[a[if val[a[0] as usize] != 0 { 1 } else { 2 }] as usize],
                Op::Deriv(_) => TEST_DERIVATIVE.to_bits(),
                Op::Scalar(op) => {
                    let v: Vec<u32> = a.iter().map(|&x| val[x as usize]).collect();
                    op.fold(&v)
                }
            };
        }
        roots.iter().map(|&r| val[r as usize]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fractional part of a number is not below 0. A shader that fades
    /// an object out compares a noise value of this form with the amount of
    /// the fade: with no fade, the comparison is false at each pixel.
    #[test]
    fn a_fractional_part_is_never_below_zero() {
        let mut g = Graph::new();
        let x = g.leaf(Kind::F, "x");
        let noise = g.op(ScalarOp::Fract, &[x]);
        let (zero, below, above) = (g.float(0.0), g.float(-0.5), g.float(0.25));
        for limit in [zero, below] {
            let cut = g.op(ScalarOp::FLt, &[noise, limit]);
            assert_eq!(g.const_bits(cut), Some(0));
            let cut = g.op(ScalarOp::FGt, &[limit, noise]);
            assert_eq!(g.const_bits(cut), Some(0));
        }
        // A limit above 0 can be true, and another value can be below 0.
        let cut = g.op(ScalarOp::FLt, &[noise, above]);
        assert_eq!(g.const_bits(cut), None);
        let cut = g.op(ScalarOp::FLt, &[x, zero]);
        assert_eq!(g.const_bits(cut), None);
    }

    #[test]
    fn a_mix_of_a_value_with_itself_is_that_value() {
        let mut g = Graph::new();
        let (a, t) = (g.leaf(Kind::F, "a"), g.leaf(Kind::F, "t"));
        assert_eq!(g.op(ScalarOp::Mix, &[a, a, t]), a);
        // Two layers that both have no clear coat: the mix is 0 for each `t`,
        // so a test of it above 0 is a constant.
        let zero = g.float(0.0);
        let coat = g.op(ScalarOp::Mix, &[zero, zero, t]);
        let has_coat = g.op(ScalarOp::FGt, &[coat, zero]);
        assert_eq!(g.const_bits(has_coat), Some(0));
        let b = g.leaf(Kind::F, "b");
        assert_ne!(g.op(ScalarOp::Mix, &[a, b, t]), a);
    }

    /// The step of a parallax search is `direction * depth / (z * steps)`.
    /// With a depth of 0 each step reads the texture at the same place.
    #[test]
    fn zero_divided_by_a_value_is_zero() {
        let mut g = Graph::new();
        let (x, z) = (g.leaf(Kind::F, "x"), g.leaf(Kind::F, "z"));
        let zero = g.float(0.0);
        let step = g.op(ScalarOp::Mul, &[x, zero]);
        let step = g.op(ScalarOp::Div, &[step, z]);
        assert_eq!(g.const_bits(step), Some(0));
        let uv = g.leaf(Kind::F, "uv");
        assert_eq!(g.op(ScalarOp::Sub, &[uv, step]), uv);
        // A value divided by 0 is not folded.
        let other = g.op(ScalarOp::Div, &[x, zero]);
        assert_eq!(g.const_bits(other), None);
    }

    #[test]
    fn equal_nodes_are_shared_and_constants_fold() {
        let mut g = Graph::new();
        let x = g.leaf(Kind::F, "x");
        let two = g.float(2.0);
        let three = g.float(3.0);
        assert_eq!(g.op(ScalarOp::Mul, &[x, two]), g.op(ScalarOp::Mul, &[two, x]));
        let six = g.op(ScalarOp::Mul, &[two, three]);
        assert_eq!(g.const_bits(six), Some(6.0f32.to_bits()));
        let one = g.float(1.0);
        assert_eq!(g.op(ScalarOp::Mul, &[x, one]), x);
    }

    #[test]
    fn a_select_on_a_constant_is_one_of_its_values() {
        let mut g = Graph::new();
        let (a, b) = (g.leaf(Kind::F, "a"), g.leaf(Kind::F, "b"));
        let yes = g.boolean(true);
        assert_eq!(g.select(yes, a, b), a);
        let c = g.leaf(Kind::B, "c");
        assert_eq!(g.select(c, a, a), a);
    }

    #[test]
    fn an_operation_on_a_select_of_constants_becomes_a_select() {
        let mut g = Graph::new();
        let c = g.leaf(Kind::B, "c");
        let (three, zero, five) = (g.int(3), g.int(0), g.int(5));
        let model = g.select(c, three, zero);
        // Both values are below 5, so the test does not depend on `c`.
        let below = g.op(ScalarOp::ULe, &[model, five]);
        assert_eq!(g.const_bits(below), Some(1));
    }

    #[test]
    fn shift_and_mask_of_an_input_word_is_a_named_field() {
        let mut g = Graph::new();
        let w = g.leaf(Kind::I, "word");
        let eight = g.int(8);
        let mask = g.int(0xFF);
        let hi = g.op(ScalarOp::Shr, &[w, eight]);
        let field = g.op(ScalarOp::BAnd, &[mask, hi]);
        assert_eq!(g.node(field).op, Op::Field { leaf: "word".into(), shift: 8, width: 8 });
    }

    /// `Entries[tintEntry - 1]` with a run-time entry (paletteLib,
    /// MeshDecal): the shader chooses the word, then unpacks it. The unpack
    /// of the chosen word is the choice of the unpacked fields.
    #[test]
    fn field_of_a_chosen_word_is_the_choice_of_the_fields() {
        let mut g = Graph::new();
        let c = g.leaf(Kind::B, "c");
        let (a, b) = (g.leaf(Kind::I, "a"), g.leaf(Kind::I, "b"));
        let word = g.select(c, a, b);
        let sixteen = g.int(16);
        let high = g.op(ScalarOp::Shr, &[word, sixteen]);
        let half = g.op(ScalarOp::Half, &[high]);
        assert_eq!(g.node(half).op, Op::Select);
        for (branch, leaf) in [(1, "a"), (2, "b")] {
            let unpacked = g.node(half).args[branch];
            assert_eq!(g.node(unpacked).op, Op::Scalar(ScalarOp::Half));
            let field = g.node(unpacked).args[0];
            assert_eq!(g.node(field).op, Op::Field { leaf: leaf.into(), shift: 16, width: 16 });
        }
    }
}
