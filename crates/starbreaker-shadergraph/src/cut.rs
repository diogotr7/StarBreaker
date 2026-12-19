//! The cut of a lit forward shader: its colour as a sum of light terms times
//! light-free coefficients, and the light-free values that the lighting
//! reads.
//!
//! After [`crate::translate_lit`], the colour of a lit forward pass depends on
//! the lights only through light leaves and light sources (`light.rs`).
//! Blender lights the surface itself, so the graph must give the values
//! around the lighting, not the lit colour:
//!
//! - [`split`]: the colour, as `sum(coefficient * term) + rest`. A term is a
//!   lit node that is not linear in the lit values (a light leaf, a product
//!   of two lit values, the result of a function of a lit value). The
//!   coefficients and the rest are free of light. The split goes through
//!   `+`, `-`, negation, a product or a quotient with one lit side, `fma`,
//!   `mix` with a light-free factor, a select on a light-free condition, and
//!   `min(x, c)` with a constant `c` of at least [`RANGE_LIMIT`].
//!   The game adds the light to the picture in this linear way
//!   (`Reflectance_DualColourBlend` in `GlassPBR`), so the coefficients are
//!   the surface values after the lighting: the albedo of the diffuse light,
//!   the weight of the specular light.
//! - [`boundary`]: the light-free nodes that a lit node reads: the inputs of
//!   the lighting (normal, smoothness, reflectance, view vector, flags). An
//!   opaque light loop hides what it reads; the [`cone`] of a node goes
//!   through the witness of each light leaf to show it.
//!
//! Which term is diffuse light and which is specular, and which boundary
//! value is the normal, is a rule of the family (the role table of the
//! export); this module gives the facts the rule needs: [`sources`] (the
//! named leaves and images in the cone of a node) and [`derives`] (one node
//! is in the cone of another).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::graph::{Graph, NodeId, Op, ScalarOp};
use crate::light::LightRule;

/// For each node of `g`: true if it depends on a source of `rule`.
pub fn lit_mask(g: &Graph, rule: &LightRule) -> Vec<bool> {
    let mut lit = Vec::with_capacity(g.len());
    for i in 0..g.len() {
        let node = g.node(i as NodeId);
        lit.push(rule.is_source(&node.op) || node.args.iter().any(|&a| lit[a as usize]));
    }
    lit
}

/// The smallest bound of a `min` that the split goes through. The game
/// clamps the colour of a forward pass to the range of its half-float render
/// target (`min(x, 64512)` in `GlassPBR_PS`): a limit of the storage, not a
/// step of the look. A lit colour in Blender is far below it.
pub const RANGE_LIMIT: f32 = 32768.0;

/// A value as `sum(terms[t] * t) + rest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linear {
    /// Term node to its coefficient node.
    pub terms: BTreeMap<NodeId, NodeId>,
    pub rest: NodeId,
}

struct Splitter<'a> {
    g: &'a mut Graph,
    /// The lit mask, extended for the nodes that the split makes.
    lit: Vec<bool>,
    memo: HashMap<NodeId, Linear>,
}

