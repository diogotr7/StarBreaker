//! Shader-local memory, on SPIR-V that each test builds.
//!
//! One test for each rule: a local variable gives back what was stored, a
//! store on one path becomes a select where the paths join, a loop counter in
//! memory unrolls, an index into a local array is a constant, and an output is
//! memory too (two stores, a store of one part, a return inside a branch).
//! Refused, because no shader in scope has one: an index into a local array
//! that is not a constant in range, and a function call. Each test also runs
//! the difference test against the interpreter.

mod common;

use common::Frag;
use rspirv::spirv::{FunctionControl, LoopControl, SelectionControl, StorageClass};
use starbreaker_shadergraph::difftest::{RandomInputs, check};
use starbreaker_shadergraph::graph::{Inputs, Kind, Op, ScalarOp, TexRead};
use starbreaker_shadergraph::interp::interpret;
use starbreaker_shadergraph::value::Value;
use starbreaker_shadergraph::{Error, Module, Translation, translate};

/// The graph and the interpreter agree on 64 seeds, exactly.
fn assert_equal(m: &Module) {
    let report = check(m, 64, 0.0).expect("both sides run");
    assert!(report.equal(), "{:?}", report.mismatches);
    assert_eq!((report.compared, report.set_aside), (64, 0));
}

/// Inputs by name. A float is given as a float, an integer as its bits; an
/// input that is not in the list is zero.
struct Named(Vec<(&'static str, f32)>, Vec<(&'static str, u32)>);

impl Inputs for Named {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        if kind == Kind::F {
            self.0.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| v.to_bits())
        } else {
            self.1.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| *v)
        }
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

fn ops(t: &Translation) -> Vec<Op> {
    t.graph.live(&t.roots()).iter().map(|&n| t.graph.node(n).op.clone()).collect()
}

#[test]
fn a_local_variable_gives_back_the_value_stored() {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let out = s.output("color", s.float);
    let two = s.f(2.0);
    s.begin();
    let v = s.local(s.float);
    let x = s.load(s.float, x_in);
    let doubled = s.b.f_mul(s.float, None, x, two).unwrap();
    s.store(v, doubled);
    let back = s.load(s.float, v);
    s.store(out, back);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    // No trace of the variable: the output is the product.
    assert_eq!(t.graph.node(t.outputs["color"][0]).op, Op::Scalar(ScalarOp::Mul));
    assert_equal(&m);
}

/// `v = y; if (x < 0.5) v = y * 2; color = v;`
#[test]
fn a_store_on_one_path_becomes_a_select_where_the_paths_join() {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let (half, two) = (s.f(0.5), s.f(2.0));
    s.begin();
    let v = s.local(s.float);
    let both = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, both, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, both, [1]).unwrap();
    s.store(v, y);
    let c = s.b.f_ord_less_than(s.boolean, None, x, half).unwrap();
    let (then, merge) = (s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(c, then, merge, []).unwrap();
    s.b.begin_block(Some(then)).unwrap();
    let doubled = s.b.f_mul(s.float, None, y, two).unwrap();
    s.store(v, doubled);
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let back = s.load(s.float, v);
    s.store(out, back);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let root = t.graph.node(t.outputs["color"][0]);
    assert_eq!(root.op, Op::Select);
    assert_eq!(t.graph.node(root.args[0]).op, Op::Scalar(ScalarOp::FLt));
    for (x, want) in [(0.25f32, 6.0f32), (0.75, 3.0)] {
        let mut inputs = Named(vec![("uv.x", x), ("uv.y", 3.0)], vec![]);
        assert_eq!(t.graph.evaluate(&t.roots(), &mut inputs)[0], want.to_bits());
        assert_eq!(interpret(&m, &mut inputs).unwrap().outputs["color"], Value::F(want));
    }
    assert_equal(&m);
}

