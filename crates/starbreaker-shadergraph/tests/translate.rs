//! Translator and reference interpreter on SPIR-V that each test builds.
//!
//! One test for each rule of the translation: straight-line arithmetic, a
//! branch to a select, loop unrolling, discard, derivatives, texture reads,
//! input names, packed fields, and the refusals. Where it applies, the test
//! also runs the difference test, so the interpreter is the second opinion.

mod common;

use common::Frag;
use rspirv::dr::Operand;
use rspirv::spirv::{GlslStd450Op, ImageOperands, LoopControl, SelectionControl, StorageClass};
use starbreaker_shadergraph::difftest::{RandomInputs, Report, check};
use starbreaker_shadergraph::graph::{Deriv, Inputs, Kind, Op, ScalarOp, TexRead};
use starbreaker_shadergraph::interp::interpret;
use starbreaker_shadergraph::value::Value;
use starbreaker_shadergraph::{Error, Module, translate};

/// The graph and the interpreter agree on 64 seeds, exactly.
fn assert_equal(m: &Module) {
    let report = check(m, 64, 0.0).expect("both sides run");
    assert!(report.equal(), "{:?}", report.mismatches);
    assert_eq!(report.compared, 64);
}

/// Every float input has the first value, every integer input the second.
struct Fixed(f32, u32);

