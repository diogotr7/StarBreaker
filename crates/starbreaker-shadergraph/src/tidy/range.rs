//! Conservative numeric bounds for the float-only integer lowering.
//!
//! `Ranges` follows the scalar DAG from constants, fields and bounded float
//! expressions. `require_exact` refuses an emitted integer without a proof
//! that its operands and result fit the contiguous exact f32 integer range.
//! Unknown inputs have no assumed range; random proof trials are not bounds.
//! Texture channels are bounded only with a caller-supplied source-format proof.
//! A bitwise and with an operand of 0 or more is bounded by that operand.
//! A signed right shift by a constant is the floor of a division.
//! The vertex colour is bounded by the export's own vertex format (u8 per channel).
//!
//! A select whose condition compares one of its values bounds that value on
//! its side (`x < -4 ? -4 : x` is at least -4). An unbounded float-to-integer
//! conversion keeps the order of its float form, so it may stay outside the
//! exact interval when every reader only compares it with an exact operand
//! or passes it through a select whose result is proven exact.

use std::collections::HashMap;

use crate::graph::{Graph, Kind, NodeId, Op, ScalarOp as S};
use crate::{Error, MeshAttribute};
use super::Bindings;

// IEEE binary32 represents every integer in this closed interval exactly.
const EXACT: f64 = (1u32 << f32::MANTISSA_DIGITS) as f64;
const SIGN_BIT: f64 = (1u32 << 31) as f64;
/// Every signed integer value.
const I32: Range = Range { low: i32::MIN as f64, high: i32::MAX as f64 };

/// Closed bounds. `Some` excludes NaN, but may include infinities.
/// f64 stores signed i32 bounds exactly, including i32::MAX.
#[derive(Clone, Copy, Debug)]
struct Range {
    low: f64,
    high: f64,
}

impl Range {
    fn new(low: f64, high: f64) -> Option<Self> {
        (low <= high).then_some(Self { low, high })
    }

    fn union(self, other: Self) -> Self {
        Self { low: self.low.min(other.low), high: self.high.max(other.high) }
    }

    fn finite(self) -> Option<Self> {
        (self.low.is_finite() && self.high.is_finite()).then_some(self)
    }

    fn integer(self) -> Option<Self> {
        (self.low >= i32::MIN as f64 && self.high <= i32::MAX as f64).then_some(self)
    }

    /// Float endpoints use f32 arithmetic too, so rounding cannot make the
    /// actual shader result escape bounds computed with f64 arithmetic.
    fn unary(self, f: impl Fn(f32) -> f32) -> Option<Self> {
        Self::new(f(self.low as f32) as f64, f(self.high as f32) as f64)
    }
}

/// The range of each operand, as the caller knows it.
type Get<'a> = &'a dyn Fn(NodeId) -> Option<Range>;

/// One value of a select where its condition says something.
enum Side {
    /// The condition cannot hold there.
    Never,
    May(Option<Range>),
}

/// All live nodes, computed once in operand order and shared by vector passes.
pub(super) struct Ranges {
    ranges: Vec<Option<Range>>,
    /// Integers that are exact, or whose only inexact readers keep the
    /// order of the float form (see [`Ranges::ordered_only`]).
    accepted: Vec<bool>,
}

impl Ranges {
    pub(super) fn new(g: &Graph, roots: &[NodeId], bindings: &Bindings) -> Self {
        let live = g.live(roots);
        let mut out = Self { ranges: vec![None; g.len()], accepted: vec![false; g.len()] };
        for &n in &live {
            out.ranges[n as usize] = out.node(g, n, bindings);
        }
        out.accept(g, &live, roots);
        out
    }

    fn get(&self, n: NodeId) -> Option<Range> {
        self.ranges[n as usize]
    }

    fn exact(&self, n: NodeId) -> bool {
        self.get(n).is_some_and(|r| r.low >= -EXACT && r.high <= EXACT)
    }

