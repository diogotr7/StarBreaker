//! Proof regressions for intrinsic domains and exact floating comparisons.
//! Synthetic graphs exercise the scalar-to-Blender boundary without game data.

use super::*;

/// Scaling rounds at each f32 operation. A later equality can observe even
/// one ULP of error, so reciprocal constant scales cannot cancel there.
#[test]
fn reciprocal_scales_keep_rounding_before_an_equality() {
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    // Synthetic factors, chosen to expose f32 rounding.
    let (small, large) = (g.float(0.1), g.float(10.0));
    let scaled = g.op(S::Mul, &[amount, small]);
    let restored = g.op(S::Mul, &[scaled, large]);
    let equal = g.op(S::FEq, &[restored, amount]);
    let different = g.op(S::FNe, &[restored, amount]);
    let above = g.op(S::FGt, &[restored, amount]);
    run(&g, &Surface { alpha: Some(equal), discard: Some(different), smoothness: Some(above), ..Surface::default() });
}

/// SmoothStep is undefined when its edges are equal or reversed. Random
/// zero material inputs must not turn those trials into proof failures.
#[test]
fn smoothstep_proof_counts_only_ordered_edges() {
    let mut g = Graph::new();
    let [width, value] = floats(&mut g, ["amount", "wear"]);
    let (low, high) = (g.float(0.01), g.float(0.02));
    let e0 = g.op(S::Mul, &[width, low]);
    let e1 = g.op(S::Mul, &[width, high]);
    let result = g.op(S::SmoothStep, &[e0, e1, value]);
    let (_, proof) = run(&g, &Surface { smoothness: Some(result), ..Surface::default() });
    assert!(proof.set_aside > 0);
}

/// Equal constant edges (an authored zero width) are outside the SPIR-V
/// domain on every trial. When both sides still agree, the trials count:
/// a material must not lose its graph for an undefined input that the
/// translation keeps unchanged.
#[test]
fn smoothstep_with_equal_edges_on_both_sides_is_proven() {
    let mut g = Graph::new();
    let [value] = floats(&mut g, ["amount"]);
    let edge = g.float(0.0);
    let result = g.op(S::SmoothStep, &[edge, edge, value]);
    let (_, proof) = run(&g, &Surface { smoothness: Some(result), ..Surface::default() });
    assert!(proof.equal());
}
