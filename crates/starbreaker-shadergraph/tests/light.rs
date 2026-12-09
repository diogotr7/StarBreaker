//! The translator with a light rule (`light.rs`): a lit loop, a lit
//! instruction that it does not have, and a lit index into a local array
//! become light leaves; the unlit values stay exact; an unlit case is still
//! refused.

mod common;

use common::Frag;
use rspirv::spirv::{LoopControl, StorageClass};
use starbreaker_shadergraph::graph::{Inputs, Kind, Op, TexRead};
use starbreaker_shadergraph::light::{LIGHT_PREFIX, LightRule};
use starbreaker_shadergraph::{Error, Module, Translation, translate, translate_lit};

fn rule(sources: &[&str]) -> LightRule {
    LightRule { sources: sources.iter().map(|s| s.to_string()).collect() }
}

/// The names of the leaves that the outputs depend on.
fn live_leaves(t: &Translation) -> Vec<String> {
    let mut names: Vec<String> = t
        .graph
        .live(&t.roots())
        .iter()
        .filter_map(|&n| match &t.graph.node(n).op {
            Op::Leaf(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    names.sort();
    names
}

/// Light leaves are 0, other floats are `y`.
struct Dark(f32);

impl Inputs for Dark {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        match kind {
            Kind::F if name.starts_with(LIGHT_PREFIX) => 0.0f32.to_bits(),
            Kind::F => self.0.to_bits(),
            _ => 0,
        }
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

fn color(t: &Translation, y: f32) -> f32 {
    f32::from_bits(t.graph.evaluate(&t.outputs["color"], &mut Dark(y))[0])
}

/// `for (i = 0; i < count; i++) acc += x; color = acc + 2 * y;` with
/// `count` a uniform.
fn loop_module() -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let y_in = s.input("y", s.float);
    let count_in = s.variable("count", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let (zero, one, two, fzero) = (s.u(0), s.u(1), s.f(2.0), s.f(0.0));
    let first = s.begin();
    let x = s.load(s.float, x_in);
    let y = s.load(s.float, y_in);
    let count = s.load(s.uint, count_in);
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
    let twice = s.b.f_mul(s.float, None, y, two).unwrap();
    let sum = s.b.f_add(s.float, None, acc, twice).unwrap();
    s.store(out, sum);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_loop_over_the_lights_becomes_light_leaves() {
    let m = loop_module();
    let t = translate_lit(&m, &rule(&["count"])).unwrap();
    let leaves = live_leaves(&t);
    // The loop result is a light leaf; `x` is read only in the loop.
    assert_eq!(leaves.iter().filter(|n| n.starts_with(LIGHT_PREFIX)).count(), 1, "{leaves:?}");
    assert!(leaves.contains(&"y".to_owned()) && !leaves.contains(&"x".to_owned()), "{leaves:?}");
    // The unlit part is exact: with no light, the colour is 2 y.
    assert_eq!(color(&t, 3.0), 6.0);
    // The witness of the leaf is its value after one iteration: it reads `x`.
    let leaf = t.graph.live(&t.roots()).into_iter().find(|&n| matches!(&t.graph.node(n).op, Op::Leaf(s) if s.starts_with(LIGHT_PREFIX))).unwrap();
    let witness = t.witness[&leaf];
    let read: Vec<String> = t.graph.live(&[witness]).into_iter().filter_map(|n| match &t.graph.node(n).op {
        Op::Leaf(s) => Some(s.clone()),
        _ => None,
    }).collect();
    assert!(read.contains(&"x".to_owned()), "{read:?}");
}

#[test]
fn a_loop_that_is_not_lit_is_still_refused() {
    let m = loop_module();
    for result in [translate(&m), translate_lit(&m, &rule(&["other"]))] {
        // WOR-1133: the refusal names the inputs of the loop's condition.
        let why = match result {
            Err(Error::Unsupported(why)) => why,
            other => panic!("{:?}", other.err()),
        };
        assert!(why.starts_with(starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS) && why.contains("count"), "{why}");
    }
}

/// `color = textureDref(map, (y, y), y) * x + y`: a depth compare read.
fn compare_module(map: &str) -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let y_in = s.input("y", s.float);
    let out = s.output("color", s.float);
    let tex = s.texture(map);
    s.begin();
    let x = s.load(s.float, x_in);
    let y = s.load(s.float, y_in);
    let sampled = s.sampled(&tex);
    let uv = s.b.composite_construct(s.vec2, None, [y, y]).unwrap();
    let shadow = s.b.image_sample_dref_implicit_lod(s.float, None, sampled, uv, y, None, []).unwrap();
    let lit = s.b.f_mul(s.float, None, shadow, x).unwrap();
    let sum = s.b.f_add(s.float, None, lit, y).unwrap();
    s.store(out, sum);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn an_instruction_on_a_light_source_becomes_light_leaves() {
    let t = translate_lit(&compare_module("ShadowMap"), &rule(&["ShadowMap"])).unwrap();
    let leaves = live_leaves(&t);
    assert!(leaves.iter().any(|n| n.starts_with(LIGHT_PREFIX)), "{leaves:?}");
    assert_eq!(color(&t, 3.0), 3.0);
}

#[test]
fn an_unknown_instruction_on_an_unlit_value_is_still_refused() {
    let m = compare_module("diffuseMap");
    assert!(matches!(translate_lit(&m, &rule(&["ShadowMap"])), Err(Error::Unsupported(_))));
}

/// `float a[4]; a[index] = x; color = a[0] + y;` with `index` a uniform.
fn array_module() -> Module {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let y_in = s.input("y", s.float);
    let index_in = s.variable("index", s.uint, StorageClass::Uniform);
    let out = s.output("color", s.float);
    let four = s.u(4);
    let array = s.b.type_array(s.float, four);
    let element = s.b.type_pointer(None, StorageClass::Function, s.float);
    let zero = s.u(0);
    s.begin();
    let a = s.local(array);
    let x = s.load(s.float, x_in);
    let y = s.load(s.float, y_in);
    let index = s.load(s.uint, index_in);
    let slot = s.b.access_chain(element, None, a, [index]).unwrap();
    s.store(slot, x);
    let first = s.b.access_chain(element, None, a, [zero]).unwrap();
    let read = s.load(s.float, first);
    let sum = s.b.f_add(s.float, None, read, y).unwrap();
    s.store(out, sum);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_store_at_a_lit_index_makes_the_array_light_leaves() {
    let t = translate_lit(&array_module(), &rule(&["index"])).unwrap();
    let leaves = live_leaves(&t);
    assert!(leaves.iter().any(|n| n.starts_with(LIGHT_PREFIX)) && !leaves.contains(&"x".to_owned()), "{leaves:?}");
    assert_eq!(color(&t, 3.0), 3.0);
}

#[test]
fn a_store_at_an_unlit_index_is_still_refused() {
    let m = array_module();
    assert!(matches!(translate_lit(&m, &rule(&["other"])), Err(Error::Unsupported(why)) if why.contains("index")));
}

#[test]
fn a_source_matches_by_whole_name_parts() {
    let r = rule(&["Tiled.Lights"]);
    assert!(r.matches("Tiled.Lights") && r.matches("Tiled.Lights.color.x") && r.matches("Tiled.Lights[?0].x"));
    assert!(!r.matches("Tiled.LightsExtra") && !r.matches("Tiled"));
    assert!(r.matches("light:loop%1.%2.0"));
}
