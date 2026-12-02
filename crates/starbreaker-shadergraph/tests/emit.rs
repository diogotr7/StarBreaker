//! The scalar graph of a variant as a contract file.
//!
//! Each test makes a small scalar graph by hand, writes the contract graph
//! and computes both with the same inputs. The contract graph is computed by
//! a small evaluator in this file, with the rule of each Blender node.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::MeshSource;
use starbreaker_shadergraph::emit::{Channel, Emit, TextureInput, emit};
use starbreaker_shadergraph::graph::{Deriv, Graph, Inputs, Kind, NodeId, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::tidy::Surface;
use starbreaker_shadergraph::tidy::surface::{Targets, decode, lighting_models};
use starbreaker_shadergraph::variant::{Binding, Live, LiveClass, Unpack, Variant, specialize};
use starbreaker_shadergraph::{
    Encoding, Error, GraphInput, InputClass, LightingType, MeshAttribute, OpKind, PalettePart, Ref, ShaderGraph,
    ValueType, validate,
};

/// Float leaves `p.<name>` are parameters, `p.<name>.<x|y|z>` components of a
/// vector parameter, `pal.gloss` a palette entry. All have the value 0.5
/// times their position in the alphabet, so no value is 0.
struct Params;

fn value_of(leaf: &str) -> f32 {
    0.25 + leaf.bytes().map(|b| b as f32).sum::<f32>() % 7.0 * 0.125
}

impl Binding for Params {
    fn external(&self, leaf: &str) -> bool {
        !(leaf.starts_with("p.") || leaf.starts_with("pal."))
    }

    fn value(&self, _: Kind, leaf: &str) -> Option<u32> {
        (!leaf.starts_with("pal.")).then(|| value_of(leaf).to_bits())
    }

    fn live(&self, leaf: &str, _: Option<(u32, u32)>, _: Unpack) -> Result<Live, String> {
        if leaf == "pal.gloss" {
            let class = LiveClass::Palette { entry: 2, part: PalettePart::Gloss };
            return Ok(Live { name: "Palette Entry 2 Gloss".into(), component: None, class, foldable: false });
        }
        let name = leaf.strip_prefix("p.").unwrap();
        let (name, component) = match name.rsplit_once('.') {
            Some((base, c)) => (base, Some("xyz".find(c).unwrap() as u8)),
            None => (name, None),
        };
        Ok(Live { name: name.to_owned(), component, class: LiveClass::Parameter, foldable: true })
    }

    fn constant_texture(&self, _: &str) -> Option<[f32; 4]> {
        None
    }
}

fn mesh() -> BTreeMap<String, MeshSource> {
    let attribute = |attribute, component| MeshSource::Attribute { attribute, component };
    BTreeMap::from([
        ("in.uv.x".to_owned(), attribute(MeshAttribute::Uv, 0)),
        ("in.uv.y".to_owned(), attribute(MeshAttribute::Uv, 1)),
        ("in.col.w".to_owned(), attribute(MeshAttribute::ColorAlpha, 0)),
    ])
}

/// A surface whose albedo is the three roots (the last one repeats) and
/// whose other values are constants.
fn surface_of(g: &mut Graph, roots: &[NodeId]) -> Surface {
    let pick = |i: usize| roots[i.min(roots.len() - 1)];
    let (zero, one) = (g.float(0.0), g.float(1.0));
    Surface {
        albedo: Some([pick(0), pick(1), pick(2)]),
        normal: Some([zero, zero, one]),
        smoothness: Some(one),
        reflectance: Some([zero, zero, zero]),
        discard: Some(g.boolean(false)),
        ..Surface::default()
    }
}

struct Case {
    variant: Variant,
    surface: Surface,
    textures: BTreeMap<String, TextureInput>,
}

impl Case {
    /// `roots` become the albedo of the surface.
    fn new(g: &Graph, roots: &[NodeId]) -> Self {
        let mut variant = specialize(g, roots, &Params).unwrap();
        let roots = variant.roots.clone();
        let surface = surface_of(&mut variant.graph, &roots);
        Case { variant, surface, textures: BTreeMap::new() }
    }

    fn emit(&self) -> Result<ShaderGraph, Error> {
        emit(&Emit {
            family: "Demo",
            variant_key: "0123456789abcdef",
            spirv_hash: "feed",
            variant: &self.variant,
            surface: &self.surface,
            mesh: &mesh(),
            textures: &self.textures,
            view_prefixes: &["VIEW.".to_owned()],
            lighting_type: LightingType::Standard,
        })
    }
}

// ---- a small evaluator of the contract graph -------------------------------

#[derive(Clone, Copy, Debug)]
enum Val {
    F(f64),
    V([f64; 3]),
}

impl Val {
    fn f(self) -> f64 {
        match self {
            Val::F(x) => x,
            Val::V(_) => panic!("a vector where a float is necessary"),
        }
    }

    fn v(self) -> [f64; 3] {
        match self {
            Val::F(x) => [x; 3],
            Val::V(v) => v,
        }
    }
}

/// The texture of the tests: channels are simple functions of the coordinate.
fn texel(name: &str, u: f64, v: f64) -> ([f64; 3], f64) {
    let k = name.len() as f64;
    ([u * 0.5 + 0.125 * k, v * 0.25, u * v], 0.75 - 0.5 * u)
}

struct Eval<'a> {
    graph: &'a ShaderGraph,
    inputs: BTreeMap<String, Val>,
    ops: BTreeMap<&'a str, (Option<Val>, BTreeMap<&'static str, Val>)>,
}

