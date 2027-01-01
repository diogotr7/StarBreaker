//! A loop that does not end in a constant number of steps refuses the shader
//! only if a value that the caller takes reads it (WOR-4306).
//!
//! Each shader is built here. `depth` stands for an output that the exporter
//! does not take, `color` for one that it takes. The refusal must have the
//! text of the strict [`translate`].

mod common;

use common::Frag;
use rspirv::spirv::{LoopControl, SelectionControl, StorageClass, Word};
use starbreaker_shadergraph::graph::{Inputs, Kind, NodeId, TexRead};
use starbreaker_shadergraph::interp::interpret;
use starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS;
use starbreaker_shadergraph::value::Value;
use starbreaker_shadergraph::variant::{Binding, Live, Unpack, Variant, specialize};
use starbreaker_shadergraph::{Error, Module, Translation, translate, translate_pixel, translate_pixel_with_counts};

/// Inputs of one trial: `count` and `flag` are small integers.
struct Trial(u32);

impl Inputs for Trial {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        match kind {
            Kind::F => (0.37 * self.0 as f32 + name.len() as f32).to_bits(),
            _ => self.0 % 5,
        }
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

/// The material: a loop count, a switch, and the assumed screen derivative.
struct Material {
    flag: u32,
}

impl Binding for Material {
    fn external(&self, leaf: &str) -> bool {
        leaf == "x"
    }
    fn value(&self, _: Kind, leaf: &str) -> Option<u32> {
        match leaf {
            "count" => Some(3),
            "flag" => Some(self.flag),
            _ => None,
        }
    }
    fn live(&self, leaf: &str, _: Option<(u32, u32)>, _: Unpack) -> Result<Live, String> {
        Err(format!("no input for {leaf}"))
    }
    fn constant_texture(&self, _: &str) -> Option<[f32; 4]> {
        None
    }
    fn derivative(&self) -> Option<f32> {
        Some(0.0)
    }
}

fn take(t: &Translation, output: &str, flag: u32) -> Result<Variant, Error> {
    let roots: Vec<NodeId> = t.outputs[output].iter().copied().chain([t.discard]).collect();
    specialize(&t.graph, &roots, &Material { flag })
}

/// The refusal of the strict translation.
fn strict(m: &Module) -> Error {
    translate(m).expect_err("the strict translation refuses the loop")
}

/// `output` is that of the interpreter, before and after the material's values.
fn assert_taken(m: &Module, t: &Translation, output: &str, flag: u32) {
    let v = take(t, output, flag).unwrap();
    for seed in 0..16 {
        // The switch of the material, so that both sides take one branch.
        struct Flagged(Trial, u32);
        impl Inputs for Flagged {
            fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
                if name == "flag" { self.1 } else { self.0.leaf(kind, name) }
            }
            fn texture(&mut self, r: &TexRead, c: &[f32], e: Option<f32>) -> [f32; 4] {
                self.0.texture(r, c, e)
            }
        }
        let want = interpret(m, &mut Flagged(Trial(seed), flag)).unwrap().outputs[output].clone();
        let whole = t.graph.evaluate(&t.outputs[output], &mut Flagged(Trial(seed), flag))[0];
        let variant = v.graph.evaluate(&v.roots, &mut Flagged(Trial(seed), flag))[0];
        assert_eq!((Value::F(f32::from_bits(whole)), Value::F(f32::from_bits(variant))), (want.clone(), want), "{seed}");
    }
}

#[derive(Default, Clone, Copy)]
struct Shape {
    /// The loop runs only for `flag == 1`.
    switched: bool,
    /// The loop discards the pixel when the sum is large.
    kill: bool,
    /// `color` adds the sum of the loop.
    colour: bool,
    /// `color` adds the screen derivative of the sum of the loop.
    derivative: bool,
    /// `color` adds the sum of the loop times 1 for `flag == 1`, else times 0.
    scaled: bool,
    /// The loop count is 100, not the input.
    long: bool,
}

