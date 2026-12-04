//! The instructions added after the translator core, on SPIR-V that each test
//! builds: remainders and integer division, `exp` and `log`, the integer
//! library operations, `step`, `reflect` and `refract`, the matrix products,
//! the texture size query and the texel fetch. Also the two forms of "not
//! equal" when an operand is not a number, and the test texture at such a
//! coordinate.
//!
//! Each test compares the graph with the interpreter on random inputs, and
//! with values worked out by hand: both readers have one author, so equality
//! alone does not catch a rule that both got wrong.

mod common;

use common::Frag;
use rspirv::dr::Operand;
use rspirv::spirv::{GlslStd450Op, ImageOperands, StorageClass, Word};
use starbreaker_shadergraph::difftest::{RandomInputs, check};
use starbreaker_shadergraph::graph::{Inputs, Kind, Op, TexRead};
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
#[derive(Default)]
struct Named(Vec<(&'static str, f32)>, Vec<(&'static str, u32)>);

impl Inputs for Named {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        if kind == Kind::F {
            self.0.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| v.to_bits())
        } else {
            self.1.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| *v)
        }
    }

    /// The coordinates and the level come back as the texel.
    fn texture(&mut self, _: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
        [coords[0], coords[1], extra.unwrap_or(-1.0), 1.0]
    }
}

/// Both readers give `want` for the flat scalars of output `name`.
fn assert_output(m: &Module, inputs: &mut Named, name: &str, want: &[u32]) {
    let t = translate(m).unwrap();
    assert_eq!(t.graph.evaluate(&t.outputs[name], inputs), want, "graph, output {name}");
    let mut flat = Vec::new();
    interpret(m, inputs).unwrap().outputs[name].flatten(&mut flat);
    assert_eq!(flat, want, "interpreter, output {name}");
}