impl<'a> Eval<'a> {
    fn value(&self, r: &Ref) -> Val {
        match r {
            Ref::Float(x) => Val::F(*x),
            Ref::Vector(v) => Val::V(*v),
            Ref::Input { input } => *self.inputs.get(input).unwrap_or_else(|| panic!("no value for the input {input}")),
            Ref::Op { op, output: None } => self.ops[op.as_str()].0.unwrap(),
            Ref::Op { op, output: Some(name) } => self.ops[op.as_str()].1[name.as_str()],
            Ref::Socket { .. } => panic!("a socket at the top level"),
        }
    }

    fn run(graph: &'a ShaderGraph, inputs: BTreeMap<String, Val>) -> Self {
        let mut e = Eval { graph, inputs, ops: BTreeMap::new() };
        for op in &graph.ops {
            let a: Vec<Val> = op.args.iter().map(|r| e.value(r)).collect();
            let f = |i: usize| a[i].f();
            let mut named = BTreeMap::new();
            let one = match op.op {
                OpKind::Add => Val::F(f(0) + f(1)),
                OpKind::Sub => Val::F(f(0) - f(1)),
                OpKind::Mul => Val::F(f(0) * f(1)),
                OpKind::Div => Val::F(if f(1) == 0.0 { 0.0 } else { f(0) / f(1) }),
                OpKind::Min => Val::F(f(0).min(f(1))),
                OpKind::Max => Val::F(f(0).max(f(1))),
                OpKind::Pow => Val::F(f(0).powf(f(1))),
                OpKind::Lt => Val::F((f(0) < f(1)) as u8 as f64),
                OpKind::Gt => Val::F((f(0) > f(1)) as u8 as f64),
                OpKind::Sqrt => Val::F(f(0).max(0.0).sqrt()),
                OpKind::Abs => Val::F(f(0).abs()),
                OpKind::Floor => Val::F(f(0).floor()),
                OpKind::Fract => Val::F(f(0) - f(0).floor()),
                OpKind::Sin => Val::F(f(0).sin()),
                OpKind::Cos => Val::F(f(0).cos()),
                OpKind::Sign => Val::F(if f(0) > 0.0 { 1.0 } else if f(0) < 0.0 { -1.0 } else { 0.0 }),
                OpKind::Compare => Val::F(((f(0) - f(1)).abs() <= f(2).max(1e-5)) as u8 as f64),
                OpKind::Madd => Val::F(f(0) * f(1) + f(2)),
                OpKind::Clamp => Val::F(f(0).max(f(1)).min(f(2))),
                OpKind::Mix => Val::F(f(0) * (1.0 - f(2)) + f(1) * f(2)),
                OpKind::Smoothstep => {
                    let t = ((f(2) - f(0)) / (f(1) - f(0))).clamp(0.0, 1.0);
                    Val::F(t * t * (3.0 - 2.0 * t))
                }
                OpKind::Combine => Val::V([f(0), f(1), f(2)]),
                OpKind::Separate => {
                    let v = a[0].v();
                    named.extend([("x", Val::F(v[0])), ("y", Val::F(v[1])), ("z", Val::F(v[2]))]);
                    Val::F(f64::NAN)
                }
                OpKind::Sample => {
                    let uv = a[0].v();
                    let (color, alpha) = texel(op.texture.as_deref().unwrap(), uv[0], uv[1]);
                    named.extend([("color", Val::V(color)), ("alpha", Val::F(alpha))]);
                    Val::F(f64::NAN)
                }
                other => panic!("the flat writer does not use {other:?}"),
            };
            e.ops.insert(op.id.as_str(), (Some(one), named));
        }
        e
    }

