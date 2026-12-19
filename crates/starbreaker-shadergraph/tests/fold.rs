//! Folds of the scalar graph that keep the result of the shader where a
//! Blender node gives another one, and that show a selection between
//! constants. Each graph is invented.

use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, Op, ScalarOp, TexRead};

/// `clamp(x / 0, low, high)`: the quotient is an infinity with the sign
/// of `x`, so the shader gets a limit. The division node gives 0, so
/// the graph must not keep the division.
#[test]
fn a_clamp_of_a_division_by_zero_is_a_step() {
    let mut g = Graph::new();
    let x = g.leaf(Kind::F, "x");
    let (zero, low, high) = (g.float(0.0), g.float(0.25), g.float(0.75));
    let quotient = g.op(ScalarOp::Div, &[x, zero]);
    let step = g.op(ScalarOp::Clamp, &[quotient, low, high]);
    struct At(f32);
    impl Inputs for At {
        fn leaf(&mut self, _: Kind, _: &str) -> u32 {
            self.0.to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            unreachable!()
        }
    }
    assert!(!g.live(&[step]).iter().any(|&n| g.node(n).op == Op::Scalar(ScalarOp::Div)));
    for (at, want) in [(0.5, 0.75), (1e-6, 0.75), (-0.5, 0.25), (-1e-6, 0.25)] {
        assert_eq!(f32::from_bits(g.evaluate(&[step], &mut At(at))[0]), want, "{at}");
    }
    // Another divisor, or a limit that is not a constant: no change.
    let two = g.float(2.0);
    let half = g.op(ScalarOp::Div, &[x, two]);
    let kept = g.op(ScalarOp::Clamp, &[half, low, high]);
    assert_eq!(g.node(kept).op, Op::Scalar(ScalarOp::Clamp));
    let limit = g.leaf(Kind::F, "limit");
    let kept = g.op(ScalarOp::Clamp, &[quotient, low, limit]);
    assert_eq!(g.node(kept).op, Op::Scalar(ScalarOp::Clamp));
}

/// An operation on a select between constants has known results, also
/// when a choice is a select between constants too (a shader that
/// selects one of three lighting models for each pixel).
#[test]
fn an_operation_on_nested_selects_of_constants_is_a_select_of_constants() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::B, "a"), g.leaf(Kind::B, "b"));
    let (five, three, none, mask) = (g.int(0x15), g.int(0x13), g.int(0x10), g.int(0x0F));
    let inner = g.select(b, three, none);
    let model = g.select(a, five, inner);
    let low = g.op(ScalarOp::BAnd, &[model, mask]);
    let number = g.op(ScalarOp::U2F, &[low]);
    let mut found = Vec::new();
    let mut stack = vec![number];
    while let Some(n) = stack.pop() {
        let node = g.node(n);
        match node.op {
            Op::Const(bits) => found.push(f32::from_bits(bits)),
            Op::Select => stack.extend(&node.args[1..]),
            ref other => panic!("not a select of constants: {other:?}"),
        }
    }
    found.sort_by(f32::total_cmp);
    assert_eq!(found, [0.0, 3.0, 5.0]);
    // A choice that is not a constant: the operation stays.
    let x = g.leaf(Kind::I, "x");
    let open = g.select(a, five, x);
    let kept = g.op(ScalarOp::BAnd, &[open, mask]);
    assert_eq!(g.node(kept).op, Op::Scalar(ScalarOp::BAnd));
}

/// `clamp(log2(0) + x, 0, 10)`: the blur level of a glass with no blur.
/// `log2(0)` is minus infinity, so the sum is minus infinity for each
/// finite `x` and the level is 0. Blender has no infinite constant, so the
/// graph must not keep it. As for a product with 0, `x` is taken as a
/// finite number.
#[test]
fn an_infinite_constant_absorbs_a_sum_and_a_limit() {
    let mut g = Graph::new();
    let x = g.leaf(Kind::F, "x");
    let (zero, ten) = (g.float(0.0), g.float(10.0));
    let (inf, minus_inf) = (g.float(f32::INFINITY), g.float(f32::NEG_INFINITY));
    let log = g.op(ScalarOp::Log2, &[zero]);
    assert_eq!(log, minus_inf);
    let sum = g.op(ScalarOp::Add, &[log, x]);
    assert_eq!(sum, minus_inf);
    let low = g.op(ScalarOp::Max, &[zero, sum]);
    let level = g.op(ScalarOp::Min, &[ten, low]);
    assert_eq!(g.const_bits(level), Some(0.0f32.to_bits()));
    // Each side of a sum and a difference.
    assert_eq!(g.op(ScalarOp::Add, &[x, inf]), inf);
    assert_eq!(g.op(ScalarOp::Sub, &[inf, x]), inf);
    assert_eq!(g.op(ScalarOp::Sub, &[x, inf]), minus_inf);
    assert_eq!(g.op(ScalarOp::Sub, &[x, minus_inf]), inf);
    // A limit at an infinity: the other operand, or the infinity.
    assert_eq!(g.op(ScalarOp::Max, &[x, minus_inf]), x);
    assert_eq!(g.op(ScalarOp::Min, &[inf, x]), x);
    assert_eq!(g.op(ScalarOp::Max, &[inf, x]), inf);
    assert_eq!(g.op(ScalarOp::Min, &[x, minus_inf]), minus_inf);
    // A finite constant: no change.
    let kept = g.op(ScalarOp::Add, &[x, ten]);
    assert_eq!(g.node(kept).op, Op::Scalar(ScalarOp::Add));
}