fn floats(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

fn ops(t: &Translation) -> Vec<Op> {
    t.graph.live(&t.roots()).iter().map(|&n| t.graph.node(n).op.clone()).collect()
}

#[test]
fn remainders_and_integer_division() {
    let mut s = Frag::new();
    let f_in = s.input("f", s.vec2);
    let ivec2 = s.b.type_vector(s.sint, 2);
    let uvec2 = s.b.type_vector(s.uint, 2);
    let i_in = s.variable("i", ivec2, StorageClass::Uniform);
    let u_in = s.variable("u", uvec2, StorageClass::Uniform);
    let ivec3 = s.b.type_vector(s.sint, 3);
    let out_f = s.output("frem", s.float);
    let out_i = s.output("ints", ivec3);
    s.begin();
    let f = s.load(s.vec2, f_in);
    let (fx, fy) = (s.b.composite_extract(s.float, None, f, [0]).unwrap(), s.b.composite_extract(s.float, None, f, [1]).unwrap());
    let frem = s.b.f_rem(s.float, None, fx, fy).unwrap();
    s.store(out_f, frem);
    let i = s.load(ivec2, i_in);
    let (ix, iy) = (s.b.composite_extract(s.sint, None, i, [0]).unwrap(), s.b.composite_extract(s.sint, None, i, [1]).unwrap());
    let u = s.load(uvec2, u_in);
    let (ux, uy) = (s.b.composite_extract(s.uint, None, u, [0]).unwrap(), s.b.composite_extract(s.uint, None, u, [1]).unwrap());
    let srem = s.b.s_rem(s.sint, None, ix, iy).unwrap();
    let sdiv = s.b.s_div(s.sint, None, ix, iy).unwrap();
    let umod = s.b.u_mod(s.uint, None, ux, uy).unwrap();
    let umod = s.b.bitcast(s.sint, None, umod).unwrap();
    let ints = s.b.composite_construct(ivec3, None, [srem, sdiv, umod]).unwrap();
    s.store(out_i, ints);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    // The remainder has the sign of the dividend; the division rounds toward zero.
    let mut inputs = Named(vec![("f.x", -7.5), ("f.y", 2.0)], vec![("i.x", -7i32 as u32), ("i.y", 2), ("u.x", 7), ("u.y", 3)]);
    assert_output(&m, &mut inputs, "frem", &floats(&[-1.5]));
    assert_output(&m, &mut inputs, "ints", &[-1i32 as u32, -3i32 as u32, 1]);
    // A division by zero is undefined: both readers give zero.
    let mut inputs = Named(vec![], vec![("i.x", 9), ("u.x", 9)]);
    assert_output(&m, &mut inputs, "ints", &[0, 0, 0]);
    // The lowest integer divided by -1 does not fit: both readers wrap.
    let mut inputs = Named(vec![], vec![("i.x", i32::MIN as u32), ("i.y", -1i32 as u32), ("u.y", 1)]);
    assert_output(&m, &mut inputs, "ints", &[0, i32::MIN as u32, 0]);
}

#[test]
fn exp_and_log() {
    let mut s = Frag::new();
    let x_in = s.input("x", s.float);
    let out = s.output("color", s.vec2);
    s.begin();
    let x = s.load(s.float, x_in);
    let e = s.ext(s.float, GlslStd450Op::Exp, &[x]);
    let l = s.ext(s.float, GlslStd450Op::Log, &[x]);
    let both = s.b.composite_construct(s.vec2, None, [e, l]).unwrap();
    s.store(out, both);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    assert_output(&m, &mut Named(vec![("x", 1.0)], vec![]), "color", &floats(&[std::f32::consts::E, 0.0]));
}

#[test]
fn integer_library_operations() {
    let mut s = Frag::new();
    let ivec3 = s.b.type_vector(s.sint, 3);
    let uvec3 = s.b.type_vector(s.uint, 3);
    let i_in = s.variable("i", ivec3, StorageClass::Uniform);
    let u_in = s.variable("u", uvec3, StorageClass::Uniform);
    let ivec2 = s.b.type_vector(s.sint, 2);
    let out_i = s.output("signed", ivec2);
    let out_u = s.output("unsigned", uvec3);
    s.begin();
    let i = s.load(ivec3, i_in);
    let (sint, uint) = (s.sint, s.uint);
    let part = |s: &mut Frag, ty: Word, v: Word, c: u32| s.b.composite_extract(ty, None, v, [c]).unwrap();
    let (ix, iy, iz) = (part(&mut s, sint, i, 0), part(&mut s, sint, i, 1), part(&mut s, sint, i, 2));
    let abs = s.ext(s.sint, GlslStd450Op::SAbs, &[ix]);
    let sclamp = s.ext(s.sint, GlslStd450Op::SClamp, &[ix, iy, iz]);
    let signed = s.b.composite_construct(ivec2, None, [abs, sclamp]).unwrap();
    s.store(out_i, signed);
    let u = s.load(uvec3, u_in);
    let (ux, uy, uz) = (part(&mut s, uint, u, 0), part(&mut s, uint, u, 1), part(&mut s, uint, u, 2));
    let uclamp = s.ext(s.uint, GlslStd450Op::UClamp, &[ux, uy, uz]);
    let umax = s.ext(s.uint, GlslStd450Op::UMax, &[ux, uz]);
    let umin = s.ext(s.uint, GlslStd450Op::UMin, &[ux, uz]);
    let unsigned = s.b.composite_construct(uvec3, None, [uclamp, umax, umin]).unwrap();
    s.store(out_u, unsigned);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    let neg = |v: i32| v as u32;
    let mut inputs = Named(vec![], vec![("i.x", neg(-5)), ("i.y", neg(-2)), ("i.z", 3), ("u.x", 9), ("u.y", 2), ("u.z", 6)]);
    assert_output(&m, &mut inputs, "signed", &[5, neg(-2)]);
    assert_output(&m, &mut inputs, "unsigned", &[6, 9, 6]);
    // As unsigned numbers, 0xFFFFFFFF is the largest, not -1.
    let mut inputs = Named(vec![], vec![("u.x", 3), ("u.y", 0), ("u.z", u32::MAX)]);
    assert_output(&m, &mut inputs, "unsigned", &[3, u32::MAX, 3]);
}

/// `UIMesh` hashes its screen noise with an exclusive or, and rounds up with `ceil`.
#[test]
fn exclusive_or_and_round_up() {
    let mut s = Frag::new();
    let uvec2 = s.b.type_vector(s.uint, 2);
    let u_in = s.variable("u", uvec2, StorageClass::Uniform);
    let x_in = s.input("x", s.float);
    let out_u = s.output("xor", s.uint);
    let out_f = s.output("ceil", s.float);
    s.begin();
    let u = s.load(uvec2, u_in);
    let uint = s.uint;
    let ux = s.b.composite_extract(uint, None, u, [0]).unwrap();
    let uy = s.b.composite_extract(uint, None, u, [1]).unwrap();
    let xor = s.b.bitwise_xor(uint, None, ux, uy).unwrap();
    s.store(out_u, xor);
    let x = s.load(s.float, x_in);
    let up = s.ext(s.float, GlslStd450Op::Ceil, &[x]);
    s.store(out_f, up);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    let mut inputs = Named(vec![("x", -1.5)], vec![("u.x", 0b1100), ("u.y", 0b1010)]);
    assert_output(&m, &mut inputs, "xor", &[0b0110]);
    assert_output(&m, &mut inputs, "ceil", &floats(&[-1.0]));
    // All bits set on both sides: none in the result. Ceil of a small fraction is 1.
    let mut inputs = Named(vec![("x", 0.25)], vec![("u.x", u32::MAX), ("u.y", u32::MAX)]);
    assert_output(&m, &mut inputs, "xor", &[0]);
    assert_output(&m, &mut inputs, "ceil", &floats(&[1.0]));
}

#[test]
fn step_reflect_and_refract() {
    let mut s = Frag::new();
    let i_in = s.input("I", s.vec3);
    let n_in = s.input("N", s.vec3);
    let k_in = s.input("k", s.vec2);
    let out_step = s.output("step", s.float);
    let out_reflect = s.output("reflect", s.vec3);
    let out_refract = s.output("refract", s.vec3);
    s.begin();
    let i = s.load(s.vec3, i_in);
    let n = s.load(s.vec3, n_in);
    let k = s.load(s.vec2, k_in);
    let edge = s.b.composite_extract(s.float, None, k, [0]).unwrap();
    let eta = s.b.composite_extract(s.float, None, k, [1]).unwrap();
    let x = s.b.composite_extract(s.float, None, i, [0]).unwrap();
    let step = s.ext(s.float, GlslStd450Op::Step, &[edge, x]);
    s.store(out_step, step);
    let reflect = s.ext(s.vec3, GlslStd450Op::Reflect, &[i, n]);
    s.store(out_reflect, reflect);
    let refract = s.ext(s.vec3, GlslStd450Op::Refract, &[i, n, eta]);
    s.store(out_refract, refract);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    let scene = |i: [f32; 3], edge: f32, eta: f32| {
        Named(vec![("I.x", i[0]), ("I.y", i[1]), ("I.z", i[2]), ("N.y", 1.0), ("k.x", edge), ("k.y", eta)], vec![])
    };
    // step: 0 below the edge, 1 at the edge and above.
    assert_output(&m, &mut scene([0.25, 0.0, 0.0], 0.5, 1.0), "step", &floats(&[0.0]));
    assert_output(&m, &mut scene([0.5, 0.0, 0.0], 0.5, 1.0), "step", &floats(&[1.0]));
    // A ray that goes down and right leaves a floor up and right.
    assert_output(&m, &mut scene([1.0, -1.0, 0.0], 0.0, 1.0), "reflect", &floats(&[1.0, 1.0, 0.0]));
    // Straight down through a surface: no bend, at any ratio.
    assert_output(&m, &mut scene([0.0, -1.0, 0.0], 0.0, 0.5), "refract", &floats(&[0.0, -1.0, 0.0]));
    // A shallow ray into a thinner medium does not pass: zero.
    assert_output(&m, &mut scene([0.8, -0.6, 0.0], 0.0, 2.0), "refract", &floats(&[0.0, 0.0, 0.0]));
}

#[test]
fn matrix_products_and_transpose() {
    let mut s = Frag::new();
    let mat2x3 = s.b.type_matrix(s.vec3, 2); // 2 columns, 3 rows
    let mat3x2 = s.b.type_matrix(s.vec2, 3); // 3 columns, 2 rows
    let mat3 = s.b.type_matrix(s.vec3, 3);
    let m_in = s.variable("M", mat2x3, StorageClass::Uniform);
    let n_in = s.variable("N", mat3x2, StorageClass::Uniform);
    let v_in = s.input("v", s.vec3);
    let k_in = s.input("k", s.float);
    let out_a = s.output("a", s.vec3);
    let out_b = s.output("b", s.vec2);
    s.begin();
    let big = s.load(mat2x3, m_in);
    let small = s.load(mat3x2, n_in);
    let v = s.load(s.vec3, v_in);
    let k = s.load(s.float, k_in);
    let product = s.b.matrix_times_matrix(mat3, None, big, small).unwrap();
    let scaled = s.b.matrix_times_scalar(mat3, None, product, k).unwrap();
    let a = s.b.matrix_times_vector(s.vec3, None, scaled, v).unwrap();
    s.store(out_a, a);
    let turned = s.b.transpose(mat3x2, None, big).unwrap();
    let b = s.b.matrix_times_vector(s.vec2, None, turned, v).unwrap();
    s.store(out_b, b);
    s.b.ret().unwrap();
    let m = s.module();
    assert_equal(&m);
    // M has the columns (1, 2, 3) and (4, 5, 6). N has the columns (1, 0), (0, 1), (1, 1).
    // M * N has the columns (1, 2, 3), (4, 5, 6), (5, 7, 9); its rows sum to 10, 14, 18.
    let floats_in = vec![
        ("M[0].x", 1.0), ("M[0].y", 2.0), ("M[0].z", 3.0), ("M[1].x", 4.0), ("M[1].y", 5.0), ("M[1].z", 6.0),
        ("N[0].x", 1.0), ("N[1].y", 1.0), ("N[2].x", 1.0), ("N[2].y", 1.0),
        ("v.x", 1.0), ("v.y", 1.0), ("v.z", 1.0), ("k", 2.0),
    ];
    let mut inputs = Named(floats_in, vec![]);
    assert_output(&m, &mut inputs, "a", &floats(&[20.0, 28.0, 36.0]));
    // The transpose has the columns (1, 4), (2, 5), (3, 6).
    assert_output(&m, &mut inputs, "b", &floats(&[6.0, 15.0]));
}

/// `size = textureSize(Base, level)`, with a constant level 0 or the uniform `level`.
fn size_module(arrayed: bool, constant_level: bool) -> Module {
    let mut s = Frag::new();
    let base = s.texture_of("Base", arrayed);
    let level_in = s.variable("level", s.sint, StorageClass::Uniform);
    let size_ty = s.b.type_vector(s.sint, if arrayed { 3 } else { 2 });
    let out = s.output("size", size_ty);
    let zero = s.i(0);
    s.begin();
    let image = s.load(base.image_ty, base.image);
    let level = if constant_level { zero } else { s.load(s.sint, level_in) };
    let size = s.b.image_query_size_lod(size_ty, None, image, level).unwrap();
    s.store(out, size);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn the_size_of_a_texture_is_a_named_integer_input() {
    let m = size_module(false, true);
    let t = translate(&m).unwrap();
    let names: Vec<Op> = t.outputs["size"].iter().map(|&n| t.graph.node(n).op.clone()).collect();
    assert_eq!(names, [Op::Leaf("size(Base).x".into()), Op::Leaf("size(Base).y".into())]);
    assert_eq!(t.graph.node(t.outputs["size"][0]).kind, Kind::I);
    assert_equal(&m);
}

#[test]
fn the_size_of_a_texture_array_has_the_layer_count_last() {
    let m = size_module(true, true);
    assert_equal(&m);
    let mut inputs = Named(vec![], vec![("size(Base).x", 64), ("size(Base).y", 32), ("size(Base).z", 6)]);
    assert_output(&m, &mut inputs, "size", &[64, 32, 6]);
}

/// No shader in scope asks for the size at another level than the constant 0.
#[test]
fn the_size_at_a_detail_level_that_is_not_the_constant_0_is_refused() {
    let m = size_module(false, false);
    assert!(matches!(translate(&m), Err(Error::Unsupported(why)) if why.contains("detail level")));
    // The interpreter has no such limit: each level halves the size, to at least 1.
    let size_at = |m: &Module, level: u32| {
        let values = vec![("size(Base).x", 64), ("size(Base).y", 32), ("size(Base).z", 6), ("level", level)];
        let mut flat = Vec::new();
        interpret(m, &mut Named(vec![], values)).unwrap().outputs["size"].flatten(&mut flat);
        flat
    };
    for (level, want) in [(0, [64, 32]), (2, [16, 8]), (5, [2, 1]), (9, [1, 1])] {
        assert_eq!(size_at(&m, level), want, "level {level}");
    }
    // The number of layers of a texture array does not change with the level.
    assert_eq!(size_at(&size_module(true, false), 2), [16, 8, 6]);
}

#[test]
fn a_texel_fetch_is_a_texture_read_with_integer_coordinates() {
    let mut s = Frag::new();
    let base = s.texture("Base");
    let ivec2 = s.b.type_vector(s.sint, 2);
    let texel_in = s.variable("texel", ivec2, StorageClass::Uniform);
    let level_in = s.variable("level", s.sint, StorageClass::Uniform);
    let out = s.output("color", s.vec4);
    s.begin();
    let image = s.load(base.image_ty, base.image);
    let texel = s.load(ivec2, texel_in);
    let level = s.load(s.sint, level_in);
    let color = s.b.image_fetch(s.vec4, None, image, texel, Some(ImageOperands::LOD), [Operand::IdRef(level)]).unwrap();
    s.store(out, color);
    s.b.ret().unwrap();
    let m = s.module();
    let t = translate(&m).unwrap();
    let read = ops(&t).into_iter().find_map(|o| if let Op::Tex(r) = o { Some(r) } else { None }).unwrap();
    // A fetch has no sampler.
    assert_eq!((read.image.as_str(), read.sampler.as_str(), read.coords), ("Base", "", 2));
    assert_eq!(format!("{:?}", read.mode), "Fetch");
    assert_equal(&m);
    // The texel position and the level reach the texture as numbers, not as bits.
    let mut inputs = Named(vec![], vec![("texel.x", 7), ("texel.y", 3), ("level", 2)]);
    assert_output(&m, &mut inputs, "color", &floats(&[7.0, 3.0, 2.0, 1.0]));
    assert_eq!(interpret(&m, &mut inputs).unwrap().outputs["color"], Value::Agg([7.0, 3.0, 2.0, 1.0].map(Value::F).to_vec()));
}

/// A texel fetch from a texture of integers, signed or not.
fn integer_fetch_module(signed: bool) -> Module {
    let mut s = Frag::new();
    let channel = if signed { s.sint } else { s.uint };
    let base = s.texture_with("Ids", channel, false);
    let ivec2 = s.b.type_vector(s.sint, 2);
    let texel_ty = s.b.type_vector(channel, 4);
    let texel_in = s.variable("texel", ivec2, StorageClass::Uniform);
    let out = s.output("ids", texel_ty);
    s.begin();
    let image = s.load(base.image_ty, base.image);
    let texel = s.load(ivec2, texel_in);
    let ids = s.b.image_fetch(texel_ty, None, image, texel, None, []).unwrap();
    s.store(out, ids);
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn a_texel_fetch_from_an_integer_texture_gives_integers() {
    // The test texture gives (x, y, level, 1). With no level operand, the level is 0.
    let m = integer_fetch_module(false);
    assert_equal(&m);
    let mut inputs = Named(vec![], vec![("texel.x", 7), ("texel.y", 3)]);
    assert_output(&m, &mut inputs, "ids", &[7, 3, 0, 1]);
    let t = translate(&m).unwrap();
    assert!(t.outputs["ids"].iter().all(|&n| t.graph.node(n).kind == Kind::I));
    let m = integer_fetch_module(true);
    assert_equal(&m);
    let mut inputs = Named(vec![], vec![("texel.x", -7i32 as u32), ("texel.y", 3)]);
    assert_output(&m, &mut inputs, "ids", &[-7i32 as u32, 3, 0, 1]);
}

/// `x = uv.x / uv.y; color = (x != 1 ordered ? 1 : 2, x != 1 unordered ? 1 : 2)`
#[test]
fn ordered_not_equal_is_false_and_unordered_not_equal_is_true_for_a_nan() {
    let mut s = Frag::new();
    let uv = s.input("uv", s.vec2);
    let out = s.output("color", s.vec2);
    let (one, two) = (s.f(1.0), s.f(2.0));
    s.begin();
    let both = s.load(s.vec2, uv);
    let a = s.b.composite_extract(s.float, None, both, [0]).unwrap();
    let b = s.b.composite_extract(s.float, None, both, [1]).unwrap();
    let x = s.b.f_div(s.float, None, a, b).unwrap();
    let ordered = s.b.f_ord_not_equal(s.boolean, None, x, one).unwrap();
    let unordered = s.b.f_unord_not_equal(s.boolean, None, x, one).unwrap();
    let first = s.b.select(s.float, None, ordered, one, two).unwrap();
    let second = s.b.select(s.float, None, unordered, one, two).unwrap();
    let color = s.b.composite_construct(s.vec2, None, [first, second]).unwrap();
    s.store(out, color);
    s.b.ret().unwrap();
    let m = s.module();
    // 0 / 0 is not a number: not "ordered", so only the unordered form is true.
    assert_output(&m, &mut Named::default(), "color", &floats(&[2.0, 1.0]));
    assert_output(&m, &mut Named(vec![("uv.x", 3.0), ("uv.y", 1.0)], vec![]), "color", &floats(&[1.0, 1.0]));
    assert_output(&m, &mut Named(vec![("uv.x", 1.0), ("uv.y", 1.0)], vec![]), "color", &floats(&[2.0, 2.0]));
    assert_equal(&m);
}

#[test]
fn the_test_texture_gives_a_texel_at_a_coordinate_that_is_not_a_number() {
    // A texture holds finite values, wherever it is read.
    let read = TexRead { image: "Base".into(), sampler: "BaseSampler".into(), mode: starbreaker_shadergraph::graph::TexMode::Lod, coords: 2 };
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for seed in 0..8 {
            let texel = RandomInputs { seed }.texture(&read, &[0.25, bad], Some(bad));
            assert!(texel.iter().all(|c| c.is_finite()), "{texel:?} at {bad}");
        }
    }
    // `color = tex(0, 0 / 0).w * 0`: the graph folds the product to 0, and
    // the interpreter must not make "not a number" from the texel.
    let mut s = Frag::new();
    let base = s.texture("Base");
    let out = s.output("color", s.float);
    let zero = s.f(0.0);
    s.begin();
    let nan = s.b.f_div(s.float, None, zero, zero).unwrap();
    let at = s.b.composite_construct(s.vec2, None, [zero, nan]).unwrap();
    let si = s.sampled(&base);
    let texel = s.b.image_sample_implicit_lod(s.vec4, None, si, at, None, []).unwrap();
    let w = s.b.composite_extract(s.float, None, texel, [3]).unwrap();
    let nothing = s.b.f_mul(s.float, None, w, zero).unwrap();
    s.store(out, nothing);
    s.b.ret().unwrap();
    assert_equal(&s.module());
}