/// `for (i = 0; i < count; i++) sum += x; color = 2 x [+ sum]; depth = sum;`
fn sum_module(shape: Shape) -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let count_in = s.variable("count", s.uint, StorageClass::Uniform);
    let flag_in = s.variable("flag", s.uint, StorageClass::Uniform);
    let (color, depth) = (s.output("color", s.float), s.output("depth", s.float));
    let (zero, one, hundred, fzero, two, large) = (s.u(0), s.u(1), s.u(100), s.f(0.0), s.f(2.0), s.f(1000.0));
    let first = s.begin();
    let x = s.load(s.float, x_in);
    let count = if shape.long { hundred } else { s.load(s.uint, count_in) };
    let flag = s.load(s.uint, flag_in);
    let (before, end) = (s.b.id(), s.b.id());
    if shape.switched {
        let on = s.b.i_equal(s.boolean, None, flag, one).unwrap();
        s.b.selection_merge(end, SelectionControl::NONE).unwrap();
        s.b.branch_conditional(on, before, end, []).unwrap();
    } else {
        s.b.branch(before).unwrap();
    }
    s.b.begin_block(Some(before)).unwrap();
    let (header, body, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
    let (i_next, sum_next) = (s.b.id(), s.b.id());
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(header)).unwrap();
    let i = s.b.phi(s.uint, None, [(zero, before), (i_next, cont)]).unwrap();
    let sum = s.b.phi(s.float, None, [(fzero, before), (sum_next, cont)]).unwrap();
    let go = s.b.u_less_than(s.boolean, None, i, count).unwrap();
    s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    s.b.branch_conditional(go, body, merge, []).unwrap();
    s.b.begin_block(Some(body)).unwrap();
    s.b.f_add(s.float, Some(sum_next), sum, x).unwrap();
    if shape.kill {
        let (kill, rest) = (s.b.id(), s.b.id());
        let over = s.b.f_ord_greater_than(s.boolean, None, sum, large).unwrap();
        s.b.selection_merge(rest, SelectionControl::NONE).unwrap();
        s.b.branch_conditional(over, kill, rest, []).unwrap();
        s.b.begin_block(Some(kill)).unwrap();
        s.b.kill().unwrap();
        s.b.begin_block(Some(rest)).unwrap();
    }
    s.b.branch(cont).unwrap();
    s.b.begin_block(Some(cont)).unwrap();
    s.b.i_add(s.uint, Some(i_next), i, one).unwrap();
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    s.b.branch(end).unwrap();
    s.b.begin_block(Some(end)).unwrap();
    let result = if shape.switched { s.b.phi(s.float, None, [(sum, merge), (fzero, first)]).unwrap() } else { sum };
    let mut c = s.b.f_mul(s.float, None, x, two).unwrap();
    if shape.colour {
        c = s.b.f_add(s.float, None, c, result).unwrap();
    }
    if shape.derivative {
        let d = s.b.d_pdx(s.float, None, result).unwrap();
        c = s.b.f_add(s.float, None, c, d).unwrap();
    }
    if shape.scaled {
        let (none, whole) = (s.f(0.0), s.f(1.0));
        let on = s.b.i_equal(s.boolean, None, flag, one).unwrap();
        let gain = s.b.select(s.float, None, on, whole, none).unwrap();
        let part = s.b.f_mul(s.float, None, result, gain).unwrap();
        c = s.b.f_add(s.float, None, c, part).unwrap();
    }
    s.store(color, c);
    s.store(depth, result);
    s.b.ret().unwrap();
    s.module()
}

/// With the number of steps of the material, the loop is unrolled: the shader
/// has the values of the interpreter, and no longer the input (WOR-4939).
#[test]
fn a_loop_whose_count_is_a_number_of_the_material_is_unrolled() {
    let m = sum_module(Shape { colour: true, ..Shape::default() });
    for steps in [0u32, 1, 3] {
        let t = translate_pixel_with_counts(&m, None, &[("count".to_owned(), steps)].into()).unwrap();
        let v = take(&t, "color", 0).unwrap();
        struct Counted(Trial, u32);
        impl Inputs for Counted {
            fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
                if name == "count" { self.1 } else { self.0.leaf(kind, name) }
            }
            fn texture(&mut self, r: &TexRead, c: &[f32], e: Option<f32>) -> [f32; 4] {
                self.0.texture(r, c, e)
            }
        }
        for seed in 0..16 {
            let want = interpret(&m, &mut Counted(Trial(seed), steps)).unwrap().outputs["color"].clone();
            // The graph does not read the count: the trial gives it another number.
            let got = v.graph.evaluate(&v.roots, &mut Trial(seed))[0];
            assert_eq!(Value::F(f32::from_bits(got)), want, "{steps} steps, seed {seed}");
        }
    }
}

