//! Scalars to vectors: the scalar graph becomes contract operations.
//!
//! [`vectorize`] walks from the surface values down. Three scalars that are
//! the x, y and z of one thing become one vector operand ([`Shape`] says
//! how): a constant, the colour of a texture read, a vector input, or one
//! vector operation in place of three equal scalar operations. A sum of
//! three products becomes a dot product. A scalar that is a component of
//! such a vector is read from it with `separate`, so the work is not done
//! two times.
//!
//! The same walk writes each scalar operation as contract operations. A
//! boolean becomes a float (1 or 0): a select becomes `mix`, "and" becomes
//! `min`, "not" becomes `1 - x` or changes the places of the values of a
//! `mix`. An operation with no Blender node (integer
//! bit logic or a screen derivative) is refused. Integer nodes need bounds
//! from `range` that prove exact float representation before lowering.
//! A texture read keeps its level only when it is a footprint read under the
//! discard condition (`sample_level`, WOR-2664).

use std::collections::{HashMap, HashSet};

use super::ir::{Roots, TOp, TRef, Tidy};
use super::range::Ranges;
use super::{Bindings, Surface};
use crate::graph::{Graph, Kind, NodeId, Op, ScalarOp, TexMode};
use crate::{Error, InputClass, OpKind, ValueType};

/// Three scalars of the scalar graph. `None` is a component that nobody reads
/// (the third coordinate of a texture read); a constant has 0 there.
type Triple = [Option<NodeId>; 3];

/// How a triple can be one vector operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Const,
    /// The same scalar three times.
    Splat,
    /// Red, green and blue of one texture read.
    Colour,
    /// The components of one vector input.
    Input,
    /// The same operation on three operand triples.
    Op,
}

fn unsupported<T>(what: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Unsupported(what.to_string()))
}

/// The vector operation for three equal scalar operations.
fn vector_kind(op: &Op) -> Option<OpKind> {
    use ScalarOp as S;
    Some(match op {
        Op::Select | Op::Scalar(S::Mix) => OpKind::Vmix,
        Op::Scalar(S::Add) => OpKind::Vadd,
        Op::Scalar(S::Sub) => OpKind::Vsub,
        Op::Scalar(S::Mul) => OpKind::Vmul,
        Op::Scalar(S::Div) => OpKind::Vdiv,
        Op::Scalar(S::Min) => OpKind::Vmin,
        Op::Scalar(S::Max) | Op::Scalar(S::Clamp) => OpKind::Vmax,
        Op::Scalar(S::Abs) => OpKind::Vabs,
        Op::Scalar(S::Floor) => OpKind::Vfloor,
        Op::Scalar(S::Fract) => OpKind::Vfract,
        Op::Scalar(S::Neg) => OpKind::Scale,
        Op::Scalar(S::Fma) => OpKind::Vmadd,
        _ => return None,
    })
}

struct Pass<'a> {
    g: &'a Graph,
    ranges: &'a Ranges,
    b: &'a Bindings,
    types: HashMap<&'a str, (InputClass, Option<ValueType>)>,
    t: Tidy,
    /// Scalar to the vector that it is a component of, from the pass before.
    part_of: &'a HashMap<NodeId, (Triple, u8)>,
    found: HashMap<NodeId, (Triple, u8)>,
    shapes: HashMap<Triple, Option<Shape>>,
    vectors: HashMap<Triple, TRef>,
    /// The vector operations whose operands are being made now.
    making: HashSet<Triple>,
    scalars: HashMap<NodeId, TRef>,
    conditions: HashMap<NodeId, (TRef, bool)>,
    /// The nodes under the discard condition: a footprint read there keeps
    /// its level ([`Pass::sample`]).
    discard_cone: &'a HashSet<NodeId>,
}

