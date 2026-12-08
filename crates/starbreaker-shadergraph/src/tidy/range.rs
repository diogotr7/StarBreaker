//! Conservative numeric bounds for the float-only integer lowering.
//!
//! `Ranges` follows the scalar DAG from constants, fields and bounded float
//! expressions. `require_exact` refuses an emitted integer without a proof
//! that its operands and result fit the contiguous exact f32 integer range.
//! Unknown inputs have no assumed range; random proof trials are not bounds.
//! Texture channels are bounded only with a caller-supplied source-format proof.

use crate::graph::{Graph, Kind, NodeId, Op, ScalarOp as S};
use crate::Error;
use super::Bindings;

// IEEE binary32 represents every integer in this closed interval exactly.
const EXACT: f64 = (1u32 << f32::MANTISSA_DIGITS) as f64;
const SIGN_BIT: f64 = (1u32 << 31) as f64;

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

/// All live nodes, computed once in operand order and shared by vector passes.
pub(super) struct Ranges(Vec<Option<Range>>);

impl Ranges {
    pub(super) fn new(g: &Graph, roots: &[NodeId], bindings: &Bindings) -> Self {
        let mut out = Self(vec![None; g.len()]);
        for n in g.live(roots) {
            out.0[n as usize] = out.node(g, n, bindings);
        }
        out
    }

    fn get(&self, n: NodeId) -> Option<Range> {
        self.0[n as usize]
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
        if self.get(n).is_some_and(|r| r.low >= -EXACT && r.high <= EXACT) {
            return Ok(());
        }
        Err(Error::Unsupported(format!(
            "integer_range: {:?} is not proven within [-2^24, 2^24]", node.op
        )))
    }

    fn node(&self, g: &Graph, n: NodeId, bindings: &Bindings) -> Option<Range> {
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
            Op::Select => Some(self.get(node.args[1])?.union(self.get(node.args[2])?)),
            Op::Scalar(op) => self.scalar(op, &node.args),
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

    fn scalar(&self, op: S, args: &[NodeId]) -> Option<Range> {
        let at = |i: usize| self.get(args[i]);
        match op {
            S::Min | S::Max => return Self::minmax(at(0), at(1), op == S::Max),
            S::Clamp => return Self::minmax(Self::minmax(at(0), at(1), true), at(2), false),
            _ => {}
        }
        let a = at(0)?;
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