    /// The lowering keeps the order of the integer: its float is the
    /// integer, or (a conversion past the signed limits) a float that the
    /// conversion would saturate. A comparison with an exact operand then
    /// has the same result. Vulkan gives a float-to-integer conversion of
    /// NaN, an infinity or a value past the integer limits no defined
    /// value, so those inputs are not covered (a select lowers to a mix,
    /// and an infinity times 0 is NaN).
    fn ordered(&self, g: &Graph, n: NodeId, ordered: &[bool]) -> bool {
        let node = g.node(n);
        node.kind == Kind::I
            && (self.exact(n)
                || node.op == Op::Scalar(S::F2S)
                || node.op == Op::Select && node.args[1..].iter().all(|&a| ordered[a as usize]))
    }

    /// Mark the integers that `require_exact` lets through: exact ones, and
    /// ordered ones whose readers only compare them with an exact operand
    /// or select them into an accepted result (readers come later in
    /// operand order, so they are decided first). A root is read by the
    /// surface, so it must be exact.
    fn accept(&mut self, g: &Graph, live: &[NodeId], roots: &[NodeId]) {
        let mut ordered = vec![false; g.len()];
        let mut readers: Vec<Vec<NodeId>> = vec![Vec::new(); g.len()];
        for &n in live {
            ordered[n as usize] = self.ordered(g, n, &ordered);
            for &a in &g.node(n).args {
                readers[a as usize].push(n);
            }
        }
        for &n in live.iter().rev() {
            self.accepted[n as usize] = self.exact(n)
                || ordered[n as usize]
                    && !roots.contains(&n)
                    && readers[n as usize].iter().all(|&r| self.ordered_only(g, n, r));
        }
    }

    /// `reader` reads `n` only through its order.
    fn ordered_only(&self, g: &Graph, n: NodeId, reader: NodeId) -> bool {
        let node = g.node(reader);
        match node.op {
            Op::Scalar(S::SLt | S::SLe | S::SGt | S::SGe | S::IEq | S::INe) => {
                let mut others = node.args.iter().filter(|&&a| a != n).peekable();
                others.peek().is_some() && others.all(|&a| self.exact(a))
            }
            Op::Select => node.args[0] != n && self.accepted[reader as usize],
            _ => false,
        }
    }

    /// What the select condition `c` says where it is `taken`: the integer
    /// it compares and its range there (`None`: the condition cannot hold).
    /// The compared integer is the operand that is not a constant.
    fn assume(&self, g: &Graph, c: NodeId, taken: bool, get: Get) -> Option<(NodeId, Option<Range>)> {
        let cond = g.node(c);
        if let Op::Scalar(S::LNot) = cond.op {
            return self.assume(g, cond.args[0], !taken, get);
        }
        let Op::Scalar(op @ (S::SLt | S::SLe | S::SGt | S::SGe)) = cond.op else { return None };
        let (p, q) = (cond.args[0], cond.args[1]);
        let first = !matches!(g.node(p).op, Op::Const(_));
        let (x, other) = if first { (p, q) } else { (q, p) };
        let o = get(other)?;
        let range = get(x).unwrap_or(I32);
        // As "x is less (or equal)" or "x is greater (or equal)" than `o`;
        // not taken, `!(x < o)` is `x >= o`.
        let less = matches!(op, S::SLt | S::SLe) == first;
        let or_equal = matches!(op, S::SLe | S::SGe);
        let (less, or_equal) = if taken { (less, or_equal) } else { (!less, !or_equal) };
        let bounded = match (less, or_equal) {
            (true, true) => Range::new(range.low, range.high.min(o.high)),
            (true, false) => Range::new(range.low, range.high.min(o.high - 1.0)),
            (false, true) => Range::new(range.low.max(o.low), range.high),
            (false, false) => Range::new(range.low.max(o.low + 1.0), range.high),
        };
        Some((x, bounded))
    }

    /// The range of the select value `v` where condition `c` is `taken`.
    /// `deep` also bounds a value made from the compared integer (a clamp
    /// of it), not only the integer itself.
    fn side(&self, g: &Graph, b: &Bindings, c: NodeId, v: NodeId, taken: bool, get: Get, deep: bool) -> Side {
        let plain = || get(v).or((g.node(v).kind == Kind::I).then_some(I32));
        match self.assume(g, c, taken, get) {
            None => Side::May(plain()),
            Some((_, None)) => Side::Never,
            Some((x, Some(r))) if x == v => Side::May(Some(r)),
            Some((x, Some(r))) if deep => Side::May(self.under(g, b, v, x, r)),
            Some(_) => Side::May(plain()),
        }
    }