impl Splitter<'_> {
    /// A node that the split makes is lit if an operand is lit (it is an
    /// operation, never a source).
    fn is_lit(&mut self, n: NodeId) -> bool {
        for i in self.lit.len()..self.g.len() {
            let lit = self.g.node(i as NodeId).args.iter().any(|&a| self.lit[a as usize]);
            self.lit.push(lit);
        }
        self.lit[n as usize]
    }

    fn range_limit(&self, n: NodeId) -> bool {
        self.g.const_bits(n).is_some_and(|b| f32::from_bits(b) >= RANGE_LIMIT)
    }

    fn scale(&mut self, x: &Linear, k: NodeId) -> Linear {
        let terms = x.terms.iter().map(|(&t, &c)| (t, self.g.op(ScalarOp::Mul, &[c, k]))).collect();
        Linear { terms, rest: self.g.op(ScalarOp::Mul, &[x.rest, k]) }
    }

    fn add(&mut self, x: &Linear, y: &Linear) -> Linear {
        let mut terms = x.terms.clone();
        for (&t, &c) in &y.terms {
            let sum = match terms.get(&t) {
                Some(&d) => self.g.op(ScalarOp::Add, &[d, c]),
                None => c,
            };
            terms.insert(t, sum);
        }
        Linear { terms, rest: self.g.op(ScalarOp::Add, &[x.rest, y.rest]) }
    }

    fn negate(&mut self, x: &Linear) -> Linear {
        let minus = self.g.float(-1.0);
        self.scale(x, minus)
    }

    fn select(&mut self, c: NodeId, x: &Linear, y: &Linear) -> Linear {
        let zero = self.g.float(0.0);
        let keys: BTreeSet<NodeId> = x.terms.keys().chain(y.terms.keys()).copied().collect();
        let terms = keys
            .into_iter()
            .map(|t| {
                let (a, b) = (x.terms.get(&t).copied().unwrap_or(zero), y.terms.get(&t).copied().unwrap_or(zero));
                (t, self.g.select(c, a, b))
            })
            .collect();
        Linear { terms, rest: self.g.select(c, x.rest, y.rest) }
    }

    /// `select(c, x, y)` with a lit condition `c` (a test of the light). A
    /// term with the same coefficient in both arms stays a term with that
    /// coefficient. Another term `t` becomes the terms `select(c, t, 0)` and
    /// `select(c, 0, t)`, each with its own coefficient; a rest that differs
    /// becomes the term `select(c, rest x, rest y)`.
    fn lit_select(&mut self, c: NodeId, x: &Linear, y: &Linear) -> Linear {
        let zero = self.g.float(0.0);
        let mut terms = BTreeMap::new();
        let keys: BTreeSet<NodeId> = x.terms.keys().chain(y.terms.keys()).copied().collect();
        for t in keys {
            match (x.terms.get(&t), y.terms.get(&t)) {
                (Some(&a), Some(&b)) if a == b => drop(terms.insert(t, a)),
                (a, b) => {
                    if let Some(&a) = a {
                        terms.insert(self.g.select(c, t, zero), a);
                    }
                    if let Some(&b) = b {
                        terms.insert(self.g.select(c, zero, t), b);
                    }
                }
            }
        }
        let mut out = Linear { terms, rest: x.rest };
        if x.rest != y.rest {
            let one = self.g.float(1.0);
            out.rest = zero;
            out.terms.insert(self.g.select(c, x.rest, y.rest), one);
        }
        out
    }

    fn term(&mut self, n: NodeId) -> Linear {
        let (one, zero) = (self.g.float(1.0), self.g.float(0.0));
        Linear { terms: BTreeMap::from([(n, one)]), rest: zero }
    }

    fn split(&mut self, n: NodeId) -> Linear {
        if !self.is_lit(n) {
            return Linear { terms: BTreeMap::new(), rest: n };
        }
        if let Some(known) = self.memo.get(&n) {
            return known.clone();
        }
        let node = self.g.node(n).clone();
        let a = &node.args;
        let lit: Vec<bool> = a.iter().map(|&x| self.is_lit(x)).collect();
        let out = match node.op {
            Op::Scalar(ScalarOp::Add) => {
                let (x, y) = (self.split(a[0]), self.split(a[1]));
                self.add(&x, &y)
            }
            Op::Scalar(ScalarOp::Sub) => {
                let (x, y) = (self.split(a[0]), self.split(a[1]));
                let minus_y = self.negate(&y);
                self.add(&x, &minus_y)
            }
            Op::Scalar(ScalarOp::Neg) => {
                let x = self.split(a[0]);
                self.negate(&x)
            }
            Op::Scalar(ScalarOp::Mul) if lit[0] != lit[1] => {
                let (l, k) = if lit[0] { (a[0], a[1]) } else { (a[1], a[0]) };
                let x = self.split(l);
                self.scale(&x, k)
            }
            Op::Scalar(ScalarOp::Div) if lit[0] && !lit[1] => {
                let x = self.split(a[0]);
                let one = self.g.float(1.0);
                let inverse = self.g.op(ScalarOp::Div, &[one, a[1]]);
                self.scale(&x, inverse)
            }
            Op::Scalar(ScalarOp::Fma) if !(lit[0] && lit[1]) => {
                let product = if lit[0] || lit[1] {
                    let (l, k) = if lit[0] { (a[0], a[1]) } else { (a[1], a[0]) };
                    let x = self.split(l);
                    self.scale(&x, k)
                } else {
                    Linear { terms: BTreeMap::new(), rest: self.g.op(ScalarOp::Mul, &[a[0], a[1]]) }
                };
                let c = self.split(a[2]);
                self.add(&product, &c)
            }
            // mix(x, y, t) = x (1 - t) + y t.
            Op::Scalar(ScalarOp::Mix) if !lit[2] => {
                let (x, y) = (self.split(a[0]), self.split(a[1]));
                let one = self.g.float(1.0);
                let keep = self.g.op(ScalarOp::Sub, &[one, a[2]]);
                let (x, y) = (self.scale(&x, keep), self.scale(&y, a[2]));
                self.add(&x, &y)
            }
            Op::Scalar(ScalarOp::Min) if self.range_limit(a[1]) || self.range_limit(a[0]) => {
                let x = if self.range_limit(a[1]) { a[0] } else { a[1] };
                self.split(x)
            }
            Op::Select if !lit[0] => {
                let (x, y) = (self.split(a[1]), self.split(a[2]));
                self.select(a[0], &x, &y)
            }
            Op::Select => {
                let (x, y) = (self.split(a[1]), self.split(a[2]));
                self.lit_select(a[0], &x, &y)
            }
            _ => self.term(n),
        };
        self.memo.insert(n, out.clone());
        out
    }
}

