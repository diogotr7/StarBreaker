//! Synthetic UV expressions must retain their material transform on a re-probe.
use super::*;

#[test]
fn material_matrix_reprobe_retains_an_affine_uv() {
    let mut g = Graph::default();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v = g.leaf(Kind::F, "in.TEXCOORD0.y");
    let x = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let y = g.leaf(Kind::F, "MAT.Matrix[1].x");
    let offset = g.leaf(Kind::F, "MAT.Matrix[3].x");
    let ux = g.op(ScalarOp::Mul, &[u, x]);
    let vy = g.op(ScalarOp::Mul, &[v, y]);
    let sum = g.op(ScalarOp::Add, &[ux, vy]);
    let root = g.op(ScalarOp::Add, &[sum, offset]);
    let outputs = BTreeMap::from([("out.uv".into(), vec![root])]);
    let locations = BTreeMap::from([("out.uv".into(), 0)]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 3.0f32,
        "MAT.Matrix[1].x" => -2.0,
        "MAT.Matrix[3].x" => 0.125,
        _ => return None,
    }.to_bits());
    let actual = layout(&g, &outputs, &locations, &streams, &uniform);
    assert_eq!(actual.outputs[&0][0], Component::UvAffine([3.0, -2.0, 0.0, 0.0, 0.125]));
    // The proof does not guess a value for an absent matrix cell.
    let missing = layout(&g, &outputs, &locations, &streams, &|_, _| None);
    assert!(!matches!(missing.outputs[&0][0], Component::UvAffine(_)));
}

#[test]
fn a_small_material_uv_scale_is_not_rounded_back_to_mesh_uv() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let scale = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let root = g.op(ScalarOp::Mul, &[u, scale]);
    let outputs = BTreeMap::from([("out.uv".into(), vec![root])]);
    let locations = BTreeMap::from([("out.uv".into(), 0)]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, _: &str| Some(1.0001f32.to_bits());
    let actual = layout(&g, &outputs, &locations, &streams, &uniform);
    assert_eq!(actual.outputs[&0][0], Component::UvAffine([1.0001, 0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn affine_uv_proof_keeps_uv2_and_refuses_nonlinear_or_unbound_inputs() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v2 = g.leaf(Kind::F, "in.SECOND_UV.y");
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv), ("in.SECOND_UV".into(), Stream::Uv2)];
    let mixed = g.op(ScalarOp::Sub, &[u, v2]);
    assert_eq!(affine::uv_affine(&g, mixed, &streams, &|_, _| None), Some([1.0, 0.0, 0.0, -1.0, 0.0]));
    let nonlinear = g.op(ScalarOp::Mul, &[u, v2]);
    assert_eq!(affine::uv_affine(&g, nonlinear, &streams, &|_, _| None), None);
    let matrix = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let missing = g.op(ScalarOp::Mul, &[u, matrix]);
    assert_eq!(affine::uv_affine(&g, missing, &streams, &|_, _| None), None);
    // A scalar public parameter remains symbolic, even if it has a value.
    let parameter = g.leaf(Kind::F, "MAT.LiveScale");
    let live = g.op(ScalarOp::Mul, &[u, parameter]);
    assert_eq!(affine::uv_affine(&g, live, &streams, &|_, _| Some(3.0f32.to_bits())), None);
}

#[test]
fn fused_matrix_dot_and_constant_projective_divisor_bind_affine_uv() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v = g.leaf(Kind::F, "in.TEXCOORD0.y");
    let x = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let y = g.leaf(Kind::F, "MAT.Matrix[1].x");
    let offset = g.leaf(Kind::F, "MAT.Matrix[3].x");
    let w = g.leaf(Kind::F, "MAT.Matrix[3].w");
    let inner = g.op(ScalarOp::Fma, &[v, y, offset]);
    let numerator = g.op(ScalarOp::Fma, &[u, x, inner]);
    let root = g.op(ScalarOp::Div, &[numerator, w]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 3.0f32, "MAT.Matrix[1].x" => -2.0,
        "MAT.Matrix[3].x" => 0.125, "MAT.Matrix[3].w" => 2.0,
        _ => return None,
    }.to_bits());
    assert_eq!(affine::uv_affine(&g, root, &streams, &uniform), Some([1.5, -1.0, 0.0, 0.0, 0.0625]));
}

#[test]
fn material_only_matrix_guard_selects_the_proven_uv_branch() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let scale = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let w = g.leaf(Kind::F, "MAT.Matrix[3].w");
    let zero = g.float(0.0);
    let enabled = g.op(ScalarOp::FNe, &[w, zero]);
    let transformed = g.op(ScalarOp::Mul, &[u, scale]);
    let root = g.select(enabled, transformed, u);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let on = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 5.0f32, "MAT.Matrix[3].w" => 1.0, _ => return None,
    }.to_bits());
    assert_eq!(affine::uv_affine(&g, root, &streams, &on), Some([5.0, 0.0, 0.0, 0.0, 0.0]));
    // Unused matrix cells may stay unknown when a known guard disables them.
    let off = |_: Kind, name: &str| (name=="MAT.Matrix[3].w").then_some(0.0f32.to_bits());
    assert_eq!(affine::uv_affine(&g, root, &streams, &off), Some([1.0, 0.0, 0.0, 0.0, 0.0]));
    assert_eq!(affine::uv_affine(&g, root, &streams, &|_,_| None), None);
}
