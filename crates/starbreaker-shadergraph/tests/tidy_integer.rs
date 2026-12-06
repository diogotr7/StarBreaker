//! Regression tests for integer exactness in the float-only tidy output.
//! All inputs and limits are synthetic; limits exercise numeric boundaries.

use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp as S};
use starbreaker_shadergraph::tidy::{Bindings, LeafBinding, Surface, vector::vectorize};
use starbreaker_shadergraph::tidy::{Meta, tidy, eval::{GraphInputs, Val, evaluate}};
use starbreaker_shadergraph::graph::{Inputs, TexRead};
use starbreaker_shadergraph::{Error, GraphInput, InputClass, LightingType, Source, ValueType};

fn bindings() -> Bindings {
    Bindings {
        inputs: vec![GraphInput {
            name: "x".into(), class: InputClass::Parameter, value_type: Some(ValueType::Float),
            encoding: None, attribute: None, entry: None, part: None,
        }],
        leaves: [("x".into(), LeafBinding { input: "x".into(), component: None })].into(),
        ..Bindings::default()
    }
}

#[test]
fn source_format_bounds_prove_texture_driven_integer_arithmetic() {
    use starbreaker_shadergraph::tidy::TextureBinding;
    use starbreaker_shadergraph::graph::TexMode;
    let mut g = Graph::new();
    let uv = g.float(0.0);
    let tex = g.tex(TexRead { image: "synthetic_unorm".into(), sampler: "linear".into(), mode: TexMode::Auto, coords: 2 }, &[uv, uv], None);
    let alpha = g.tex_channel(tex, 3);
    let floor = g.op(S::Floor, &[alpha]);
    let one = g.float(1.0);
    let wear = g.op(S::Sub, &[one, floor]);
    let wear = g.op(S::F2U, &[wear]);
    let index = g.int(3);
    let product = g.op(S::IMul, &[index, wear]);
    let surface = Surface { smoothness: Some(product), ..Surface::default() };
    let mut b = bindings();
    b.inputs.push(GraphInput { name: "image".into(), class: InputClass::Texture,
        value_type: None, encoding: Some(starbreaker_shadergraph::Encoding::Linear),
        attribute: None, entry: None, part: None });
    b.textures.insert("synthetic_unorm".into(), TextureBinding { input: "image".into(), layer: None, unorm: false });
    assert!(vectorize(&g, &surface, &b).is_err(), "unknown image bounds must refuse");
    b.textures.get_mut("synthetic_unorm").unwrap().unorm = true;
    assert!(vectorize(&g, &surface, &b).is_ok(), "UNORM proves wear in [0, 1], product in [0, 3]");
    let meta = Meta { source: Source { spirv_hash: "synthetic".into(), translator_version: "synthetic".into() },
        family: "Synthetic".into(), variant_key: "synthetic".into(), lighting_type: LightingType::Standard };
    let file = tidy(&g, &surface, &b, &meta).unwrap();
    struct Image(f32);
    impl Inputs for Image {
        fn leaf(&mut self, _: Kind, _: &str) -> u32 { panic!("no leaf") }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] { [self.0; 4] }
    }
    impl GraphInputs for Image {
        fn value(&mut self, _: &str, _: ValueType) -> Val { panic!("no value") }
        fn sample(&mut self, _: &str, _: [f32; 3]) -> [f32; 4] { [self.0; 4] }
    }
    for alpha in [0.0, f32::MIN_POSITIVE, 0.25, 0.5, f32::from_bits(1.0f32.to_bits()-1), 1.0] {
        let want = g.evaluate(&[product], &mut Image(alpha))[0] as i32 as f32;
        let got = evaluate(&file, &mut Image(alpha)).unwrap()[0].1.float().unwrap();
        assert_eq!(got, want, "alpha={alpha}");
    }
}

fn bounded(g: &mut Graph, low: f32, high: f32) -> NodeId {
    let x = g.leaf(Kind::F, "x");
    let (lo, hi) = (g.float(low), g.float(high));
    g.op(S::Clamp, &[x, lo, hi])
}

