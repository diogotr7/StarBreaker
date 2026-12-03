//! The scalar operations of the graph and their arithmetic on constants.
//!
//! [`ScalarOp`] is the fixed operation set of a graph node. [`ScalarOp::fold`]
//! computes one operation on concrete 32-bit values; the graph uses it to fold
//! constants and to evaluate. Floats are IEEE single precision, so that a
//! folded constant is the value a 32-bit shader would compute. The reference
//! interpreter does not use this table: it has its own arithmetic.

use crate::graph::Kind;

/// One scalar operation. Operands and result are 32-bit values: a float (by
/// its bits), an integer, or a boolean (0 or 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarOp {
    Add, Sub, Mul, Div, FRem, Neg, Abs, Min, Max, Sqrt, Pow, Floor, Fract, Sin, Cos, Exp, Exp2, Log, Log2, Sign,
    Mix, Clamp, SmoothStep, Fma,
    /// Float comparisons. All are ordered: false when an operand is NaN.
    FLt, FGt, FLe, FGe, FEq, FNe,
    LAnd, LOr, LNot,
    IAdd, ISub, IMul, SDiv, SRem, UMod, INeg, Shr, Shl, Sar, BAnd, BOr, BXor,
    IEq, INe, ULt, ULe, UGt, UGe, SLt, SLe, SGt, SGe,
    U2F, S2F, F2U, F2S, Half, Bits2F, F2Bits,
}

fn f(x: u32) -> f32 {
    f32::from_bits(x)
}

/// Half-float bits to a float, by building the bits of the result.
pub fn half_to_f32(h: u32) -> f32 {
    let sign = (h & 0x8000) << 16;
    let exp = (h >> 10) & 0x1F;
    let man = h & 0x3FF;
    let magnitude = match exp {
        0 => (man as f32 * f32::from_bits(0x3380_0000)).to_bits(), // man * 2^-24, exact
        31 => 0x7F80_0000 | (man << 13),
        e => ((e + 112) << 23) | (man << 13),
    };
    f32::from_bits(sign | magnitude)
}

impl ScalarOp {
    /// The kind of the result.
    pub fn kind(self) -> Kind {
        use ScalarOp::*;
        match self {
            Add | Sub | Mul | Div | FRem | Neg | Abs | Min | Max | Sqrt | Pow | Floor | Fract | Sin | Cos | Exp | Exp2
            | Log | Log2 | Sign | Mix | Clamp | SmoothStep | Fma | U2F | S2F | Half | Bits2F => Kind::F,
            FLt | FGt | FLe | FGe | FEq | FNe | LAnd | LOr | LNot | IEq | INe | ULt | ULe | UGt | UGe | SLt | SLe
            | SGt | SGe => Kind::B,
            IAdd | ISub | IMul | SDiv | SRem | UMod | INeg | Shr | Shl | Sar | BAnd | BOr | BXor | F2U | F2S | F2Bits => Kind::I,
        }
    }

    /// True if the two operands can change places.
    pub fn commutative(self) -> bool {
        use ScalarOp::*;
        matches!(self, Add | Mul | Min | Max | LAnd | LOr | IAdd | IMul | BAnd | BOr | BXor | FEq | FNe | IEq | INe)
    }