impl<'a> Pass<'a> {
    fn shape(&mut self, t: Triple) -> Option<Shape> {
        if let Some(&s) = self.shapes.get(&t) {
            return s;
        }
        let g = self.g;
        let real: Vec<NodeId> = t.iter().flatten().copied().collect();
        let first = g.node(*real.first()?);
        let same_op = real.iter().all(|&x| g.node(x).op == first.op);
        let shape = if real.iter().all(|&x| g.const_bits(x).is_some()) {
            Some(Shape::Const)
        } else if real.iter().all(|&x| x == real[0]) {
            Some(Shape::Splat)
        } else if real.iter().all(|&x| matches!(g.node(x).op, Op::TexChannel(_))) {
            let source = first.args[0];
            let in_order = t.iter().enumerate().all(|(i, x)| {
                x.is_none_or(|x| g.node(x).op == Op::TexChannel(i as u8) && g.node(x).args[0] == source)
            });
            let flat = matches!(&g.node(source).op, Op::Tex(read) if read.coords == 2);
            (in_order && flat).then_some(Shape::Colour)
        } else if real.iter().all(|&x| matches!(g.node(x).op, Op::Leaf(_))) {
            let input = self.leaf(real[0]).map(|l| l.input.as_str());
            let in_order = t.iter().enumerate().all(|(i, x)| {
                x.is_none_or(|x| self.leaf(x).is_some_and(|l| Some(l.input.as_str()) == input && l.component == Some(i as u8)))
            });
            in_order.then_some(Shape::Input)
        } else if same_op && vector_kind(&first.op).is_some() && real.iter().all(|&x| g.node(x).kind == Kind::F) {
            // Marked first: an operand column asks for the shape of its own triples only.
            self.shapes.insert(t, None);
            self.align(t).map(|_| Shape::Op)
        } else {
            None
        };
        self.shapes.insert(t, shape);
        shape
    }