/// `for (i = 0; i < 4; i++) acc += x;` with `i` and `acc` in memory.
#[test]
fn a_loop_with_its_counter_in_memory_is_unrolled() {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let out = s.output("color", s.float);
    let (zero, one, four, fzero) = (s.u(0), s.u(1), s.u(4), s.f(0.0));
    s.begin();
    let i = s.local(s.uint);
    let acc = s.local(s.float);
    let x = s.load(s.float, x_in);
    s.store(i, zero);
    s.store(acc, fzero);
    let (header, body, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(header)).unwrap();
    let at = s.load(s.uint, i);
    let go = s.b.u_less_than(s.boolean, None, at, four).unwrap();
    s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    s.b.branch_conditional(go, body, merge, []).unwrap();
    s.b.begin_block(Some(body)).unwrap();
    let sum = s.load(s.float, acc);
    let more = s.b.f_add(s.float, None, sum, x).unwrap();
    s.store(acc, more);
    s.b.branch(cont).unwrap();
    s.b.begin_block(Some(cont)).unwrap();
    let at = s.load(s.uint, i);
    let next = s.b.i_add(s.uint, None, at, one).unwrap();
    s.store(i, next);
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let result = s.load(s.float, acc);
    s.store(out, result);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    assert_eq!((t.stats.loops, t.stats.iterations), (1, 4));
    // ((x + x) + x) + x: the first addition, to zero, folds away.
    let live = ops(&t);
    assert_eq!(live.iter().filter(|o| **o == Op::Scalar(ScalarOp::Add)).count(), 3);
    assert!(!live.contains(&Op::Select));
    assert_equal(&m);
}

/// `a = {x, y, x * y}; a[index] = 5; color = pick < 3 ? a[pick] : 0.5;`
/// `index` and `pick` are the uniforms of those names, or the constants given.
fn local_array_module(constants: Option<(u32, u32)>) -> Module {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let index_in = s.variable("index", s.uint, StorageClass::Uniform);
    let pick_in = s.variable("pick", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let (three, five, grey) = (s.u(3), s.f(5.0), s.f(0.5));
    let array_ty = s.b.type_array(s.float, three);
    let element = s.pointer(s.float, StorageClass::Function);
    s.begin();
    let a = s.local(array_ty);
    let both = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, both, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, both, [1]).unwrap();
    let xy = s.b.f_mul(s.float, None, x, y).unwrap();
    let whole = s.b.composite_construct(array_ty, None, [x, y, xy]).unwrap();
    s.store(a, whole);
    let index = match constants {
        Some((index, _)) => s.u(index),
        None => s.load(s.uint, index_in),
    };
    let slot = s.b.access_chain(element, None, a, [index]).unwrap();
    s.store(slot, five);
    let pick = match constants {
        Some((_, pick)) => s.u(pick),
        None => s.load(s.uint, pick_in),
    };
    let from = s.b.access_chain(element, None, a, [pick]).unwrap();
    let entry = s.load(s.float, from);
    let used = s.b.u_less_than(s.boolean, None, pick, three).unwrap();
    let result = s.b.select(s.float, None, used, entry, grey).unwrap();
    s.store(out, result);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_constant_index_into_a_local_array_reads_and_writes_one_element() {
    // (index, pick, result), with x = 2 and y = 3.
    for (index, pick, want) in [(1, 1, 5.0f32), (1, 0, 2.0), (1, 2, 6.0), (2, 2, 5.0)] {
        let m = local_array_module(Some((index, pick)));
        let t = translate(&m).unwrap();
        let mut inputs = Named(vec![("uv.x", 2.0), ("uv.y", 3.0)], vec![]);
        assert_eq!(t.graph.evaluate(&t.roots(), &mut inputs)[0], want.to_bits(), "index {index}, pick {pick}");
        assert_eq!(interpret(&m, &mut inputs).unwrap().outputs["color"], Value::F(want), "index {index}, pick {pick}");
        assert_equal(&m);
    }
}

#[test]
fn an_index_into_a_local_array_that_is_not_a_constant_in_range_is_refused() {
    let refused = |m: &Module| matches!(translate(m), Err(Error::Unsupported(why)) if why.contains("index into a local variable"));
    let m = local_array_module(None);
    assert!(refused(&m), "an index that is an input");
    assert!(refused(&local_array_module(Some((7, 1)))), "a store out of range");
    assert!(refused(&local_array_module(Some((1, 7)))), "a load out of range");
    // The interpreter has no such limit. Out of range, a load gives zero and
    // a store does nothing; it counts both. With x = 2 and y = 3:
    for (index, pick, want, out_of_range) in
        [(1, 1, 5.0f32, 0), (1, 0, 2.0, 0), (1, 2, 6.0, 0), (2, 2, 5.0, 0), (7, 2, 6.0, 1), (0, 7, 0.5, 1)]
    {
        let mut inputs = Named(vec![("uv.x", 2.0), ("uv.y", 3.0)], vec![("index", index), ("pick", pick)]);
        let run = interpret(&m, &mut inputs).unwrap();
        assert_eq!((&run.outputs["color"], run.out_of_range), (&Value::F(want), out_of_range), "index {index}, pick {pick}");
    }
}

/// `if (x < 0.5) color = y * 2; else color = y + 1;` with no phi.
#[test]
fn an_output_stored_on_two_paths_has_the_value_of_the_path_taken() {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let (half, one, two) = (s.f(0.5), s.f(1.0), s.f(2.0));
    s.begin();
    let both = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, both, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, both, [1]).unwrap();
    let c = s.b.f_ord_less_than(s.boolean, None, x, half).unwrap();
    let (then, other, merge) = (s.b.id(), s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(c, then, other, []).unwrap();
    s.b.begin_block(Some(then)).unwrap();
    let a = s.b.f_mul(s.float, None, y, two).unwrap();
    s.store(out, a);
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(other)).unwrap();
    let b = s.b.f_add(s.float, None, y, one).unwrap();
    s.store(out, b);
    s.b.branch(merge).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    assert_eq!(t.graph.node(t.outputs["color"][0]).op, Op::Select);
    assert_equal(&m);
}

