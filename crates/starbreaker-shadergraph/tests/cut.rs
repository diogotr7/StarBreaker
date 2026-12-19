//! The linear split of a lit colour (`cut.rs`): each operation that the split
//! goes through, and the property that `sum(coefficient * term) + rest` is
//! the value it splits, on pseudo-random inputs.

use starbreaker_shadergraph::cut::{Linear, RANGE_LIMIT, lit_mask, split};
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp};
use starbreaker_shadergraph::light::LightRule;

fn rule() -> LightRule {
    LightRule { sources: vec!["sun".into()] }
}

/// `sum(coefficient * term) + rest` as a node.
fn rebuild(g: &mut Graph, x: &Linear) -> NodeId {
    let mut sum = x.rest;
    for (&t, &c) in &x.terms {
        let product = g.op(ScalarOp::Mul, &[c, t]);
        sum = g.op(ScalarOp::Add, &[sum, product]);
    }
    sum
}

/// The split of `root` rebuilds `root` on the seeds where `root` is below
/// the range clamp (at least 16 of 64), and no coefficient and no rest is lit.
fn check(g: &mut Graph, root: NodeId) -> Linear {
    let lit = lit_mask(g, &rule());
    let x = split(g, &lit, &[root]).remove(0);
    let again = rebuild(g, &x);
    let lit = lit_mask(g, &rule());
    assert!(!lit[x.rest as usize] && x.terms.values().all(|&c| !lit[c as usize]), "{x:?}");
    let mut compared = 0;
    for seed in 0..64 {
        let v = g.evaluate(&[root, again], &mut RandomInputs { seed });
        let (a, b) = (f32::from_bits(v[0]), f32::from_bits(v[1]));
        if a.abs() >= RANGE_LIMIT {
            continue;
        }
        compared += 1;
        assert!((a - b).abs() <= 1e-4 * a.abs().max(1.0) || (a.is_nan() && b.is_nan()), "seed {seed}: {a} {b}");
    }
    assert!(compared >= 16, "only {compared} seeds below the range clamp");
    x
}

struct Leaves {
    sun: NodeId,
    sky: NodeId,
    x: NodeId,
    y: NodeId,
}

fn leaves(g: &mut Graph) -> Leaves {
    Leaves { sun: g.leaf(Kind::F, "sun.x"), sky: g.leaf(Kind::F, "light:loop%1.%2.0"), x: g.leaf(Kind::F, "x"), y: g.leaf(Kind::F, "y") }
}

#[test]
fn sums_and_products_with_one_lit_side_split() {
    let mut g = Graph::new();
    let l = leaves(&mut g);
    // (sun * x - sky / y) + fma(sky, x, y) + mix(sun, y, x), under the half-float clamp.
    let a = g.op(ScalarOp::Mul, &[l.sun, l.x]);
    let b = g.op(ScalarOp::Div, &[l.sky, l.y]);
    let c = g.op(ScalarOp::Sub, &[a, b]);
    let d = g.op(ScalarOp::Fma, &[l.sky, l.x, l.y]);
    let e = g.op(ScalarOp::Mix, &[l.sun, l.y, l.x]);
    let sum = g.op(ScalarOp::Add, &[c, d]);
    let sum = g.op(ScalarOp::Add, &[sum, e]);
    let limit = g.float(64512.0);
    let root = g.op(ScalarOp::Min, &[sum, limit]);
    let x = check(&mut g, root);
    assert_eq!(x.terms.keys().copied().collect::<Vec<_>>(), vec![l.sun.min(l.sky), l.sun.max(l.sky)]);
}

#[test]
fn a_product_of_two_lit_values_is_one_term() {
    let mut g = Graph::new();
    let l = leaves(&mut g);
    let both = g.op(ScalarOp::Mul, &[l.sun, l.sky]);
    let root = g.op(ScalarOp::Mul, &[both, l.x]);
    let x = check(&mut g, root);
    assert_eq!(x.terms.keys().copied().collect::<Vec<_>>(), vec![both]);
}

#[test]
fn a_select_on_a_light_test_keeps_the_terms() {
    let mut g = Graph::new();
    let l = leaves(&mut g);
    let zero = g.float(0.0);
    let facing = g.op(ScalarOp::FGt, &[l.sun, zero]);
    // facing ? sky * x + sun * y : sky * x + y
    let common = g.op(ScalarOp::Mul, &[l.sky, l.x]);
    let lit_arm = g.op(ScalarOp::Mul, &[l.sun, l.y]);
    let then = g.op(ScalarOp::Add, &[common, lit_arm]);
    let other = g.op(ScalarOp::Add, &[common, l.y]);
    let root = g.select(facing, then, other);
    let x = check(&mut g, root);
    // `sky` keeps its coefficient; `sun` only in one arm; the rest differs.
    assert_eq!(x.terms.get(&l.sky), Some(&l.x));
    assert_eq!(x.terms.len(), 3);
}

#[test]
fn a_clamp_below_the_range_limit_is_a_term() {
    let mut g = Graph::new();
    let l = leaves(&mut g);
    let one = g.float(1.0);
    let root = g.op(ScalarOp::Min, &[l.sun, one]);
    let x = check(&mut g, root);
    assert_eq!(x.terms.keys().copied().collect::<Vec<_>>(), vec![root]);
}