fn accepted(g: &Graph, root: NodeId) {
    let surface = Surface { smoothness: Some(root), ..Surface::default() };
    let meta = Meta {
        source: Source { spirv_hash: "synthetic".into(), translator_version: "synthetic".into() },
        family: "Synthetic".into(), variant_key: "synthetic".into(), lighting_type: LightingType::Standard,
    };
    let out = tidy(g, &surface, &bindings(), &meta).expect("bounded integer");
    for x in [-f32::MAX, -16_777_216.0, -100.5, -1.5, 0.0, 1.5, 100.5, 16_777_216.0, f32::MAX,
              f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
        let bits = g.evaluate(&[root], &mut Sample(x))[0];
        let want = if g.node(root).kind == Kind::I { bits as i32 as f32 } else { f32::from_bits(bits) };
        let got = evaluate(&out, &mut Sample(x)).expect("evaluate")[0].1.float().expect("scalar");
        assert_eq!(got, want, "input {x}");
    }
}

struct Sample(f32);

impl Inputs for Sample {
    fn leaf(&mut self, _: Kind, _: &str) -> u32 { self.0.to_bits() }
    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] { panic!("no texture") }
}

impl GraphInputs for Sample {
    fn value(&mut self, _: &str, _: ValueType) -> Val { Val::F(self.0) }
    fn sample(&mut self, _: &str, _: [f32; 3]) -> [f32; 4] { panic!("no texture") }
}

fn refused(g: &Graph, root: NodeId, reason: &str) {
    let result = vectorize(g, &Surface { smoothness: Some(root), ..Surface::default() }, &bindings());
    assert!(matches!(&result, Err(Error::Unsupported(why)) if why.contains(reason)), "{result:?}");
}

#[test]
fn integer_constants_must_not_round_in_scalar_or_vector_paths() {
    for value in [16_777_217i32, -16_777_217, i32::MAX, i32::MIN] {
        let mut g = Graph::new();
        let bad = g.int(value as u32);
        refused(&g, bad, "integer_range");
        let result = vectorize(&g, &Surface { albedo: Some([bad; 3]), ..Surface::default() }, &bindings());
        assert!(matches!(result, Err(Error::Unsupported(why)) if why.contains("integer_range")));
    }
}

#[test]
fn arithmetic_refuses_results_outside_the_exact_integer_interval() {
    for (op, lo, hi, rhs) in [
        (S::IAdd, 0.0, 16_777_216.0, 1i32),
        (S::ISub, -16_777_216.0, 0.0, 1),
        (S::IMul, -8_388_609.0, 8_388_609.0, 2),
    ] {
        let mut g = Graph::new();
        let x = bounded(&mut g, lo, hi);
        let x = g.op(S::F2S, &[x]);
        let rhs = g.int(rhs as u32);
        let result = g.op(op, &[x, rhs]);
        refused(&g, result, "integer_range");
    }
}

#[test]
fn unbounded_conversions_and_integer_inputs_are_refused() {
    for op in [S::F2S, S::F2U] {
        let mut g = Graph::new();
        let x = g.leaf(Kind::F, "x");
        let result = g.op(op, &[x]);
        refused(&g, result, if op == S::F2U { "f2u_range" } else { "integer_range" });
    }
    let mut g = Graph::new();
    let x = g.leaf(Kind::I, "x");
    refused(&g, x, "integer_range");
}

#[test]
fn unsigned_conversion_refuses_the_signed_boundary_and_saturation() {
    for high in [2_147_483_648.0, 4_294_967_296.0, f32::INFINITY] {
        let mut g = Graph::new();
        let x = bounded(&mut g, 0.0, high);
        let result = g.op(S::F2U, &[x]);
        refused(&g, result, "f2u_range");
    }
    // Below 2^31 the signed convention holds, but float precision is still required.
    let mut g = Graph::new();
    let x = bounded(&mut g, 0.0, 16_777_218.0);
    let result = g.op(S::F2U, &[x]);
    refused(&g, result, "integer_range");
}