    fn albedo(&self) -> [f64; 3] {
        self.value(self.graph.outputs.albedo.as_ref().unwrap()).v()
    }
}

/// Values for the scalar graph: the same numbers as the contract inputs.
struct ScalarInputs<'a>(&'a BTreeMap<String, f32>);

impl Inputs for ScalarInputs<'_> {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        self.0.get(name).unwrap_or_else(|| panic!("no value for the leaf {name}")).to_bits()
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], _: Option<f32>) -> [f32; 4] {
        let (c, a) = texel(&read.image, coords[0] as f64, coords[1] as f64);
        // What the shader's sampler returns. For `GlossMap` that is one
        // channel, and the exported image has it in its alpha.
        if read.image == "GlossMap" {
            return [a as f32, 0.0, 0.0, 0.0];
        }
        [c[0] as f32, c[1] as f32, c[2] as f32, a as f32]
    }
}

/// Compute the albedo roots with the scalar graph and with the contract
/// graph, and compare. `leaves`: values of the leaves that are not live.
fn assert_same(case: &Case, graph: &ShaderGraph, leaves: &[(&str, f32)], inputs: &[(&str, Val)]) {
    let mut scalar: BTreeMap<String, f32> = leaves.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
    let mut contract: BTreeMap<String, Val> = inputs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
    for (leaf, l) in &case.variant.live {
        let v = l.value.unwrap_or(0.375);
        scalar.insert(leaf.clone(), v);
        let slot = contract.entry(l.live.name.clone());
        match l.live.component {
            None => drop(slot.or_insert(Val::F(v as f64))),
            Some(c) => match slot.or_insert(Val::V([0.0; 3])) {
                Val::V(vector) => vector[c as usize] = v as f64,
                Val::F(_) => panic!("a float and a vector with one name"),
            },
        }
    }
    let want = case.variant.graph.evaluate(&case.surface.albedo.unwrap(), &mut ScalarInputs(&scalar));
    let got = Eval::run(graph, contract).albedo();
    for (w, g) in want.iter().zip(got) {
        let w = f32::from_bits(*w) as f64;
        assert!((w - g).abs() <= 1e-5 * w.abs().max(1.0), "scalar {w} contract {g}");
    }
}

fn input<'a>(graph: &'a ShaderGraph, name: &str) -> &'a GraphInput {
    graph.inputs.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no input {name}"))
}

#[test]
fn arithmetic_gives_the_same_numbers_and_the_file_is_valid() {
    let mut g = Graph::new();
    let (a, b, c) = (g.leaf(Kind::F, "p.a"), g.leaf(Kind::F, "p.b"), g.leaf(Kind::F, "p.c"));
    let two = g.float(2.0);
    let sum = g.op(ScalarOp::Add, &[a, b]);
    let neg = g.op(ScalarOp::Neg, &[sum]);
    let fma = g.op(ScalarOp::Fma, &[neg, c, two]);
    let root = g.op(ScalarOp::Sqrt, &[b]);
    let pow = g.op(ScalarOp::Pow, &[a, root]);
    let exp2 = g.op(ScalarOp::Exp2, &[c]);
    let mixed = g.op(ScalarOp::Mix, &[pow, exp2, b]);
    let clamped = g.op(ScalarOp::Clamp, &[fma, a, two]);
    let smooth = g.op(ScalarOp::SmoothStep, &[a, two, c]);
    let fract = g.op(ScalarOp::Fract, &[fma]);
    let floor = g.op(ScalarOp::Floor, &[fma]);
    let div = g.op(ScalarOp::Div, &[fract, smooth]);
    let third = g.op(ScalarOp::Sub, &[div, floor]);
    let case = Case::new(&g, &[mixed, clamped, third]);
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();
    assert_eq!((graph.family.as_str(), graph.variant_key.as_str()), ("Demo", "0123456789abcdef"));
    assert_eq!(graph.source.spirv_hash, "feed");
    assert!(graph.regions.is_empty());
    assert_same(&case, &graph, &[], &[]);
}

