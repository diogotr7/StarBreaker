//! Regression tests for integer exactness in the float-only tidy output.
//! All inputs and limits are synthetic; limits exercise numeric boundaries.

use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, Op, ScalarOp as S};
use starbreaker_shadergraph::tidy::{Bindings, LeafBinding, Surface, vector::vectorize};
use starbreaker_shadergraph::tidy::{Meta, tidy, eval::{GraphInputs, Val, evaluate}};
use starbreaker_shadergraph::graph::{Inputs, TexRead};
use starbreaker_shadergraph::{Error, GraphInput, InputClass, LightingType, MeshAttribute, Source, ValueType};

fn bindings() -> Bindings {
    Bindings {
        inputs: vec![GraphInput {
            name: "x".into(), class: InputClass::Parameter, value_type: Some(ValueType::Float),
            encoding: None, attribute: None, entry: None, part: None, default: None,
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
        attribute: None, entry: None, part: None, default: None });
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

/// `clamp(int(floor(x)), -4, 3)` written as two compare-and-selects, as a
/// shader's tile index is: the conversion is unbounded, the index is not.
fn select_clamped_index(g: &mut Graph) -> (NodeId, NodeId) {
    let x = g.leaf(Kind::F, "x");
    let floor = g.op(S::Floor, &[x]);
    let index = g.op(S::F2S, &[floor]);
    let (low, high) = (g.int(-4i32 as u32), g.int(3));
    let below = g.op(S::SLt, &[index, low]);
    let raised = g.select(below, low, index);
    let above = g.op(S::SLt, &[high, raised]);
    let clamped = g.select(above, high, raised);
    (index, clamped)
}

#[test]
fn a_select_clamp_proves_the_index_of_an_unbounded_conversion() {
    let mut g = Graph::new();
    let (index, clamped) = select_clamped_index(&mut g);
    let zero = g.int(0);
    let positive = g.op(S::SGe, &[index, zero]);
    // Below 0 the index is mirrored: `4 - |clamped|`, so it is never
    // negative, which the unsigned conversion needs. The condition tests the
    // unclamped index, so the bound of each side comes from that test.
    let negative = g.op(S::SLt, &[clamped, zero]);
    let flipped = g.op(S::INeg, &[clamped]);
    let magnitude = g.select(negative, flipped, clamped);
    let four = g.int(4);
    let mirrored = g.op(S::ISub, &[four, magnitude]);
    let chosen = g.select(positive, clamped, mirrored);
    let unsigned = g.op(S::U2F, &[chosen]);
    let back = g.op(S::F2U, &[unsigned]);
    let one = g.int(1);
    let product = g.op(S::IMul, &[one, back]);
    let meta = Meta {
        source: Source { spirv_hash: "synthetic".into(), translator_version: "synthetic".into() },
        family: "Synthetic".into(), variant_key: "synthetic".into(), lighting_type: LightingType::Standard,
    };
    let out = tidy(&g, &Surface { smoothness: Some(product), ..Surface::default() }, &bindings(), &meta)
        .expect("the clamped index is exact");
    // No NaN or infinity: Vulkan gives their conversion to an integer no
    // defined value, so the scalar graph's result is not the shader's.
    // Finite values past the integer limits still agree (saturation).
    for x in [-f32::MAX, -3e9, -16_777_217.0, -5.5, -4.0, -3.5, -0.5, 0.0, 0.5, 2.5, 3.0, 3.5, 7.0,
              16_777_217.0, 3e9, f32::MAX] {
        let want = g.evaluate(&[product], &mut Sample(x))[0] as i32 as f32;
        let got = evaluate(&out, &mut Sample(x)).expect("evaluate")[0].1.float().expect("scalar");
        assert_eq!(got, want, "input {x}");
    }
}

#[test]
fn an_unbounded_conversion_that_reaches_arithmetic_is_still_refused() {
    // Only the lower side is clamped: the value can still be 2^31 - 1.
    let mut g = Graph::new();
    let x = g.leaf(Kind::F, "x");
    let index = g.op(S::F2S, &[x]);
    let low = g.int(-4i32 as u32);
    let below = g.op(S::SLt, &[index, low]);
    let raised = g.select(below, low, index);
    let two = g.int(2);
    let product = g.op(S::IMul, &[raised, two]);
    refused(&g, product, "integer_range");
    // The conversion read by arithmetic directly.
    let mut g = Graph::new();
    let (index, clamped) = select_clamped_index(&mut g);
    let sum = g.op(S::IAdd, &[index, clamped]);
    refused(&g, sum, "integer_range");
    // A comparison with an operand that is not exact proves nothing.
    let mut g = Graph::new();
    let (index, _) = select_clamped_index(&mut g);
    let y = g.leaf(Kind::F, "x");
    let other = g.op(S::F2S, &[y]);
    let less = g.op(S::SLt, &[index, other]);
    let picked = g.select(less, index, other);
    refused(&g, picked, "integer_range");
}

/// One input `c`: the mesh attribute `attribute`, or a parameter.
fn colour_bindings(attribute: Option<MeshAttribute>) -> Bindings {
    let vector = attribute != Some(MeshAttribute::ColorAlpha);
    Bindings {
        inputs: vec![GraphInput {
            name: "c".into(),
            class: if attribute.is_some() { InputClass::MeshAttribute } else { InputClass::Parameter },
            value_type: Some(if vector { ValueType::Vector } else { ValueType::Float }),
            encoding: None, attribute, entry: None, part: None, default: None,
        }],
        leaves: [("c.z".into(), LeafBinding { input: "c".into(), component: vector.then_some(2) })].into(),
        ..Bindings::default()
    }
}

#[test]
fn the_vertex_colour_is_a_unorm_value() {
    // `int(min(colour.z * 4 + 0.5, 3))`: a colour channel chooses one of four.
    let mut g = Graph::new();
    let c = g.leaf(Kind::F, "c.z");
    let four = g.float(4.0);
    let scaled = g.op(S::Mul, &[c, four]);
    let half = g.float(0.5);
    let rounded = g.op(S::Add, &[scaled, half]);
    let three = g.float(3.0);
    let capped = g.op(S::Min, &[rounded, three]);
    let index = g.op(S::F2S, &[capped]);
    let one = g.int(1);
    let product = g.op(S::IMul, &[one, index]);
    let surface = Surface { smoothness: Some(product), ..Surface::default() };
    let colour = colour_bindings(Some(MeshAttribute::Color));
    assert!(vectorize(&g, &surface, &colour).is_ok(), "the exported vertex colour is u8 per channel");
    let alpha = colour_bindings(Some(MeshAttribute::ColorAlpha));
    assert!(vectorize(&g, &surface, &alpha).is_ok(), "the vertex colour alpha too");
    let uv = colour_bindings(Some(MeshAttribute::Uv));
    assert!(vectorize(&g, &surface, &uv).is_err(), "a texture coordinate has no bound");
    assert!(vectorize(&g, &surface, &colour_bindings(None)).is_err(), "a parameter has no bound");
}

/// The UDIM tint modes of MeshDecal (`ETintModeType` 5 and 6) choose the
/// tint entry from the UV tile: `(clamp(floor(uv), -4, 7) + 8) & 3`. A mask
/// of low bits keeps the index in [0, 3] whatever the tile, and is the
/// remainder by a power of two, which floats compute exactly.
#[test]
fn a_low_bit_mask_of_a_clamped_tile_index_is_kept_exactly() {
    let mut g = Graph::new();
    let x = bounded(&mut g, -1_000.0, 1_000.0);
    let tile = g.op(S::Floor, &[x]);
    let tile = g.op(S::F2S, &[tile]);
    let (low, high) = (g.int(-4i32 as u32), g.int(7));
    let below = g.op(S::SLt, &[tile, low]);
    let tile = g.select(below, low, tile);
    let above = g.op(S::SLt, &[high, tile]);
    let tile = g.select(above, high, tile);
    let eight = g.int(8);
    let shifted = g.op(S::IAdd, &[tile, eight]);
    let three = g.int(3);
    let index = g.op(S::BAnd, &[shifted, three]);
    let stride = g.int(2);
    let entry = g.op(S::IMul, &[stride, index]);
    accepted(&g, entry);
}

/// A mask that is not a run of low bits has no float form.
#[test]
fn a_mask_that_is_not_low_bits_is_refused() {
    let mut g = Graph::new();
    let x = bounded(&mut g, 0.0, 100.0);
    let x = g.op(S::F2S, &[x]);
    let mask = g.int(6);
    let result = g.op(S::BAnd, &[x, mask]);
    let result = vectorize(&g, &Surface { smoothness: Some(result), ..Surface::default() }, &bindings());
    assert!(result.is_err(), "{result:?}");
}

/// The room layout of an interior window packs 2-bit numbers in one byte:
/// `(int(floor(x)) >> k) & 3`. The shift is the floor of a division, also
/// for a negative number.
#[test]
fn a_right_shift_by_a_constant_is_kept_exactly() {
    for (low, high) in [(0.0, 255.0), (-16_777_216.0, 16_777_216.0)] {
        for by in [0, 2, 4, 31] {
            let mut g = Graph::new();
            let x = bounded(&mut g, low, high);
            let x = g.op(S::Floor, &[x]);
            let x = g.op(S::F2S, &[x]);
            let by = g.int(by);
            let shifted = g.op(S::Sar, &[x, by]);
            accepted(&g, shifted);
            let three = g.int(3);
            let field = g.op(S::BAnd, &[shifted, three]);
            accepted(&g, field);
        }
    }
}

#[test]
fn a_right_shift_with_no_bounds_or_by_a_value_is_refused() {
    let mut g = Graph::new();
    let x = g.leaf(Kind::F, "x");
    let x = g.op(S::F2S, &[x]);
    let two = g.int(2);
    let shifted = g.op(S::Sar, &[x, two]);
    refused(&g, shifted, "integer_range");
    let mut g = Graph::new();
    let x = bounded(&mut g, 0.0, 4.0);
    let by = g.op(S::F2S, &[x]);
    let sixteen = g.int(16);
    let shifted = g.op(S::Sar, &[sixteen, by]);
    refused(&g, shifted, "integer_range");
}

/// The room choice of an interior window: `rooms |= c ? bit : 0` for eight
/// conditions, then `rooms & mask` tests one or two of them. No bit operation
/// is left: each test is the conditions of its flags.
#[test]
fn a_test_of_a_flag_word_is_the_conditions_of_its_flags() {
    struct Conditions(u32);
    impl Inputs for Conditions {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            let bit: u32 = name[1..].parse().unwrap();
            ((self.0 >> bit & 1) as f32).to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            unreachable!("the graph has no texture")
        }
    }
    for mask in [3u32, 12, 48, 192, 2, 8, 128, 0b1010_0101] {
        let mut g = Graph::new();
        let (zero, half) = (g.int(0), g.float(0.5));
        let mut rooms = zero;
        for bit in 0..8 {
            let x = g.leaf(Kind::F, &format!("c{bit}"));
            let on = g.op(S::FGt, &[x, half]);
            let flag = g.int(1 << bit);
            let flag = g.select(on, flag, zero);
            rooms = g.op(S::BOr, &[rooms, flag]);
        }
        let constant = g.int(mask);
        let tested = g.op(S::BAnd, &[rooms, constant]);
        let (any, none) = (g.op(S::INe, &[tested, zero]), g.op(S::IEq, &[tested, zero]));
        for n in g.live(&[any, none]) {
            assert!(!matches!(g.node(n).op, Op::Scalar(S::BOr | S::BAnd)), "mask {mask}: {:?}", g.node(n));
        }
        for flags in 0..256 {
            let got = g.evaluate(&[any, none], &mut Conditions(flags));
            let expected = (flags & mask != 0) as u32;
            assert_eq!(got, [expected, 1 - expected], "flags {flags:08b}, mask {mask:08b}");
        }
    }
}