/// Each root of `roots` as a [`Linear`] in the lit values. `lit` is the mask
/// of [`lit_mask`] (or of more sources); nodes that the split makes are
/// above its end, and are light-free.
pub fn split(g: &mut Graph, lit: &[bool], roots: &[NodeId]) -> Vec<Linear> {
    let mut s = Splitter { g, lit: lit.to_vec(), memo: HashMap::new() };
    roots.iter().map(|&r| s.split(r)).collect()
}

/// The nodes in the cone of `roots`, through the witnesses of light leaves
/// ([`crate::Translation::witness`]): a light leaf with a witness adds the
/// cone of the witness. In rising order.
pub fn cone(g: &Graph, witness: &BTreeMap<NodeId, NodeId>, roots: &[NodeId]) -> Vec<NodeId> {
    let mut seen = vec![false; g.len()];
    let mut stack = roots.to_vec();
    while let Some(n) = stack.pop() {
        if !std::mem::replace(&mut seen[n as usize], true) {
            stack.extend(&g.node(n).args);
            stack.extend(witness.get(&n));
        }
    }
    (0..g.len() as NodeId).filter(|&n| seen[n as usize]).collect()
}

/// The light-free nodes that a lit node in the [`cone`] of `roots` reads, in
/// rising order. Constants are not counted.
pub fn boundary(g: &Graph, lit: &[bool], witness: &BTreeMap<NodeId, NodeId>, roots: &[NodeId]) -> Vec<NodeId> {
    let is_lit = |n: NodeId| lit.get(n as usize).copied().unwrap_or(false);
    let mut out = BTreeSet::new();
    for n in cone(g, witness, roots) {
        if !is_lit(n) {
            continue;
        }
        for &a in &g.node(n).args {
            if !is_lit(a) && g.const_bits(a).is_none() {
                out.insert(a);
            }
        }
    }
    out.into_iter().collect()
}

/// The named leaves and images in the [`cone`] of `n`: a leaf by its name, a
/// texture read by `tex:<image>`.
pub fn sources(g: &Graph, witness: &BTreeMap<NodeId, NodeId>, n: NodeId) -> BTreeSet<String> {
    cone(g, witness, &[n])
        .into_iter()
        .filter_map(|m| match &g.node(m).op {
            Op::Leaf(name) | Op::Field { leaf: name, .. } => Some(name.clone()),
            Op::Tex(read) => Some(format!("tex:{}", read.image)),
            _ => None,
        })
        .collect()
}

/// True if `of` is in the cone of `n` (and is not `n`).
pub fn derives(g: &Graph, n: NodeId, of: NodeId) -> bool {
    n != of && g.live(&[n]).contains(&of)
}