#[test]
fn conditions_are_floats_and_a_select_is_a_mix() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::F, "p.a"), g.leaf(Kind::F, "p.b"));
    let front = g.leaf(Kind::B, "builtin.17");
    let lt = g.op(ScalarOp::FLt, &[a, b]);
    let ge = g.op(ScalarOp::FGe, &[a, b]);
    let le = g.op(ScalarOp::FLe, &[a, a]);
    let ne = g.op(ScalarOp::FNe, &[a, b]);
    let both = g.op(ScalarOp::LAnd, &[lt, front]);
    let either = g.op(ScalarOp::LOr, &[ge, front]);
    let not = g.op(ScalarOp::LNot, &[either]);
    let both = g.op(ScalarOp::LAnd, &[both, le]);
    let first = g.select(both, a, b);
    let second = g.select(not, a, b);
    let third = g.select(ne, b, a);
    let case = Case::new(&g, &[first, second, third]);
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();
    let facing = input(&graph, "front_facing");
    assert_eq!((facing.class, facing.attribute), (InputClass::MeshAttribute, Some(MeshAttribute::FrontFacing)));
    for front in [0.0, 1.0] {
        assert_same(&case, &graph, &[("builtin.17", front)], &[("front_facing", Val::F(front as f64))]);
    }
}

#[test]
fn inputs_have_the_class_and_the_type_of_their_source() {
    let mut g = Graph::new();
    let (x, z) = (g.leaf(Kind::F, "p.tint.x"), g.leaf(Kind::F, "p.tint.z"));
    let gloss = g.leaf(Kind::F, "pal.gloss");
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let alpha = g.leaf(Kind::F, "in.col.w");
    let sun = g.leaf(Kind::F, "VIEW.sun.y");
    let a = g.op(ScalarOp::Mul, &[x, u]);
    let b = g.op(ScalarOp::Mul, &[z, v]);
    let c = g.op(ScalarOp::Mul, &[gloss, alpha]);
    let c = g.op(ScalarOp::Add, &[c, sun]);
    let case = Case::new(&g, &[a, b, c]);
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();

    let tint = input(&graph, "tint");
    assert_eq!((tint.class, tint.value_type), (InputClass::Parameter, Some(ValueType::Vector)));
    let gloss = input(&graph, "Palette Entry 2 Gloss");
    assert_eq!((gloss.class, gloss.entry, gloss.part), (InputClass::PaletteEntry, Some(2), Some(PalettePart::Gloss)));
    assert_eq!(gloss.value_type, Some(ValueType::Float));
    let uv = input(&graph, "uv");
    assert_eq!((uv.class, uv.attribute), (InputClass::MeshAttribute, Some(MeshAttribute::Uv)));
    assert_eq!(input(&graph, "color_alpha").value_type, Some(ValueType::Float));
    let sun = input(&graph, "VIEW.sun");
    assert_eq!((sun.class, sun.value_type), (InputClass::View, Some(ValueType::Vector)));

    assert_same(
        &case,
        &graph,
        &[("in.uv.x", 0.5), ("in.uv.y", 0.25), ("in.col.w", 0.75), ("VIEW.sun.y", -0.5)],
        &[("uv", Val::V([0.5, 0.25, 0.0])), ("color_alpha", Val::F(0.75)), ("VIEW.sun", Val::V([9.0, -0.5, 9.0]))],
    );
}

fn read(image: &str, sampler: &str, coords: u8) -> TexRead {
    TexRead { image: image.into(), sampler: sampler.into(), mode: TexMode::Auto, coords }
}

fn texture(name: &str, channels: [Channel; 4]) -> TextureInput {
    TextureInput {
        name: name.to_owned(),
        class: InputClass::Texture,
        encoding: Encoding::Linear,
        channels,
        clamp: None,
        volume: None,
    }
}