    /// The range of `v` when the integer `x` is in `r`. A node made before
    /// `x` (a lower id: operands come first) does not read it.
    fn under(&self, g: &Graph, b: &Bindings, v: NodeId, x: NodeId, r: Range) -> Option<Range> {
        let mut known: HashMap<NodeId, Option<Range>> = HashMap::from([(x, Some(r))]);
        let mut stack = vec![(v, false)];
        while let Some((n, ready)) = stack.pop() {
            if n < x || known.contains_key(&n) {
                continue;
            }
            if !ready {
                stack.push((n, true));
                stack.extend(g.node(n).args.iter().map(|&a| (a, false)));
                continue;
            }
            let get = |a: NodeId| if a < x { self.get(a) } else { known[&a] };
            let range = self.eval(g, n, b, &get, false);
            known.insert(n, range);
        }
        if v < x { self.get(v) } else { known[&v] }
    }

    pub(super) fn require_exact(&self, g: &Graph, n: NodeId) -> Result<(), Error> {
        let node = g.node(n);
        if node.kind != Kind::I {
            return Ok(());
        }
        // The signed-float convention cannot represent this F2U branch.
        // Check it before the narrower precision guard to name the cause.
        if node.op == Op::Scalar(S::F2U) && self.get(node.args[0]).is_none_or(|r| r.high >= SIGN_BIT) {
            return Err(Error::Unsupported("f2u_range: input is not proven below 2^31".into()));
        }
        if self.accepted[n as usize] {
            return Ok(());
        }
        Err(Error::Unsupported(format!(
            "integer_range: {:?} is not proven within [-2^24, 2^24]", node.op
        )))
    }

    fn node(&self, g: &Graph, n: NodeId, bindings: &Bindings) -> Option<Range> {
        self.eval(g, n, bindings, &|a| self.get(a), true)
    }

    /// The range of `n` from the ranges of its operands (`get`).
    fn eval(&self, g: &Graph, n: NodeId, bindings: &Bindings, get: Get, deep: bool) -> Option<Range> {
        let node = g.node(n);
        if node.kind == Kind::B {
            return Range::new(0.0, 1.0);
        }
        match node.op {
            Op::Const(bits) => {
                let x = match node.kind {
                    Kind::I => bits as i32 as f64,
                    Kind::F => f32::from_bits(bits) as f64,
                    _ => return None,
                };
                Range::new(x, x)
            }
            Op::Field { width, .. } if width < 32 => Range::new(0.0, ((1u32 << width) - 1) as f64),
            Op::TexChannel(_) => {
                let Op::Tex(read) = &g.node(node.args[0]).op else { return None };
                bindings.textures.get(&read.image).filter(|t| t.unorm)?;
                Range::new(0.0, 1.0)
            }
            Op::Select => {
                let c = node.args[0];
                match [true, false].map(|taken| self.side(g, bindings, c, node.args[2 - taken as usize], taken, get, deep)) {
                    [Side::May(r), Side::Never] | [Side::Never, Side::May(r)] => r,
                    [Side::May(a), Side::May(b)] => Some(a?.union(b?)),
                    [Side::Never, Side::Never] => None,
                }
            }
            Op::Leaf(ref name) if node.kind == Kind::F => {
                let input = &bindings.leaves.get(name)?.input;
                let attribute = bindings.inputs.iter().find(|i| &i.name == input)?.attribute;
                matches!(attribute, Some(MeshAttribute::Color | MeshAttribute::ColorAlpha)).then_some(())?;
                Range::new(0.0, 1.0)
            }
            Op::Scalar(op) => self.scalar(op, &node.args, get),
            _ => None,
        }
    }

