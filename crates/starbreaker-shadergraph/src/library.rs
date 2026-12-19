//! SPIR-V to scalar graph: the GLSL.std.450 instruction set.
//!
//! `Translator::glsl` turns one extended instruction into graph nodes. An
//! instruction with a scalar operation of its own is in the table (`direct`).
//! The others are built from scalar operations here: the vector functions
//! (`normalize`, `cross`, `reflect`, `refract`, ...), `step`, and the integer
//! minimum, maximum, clamp and absolute value, which are selects on a
//! comparison. An instruction that is not here is refused.

use rspirv::spirv::GlslStd450Op as Gl;

use crate::Error;
use crate::exec::{Scalars, unsupported};
use crate::graph::{NodeId, ScalarOp};
use crate::translate::Translator;

/// A component-wise instruction that is one scalar operation.
fn direct(op: Gl) -> Option<ScalarOp> {
    use ScalarOp::*;
    Some(match op {
        Gl::FAbs => Abs,
        Gl::Sqrt => Sqrt,
        Gl::Floor => Floor,
        Gl::Fract => Fract,
        Gl::Sin => Sin,
        Gl::Cos => Cos,
        Gl::Exp => Exp,
        Gl::Exp2 => Exp2,
        Gl::Log => Log,
        Gl::Log2 => Log2,
        Gl::FSign => Sign,
        Gl::FMax | Gl::NMax => Max,
        Gl::FMin | Gl::NMin => Min,
        Gl::Pow => Pow,
        Gl::FMix => Mix,
        Gl::FClamp | Gl::NClamp => Clamp,
        Gl::SmoothStep => SmoothStep,
        Gl::Fma => Fma,
        _ => return None,
    })
}