#[test]
fn a_texture_read_is_a_sample_and_its_channels_follow_the_layout_of_the_file() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let scale = g.leaf(Kind::F, "p.a");
    let (su, sv) = (g.op(ScalarOp::Mul, &[u, scale]), g.op(ScalarOp::Mul, &[v, scale]));
    let normal = g.tex(read("Normal", "wrap", 2), &[su, sv], None);
    let gloss = g.tex(read("GlossMap", "wrap", 2), &[su, sv], None);
    let (nx, ny) = (g.tex_channel(normal, 0), g.tex_channel(normal, 1));
    let smooth = g.tex_channel(gloss, 0);
    let mut case = Case::new(&g, &[nx, ny, smooth]);
    let color = [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha];
    let mut normal = texture("Normal", color);
    normal.encoding = Encoding::Signed;
    case.textures.insert("Normal".into(), normal);
    // The shader's one channel is the alpha of the file.
    let attached = [Channel::Alpha, Channel::Constant(0.0), Channel::Constant(0.0), Channel::Constant(0.0)];
    case.textures.insert("GlossMap".into(), texture("GlossMap", attached));
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();
    let normal = input(&graph, "Normal");
    assert_eq!((normal.class, normal.encoding), (InputClass::Texture, Some(Encoding::Signed)));
    assert_eq!(graph.ops.iter().filter(|op| op.op == OpKind::Sample).count(), 2);
    assert_same(&case, &graph, &[("in.uv.x", 0.5), ("in.uv.y", 0.25)], &[("uv", Val::V([0.5, 0.25, 0.0]))]);
}

#[test]
fn a_clamp_sampler_keeps_the_coordinate_inside_the_image() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let lut = g.tex(read("Lut", "clamp", 2), &[u, v], None);
    let r = g.tex_channel(lut, 0);
    let mut case = Case::new(&g, &[r]);
    let mut lut = texture("Lut", [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]);
    lut.class = InputClass::EngineTexture;
    lut.clamp = Some([0.125, 0.25]);
    case.textures.insert("Lut".into(), lut);
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();
    assert_eq!(input(&graph, "Lut").class, InputClass::EngineTexture);
    // u = 1.5 is read at 1 - 0.125; the test texture gives 0.5 u + 0.375 there.
    let got = Eval::run(&graph, BTreeMap::from([("uv".to_owned(), Val::V([1.5, 0.5, 0.0]))])).albedo();
    assert!((got[0] - (0.875 * 0.5 + 0.375)).abs() < 1e-9, "{got:?}");
}

#[test]
fn a_volume_texture_is_two_reads_of_an_atlas_and_a_mix() {
    let mut g = Graph::new();
    let (u, v, w) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"), g.leaf(Kind::F, "p.a"));
    let lut = g.tex(read("Hue", "clamp", 3), &[u, v, w], None);
    let r = g.tex_channel(lut, 0);
    let mut case = Case::new(&g, &[r]);
    let mut hue = texture("Hue", [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]);
    hue.class = InputClass::EngineTexture;
    hue.volume = Some([8, 8, 4]);
    case.textures.insert("Hue".into(), hue);
    let graph = case.emit().unwrap();
    validate(&graph).unwrap();
    assert_eq!(graph.ops.iter().filter(|op| op.op == OpKind::Sample).count(), 2);

    // The atlas has the 4 slices side by side. With u = 0.5 and w from `p.a`:
    // slice position z = w * 4 - 0.5, between slice floor(z) and the next.
    let w = case.variant.live["live:a"].value.unwrap() as f64;
    let z = (w * 4.0 - 0.5).clamp(0.0, 3.0);
    let (z0, f) = (z.floor(), z - z.floor());
    let z1 = (z0 + 1.0).min(3.0);
    let red = |slice: f64| texel("Hue", (slice + 0.5) / 4.0, 0.25).0[0];
    let want = red(z0) * (1.0 - f) + red(z1) * f;
    let inputs = BTreeMap::from([("uv".to_owned(), Val::V([0.5, 0.25, 0.0])), ("a".to_owned(), Val::F(w))]);
    let got = Eval::run(&graph, inputs).albedo();
    assert!((got[0] - want).abs() < 1e-9, "{got:?} {want}");
}