#[test]
fn a_loop_that_only_an_output_not_taken_reads_is_translated() {
    let m = sum_module(Shape::default());
    assert!(matches!(strict(&m), Error::Unsupported(why) if why.starts_with(LOOP_TRIP_INPUTS)));
    let t = translate_pixel(&m, None).unwrap();
    assert_taken(&m, &t, "color", 0);
    assert_eq!(take(&t, "depth", 0).unwrap_err(), strict(&m));
}

#[test]
fn a_loop_that_a_taken_output_reads_is_refused_with_the_strict_text() {
    let refused = |shape: Shape| {
        let m = sum_module(shape);
        assert_eq!(translate_pixel(&m, None).and_then(|t| take(&t, "color", 0)).unwrap_err(), strict(&m));
    };
    refused(Shape { colour: true, ..Shape::default() });
    // The family's assumed derivative (0) must not hide the loop.
    refused(Shape { derivative: true, ..Shape::default() });
    refused(Shape { colour: true, long: true, ..Shape::default() });
}

/// `0 * y` folds to 0 because `y` is taken as a finite number, and that is not
/// proven here. The particle colour of `SDFImpactGlow` has no data and is 0: the
/// fold made its glow a black surface in place of a refusal.
#[test]
fn a_factor_of_zero_does_not_hide_the_loop() {
    let m = sum_module(Shape { scaled: true, ..Shape::default() });
    let t = translate_pixel(&m, None).unwrap();
    for flag in [0, 1] {
        assert_eq!(take(&t, "color", flag).unwrap_err(), strict(&m), "flag {flag}");
    }
}

#[test]
fn a_constant_count_above_the_unroll_limit_is_the_same_rule() {
    let m = sum_module(Shape { long: true, ..Shape::default() });
    let t = translate_pixel(&m, None).unwrap();
    assert_taken(&m, &t, "color", 0);
}

#[test]
fn a_loop_in_a_branch_that_the_material_switches_off_is_translated() {
    let m = sum_module(Shape { switched: true, colour: true, ..Shape::default() });
    let t = translate_pixel(&m, None).unwrap();
    assert_taken(&m, &t, "color", 0);
    assert_eq!(take(&t, "color", 1).unwrap_err(), strict(&m));
}

#[test]
fn a_loop_that_can_discard_is_refused() {
    let m = sum_module(Shape { kill: true, ..Shape::default() });
    assert_eq!(translate_pixel(&m, None).unwrap_err(), strict(&m));
}

/// How the shader uses its local array.
#[derive(Clone, Copy, PartialEq)]
enum Local {
    /// The loop writes `a[1]`.
    One,
    /// And `a[0]`, in step 70 only: after the steps that are unrolled.
    Late,
    /// The loop writes `a[i & 1]`.
    ByStep,
    /// The loop writes `a[1]`; `depth = a[i & 1]` with `i` after the loop.
    ReadByStep,
}