    /// `min`/`max` ignore one NaN, as `ScalarOp::fold` does. A known side
    /// therefore supplies a one-sided bound even when the other is unknown.
    fn minmax(a: Option<Range>, b: Option<Range>, max: bool) -> Option<Range> {
        let combine = |x: f64, y: f64| if max { x.max(y) } else { x.min(y) };
        match (a, b) {
            (Some(a), Some(b)) => Range::new(combine(a.low, b.low), combine(a.high, b.high)),
            (Some(r), None) | (None, Some(r)) => {
                if max { Range::new(r.low, f64::INFINITY) } else { Range::new(f64::NEG_INFINITY, r.high) }
            }
            _ => None,
        }
    }

    fn scalar(&self, op: S, args: &[NodeId], get: Get) -> Option<Range> {
        let at = |i: usize| get(args[i]);
        match op {
            S::Min | S::Max => return Self::minmax(at(0), at(1), op == S::Max),
            S::Clamp => return Self::minmax(Self::minmax(at(0), at(1), true), at(2), false),
            _ => {}
        }
        // Two's complement `x & m` is in [0, m] for any `x` when `m` is 0 or more.
        if op == S::BAnd {
            let high = [at(0), at(1)].into_iter().flatten().filter(|r| r.low >= 0.0).map(|r| r.high).reduce(f64::min);
            return high.and_then(|high| Range::new(0.0, high));
        }
        let a = at(0)?;
        if op == S::Sar {
            let by = at(1).filter(|b| b.low == b.high && (0.0..32.0).contains(&b.low))?;
            let scale = 2f64.powi(by.low as i32);
            return Range::new((a.low / scale).floor(), (a.high / scale).floor());
        }
        // Saturation follows the scalar graph's Rust cast rules. F2U's
        // signed transition is checked separately by `require_exact`.
        match op {
            S::F2S => return Range::new(a.low as i32 as f64, a.high as i32 as f64),
            S::F2U if a.high < SIGN_BIT => return Range::new(a.low as u32 as f64, a.high as u32 as f64),
            S::S2F => return a.unary(|x| x),
            S::U2F => {
                let convert = |x: f64| (x as i32 as u32 as f32) as f64;
                return if a.low < 0.0 && a.high >= 0.0 {
                    Range::new(0.0, u32::MAX as f32 as f64)
                } else {
                    Range::new(convert(a.low), convert(a.high))
                };
            }
            S::INeg => return Range::new(-a.high, -a.low)?.integer(),
            S::IAdd | S::ISub | S::IMul => {
                let b = at(1)?;
                let r = match op {
                    S::IAdd => Range::new(a.low + b.low, a.high + b.high),
                    S::ISub => Range::new(a.low - b.high, a.high - b.low),
                    _ => {
                        let p = [a.low * b.low, a.low * b.high, a.high * b.low, a.high * b.high];
                        Range::new(p.into_iter().fold(f64::INFINITY, f64::min), p.into_iter().fold(f64::NEG_INFINITY, f64::max))
                    }
                };
                // A wrapping interval needs modular analysis. Refuse it.
                return r?.integer();
            }
            _ => {}
        }
        let a = a.finite()?;
        match op {
            S::Neg => Range::new(-a.high, -a.low),
            S::Floor => a.unary(f32::floor),
            S::Abs => Range::new(if a.low <= 0.0 && a.high >= 0.0 { 0.0 } else { a.low.abs().min(a.high.abs()) }, a.low.abs().max(a.high.abs())),
            S::Fract => Range::new(0.0, 1.0),
            S::Sign | S::Sin | S::Cos => Range::new(-1.0, 1.0),
            S::Add | S::Sub | S::Mul | S::Div => {
                let b = at(1)?.finite()?;
                if op == S::Div && b.low <= 0.0 && b.high >= 0.0 {
                    return None;
                }
                let mut low = f64::INFINITY;
                let mut high = f64::NEG_INFINITY;
                for x in [a.low as f32, a.high as f32] {
                    for y in [b.low as f32, b.high as f32] {
                        let z = match op { S::Add => x + y, S::Sub => x - y, S::Mul => x * y, _ => x / y } as f64;
                        low = low.min(z);
                        high = high.max(z);
                    }
                }
                Range::new(low, high)
            }
            _ => None,
        }
    }
}