    /// The result for concrete operands. Results that SPIR-V leaves undefined
    /// (a shift by 32 or more, a float that the integer type cannot hold, `Min`
    /// with a NaN) get the value of the plain Rust expression. An integer
    /// division by zero gives 0, and one that does not fit wraps.
    pub fn fold(self, a: &[u32]) -> u32 {
        use ScalarOp::*;
        let fl = |v: f32| v.to_bits();
        let b = |v: bool| v as u32;
        match self {
            Add => fl(f(a[0]) + f(a[1])),
            Sub => fl(f(a[0]) - f(a[1])),
            Mul => fl(f(a[0]) * f(a[1])),
            Div => fl(f(a[0]) / f(a[1])),
            // The sign of the dividend, as `OpFRem`.
            FRem => fl(f(a[0]) % f(a[1])),
            Neg => fl(-f(a[0])),
            Abs => fl(f(a[0]).abs()),
            Min => fl(f(a[0]).min(f(a[1]))),
            Max => fl(f(a[0]).max(f(a[1]))),
            Sqrt => fl(f(a[0]).sqrt()),
            Pow => fl(f(a[0]).powf(f(a[1]))),
            Floor => fl(f(a[0]).floor()),
            Fract => fl(f(a[0]) - f(a[0]).floor()),
            Sin => fl(f(a[0]).sin()),
            Cos => fl(f(a[0]).cos()),
            Exp => fl(f(a[0]).exp()),
            Exp2 => fl(f(a[0]).exp2()),
            Log => fl(f(a[0]).ln()),
            Log2 => fl(f(a[0]).log2()),
            Sign => {
                let x = f(a[0]);
                fl(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 })
            }
            Mix => fl(f(a[0]) * (1.0 - f(a[2])) + f(a[1]) * f(a[2])),
            Clamp => fl(f(a[0]).max(f(a[1])).min(f(a[2]))),
            SmoothStep => {
                let t = ((f(a[2]) - f(a[0])) / (f(a[1]) - f(a[0]))).max(0.0).min(1.0);
                fl(t * t * (3.0 - 2.0 * t))
            }
            Fma => fl(f(a[0]) * f(a[1]) + f(a[2])),
            FLt => b(f(a[0]) < f(a[1])),
            FGt => b(f(a[0]) > f(a[1])),
            FLe => b(f(a[0]) <= f(a[1])),
            FGe => b(f(a[0]) >= f(a[1])),
            FEq => b(f(a[0]) == f(a[1])),
            // Ordered, as the other comparisons: false when an operand is NaN.
            FNe => b(f(a[0]) < f(a[1]) || f(a[0]) > f(a[1])),
            LAnd => b(a[0] != 0 && a[1] != 0),
            LOr => b(a[0] != 0 || a[1] != 0),
            LNot => b(a[0] == 0),
            IAdd => a[0].wrapping_add(a[1]),
            ISub => a[0].wrapping_sub(a[1]),
            IMul => a[0].wrapping_mul(a[1]),
            SDiv => (a[0] as i32).checked_div(a[1] as i32).unwrap_or(if a[1] == 0 { 0 } else { i32::MIN }) as u32,
            SRem => (a[0] as i32).checked_rem(a[1] as i32).unwrap_or(0) as u32,
            UMod => a[0].checked_rem(a[1]).unwrap_or(0),
            INeg => a[0].wrapping_neg(),
            Shr => a[0].wrapping_shr(a[1]),
            Shl => a[0].wrapping_shl(a[1]),
            Sar => (a[0] as i32).wrapping_shr(a[1]) as u32,
            BAnd => a[0] & a[1],
            BOr => a[0] | a[1],
            BXor => a[0] ^ a[1],
            IEq => b(a[0] == a[1]),
            INe => b(a[0] != a[1]),
            ULt => b(a[0] < a[1]),
            ULe => b(a[0] <= a[1]),
            UGt => b(a[0] > a[1]),
            UGe => b(a[0] >= a[1]),
            SLt => b((a[0] as i32) < a[1] as i32),
            SLe => b(a[0] as i32 <= a[1] as i32),
            SGt => b(a[0] as i32 > a[1] as i32),
            SGe => b(a[0] as i32 >= a[1] as i32),
            U2F => fl(a[0] as f32),
            S2F => fl(a[0] as i32 as f32),
            F2U => f(a[0]) as u32,
            F2S => f(a[0]) as i32 as u32,
            Half => fl(half_to_f32(a[0] & 0xFFFF)),
            Bits2F | F2Bits => a[0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_decode() {
        assert_eq!(half_to_f32(0x3C00), 1.0);
        assert_eq!(half_to_f32(0xC000), -2.0);
        assert_eq!(half_to_f32(0x3555), 0.333_251_95);
        assert_eq!(half_to_f32(0x0001), 2.0f32.powi(-24));
        assert_eq!(half_to_f32(0x7C00), f32::INFINITY);
        assert!(half_to_f32(0x7E00).is_nan());
        assert_eq!(half_to_f32(0x8000).to_bits(), 0x8000_0000);
    }

    #[test]
    fn integer_operations_wrap_and_respect_the_sign() {
        assert_eq!(ScalarOp::SDiv.fold(&[-7i32 as u32, 2]), -3i32 as u32);
        assert_eq!(ScalarOp::SRem.fold(&[-7i32 as u32, 2]), -1i32 as u32);
        assert_eq!(ScalarOp::SDiv.fold(&[i32::MIN as u32, u32::MAX]), i32::MIN as u32);
        assert_eq!(ScalarOp::SRem.fold(&[i32::MIN as u32, u32::MAX]), 0);
        assert_eq!([ScalarOp::SDiv, ScalarOp::SRem, ScalarOp::UMod].map(|op| op.fold(&[9, 0])), [0, 0, 0]);
        assert_eq!(ScalarOp::FRem.fold(&[(-7.5f32).to_bits(), 2.0f32.to_bits()]), (-1.5f32).to_bits());
        assert_eq!(ScalarOp::IAdd.fold(&[u32::MAX, 2]), 1);
        assert_eq!(ScalarOp::Sar.fold(&[0x8000_0000, 31]), u32::MAX);
        assert_eq!(ScalarOp::Shr.fold(&[0x8000_0000, 31]), 1);
        assert_eq!(ScalarOp::SLt.fold(&[u32::MAX, 0]), 1);
        assert_eq!(ScalarOp::ULt.fold(&[u32::MAX, 0]), 0);
        assert_eq!(ScalarOp::S2F.fold(&[u32::MAX]), (-1.0f32).to_bits());
    }
}