/// `a = {x, x}; for (i = 0; i < count; i++) <write>; color = a[0]; depth = a[1];`
fn local_module(local: Local) -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let count_in = s.variable("count", s.uint, StorageClass::Uniform);
    let (color, depth) = (s.output("color", s.float), s.output("depth", s.float));
    let (zero, one, two, seventy, half) = (s.u(0), s.u(1), s.u(2), s.u(70), s.f(0.5));
    let array = s.b.type_array(s.float, two);
    let (array_ptr, slot_ptr) =
        (s.b.type_pointer(None, StorageClass::Function, array), s.b.type_pointer(None, StorageClass::Function, s.float));
    let first = s.begin();
    let a = s.b.variable(array_ptr, None, StorageClass::Function, None);
    let x = s.load(s.float, x_in);
    let count = s.load(s.uint, count_in);
    let slot = |s: &mut Frag, i: Word| s.b.access_chain(slot_ptr, None, a, [i]).unwrap();
    for i in [zero, one] {
        let p = slot(&mut s, i);
        s.store(p, x);
    }
    let (header, body, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
    let i_next = s.b.id();
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(header)).unwrap();
    let i = s.b.phi(s.uint, None, [(zero, first), (i_next, cont)]).unwrap();
    let go = s.b.u_less_than(s.boolean, None, i, count).unwrap();
    s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    s.b.branch_conditional(go, body, merge, []).unwrap();
    s.b.begin_block(Some(body)).unwrap();
    let odd = s.b.bitwise_and(s.uint, None, i, one).unwrap();
    let p = slot(&mut s, if local == Local::ByStep { odd } else { one });
    s.store(p, half);
    if local == Local::Late {
        let (write, rest) = (s.b.id(), s.b.id());
        let late = s.b.i_equal(s.boolean, None, i, seventy).unwrap();
        s.b.selection_merge(rest, SelectionControl::NONE).unwrap();
        s.b.branch_conditional(late, write, rest, []).unwrap();
        s.b.begin_block(Some(write)).unwrap();
        let p = slot(&mut s, zero);
        s.store(p, half);
        s.b.branch(rest).unwrap();
        s.b.begin_block(Some(rest)).unwrap();
    }
    s.b.branch(cont).unwrap();
    s.b.begin_block(Some(cont)).unwrap();
    s.b.i_add(s.uint, Some(i_next), i, one).unwrap();
    s.b.branch(header).unwrap();
    s.b.begin_block(Some(merge)).unwrap();
    let last = if local == Local::ReadByStep { s.b.bitwise_and(s.uint, None, i, one).unwrap() } else { one };
    for (out, i) in [(color, zero), (depth, last)] {
        let p = slot(&mut s, i);
        let v = s.load(s.float, p);
        s.store(out, v);
    }
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn only_the_memory_that_the_loop_can_write_is_unproven() {
    let m = local_module(Local::One);
    let t = translate_pixel(&m, None).unwrap();
    assert_taken(&m, &t, "color", 0);
    assert_eq!(take(&t, "depth", 0).unwrap_err(), strict(&m));
    // A write that no unrolled step makes, and one to an unknown slot, count.
    for local in [Local::Late, Local::ByStep] {
        let m = local_module(local);
        let t = translate_pixel(&m, None).unwrap();
        assert_eq!(take(&t, "color", 0).unwrap_err(), strict(&m));
    }
    // An unproven index into local memory refuses the shader, with the loop's text.
    let m = local_module(Local::ReadByStep);
    assert_eq!(translate_pixel(&m, None).unwrap_err(), strict(&m));
}

/// A loop over `count` around a loop over `count`: `depth` is the sum.
#[test]
fn a_loop_whose_count_reads_an_unproven_loop_keeps_the_input_names() {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let count_in = s.variable("count", s.uint, StorageClass::Uniform);
    let (color, depth) = (s.output("color", s.float), s.output("depth", s.float));
    let (zero, one, fzero) = (s.u(0), s.u(1), s.f(0.0));
    let mut from = s.begin();
    let x = s.load(s.float, x_in);
    let mut count = s.load(s.uint, count_in);
    let mut sum = fzero;
    // The second loop counts to the last `i` of the first one.
    for _ in 0..2 {
        let (header, body, cont, merge) = (s.b.id(), s.b.id(), s.b.id(), s.b.id());
        let (i_next, sum_next) = (s.b.id(), s.b.id());
        s.b.branch(header).unwrap();
        s.b.begin_block(Some(header)).unwrap();
        let i = s.b.phi(s.uint, None, [(zero, from), (i_next, cont)]).unwrap();
        let acc = s.b.phi(s.float, None, [(sum, from), (sum_next, cont)]).unwrap();
        let go = s.b.u_less_than(s.boolean, None, i, count).unwrap();
        s.b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
        s.b.branch_conditional(go, body, merge, []).unwrap();
        s.b.begin_block(Some(body)).unwrap();
        s.b.f_add(s.float, Some(sum_next), acc, x).unwrap();
        s.b.branch(cont).unwrap();
        s.b.begin_block(Some(cont)).unwrap();
        s.b.i_add(s.uint, Some(i_next), i, one).unwrap();
        s.b.branch(header).unwrap();
        s.b.begin_block(Some(merge)).unwrap();
        (from, count, sum) = (merge, i, acc);
    }
    s.store(color, x);
    s.store(depth, sum);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate_pixel(&m, None).unwrap();
    assert_taken(&m, &t, "color", 0);
    assert_eq!(take(&t, "depth", 0).unwrap_err(), strict(&m));
}