impl Inputs for Fixed {
    fn leaf(&mut self, kind: Kind, _: &str) -> u32 {
        if kind == Kind::F { self.0.to_bits() } else { self.1 }
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

fn ops(t: &starbreaker_shadergraph::Translation) -> Vec<Op> {
    t.graph.live(&t.roots()).iter().map(|&n| t.graph.node(n).op.clone()).collect()
}

#[test]
fn straight_line_arithmetic_names_its_inputs() {
    let mut s = Frag::new();
    let uv = s.input("TEXCOORD0", s.vec2);
    let out = s.output("SV_Target0", s.float);
    let two = s.f(2.0);
    s.begin();
    let v = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, v, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, v, [1]).unwrap();
    let x2 = s.b.f_mul(s.float, None, x, two).unwrap();
    let sum = s.b.f_add(s.float, None, x2, y).unwrap();
    s.store(out, sum);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    assert_eq!(t.outputs.keys().collect::<Vec<_>>(), ["SV_Target0"]);
    let leaves: Vec<Op> = ops(&t).into_iter().filter(|o| matches!(o, Op::Leaf(_))).collect();
    assert_eq!(leaves, [Op::Leaf("TEXCOORD0.x".into()), Op::Leaf("TEXCOORD0.y".into())]);
    assert_eq!(t.graph.const_bits(t.discard), Some(0));
    assert_equal(&m);
}

/// `x < 0.5 ? y * 2 : y + 1`, with a phi at the merge block.
fn branch_module() -> Module {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let (half, one, two) = (s.f(0.5), s.f(1.0), s.f(2.0));
    s.begin();
    let v = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, v, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, v, [1]).unwrap();
    let c = s.b.f_ord_less_than(s.boolean, None, x, half).unwrap();
    let (then, other, merge) = (s.b.id(), s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(c, then, other, []).unwrap();
    s.b.begin_block(Some(then)).unwrap();
    let a = s.b.f_mul(s.float, None, y, two).unwrap();
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(other)).unwrap();
    let b = s.b.f_add(s.float, None, y, one).unwrap();
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let r = s.b.phi(s.float, None, [(a, then), (b, other)]).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_branch_becomes_a_select() {
    let m = branch_module();
    let t = translate(&m).unwrap();
    let root = t.graph.node(t.outputs["color"][0]);
    assert_eq!(root.op, Op::Select);
    assert_eq!(t.graph.node(root.args[0]).op, Op::Scalar(ScalarOp::FLt));
    assert_equal(&m);
}

/// `for (i = 0; i < count; i++) acc += x;` with `count` a constant or an input.
fn loop_module(constant_count: bool) -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let count_in = s.variable("count", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let (zero, one, four, fzero) = (s.u(0), s.u(1), s.u(4), s.f(0.0));
    let first = s.begin();
    let x = s.load(s.float, x_in);
    let count = if constant_count { four } else { s.load(s.uint, count_in) };
    let (header, body, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
    let (i_next, acc_next) = (s.b.id(), s.b.id());
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(header)).unwrap();
    let i = s.b.phi(s.uint, None, [(zero, first), (i_next, cont)]).unwrap();
    let acc = s.b.phi(s.float, None, [(fzero, first), (acc_next, cont)]).unwrap();
    let go = s.b.u_less_than(s.boolean, None, i, count).unwrap();
    s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    s.b.branch_conditional(go, body, merge, []).unwrap();
    s.b.begin_block(Some(body)).unwrap();
    s.b.f_add(s.float, Some(acc_next), acc, x).unwrap();
    s.b.branch(cont).unwrap();
    s.b.begin_block(Some(cont)).unwrap();
    s.b.i_add(s.uint, Some(i_next), i, one).unwrap();
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    s.store(out, acc);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_loop_with_a_constant_count_is_unrolled() {
    let m = loop_module(true);
    let t = translate(&m).unwrap();
    assert_eq!((t.stats.loops, t.stats.iterations), (1, 4));
    // ((x + x) + x) + x: three additions of one input, and no select.
    let live = ops(&t);
    assert_eq!(live.iter().filter(|o| **o == Op::Scalar(ScalarOp::Add)).count(), 3);
    assert!(!live.contains(&Op::Select));
    assert_equal(&m);
}

#[test]
fn a_loop_with_an_input_count_is_refused() {
    let m = loop_module(false);
    // WOR-1133: the refusal names the inputs of the loop's condition.
    let loop_inputs = starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS;
    assert!(matches!(translate(&m), Err(Error::Unsupported(why)) if why.starts_with(loop_inputs)));
    // The interpreter has no such limit: 3 iterations of `acc += x`, with x = 3.
    let run = interpret(&m, &mut Fixed(3.0, 3)).unwrap();
    assert_eq!(run.outputs["color"], Value::F(9.0));
}

/// A search loop that leaves early: `for (i = 0; i < 4; i++) { if (tex(i * x).r < y) break; depth += 1; }`.
#[test]
fn a_loop_with_an_early_exit_selects_the_exit_taken() {
    let mut s = Frag::new();
    let uv_in = s.input("uv", s.vec2);
    let height = s.texture("Height");
    let out = s.output("color", s.float);
    let (zero, one, four, fzero, fone) = (s.u(0), s.u(1), s.u(4), s.f(0.0), s.f(1.0));
    let first = s.begin();
    let uv = s.load(s.vec2, uv_in);
    let y = s.b.composite_extract(s.float, None, uv, [1]).unwrap();
    let (header, body, rest, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id(), s.b.id());
    let (i_next, depth_next) = (s.b.id(), s.b.id());
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(header)).unwrap();
    let i = s.b.phi(s.uint, None, [(zero, first), (i_next, cont)]).unwrap();
    let depth = s.b.phi(s.float, None, [(fzero, first), (depth_next, cont)]).unwrap();
    let go = s.b.u_less_than(s.boolean, None, i, four).unwrap();
    s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    s.b.branch_conditional(go, body, merge, []).unwrap();
    s.b.begin_block(Some(body)).unwrap();
    let fi = s.b.convert_u_to_f(s.float, None, i).unwrap();
    let at = s.b.vector_times_scalar(s.vec2, None, uv, fi).unwrap();
    let si = s.sampled(&height);
    let texel = s.b.image_sample_explicit_lod(s.vec4, None, si, at, ImageOperands::LOD, [Operand::IdRef(fzero)]).unwrap();
    let h = s.b.composite_extract(s.float, None, texel, [0]).unwrap();
    let hit = s.b.f_ord_less_than(s.boolean, None, h, y).unwrap();
    s.b.selection_merge(rest, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(hit, merge, rest, []).unwrap();
    s.b.begin_block(Some(rest)).unwrap();
    s.b.f_add(s.float, Some(depth_next), depth, fone).unwrap();
    s.b.branch(cont).unwrap();
    s.b.begin_block(Some(cont)).unwrap();
    s.b.i_add(s.uint, Some(i_next), i, one).unwrap();
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let result = s.b.phi(s.float, None, [(depth, header), (depth, body)]).unwrap();
    s.store(out, result);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    assert_eq!((t.stats.loops, t.stats.iterations), (1, 4));
    // One read for each iteration; each later one is under the exits before it.
    assert_eq!(ops(&t).iter().filter(|o| matches!(o, Op::Tex(_))).count(), 4);
    assert_equal(&m);
}

/// `if (x < 0.5) discard; color = y * k;` where `k` is made in the arm that goes on.
fn discard_module() -> Module {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let (half, three) = (s.f(0.5), s.f(3.0));
    s.begin();
    let v = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, v, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, v, [1]).unwrap();
    let c = s.b.f_ord_less_than(s.boolean, None, x, half).unwrap();
    let (kill, keep, merge) = (s.b.id(), s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(c, kill, keep, []).unwrap();
    s.b.begin_block(Some(kill)).unwrap();
    s.b.kill().unwrap();
    s.b.begin_block(Some(keep)).unwrap();
    let k = s.b.f_mul(s.float, None, y, three).unwrap();
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    s.store(out, k); // `keep` dominates the merge block: no phi
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn discard_becomes_a_condition() {
    let m = discard_module();
    let t = translate(&m).unwrap();
    assert_eq!(t.graph.node(t.discard).op, Op::Scalar(ScalarOp::FLt));
    // The output does not depend on the discard test.
    assert_eq!(t.graph.node(t.outputs["color"][0]).op, Op::Scalar(ScalarOp::Mul));
    let report = check(&m, 64, 0.0).unwrap();
    assert!(report.equal(), "{:?}", report.mismatches);
    assert!(report.discarded > 0 && report.discarded < 64, "{} discarded", report.discarded);
}

#[test]
fn a_switch_selects_by_case() {
    let mut s = Frag::new();
    let sel_in = s.variable("mode", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let (a, b, c) = (s.f(10.0), s.f(20.0), s.f(30.0));
    s.begin();
    let sel = s.load(s.uint, sel_in);
    let (case1, case5, default, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.switch(sel, default, [(Operand::LiteralBit32(1), case1), (Operand::LiteralBit32(5), case5)]).unwrap();
    for block in [case1, case5, default] {
        s.b.begin_block(Some(block)).unwrap();
        s.b.branch(merge).unwrap();
    }
    s.b.begin_block(Some(merge)).unwrap();
    let r = s.b.phi(s.float, None, [(a, case1), (b, case5), (c, default)]).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    let t = translate(&m).unwrap();
    for (mode, want) in [(1, 10.0f32), (5, 20.0), (0, 30.0), (7, 30.0)] {
        assert_eq!(t.graph.evaluate(&t.roots(), &mut Fixed(0.0, mode))[0], want.to_bits());
        assert_eq!(interpret(&m, &mut Fixed(0.0, mode)).unwrap().outputs["color"], Value::F(want));
    }
}

/// `color = dFdx(x)`, or a texture read with explicit gradients of `uv`.
fn derivative_module(into_texture: bool) -> Module {
    let mut s = Frag::new();
    let uv_in = s.input("uv", s.vec2);
    let base = s.texture("Base");
    let out = s.output("color", s.vec4);
    s.begin();
    let uv = s.load(s.vec2, uv_in);
    let dx = s.b.d_pdx(s.vec2, None, uv).unwrap();
    let dy = s.b.d_pdy(s.vec2, None, uv).unwrap();
    let result = if into_texture {
        let si = s.sampled(&base);
        let grad = [Operand::IdRef(dx), Operand::IdRef(dy)];
        s.b.image_sample_explicit_lod(s.vec4, None, si, uv, ImageOperands::GRAD, grad).unwrap()
    } else {
        s.b.composite_construct(s.vec4, None, [dx, dy]).unwrap()
    };
    s.store(out, result);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_derivative_is_a_node_and_a_texture_gradient_is_dropped() {
    let m = derivative_module(false);
    let t = translate(&m).unwrap();
    assert_eq!(t.live_derivatives(), 4);
    assert_eq!(t.graph.node(t.outputs["color"][0]).op, Op::Deriv(Deriv::Dx));
    assert_eq!(t.graph.node(t.outputs["color"][3]).op, Op::Deriv(Deriv::Dy));
    assert_equal(&m);

    let m = derivative_module(true);
    let t = translate(&m).unwrap();
    assert_eq!(t.stats.derivatives, 2);
    assert_eq!(t.live_derivatives(), 0);
    let read = ops(&t).into_iter().find_map(|o| if let Op::Tex(r) = o { Some(r) } else { None }).unwrap();
    assert_eq!((read.image.as_str(), read.sampler.as_str(), read.coords), ("Base", "BaseSampler", 2));
    assert_equal(&m);
}

#[test]
fn a_packed_word_of_a_uniform_block_becomes_named_fields() {
    let mut s = Frag::new();
    let block_ty = s.b.type_struct([s.vec4, s.uint]);
    s.b.name(block_ty, "Material");
    s.b.member_name(block_ty, 0, "Tint");
    s.b.member_name(block_ty, 1, "Packed");
    let block = s.variable("Material", block_ty, StorageClass::Uniform);
    let out = s.output("color", s.vec2);
    let (one, eight, mask, scale) = (s.u(1), s.u(8), s.u(0xFF), s.f(255.0));
    let uint_ptr = s.b.type_pointer(None, StorageClass::Uniform, s.uint);
    s.begin();
    let p = s.b.access_chain(uint_ptr, None, block, [one]).unwrap();
    let word = s.load(s.uint, p);
    let shifted = s.b.shift_right_logical(s.uint, None, word, eight).unwrap();
    let byte = s.b.bitwise_and(s.uint, None, shifted, mask).unwrap();
    let as_float = s.b.convert_u_to_f(s.float, None, byte).unwrap();
    let unpacked = s.b.f_div(s.float, None, as_float, scale).unwrap();
    let halves = s.ext(s.vec2, GlslStd450Op::UnpackHalf2x16, &[word]);
    let low = s.b.composite_extract(s.float, None, halves, [0]).unwrap();
    let result = s.b.composite_construct(s.vec2, None, [unpacked, low]).unwrap();
    s.store(out, result);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let live = ops(&t);
    assert!(live.contains(&Op::Field { leaf: "Material.Packed".into(), shift: 8, width: 8 }), "{live:?}");
    assert!(live.contains(&Op::Field { leaf: "Material.Packed".into(), shift: 0, width: 16 }), "{live:?}");
    assert!(!live.iter().any(|o| matches!(o, Op::Leaf(_))), "the word itself is not read: {live:?}");
    assert_equal(&m);
}

/// `color = palette[index - 1]`, used only when `index - 1 < 3`, or always.
fn palette_module(guarded: bool) -> Module {
    let mut s = Frag::new();
    let (one, three, grey) = (s.u(1), s.u(3), s.f(0.5));
    let array_ty = s.b.type_array(s.float, three);
    let palette = s.variable("palette", array_ty, StorageClass::Uniform);
    let index_in = s.variable("index", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let float_ptr = s.b.type_pointer(None, StorageClass::Uniform, s.float);
    s.begin();
    let index = s.load(s.uint, index_in);
    let slot = s.b.i_sub(s.uint, None, index, one).unwrap();
    let p = s.b.access_chain(float_ptr, None, palette, [slot]).unwrap();
    let entry = s.load(s.float, p);
    let used = s.b.u_less_than(s.boolean, None, slot, three).unwrap();
    let result = if guarded { s.b.select(s.float, None, used, entry, grey).unwrap() } else { entry };
    s.store(out, result);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_dynamic_array_index_reads_every_element_and_selects() {
    let m = palette_module(true);
    let t = translate(&m).unwrap();
    let leaves: Vec<Op> = ops(&t).into_iter().filter(|o| matches!(o, Op::Leaf(_))).collect();
    let names = ["index", "palette[0]", "palette[1]", "palette[2]"].map(|n| Op::Leaf(n.into()));
    assert!(names.iter().all(|n| leaves.contains(n)) && leaves.len() == 4, "{leaves:?}");
    // Index 0 reads element -1, and the shader does not use it: the trial counts.
    let run = interpret(&m, &mut Fixed(7.0, 0)).unwrap();
    assert_eq!((run.out_of_range, &run.outputs["color"]), (1, &Value::F(0.5)));
    assert_eq!(t.graph.evaluate(&t.roots(), &mut Fixed(7.0, 0))[0], 0.5f32.to_bits());
    let report = check(&m, 64, 0.0).unwrap();
    assert!(report.equal() && report.set_aside == 0, "{report:?}");
}

/// `color = weights[index]` for a uniform vector `weights`, or
/// `color = columns[index].y` for a uniform matrix `columns`.
fn vector_index_module(matrix: bool) -> Module {
    let mut s = Frag::new();
    let one = s.u(1);
    let mat_ty = s.b.type_matrix(s.vec4, 3);
    let index_in = s.variable("index", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let float_ptr = s.b.type_pointer(None, StorageClass::Uniform, s.float);
    let base = if matrix { s.variable("columns", mat_ty, StorageClass::Uniform) } else { s.variable("weights", s.vec4, StorageClass::Uniform) };
    s.begin();
    let index = s.load(s.uint, index_in);
    let chain: Vec<u32> = if matrix { vec![index, one] } else { vec![index] };
    let p = s.b.access_chain(float_ptr, None, base, chain).unwrap();
    let entry = s.load(s.float, p);
    s.store(out, entry);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_dynamic_vector_or_matrix_index_reads_every_component_and_selects() {
    for (matrix, names) in [
        (false, vec!["weights.x", "weights.y", "weights.z", "weights.w"]),
        (true, vec!["columns[0].y", "columns[1].y", "columns[2].y"]),
    ] {
        let m = vector_index_module(matrix);
        let t = translate(&m).unwrap();
        let leaves: Vec<Op> = ops(&t).into_iter().filter(|o| matches!(o, Op::Leaf(_))).collect();
        let want: Vec<Op> = std::iter::once("index").chain(names).map(|n| Op::Leaf(n.into())).collect();
        assert!(want.iter().all(|n| leaves.contains(n)) && leaves.len() == want.len(), "{leaves:?}");
        let report = check(&m, 64, 0.0).unwrap();
        assert!(report.mismatches.is_empty() && report.compared > 0, "{report:?}");
    }
}

#[test]
fn a_result_that_depends_on_an_out_of_range_read_is_set_aside() {
    let report = check(&palette_module(false), 64, 0.0).unwrap();
    assert!(report.mismatches.is_empty(), "{:?}", report.mismatches);
    assert!(report.set_aside > 0 && report.compared > 0, "{report:?}");
}

#[test]
fn vector_and_library_operations_agree_with_the_interpreter() {
    let mut s = Frag::new();
    let n_in = s.input("normal", s.vec3);
    let l_in = s.input("light", s.vec3);
    let out = s.output("color", s.vec4);
    let (zero, one) = (s.f(0.0), s.f(1.0));
    s.begin();
    let n = s.load(s.vec3, n_in);
    let l = s.load(s.vec3, l_in);
    let nn = s.ext(s.vec3, GlslStd450Op::Normalize, &[n]);
    let cross = s.ext(s.vec3, GlslStd450Op::Cross, &[nn, l]);
    let d = s.b.dot(s.float, None, nn, l).unwrap();
    let lit = s.ext(s.float, GlslStd450Op::FClamp, &[d, zero, one]);
    let len = s.ext(s.float, GlslStd450Op::Length, &[cross]);
    let mixed = s.ext(s.vec3, GlslStd450Op::FMix, &[n, l, cross]);
    let p = s.ext(s.float, GlslStd450Op::Pow, &[lit, len]);
    let smooth = s.ext(s.float, GlslStd450Op::SmoothStep, &[zero, one, d]);
    let shuffled = s.b.vector_shuffle(s.vec2, None, mixed, cross, [0, 5]).unwrap();
    let result = s.b.composite_construct(s.vec4, None, [shuffled, p, smooth]).unwrap();
    s.store(out, result);
    s.b.ret().unwrap();
    assert_equal(&s.module());
}

#[test]
fn an_unknown_instruction_is_refused_by_both() {
    let mut s = Frag::new();
    let w_in = s.variable("word", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.uint);
    s.begin();
    let w = s.load(s.uint, w_in);
    let r = s.b.bit_reverse(s.uint, None, w).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let m = s.module();
    assert!(matches!(translate(&m), Err(Error::Unsupported(why)) if why == "BitReverse"));
    assert!(matches!(interpret(&m, &mut RandomInputs { seed: 0 }), Err(Error::Unsupported(why)) if why == "BitReverse"));
}

#[test]
fn bytes_that_are_not_spirv_are_refused() {
    assert!(matches!(Module::parse(b"not a shader"), Err(Error::Parse(_))));
}

#[test]
fn a_report_with_fewer_compared_trials_than_asked_for_is_not_equal() {
    let short = Report { trials: 40, compared: 39, set_aside: 400, ..Report::default() };
    assert!(!short.equal(), "{short:?}");
    let full = Report { trials: 40, compared: 40, ..Report::default() };
    assert!(full.equal(), "{full:?}");
    assert!(!Report::default().equal(), "no trial asked for");
    let report = check(&palette_module(true), 64, 0.0).unwrap();
    assert_eq!((report.trials, report.compared), (64, 64));
}

/// `color = textureLodOffset(map, uv, 0, ivec2(2, -1)).r`: the offset moves
/// the coordinates by whole texels of the image size.
#[test]
fn a_constant_texel_offset_moves_the_coordinates() {
    let mut s = Frag::new();
    let uv_in = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let tex = s.texture("map");
    let ivec2 = s.b.type_vector(s.sint, 2);
    let (two, minus_one, level) = (s.i(2), s.i(-1), s.f(0.0));
    let offset = s.b.constant_composite(ivec2, [two, minus_one]);
    s.begin();
    let uv = s.load(s.vec2, uv_in);
    let sampled = s.sampled(&tex);
    let texel = s
        .b
        .image_sample_explicit_lod(
            s.vec4,
            None,
            sampled,
            uv,
            ImageOperands::LOD | ImageOperands::CONST_OFFSET,
            [Operand::IdRef(level), Operand::IdRef(offset)],
        )
        .unwrap();
    let r = s.b.composite_extract(s.float, None, texel, [0]).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let leaves: Vec<Op> = ops(&t).into_iter().filter(|o| matches!(o, Op::Leaf(n) if n.starts_with("size(map)"))).collect();
    assert_eq!(leaves.len(), 2, "{leaves:?}");
    assert_equal(&m);
}

/// `color = textureOffset(map, uv, ivec2(1, -1)).r`: at the implicit level
/// the texel is set by the screen derivatives, which the graph has no input
/// for. The owner's decision (WOR-1239, UIPlane `%EDGE_HIGHLIGHT` Sobel):
/// the offset is taken at level 0, `offset / size`.
#[test]
fn a_texel_offset_at_the_implicit_level_is_taken_at_level_0() {
    let mut s = Frag::new();
    let uv_in = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let tex = s.texture("map");
    let ivec2 = s.b.type_vector(s.sint, 2);
    let (one, minus_one) = (s.i(1), s.i(-1));
    let offset = s.b.constant_composite(ivec2, [one, minus_one]);
    s.begin();
    let uv = s.load(s.vec2, uv_in);
    let sampled = s.sampled(&tex);
    let texel = s
        .b
        .image_sample_implicit_lod(s.vec4, None, sampled, uv, Some(ImageOperands::CONST_OFFSET), [Operand::IdRef(offset)])
        .unwrap();
    let r = s.b.composite_extract(s.float, None, texel, [0]).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let leaves: Vec<Op> = ops(&t).into_iter().filter(|o| matches!(o, Op::Leaf(n) if n.starts_with("size(map)"))).collect();
    assert_eq!(leaves.len(), 2, "{leaves:?}");
    assert_equal(&m);
}

/// WOR-1135: an element of an array of textures (`Field3DTexture[i]` of the
/// include `RParticleCommon`, in an unrolled loop) is a texture named by its
/// path, as a single texture is by its variable name.
#[test]
fn an_element_of_a_texture_array_is_a_texture_named_by_its_path() {
    use rspirv::spirv::{Dim, ImageFormat};
    let mut s = Frag::new();
    let uv_in = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let image_ty = s.b.type_image(s.float, Dim::Dim2D, 0, 0, 0, 1, ImageFormat::Unknown, None);
    let two = s.u(2);
    let array_ty = s.b.type_array(image_ty, two);
    let images = s.variable("Fields", array_ty, StorageClass::UniformConstant);
    let sampler_ty = s.b.type_sampler();
    let sampler = s.variable("FieldSampler", sampler_ty, StorageClass::UniformConstant);
    let sampled_ty = s.b.type_sampled_image(image_ty);
    let image_ptr = s.pointer(image_ty, StorageClass::UniformConstant);
    let (one, level) = (s.u(1), s.f(0.0));
    s.begin();
    let uv = s.load(s.vec2, uv_in);
    let element = s.b.access_chain(image_ptr, None, images, [one]).unwrap();
    let image = s.load(image_ty, element);
    let sampler = s.load(sampler_ty, sampler);
    let sampled = s.b.sampled_image(sampled_ty, None, image, sampler).unwrap();
    let texel = s.b.image_sample_explicit_lod(s.vec4, None, sampled, uv, ImageOperands::LOD, [Operand::IdRef(level)]).unwrap();
    let r = s.b.composite_extract(s.float, None, texel, [0]).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let t = translate(&s.module()).unwrap();
    let images: Vec<String> = ops(&t).into_iter().filter_map(|o| match o {
        Op::Tex(read) => Some(read.image),
        _ => None,
    }).collect();
    assert_eq!(images, ["Fields[1]"]);
}

/// WOR-1293: the readers of a loop refusal (`missing_data` in the exporter)
/// get its leaves back through the parser that sits next to the format.
#[test]
fn a_loop_refusal_gives_back_its_leaves() {
    use starbreaker_shadergraph::translate::{loop_trip_leaves, loop_trip_refusal};
    let reason = format!("not supported: {}", loop_trip_refusal(&["CB.count", "in.var.TEXCOORD0.x"]));
    assert_eq!(loop_trip_leaves(&reason), Some(vec!["CB.count", "in.var.TEXCOORD0.x"]));
    assert_eq!(loop_trip_leaves("loop does not fold to a constant trip count"), None);
}