/// `color = (x, y, x, y); color.z = 1;`
#[test]
fn a_store_through_an_access_chain_changes_one_part_of_an_output() {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.vec4);
    let (two, one) = (s.u(2), s.f(1.0));
    let part = s.pointer(s.float, StorageClass::Output);
    s.begin();
    let both = s.load(s.vec2, uv);
    let whole = s.b.composite_construct(s.vec4, None, [both, both]).unwrap();
    s.store(out, whole);
    let z = s.b.access_chain(part, None, out, [two]).unwrap();
    s.store(z, one);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let color = &t.outputs["color"];
    assert_eq!(t.graph.const_bits(color[2]), Some(1.0f32.to_bits()));
    assert_eq!(t.graph.node(color[3]).op, Op::Leaf("uv.y".into()));
    assert_equal(&m);
}

/// `color = y; if (x < 0.5) return; color = y * 2;`
#[test]
fn a_return_inside_a_branch_keeps_the_output_of_that_moment() {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.float);
    let (half, two) = (s.f(0.5), s.f(2.0));
    s.begin();
    let both = s.load(s.vec2, uv);
    let x = s.b.composite_extract(s.float, None, both, [0]).unwrap();
    let y = s.b.composite_extract(s.float, None, both, [1]).unwrap();
    s.store(out, y);
    let c = s.b.f_ord_less_than(s.boolean, None, x, half).unwrap();
    let (early, merge) = (s.b.id(), s.b.id());
    s.b.selection_merge(merge, SelectionControl::NONE).unwrap();
    s.b.branch_conditional(c, early, merge, []).unwrap();
    s.b.begin_block(Some(early)).unwrap();
    s.b.ret().unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let doubled = s.b.f_mul(s.float, None, y, two).unwrap();
    s.store(out, doubled);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    for (x, want) in [(0.25f32, 3.0f32), (0.75, 6.0)] {
        let mut inputs = Named(vec![("uv.x", x), ("uv.y", 3.0)], vec![]);
        assert_eq!(t.graph.evaluate(&t.roots(), &mut inputs)[0], want.to_bits());
        assert_eq!(interpret(&m, &mut inputs).unwrap().outputs["color"], Value::F(want));
    }
    assert_equal(&m);
}

/// An output that no instruction stores to is not in the result.
#[test]
fn an_output_that_is_never_stored_is_not_reported() {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let out = s.output("color", s.float);
    s.output("unused", s.vec4);
    s.begin();
    let x = s.load(s.float, x_in);
    s.store(out, x);
    s.b.ret().unwrap();
    let m = s.module();
    assert_eq!(translate(&m).unwrap().outputs.keys().collect::<Vec<_>>(), ["color"]);
    assert_eq!(interpret(&m, &mut RandomInputs { seed: 0 }).unwrap().outputs.keys().collect::<Vec<_>>(), ["color"]);
    assert_equal(&m);
}

#[test]
fn a_function_call_is_refused_by_both() {
    let mut s = Frag::new();
    let out = s.output("color", s.float);
    let one = s.f(1.0);
    let callee_ty = s.b.type_function(s.float, []);
    let callee = s.b.begin_function(s.float, None, FunctionControl::NONE, callee_ty).unwrap();
    s.b.begin_block(None).unwrap();
    s.b.ret_value(one).unwrap();
    s.b.end_function().unwrap();
    s.begin();
    let r = s.b.function_call(s.float, None, callee, []).unwrap();
    s.store(out, r);
    s.b.ret().unwrap();
    let m = s.module();
    assert!(matches!(translate(&m), Err(Error::Unsupported(why)) if why == "FunctionCall"));
    assert!(matches!(interpret(&m, &mut RandomInputs { seed: 0 }), Err(Error::Unsupported(why)) if why == "FunctionCall"));
}