impl Translator<'_> {
    /// The larger (`larger`) or the smaller of two integers, each component.
    /// `less` is the comparison of the sign wanted (`SLt` or `ULt`).
    fn extreme(&mut self, less: ScalarOp, larger: bool, x: &[NodeId], y: &[NodeId]) -> Vec<NodeId> {
        x.iter().zip(y).map(|(&x, &y)| {
            let take_y = if larger { self.g.op(less, &[x, y]) } else { self.g.op(less, &[y, x]) };
            self.g.select(take_y, y, x)
        }).collect()
    }

    pub(crate) fn glsl(&mut self, code: u32, v: &[Scalars]) -> Result<Vec<NodeId>, Error> {
        let Some(op) = Gl::from_u32(code) else { return unsupported(format!("GLSL.std.450 {code}")) };
        if let Some(o) = direct(op) {
            return self.map(o, v);
        }
        let operands = match op {
            Gl::Refract | Gl::SClamp | Gl::UClamp => 3,
            Gl::Distance | Gl::Cross | Gl::Step | Gl::Reflect | Gl::UMax | Gl::UMin => 2,
            _ => 1,
        };
        if v.len() != operands {
            return Err(Error::Malformed(format!("GLSL.std.450 {op:?} with {} operands", v.len())));
        }
        let x = &v[0];
        Ok(match op {
            // `ceil(x)` is `-floor(-x)`, exact for every float (also -0 and NaN),
            // so the graph needs no operation of its own for it.
            Gl::Ceil => x.iter().map(|&c| {
                let n = self.g.op(ScalarOp::Neg, &[c]);
                let f = self.g.op(ScalarOp::Floor, &[n]);
                self.g.op(ScalarOp::Neg, &[f])
            }).collect(),
            Gl::Normalize => {
                let d = self.dot(x, x);
                let len = self.g.op(ScalarOp::Sqrt, &[d]);
                x.iter().map(|&c| self.g.op(ScalarOp::Div, &[c, len])).collect()
            }
            Gl::InverseSqrt => {
                let one = self.g.float(1.0);
                x.iter().map(|&c| {
                    let root = self.g.op(ScalarOp::Sqrt, &[c]);
                    self.g.op(ScalarOp::Div, &[one, root])
                }).collect()
            }
            Gl::Length => {
                let d = self.dot(x, x);
                vec![self.g.op(ScalarOp::Sqrt, &[d])]
            }
            Gl::Distance => {
                let d = self.map(ScalarOp::Sub, v)?;
                let dd = self.dot(&d, &d);
                vec![self.g.op(ScalarOp::Sqrt, &[dd])]
            }
            Gl::Cross => {
                let y = &v[1];
                [(1, 2), (2, 0), (0, 1)].iter().map(|&(i, j)| {
                    let l = self.g.op(ScalarOp::Mul, &[x[i], y[j]]);
                    let r = self.g.op(ScalarOp::Mul, &[x[j], y[i]]);
                    self.g.op(ScalarOp::Sub, &[l, r])
                }).collect()
            }
            Gl::UnpackHalf2x16 => {
                let sixteen = self.g.int(16);
                let high = self.g.op(ScalarOp::Shr, &[x[0], sixteen]);
                vec![self.g.op(ScalarOp::Half, &[x[0]]), self.g.op(ScalarOp::Half, &[high])]
            }
            // step(edge, x): 0 below the edge, else 1
            Gl::Step => {
                let (zero, one) = (self.g.float(0.0), self.g.float(1.0));
                self.map(ScalarOp::FLt, &[v[1].clone(), x.clone()])?.iter().map(|&below| self.g.select(below, zero, one)).collect()
            }
            // reflect(I, N) = I - 2 * dot(N, I) * N
            Gl::Reflect => {
                let n = &v[1];
                let d = self.dot(n, x);
                let two = self.g.float(2.0);
                let twice = self.g.op(ScalarOp::Mul, &[two, d]);
                x.iter().zip(n.iter()).map(|(&i, &n)| {
                    let along = self.g.op(ScalarOp::Mul, &[twice, n]);
                    self.g.op(ScalarOp::Sub, &[i, along])
                }).collect()
            }
            // refract(I, N, eta): k = 1 - eta^2 * (1 - dot(N, I)^2);
            // k < 0 ? 0 : eta * I - (eta * dot(N, I) + sqrt(k)) * N
            Gl::Refract => {
                let (n, &[eta]) = (&v[1], &*v[2]) else {
                    return Err(Error::Malformed("refract with a ratio that is not a scalar".into()));
                };
                let (zero, one) = (self.g.float(0.0), self.g.float(1.0));
                let d = self.dot(n, x);
                let eta2 = self.g.op(ScalarOp::Mul, &[eta, eta]);
                let d2 = self.g.op(ScalarOp::Mul, &[d, d]);
                let sin2 = self.g.op(ScalarOp::Sub, &[one, d2]);
                let scaled = self.g.op(ScalarOp::Mul, &[eta2, sin2]);
                let k = self.g.op(ScalarOp::Sub, &[one, scaled]);
                let none = self.g.op(ScalarOp::FLt, &[k, zero]);
                let root = self.g.op(ScalarOp::Sqrt, &[k]);
                let eta_d = self.g.op(ScalarOp::Mul, &[eta, d]);
                let along = self.g.op(ScalarOp::Add, &[eta_d, root]);
                x.iter().zip(n.iter()).map(|(&i, &n)| {
                    let bent = self.g.op(ScalarOp::Mul, &[eta, i]);
                    let back = self.g.op(ScalarOp::Mul, &[along, n]);
                    let ray = self.g.op(ScalarOp::Sub, &[bent, back]);
                    self.g.select(none, zero, ray)
                }).collect()
            }
            Gl::SAbs => {
                let zero = self.g.int(0);
                x.iter().map(|&x| {
                    let negative = self.g.op(ScalarOp::SLt, &[x, zero]);
                    let opposite = self.g.op(ScalarOp::INeg, &[x]);
                    self.g.select(negative, opposite, x)
                }).collect()
            }
            Gl::UMax => self.extreme(ScalarOp::ULt, true, x, &v[1]),
            Gl::UMin => self.extreme(ScalarOp::ULt, false, x, &v[1]),
            // clamp(x, low, high) = min(max(x, low), high)
            Gl::SClamp | Gl::UClamp => {
                let less = if op == Gl::SClamp { ScalarOp::SLt } else { ScalarOp::ULt };
                let raised = self.extreme(less, true, x, &v[1]);
                self.extreme(less, false, &raised, &v[2])
            }
            op => return unsupported(format!("GLSL.std.450 {op:?}")),
        })
    }
}
