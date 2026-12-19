//! Values of a material that the engine moves with the game time (WOR-1111).
//!
//! [`TimeExpr`] is a scalar expression of the time in seconds: the `view`
//! input [`TIME`] of a graph (`docs/shader-graph-contract.md`), 0 at the
//! first frame. The export builds one for each texture matrix cell that a
//! TexMod animates (`starbreaker-3d` `shader_graph/texmod.rs`); the variant
//! writes it into the graph in place of the cell ([`TimeExpr::emit`]).
//! Operations on constants fold, so an expression that does not read the
//! time is a constant ([`TimeExpr::constant`]).

use crate::fold::ScalarOp;
use crate::graph::{Graph, Kind, NodeId};

/// The name of the `view` input of the game time in seconds (`g_Time.x`).
pub const TIME: &str = "time";

/// A float expression of the time.
#[derive(Debug, Clone, PartialEq)]
pub enum TimeExpr {
    Const(f32),
    /// The time in seconds.
    Time,
    /// A float operation of [`ScalarOp`] on the arguments.
    Op(ScalarOp, Vec<TimeExpr>),
}

impl TimeExpr {
    /// The operation, folded if all arguments are constants.
    pub fn op(op: ScalarOp, args: Vec<TimeExpr>) -> Self {
        debug_assert_eq!(op.kind(), Kind::F);
        match args.iter().map(TimeExpr::constant).collect::<Option<Vec<f32>>>() {
            Some(values) => TimeExpr::Const(f32::from_bits(op.fold(&values.iter().map(|v| v.to_bits()).collect::<Vec<_>>()))),
            None => TimeExpr::Op(op, args),
        }
    }

    /// The value, if it does not read the time.
    pub fn constant(&self) -> Option<f32> {
        match self {
            TimeExpr::Const(v) => Some(*v),
            _ => None,
        }
    }

    /// The value at the time `t` (seconds).
    pub fn eval(&self, t: f32) -> f32 {
        match self {
            TimeExpr::Const(v) => *v,
            TimeExpr::Time => t,
            TimeExpr::Op(op, args) => {
                let bits: Vec<u32> = args.iter().map(|a| a.eval(t).to_bits()).collect();
                f32::from_bits(op.fold(&bits))
            }
        }
    }

    /// The expression in `g`; the time is the leaf [`TIME`].
    pub fn emit(&self, g: &mut Graph) -> NodeId {
        match self {
            TimeExpr::Const(v) => g.float(*v),
            TimeExpr::Time => g.leaf(Kind::F, TIME),
            TimeExpr::Op(op, args) => {
                let args: Vec<NodeId> = args.iter().map(|a| a.emit(g)).collect();
                g.op(*op, &args)
            }
        }
    }
}

impl From<f32> for TimeExpr {
    fn from(v: f32) -> Self {
        TimeExpr::Const(v)
    }
}

impl std::ops::Add for TimeExpr {
    type Output = TimeExpr;
    fn add(self, other: TimeExpr) -> TimeExpr {
        match (self.constant(), other.constant()) {
            (Some(_), Some(_)) => TimeExpr::op(ScalarOp::Add, vec![self, other]),
            (Some(a), _) if a == 0.0 => other,
            (_, Some(b)) if b == 0.0 => self,
            _ => TimeExpr::op(ScalarOp::Add, vec![self, other]),
        }
    }
}

impl std::ops::Mul for TimeExpr {
    type Output = TimeExpr;
    fn mul(self, other: TimeExpr) -> TimeExpr {
        match (self.constant(), other.constant()) {
            (Some(_), Some(_)) => TimeExpr::op(ScalarOp::Mul, vec![self, other]),
            (Some(a), _) if a == 1.0 => other,
            (_, Some(b)) if b == 1.0 => self,
            // A matrix product multiplies the time by the 0 of the identity;
            // the engine's time is finite, so the term is 0.
            (Some(a), _) | (_, Some(a)) if a == 0.0 => TimeExpr::Const(0.0),
            _ => TimeExpr::op(ScalarOp::Mul, vec![self, other]),
        }
    }
}

impl std::ops::Neg for TimeExpr {
    type Output = TimeExpr;
    fn neg(self) -> TimeExpr {
        TimeExpr::op(ScalarOp::Neg, vec![self])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_fold_and_the_time_stays() {
        let t = TimeExpr::Time * TimeExpr::from(2.0) + TimeExpr::from(0.5);
        assert_eq!(t.constant(), None);
        assert_eq!(t.eval(3.0), 6.5);
        let sin = TimeExpr::op(ScalarOp::Sin, vec![TimeExpr::from(0.0)]);
        assert_eq!(sin.constant(), Some(0.0));
        assert_eq!((TimeExpr::Time * TimeExpr::from(0.0)).constant(), Some(0.0));
        let mut g = Graph::default();
        let n = t.emit(&mut g);
        assert!(g.live(&[n]).iter().any(|&m| matches!(&g.node(m).op, crate::graph::Op::Leaf(name) if name == TIME)));
    }
}