    fn leaf(&self, n: NodeId) -> Option<&'a super::LeafBinding> {
        match &self.g.node(n).op {
            Op::Leaf(name) => self.b.leaves.get(name),
            _ => None,
        }
    }

    /// The operand triples of a vector operation: column `i` holds operand
    /// `i` of each component. `None` when more than one column is no vector.
    fn align(&mut self, t: Triple) -> Option<Vec<Triple>> {
        let g = self.g;
        let rows: Vec<Option<&[NodeId]>> = t.iter().map(|x| x.map(|x| g.node(x).args.as_slice())).collect();
        let first = g.node(t.iter().flatten().copied().next()?);
        let width = first.args.len();
        if rows.iter().flatten().any(|r| r.len() != width) {
            return None;
        }
        if first.op == Op::Scalar(ScalarOp::Clamp) && rows.iter().flatten().any(|r| r[1..].iter().any(|&x| g.const_bits(x).is_none())) {
            return None;
        }
        // The scalar graph sorts the operands of `a + b`, so a row can be reversed.
        let can_flip = matches!(first.op, Op::Scalar(op) if op.commutative()) && width == 2;
        let mut best: Option<(usize, Vec<Triple>)> = None;
        for flips in 0..(if can_flip { 4u32 } else { 1 }) {
            let columns: Vec<Triple> = (0..width)
                .map(|i| {
                    std::array::from_fn(|c| {
                        let flip = c > 0 && flips >> (c - 1) & 1 == 1;
                        rows[c].map(|r| r[if flip { width - 1 - i } else { i }])
                    })
                })
                .collect();
            let bad = columns.iter().filter(|&&c| self.shape(c).is_none()).count();
            if best.as_ref().is_none_or(|(b, _)| bad < *b) {
                best = Some((bad, columns));
            }
        }
        best.filter(|(bad, _)| *bad <= 1).map(|(_, columns)| columns)
    }

    fn constant(&self, n: NodeId) -> Result<u32, Error> {
        self.ranges.require_exact(self.g, n)?;
        let node = self.g.node(n);
        let Op::Const(bits) = node.op else { return unsupported("not a constant") };
        match node.kind {
            Kind::B => Ok((bits as f32).to_bits()),
            Kind::F if f32::from_bits(bits).is_finite() => Ok(bits),
            Kind::F => unsupported(format!("the constant {} is not finite", f32::from_bits(bits))),
            // A signed integer: see `integer_op`.
            Kind::I => Ok((bits as i32 as f32).to_bits()),
            _ => unsupported("integer constant"),
        }
    }

    /// The triple as one operand: a vector, or a float that stands for all three.
    fn vector(&mut self, t: Triple) -> Result<TRef, Error> {
        for n in t.into_iter().flatten() {
            self.ranges.require_exact(self.g, n)?;
        }
        if let Some(&r) = self.vectors.get(&t) {
            return Ok(r);
        }
        let g = self.g;
        // Two components of a vector that is known, and a third that nobody reads: that vector.
        let known = t.iter().flatten().next().and_then(|x| self.part_of.get(x)).map(|&(whole, _)| whole);
        if let Some(whole) = known.filter(|&whole| whole != t) {
            let fits = |(i, x): (usize, &Option<NodeId>)| x.is_none_or(|x| self.part_of.get(&x) == Some(&(whole, i as u8)));
            if t.iter().enumerate().all(fits) {
                let r = self.vector(whole)?;
                self.vectors.insert(t, r);
                return Ok(r);
            }
        }
        let shape = self.shape(t);
        let first = t.iter().flatten().copied().next();
        let r = match (shape, first) {
            (Some(Shape::Const), _) => {
                let mut v = [0u32; 3];
                for (slot, x) in v.iter_mut().zip(t) {
                    *slot = x.map(|x| self.constant(x)).transpose()?.unwrap_or(0);
                }
                if v[0] == v[1] && v[1] == v[2] { TRef::F(v[0]) } else { TRef::V(v) }
            }
            (Some(Shape::Splat), Some(x)) => self.scalar(x)?,
            (Some(Shape::Colour), Some(x)) => TRef::N(self.sample(g.node(x).args[0])?, 0),
            (Some(Shape::Input), Some(x)) => match self.leaf(x) {
                Some(l) => self.input(&l.input)?,
                None => return unsupported("input with no binding"),
            },
            (Some(Shape::Op), Some(x)) => {
                let columns = self.align(t).ok_or_else(|| Error::Malformed("vector operation lost its operands".into()))?;
                let mut args = Vec::with_capacity(columns.len());
                self.making.insert(t);
                for &c in &columns {
                    args.push(self.vector(c)?);
                }
                self.making.remove(&t);
                // One condition for all components: "not" changes the places of the two values.
                if let (Op::Select, Some(Shape::Splat), Some(c)) = (&g.node(x).op, self.shape(columns[0]), columns[0][0]) {
                    let (condition, negated) = self.condition(c)?;
                    args[0] = condition;
                    if negated {
                        args.swap(1, 2);
                    }
                }
                self.vector_op(&g.node(x).op, args)
            }
            _ => {
                let mut parts = [TRef::float(0.0); 3];
                for (slot, x) in parts.iter_mut().zip(t) {
                    if let Some(x) = x {
                        *slot = self.scalar(x)?;
                    }
                }
                self.t.math(OpKind::Combine, &parts)
            }
        };
        if matches!(shape, Some(Shape::Op | Shape::Colour | Shape::Input)) && self.t.is_vector(r) {
            for (i, x) in t.iter().enumerate() {
                if let Some(x) = x.filter(|&x| g.const_bits(x).is_none()) {
                    self.found.entry(x).or_insert((t, i as u8));
                }
            }
        }
        self.vectors.insert(t, r);
        Ok(r)
    }

    fn vector_op(&mut self, op: &Op, a: Vec<TRef>) -> TRef {
        use ScalarOp as S;
        let t = &mut self.t;
        match op {
            // `c ? a : b` is `mix(b, a, c)` with c as 1 or 0.
            Op::Select => t.math(OpKind::Vmix, &[a[2], a[1], a[0]]),
            Op::Scalar(S::Clamp) => {
                let low = t.math(OpKind::Vmax, &a[..2]);
                t.math(OpKind::Vmin, &[low, a[2]])
            }
            Op::Scalar(S::Neg) => t.math(OpKind::Scale, &[a[0], TRef::float(-1.0)]),
            Op::Scalar(S::Mul) => match (t.is_vector(a[0]), t.is_vector(a[1])) {
                (true, false) => t.math(OpKind::Scale, &[a[0], a[1]]),
                (false, true) => t.math(OpKind::Scale, &[a[1], a[0]]),
                _ => t.math(OpKind::Vmul, &a),
            },
            // `vector_kind` is `Some` for each operation with the shape `Op`.
            other => t.math(vector_kind(other).unwrap_or(OpKind::Vadd), &a),
        }
    }

    fn input(&mut self, name: &str) -> Result<TRef, Error> {
        let Some(&(class, value_type)) = self.types.get(name) else {
            return unsupported(format!("the binding names the input {name}, which is not declared"));
        };
        if class.is_texture() {
            return unsupported(format!("the texture input {name} is read as a value"));
        }
        let vector = value_type == Some(ValueType::Vector);
        Ok(TRef::N(self.t.add(TOp::Input { name: name.to_owned(), vector }, Vec::new()), 0))
    }

    fn sample(&mut self, tex: NodeId) -> Result<u32, Error> {
        let node = self.g.node(tex);
        let Op::Tex(read) = &node.op else { return Err(Error::Malformed("a channel of a node that is no texture read".into())) };
        if read.coords != 2 {
            return unsupported(format!("texture {} is read with {} coordinates", read.image, read.coords));
        }
        if read.mode == TexMode::Fetch {
            return unsupported(format!("texture {} is read by a texel fetch", read.image));
        }
        let Some(binding) = self.b.textures.get(&read.image) else {
            return unsupported(format!("texture with no binding: {}", read.image));
        };
        if !self.types.get(binding.input.as_str()).is_some_and(|(class, _)| class.is_texture()) {
            return unsupported(format!("the binding of {} names {}, which is no texture input", read.image, binding.input));
        }
        let uv = self.vector([Some(node.args[0]), Some(node.args[1]), None])?;
        // A footprint read (the implicit level made explicit) under the
        // discard condition keeps its level (WOR-2664): a threshold on the
        // texels of level 0 drops thin detail that the game's mip keeps, and
        // supersampling cannot average a threshold back. Any other level or
        // bias operand is dropped: Blender selects the detail level.
        if read.mode == TexMode::Footprint && self.discard_cone.contains(&tex) {
            let level = self.scalar(node.args[2])?;
            return Ok(self.t.add(TOp::Sample(binding.input.clone()), vec![uv, level]));
        }
        Ok(self.t.add(TOp::Sample(binding.input.clone()), vec![uv]))
    }

    fn dot(&mut self, n: NodeId) -> Result<Option<TRef>, Error> {
        let g = self.g;
        let is = |x: NodeId, op: ScalarOp| g.node(x).op == Op::Scalar(op);
        let args = &g.node(n).args;
        let inner: Vec<NodeId> = args.iter().copied().filter(|&x| is(x, ScalarOp::Add)).collect();
        if inner.len() != 1 {
            return Ok(None);
        }
        // (t0 + t1) + t2
        let mut terms = g.node(inner[0]).args.clone();
        terms.extend(args.iter().copied().filter(|&x| x != inner[0]));
        if terms.len() != 3 || terms.iter().any(|&x| !is(x, ScalarOp::Mul)) {
            return Ok(None);
        }
        let pair = |i: usize, flip: bool| {
            let p = &g.node(terms[i]).args;
            if flip { (p[1], p[0]) } else { (p[0], p[1]) }
        };
        for flips in 0..4u32 {
            let p = [pair(0, false), pair(1, flips & 1 == 1), pair(2, flips & 2 == 2)];
            let (a, b): (Triple, Triple) = (p.map(|x| Some(x.0)), p.map(|x| Some(x.1)));
            let (ka, kb) = (self.shape(a), self.shape(b));
            let (Some(ka), Some(kb)) = (ka, kb) else { continue };
            if ka != Shape::Splat && kb != Shape::Splat && !(ka == Shape::Const && kb == Shape::Const) {
                let (va, vb) = (self.vector(a)?, self.vector(b)?);
                return Ok(Some(self.t.math(OpKind::Dot, &[va, vb])));
            }
        }
        Ok(None)
    }

    /// One scalar of the scalar graph as a float operand.
    fn scalar(&mut self, n: NodeId) -> Result<TRef, Error> {
        self.ranges.require_exact(self.g, n)?;
        if let Some(&r) = self.scalars.get(&n) {
            return Ok(r);
        }
        let g = self.g;
        let node = g.node(n);
        let r = if let Op::Const(_) = node.op {
            TRef::F(self.constant(n)?)
        } else if let Some(&(t, i)) = self.part_of.get(&n).filter(|(t, _)| !self.making.contains(t)) {
            // Not while the operands of `t` are made: a component of `t` can
            // be below another component of it, and `t` is not there yet.
            let v = self.vector(t)?;
            self.t.component(v, i)
        } else {
            match &node.op {
                Op::Leaf(name) => {
                    let Some(l) = self.b.leaves.get(name) else { return unsupported(format!("input with no binding: {name}")) };
                    let v = self.input(&l.input)?;
                    match (l.component, self.t.is_vector(v)) {
                        (Some(c), true) if c < 3 => self.t.component(v, c),
                        (None, false) => v,
                        _ => return unsupported(format!("the binding of {name} does not fit the type of {}", l.input)),
                    }
                }
                Op::TexChannel(c) => {
                    let s = self.sample(node.args[0])?;
                    if *c == 3 { TRef::N(s, 1) } else { self.t.component(TRef::N(s, 0), *c) }
                }
                Op::Select => {
                    let (c, negated) = self.condition(node.args[0])?;
                    let (a, b) = (self.scalar(node.args[1])?, self.scalar(node.args[2])?);
                    // `c ? a : b` is `mix(b, a, c)` with c as 1 or 0.
                    self.t.math(OpKind::Mix, &if negated { [a, b, c] } else { [b, a, c] })
                }
                Op::Scalar(
                    ScalarOp::FLe
                    | ScalarOp::FGe
                    | ScalarOp::FNe
                    | ScalarOp::SLe
                    | ScalarOp::SGe
                    | ScalarOp::INe
                    | ScalarOp::LNot
                    | ScalarOp::LAnd
                    | ScalarOp::LOr,
                ) => {
                    let (c, negated) = self.condition(n)?;
                    if negated { self.t.math(OpKind::Sub, &[TRef::float(1.0), c]) } else { c }
                }
                Op::Scalar(op) => {
                    let dot = if *op == ScalarOp::Add { self.dot(n)? } else { None };
                    match dot {
                        Some(d) => d,
                        None => {
                            let mut a = Vec::with_capacity(node.args.len());
                            for &x in &node.args {
                                a.push(self.scalar(x)?);
                            }
                            self.scalar_op(*op, &a)?
                        }
                    }
                }
                Op::Deriv(_) => {
                    let of = match &g.node(node.args[0]).op {
                        Op::Leaf(leaf) => format!(" (of {leaf})"),
                        _ => String::new(),
                    };
                    return unsupported(format!("a screen derivative that is not the detail level of a texture read{of}"));
                }
                Op::Field { leaf, .. } => return unsupported(format!("a bit field of {leaf} is not a constant and not an input")),
                other => return unsupported(format!("{other:?} has no node")),
            }
        };
        self.scalars.insert(n, r);
        Ok(r)
    }

    /// A boolean as a float (1 or 0) and a flag: with the flag, the boolean
    /// is "not" the float. The contract has no "less or equal": `a <= b` is
    /// "not `a > b`" (the two differ only when an operand is not a number).
    /// A reader that can take the "not" itself (a select changes the places
    /// of its two values) needs no `1 - x` node.
    fn condition(&mut self, n: NodeId) -> Result<(TRef, bool), Error> {
        use OpKind as K;
        use ScalarOp as S;
        if let Some(&r) = self.conditions.get(&n) {
            return Ok(r);
        }
        let node = self.g.node(n);
        let r = match node.op {
            Op::Scalar(op @ (S::FLe | S::FGe | S::SLe | S::SGe | S::INe)) => {
                let (a, b) = (self.scalar(node.args[0])?, self.scalar(node.args[1])?);
                let not = match op {
                    S::FLe | S::SLe => self.t.math(K::Gt, &[a, b]),
                    S::FGe | S::SGe => self.t.math(K::Lt, &[a, b]),
                    _ => self.t.math(K::Compare, &[a, b, TRef::float(0.0)]),
                };
                (not, true)
            }
            Op::Scalar(S::FNe) => {
                let (a, b) = (self.scalar(node.args[0])?, self.scalar(node.args[1])?);
                let lt = self.t.math(K::Lt, &[a, b]);
                let gt = self.t.math(K::Gt, &[a, b]);
                (self.t.math(K::Max, &[lt, gt]), false)
            }
            Op::Scalar(S::LNot) => {
                let (c, negated) = self.condition(node.args[0])?;
                (c, !negated)
            }
            Op::Scalar(op @ (S::LAnd | S::LOr)) => {
                let (p, q) = (self.condition(node.args[0])?, self.condition(node.args[1])?);
                // "And" of 1-or-0 floats is `min`, "or" is `max`. Not-p and not-q is not (p or q).
                let (plain, both_negated) = if op == S::LAnd { (K::Min, K::Max) } else { (K::Max, K::Min) };
                if p.1 && q.1 {
                    (self.t.math(both_negated, &[p.0, q.0]), true)
                } else {
                    let float = |t: &mut Tidy, (c, negated): (TRef, bool)| if negated { t.math(K::Sub, &[TRef::float(1.0), c]) } else { c };
                    let (p, q) = (float(&mut self.t, p), float(&mut self.t, q));
                    (self.t.math(plain, &[p, q]), false)
                }
            }
            _ => (self.scalar(n)?, false),
        };
        self.conditions.insert(n, r);
        Ok(r)
    }

    fn scalar_op(&mut self, op: ScalarOp, a: &[TRef]) -> Result<TRef, Error> {
        use OpKind as K;
        use ScalarOp as S;
        let t = &mut self.t;
        let same = |op| match op {
            S::Add => Some(K::Add),
            S::Sub => Some(K::Sub),
            S::Mul => Some(K::Mul),
            S::Div => Some(K::Div),
            S::Min => Some(K::Min),
            S::Max => Some(K::Max),
            S::Pow => Some(K::Pow),
            S::Sqrt => Some(K::Sqrt),
            S::Abs => Some(K::Abs),
            S::Floor => Some(K::Floor),
            S::Fract => Some(K::Fract),
            S::Sin => Some(K::Sin),
            S::Cos => Some(K::Cos),
            S::Sign => Some(K::Sign),
            S::Mix => Some(K::Mix),
            S::Clamp => Some(K::Clamp),
            S::SmoothStep => Some(K::Smoothstep),
            S::Fma => Some(K::Madd),
            S::FLt => Some(K::Lt),
            S::FGt => Some(K::Gt),
            S::FRem => Some(K::Frem),
            S::Exp => Some(K::Exp),
            _ => None,
        };
        if let Some(kind) = same(op) {
            return Ok(t.math(kind, a));
        }
        Ok(match op {
            S::Neg => t.math(K::Mul, &[a[0], TRef::float(-1.0)]),
            S::Exp2 => t.math(K::Pow, &[TRef::float(2.0), a[0]]),
            // The Logarithm node divides by the logarithm of its base.
            S::Log => t.math(K::Log, &[a[0], TRef::float(std::f32::consts::E)]),
            S::Log2 => t.math(K::Log, &[a[0], TRef::float(2.0)]),
            // Blender Compare has a minimum epsilon, including when its
            // epsilon socket is zero. Ordered comparisons keep exact f32
            // equality on finite values instead.
            S::FEq => {
                let lt = t.math(K::Lt, a);
                let gt = t.math(K::Gt, a);
                let unequal = t.math(K::Max, &[lt, gt]);
                t.math(K::Sub, &[TRef::float(1.0), unequal])
            }
            other => return self.integer_op(other, a),
        })
    }

    /// Signed integer logic on floats of the mesh or the material (an
    /// array index from `floor(uv)`, paletteLib): Blender has no integer
    /// node, so each integer is the float of the same value. That is exact
    /// for the small integers of an index or a count, proven by `Ranges`
    /// before this method is reached. An unsigned integer is
    /// the float of its signed value too. No float form: an unsigned compare
    /// and the bit operations, except a mask of low bits and a signed right
    /// shift by a constant.
    fn integer_op(&mut self, op: ScalarOp, a: &[TRef]) -> Result<TRef, Error> {
        use OpKind as K;
        use ScalarOp as S;
        let t = &mut self.t;
        Ok(match op {
            S::IAdd => t.math(K::Add, a),
            S::ISub => t.math(K::Sub, a),
            S::IMul => t.math(K::Mul, a),
            S::INeg => t.math(K::Mul, &[a[0], TRef::float(-1.0)]),
            S::IEq => t.math(K::Compare, &[a[0], a[1], TRef::float(0.0)]),
            S::SLt => t.math(K::Lt, a),
            S::SGt => t.math(K::Gt, a),
            S::S2F => a[0],
            // Below 0 the signed value is the unsigned value less 2^32. The
            // sum rounds once, as the conversion of the unsigned value does.
            S::U2F => {
                let negative = t.math(K::Lt, &[a[0], TRef::float(0.0)]);
                t.math(K::Madd, &[negative, TRef::float(4_294_967_296.0), a[0]])
            }
            // The scalar graph (and the GPU) saturate a negative float to 0.
            S::F2U => {
                let positive = t.math(K::Max, &[a[0], TRef::float(0.0)]);
                t.math(K::Floor, &[positive])
            }
            // A mask of the `k` low bits (`2^k - 1`, k up to 24) is the
            // remainder by `2^k` towards minus infinity, also in two's
            // complement: `x - floor(x / 2^k) * 2^k`. Division by a power of
            // two and the products are exact for an exact integer `x`.
            S::BAnd => {
                let mask = |r: &TRef| match *r {
                    TRef::F(bits) => Some(f32::from_bits(bits) + 1.0)
                        .filter(|&m| m >= 1.0 && m <= (1u32 << 24) as f32 && (m as u32).is_power_of_two()),
                    _ => None,
                };
                let (x, m) = match (mask(&a[0]), mask(&a[1])) {
                    (_, Some(m)) => (a[0], m),
                    (Some(m), None) => (a[1], m),
                    (None, None) => return unsupported("BAnd of a mask that is not low bits has no node"),
                };
                let scaled = t.math(K::Mul, &[x, TRef::float(1.0 / m)]);
                let quotient = t.math(K::Floor, &[scaled]);
                t.math(K::Madd, &[quotient, TRef::float(-m), x])
            }
            // `x >> k` with the sign kept is `floor(x / 2^k)`, exact as above.
            S::Sar => {
                let TRef::F(bits) = a[1] else { return unsupported("Sar by a value that is not a constant has no node") };
                let by = f32::from_bits(bits);
                if !(0.0..32.0).contains(&by) {
                    return unsupported(format!("Sar by {by} has no node"));
                }
                let scaled = t.math(K::Mul, &[a[0], TRef::float((-by).exp2())]);
                t.math(K::Floor, &[scaled])
            }
            // Towards zero: `sign(x) * floor(|x|)`.
            S::F2S => {
                let magnitude = t.math(K::Abs, &[a[0]]);
                let whole = t.math(K::Floor, &[magnitude]);
                let sign = t.math(K::Sign, &[a[0]]);
                t.math(K::Mul, &[sign, whole])
            }
            other => return unsupported(format!("{other:?} has no node")),
        })
    }

    fn roots(&mut self, surface: &Surface) -> Result<Roots, Error> {
        let mut out = Roots::new();
        for (name, nodes) in surface.values() {
            match nodes[..] {
                [x, y, z] => out.push((name, self.vector([Some(x), Some(y), Some(z)])?, true)),
                [x] => out.push((name, self.scalar(x)?, false)),
                _ => {}
            }
        }
        Ok(out)
    }
}