#[test]
fn signed_conversion_refuses_out_of_range_saturation() {
    let mut g = Graph::new();
    let x = bounded(&mut g, -4_294_967_296.0, 4_294_967_296.0);
    let result = g.op(S::F2S, &[x]);
    refused(&g, result, "integer_range");
}

#[test]
fn bounded_arithmetic_at_both_exact_endpoints_is_kept() {
    let mut g = Graph::new();
    let x = bounded(&mut g, -8_388_608.0, 8_388_608.0);
    let x = g.op(S::F2S, &[x]);
    let two = g.int(2);
    let product = g.op(S::IMul, &[x, two]);
    let negative = g.op(S::INeg, &[product]);
    let result = g.op(S::S2F, &[negative]);
    accepted(&g, result);
    for value in [-16_777_216i32, 16_777_216] {
        let x = g.int(value as u32);
        accepted(&g, x);
    }
}

#[test]
fn negative_unsigned_conversion_and_bounded_float_roundtrip_are_kept() {
    let mut g = Graph::new();
    let x = bounded(&mut g, -100.0, 100.0);
    let x = g.op(S::F2U, &[x]);
    let float = g.op(S::U2F, &[x]);
    let back = g.op(S::F2S, &[float]);
    accepted(&g, back);
    // A negative signed representation must still convert to the rounded
    // unsigned float. That float need not itself be an exact integer input.
    let x = bounded(&mut g, -100.0, 100.0);
    let signed = g.op(S::F2S, &[x]);
    let unsigned_float = g.op(S::U2F, &[signed]);
    accepted(&g, unsigned_float);
}

#[test]
fn comparisons_cannot_hide_an_inexact_integer_operand() {
    for op in [S::IEq, S::INe, S::SLt, S::SLe, S::SGt, S::SGe] {
        let mut g = Graph::new();
        let x = bounded(&mut g, 0.0, 16_777_218.0);
        let x = g.op(S::F2S, &[x]);
        let rhs = g.int(16_777_217);
        let result = g.op(op, &[x, rhs]);
        refused(&g, result, "integer_range");
    }
}

#[test]
fn integer_wrap_and_negating_the_signed_minimum_are_refused() {
    for op in [S::IAdd, S::ISub, S::IMul, S::INeg] {
        let mut g = Graph::new();
        let x = bounded(&mut g, -2_147_483_648.0, 2_147_483_648.0);
        let x = g.op(S::F2S, &[x]);
        let rhs = g.int(2);
        let result = if op == S::INeg { g.op(op, &[x]) } else { g.op(op, &[x, rhs]) };
        refused(&g, result, "integer_range");
    }
}

#[test]
fn bounds_follow_selects_and_rounded_float_arithmetic() {
    let mut g = Graph::new();
    let x = bounded(&mut g, -12.0, 12.0);
    let three = g.float(3.0);
    let scaled = g.op(S::Div, &[x, three]);
    let rounded = g.op(S::Floor, &[scaled]);
    let signed = g.op(S::F2S, &[rounded]);
    let zero = g.int(0);
    let negative = g.op(S::SLt, &[signed, zero]);
    let positive = g.op(S::INeg, &[signed]);
    let chosen = g.select(negative, positive, signed);
    let back = g.op(S::S2F, &[chosen]);
    let again = g.op(S::F2S, &[back]);
    accepted(&g, again);
}

#[test]
fn bounds_use_float_rounding_before_integer_conversion() {
    let mut g = Graph::new();
    let x = bounded(&mut g, 0.0, 16_777_216.0);
    let one = g.float(1.0);
    // f32 rounds 2^24 + 1 back to 2^24. An f64 endpoint would spuriously
    // refuse this conversion, although integer IAdd must still be refused.
    let sum = g.op(S::Add, &[x, one]);
    let integer = g.op(S::F2U, &[sum]);
    accepted(&g, integer);
}