#[test]
fn what_blender_has_no_node_for_is_refused_with_the_reason() {
    let refusal = |g: &Graph, root: NodeId| Case::new(g, &[root]).emit().unwrap_err();
    let mut g = Graph::new();
    let a = g.leaf(Kind::F, "p.a");

    let stray = g.leaf(Kind::F, "in.unknown.x");
    let root = g.op(ScalarOp::Mul, &[a, stray]);
    assert_eq!(refusal(&g, root), Error::Unsupported("pixel input without a binding: in.unknown.x".into()));

    let slope = g.deriv(Deriv::Dx, a);
    assert_eq!(
        refusal(&g, slope),
        Error::Unsupported("screen derivative that is not for a texture read".into())
    );

    let log = g.op(ScalarOp::Log2, &[a]);
    assert_eq!(refusal(&g, log), Error::Unsupported("operation with no node: Log2".into()));

    let int = g.op(ScalarOp::F2U, &[a]);
    let back = g.op(ScalarOp::U2F, &[int]);
    assert_eq!(refusal(&g, back), Error::Unsupported("integer operation on a live value: F2U".into()));

    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let tex = g.tex(read("Unbound", "wrap", 2), &[u, v], None);
    let r = g.tex_channel(tex, 0);
    assert_eq!(refusal(&g, r), Error::Unsupported("texture without a file: Unbound".into()));

    // One texel with no filter: the contract has no such read.
    let fetch = TexRead { mode: TexMode::Fetch, ..read("Unbound", "", 2) };
    let tex = g.tex(fetch, &[u, v], None);
    let r = g.tex_channel(tex, 0);
    assert_eq!(refusal(&g, r), Error::Unsupported("texture Unbound is read by a texel fetch".into()));

    // A float operation that the contract has no operation for has its own name.
    let rem = g.op(ScalarOp::FRem, &[u, v]);
    assert_eq!(refusal(&g, rem), Error::Unsupported("operation with no node: FRem".into()));
}

#[test]
fn the_surface_is_decoded_from_the_three_targets() {
    // Encode a known surface the way a G-buffer shader does, as constants.
    let albedo = [0.25f32, 0.5, 1.0];
    let normal = [0.0f32, 0.6, 0.8];
    let (smoothness, reflect) = (0.75f32, [0.04f32, 0.09, 0.16]);
    let root: Vec<f32> = reflect.iter().map(|c| c.sqrt()).collect();
    let y = 0.299 * root[0] + 0.587 * root[1] + 0.114 * root[2];
    let cb = -0.1687 * root[0] - 0.3312 * root[1] + 0.5 * root[2];
    let cr = 0.5 * root[0] - 0.4186 * root[1] - 0.0813 * root[2];
    let mid = 127.0 / 255.0;
    let model = 3.0 / 255.0;
    let targets = [
        normal[0] * 0.5 + 0.5, normal[1] * 0.5 + 0.5, normal[2] * 0.5 + 0.5, model,
        albedo[0].sqrt(), albedo[1].sqrt(), albedo[2].sqrt(), 0.0,
        smoothness, y, cb * mid + mid, cr * mid + mid,
    ];
    let mut g = Graph::new();
    let mut roots: Vec<NodeId> = targets.iter().map(|v| g.float(*v)).collect();
    roots.push(g.boolean(false));
    let targets = Targets::from_roots(&roots).unwrap();
    let s = decode(&mut g, &targets);
    let value = |n: NodeId| f32::from_bits(g.const_bits(n).expect("a constant"));
    let near = |got: [NodeId; 3], want: [f32; 3]| {
        for (n, w) in got.iter().zip(want) {
            assert!((value(*n) - w).abs() < 2e-3, "{} {w}", value(*n));
        }
    };
    near(s.albedo.unwrap(), albedo);
    near(s.normal.unwrap(), normal);
    near(s.reflectance.unwrap(), reflect);
    assert_eq!(value(s.smoothness.unwrap()), smoothness);
    assert_eq!(lighting_models(&g, targets.normal[3]), Some(vec![3]));
    assert_eq!(g.const_bits(s.discard.unwrap()), Some(0));
    // A G-buffer shader has 13 roots.
    assert!(Targets::from_roots(&roots[..12]).is_err());
}

/// A shader can select the lighting model for each pixel: all the numbers
/// that the selection can give are the result.
#[test]
fn the_lighting_model_can_be_a_selection_between_constants() {
    let mut g = Graph::new();
    let x = g.leaf(Kind::F, "p.a");
    let quarter = g.float(0.25);
    let shiny = g.op(ScalarOp::FGt, &[x, quarter]);
    // Model 3 with geometry type 1 in the bits above it, or model 0.
    let (metal, plain) = (g.float((3 + 16) as f32 / 255.0), g.float(0.0));
    let model = g.select(shiny, metal, plain);
    let zero = g.float(0.0);
    let mut roots = vec![zero; 13];
    roots[3] = model;
    roots[12] = g.boolean(false);
    assert_eq!(lighting_models(&g, Targets::from_roots(&roots).unwrap().normal[3]), Some(vec![0, 3]));

    // A number that is computed is not known.
    roots[3] = g.op(ScalarOp::Mul, &[x, quarter]);
    assert_eq!(lighting_models(&g, Targets::from_roots(&roots).unwrap().normal[3]), None);
}