/// The scalar graph below `surface` as contract operations.
pub fn vectorize(g: &Graph, surface: &Surface, b: &Bindings) -> Result<(Tidy, Roots), Error> {
    let ranges = Ranges::new(g, &surface.roots(), b);
    let types: HashMap<&str, _> = b.inputs.iter().map(|i| (i.name.as_str(), (i.class, input_type(i)))).collect();
    // A later pass knows which scalars are components of a vector.
    let mut part_of = HashMap::new();
    let discard_cone: HashSet<NodeId> = surface.discard.iter().flat_map(|&d| g.live(&[d])).collect();
    let mut result = None;
    for _ in 0..4 {
        let mut pass = Pass {
            g,
            ranges: &ranges,
            b,
            types: types.clone(),
            t: Tidy::default(),
            part_of: &part_of,
            found: HashMap::new(),
            shapes: HashMap::new(),
            vectors: HashMap::new(),
            making: HashSet::new(),
            scalars: HashMap::new(),
            conditions: HashMap::new(),
            discard_cone: &discard_cone,
        };
        let roots = pass.roots(surface)?;
        let same = pass.found == part_of;
        let Pass { t, found, .. } = pass;
        result = Some((t, roots));
        if same {
            break;
        }
        part_of = found;
    }
    result.ok_or_else(|| Error::Malformed("no vector pass ran".into()))
}

/// The value type of a non-texture input.
pub(super) fn input_type(i: &crate::GraphInput) -> Option<ValueType> {
    i.value_type.or(i.attribute.map(|a| a.value_type())).or(i.part.map(|p| p.value_type()))
}
