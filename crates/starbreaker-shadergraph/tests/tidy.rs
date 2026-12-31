//! Tidy pass: scalar graphs that the test builds itself become contract
//! files. Each test checks the shape of the file (which operations, which
//! regions) and that the file computes the numbers of the scalar graph.
//! All names are synthetic.

use std::collections::HashMap;

use starbreaker_shadergraph::graph::{Deriv, Graph, Kind, NodeId, Op, ScalarOp as S, TexMode, TexRead};
use starbreaker_shadergraph::tidy::check::{Report, check};
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::tidy::surface::{Form, Targets, blended, decode, lighting_models, standard, unlit};
use starbreaker_shadergraph::tidy::{Bindings, LeafBinding, Meta, Surface, TextureBinding, tidy};
use starbreaker_shadergraph::{
    Encoding, Error, GraphInput, InputClass, LightingType, MeshAttribute, OpKind, Ref, ShaderGraph, Source, ValueType, validate,
};

fn input(name: &str, class: InputClass) -> GraphInput {
    GraphInput { name: name.into(), class, value_type: None, encoding: None, attribute: None, entry: None, part: None, default: None }
}

/// The inputs of every test graph, and the leaf names that read them.
fn bindings() -> Bindings {
    let mut b = Bindings::default();
    let mut value = |name: &str, class, value_type, attribute: Option<MeshAttribute>, leaves: &[&str]| {
        b.inputs.push(GraphInput { value_type: Some(value_type), attribute, ..input(name, class) });
        for (c, leaf) in leaves.iter().enumerate() {
            let component = (value_type == ValueType::Vector).then_some(c as u8);
            b.leaves.insert((*leaf).into(), LeafBinding { input: name.into(), component });
        }
    };
    use InputClass::{MeshAttribute as Mesh, PackedField, Parameter};
    value("Test UV", Mesh, ValueType::Vector, Some(MeshAttribute::Uv), &["uv.x", "uv.y"]);
    value("Test Normal", Mesh, ValueType::Vector, Some(MeshAttribute::Normal), &["nrm.x", "nrm.y", "nrm.z"]);
    value("Test Front", Mesh, ValueType::Float, Some(MeshAttribute::FrontFacing), &["front"]);
    value("Test Tint", Parameter, ValueType::Vector, None, &["tint.x", "tint.y", "tint.z"]);
    value("Test Shine", Parameter, ValueType::Vector, None, &["shine.x", "shine.y", "shine.z"]);
    value("Test Amount", Parameter, ValueType::Float, None, &["amount"]);
    value("Test Wear", PackedField, ValueType::Float, None, &["wear"]);
    let mut texture = |image: &str, name: &str, class, layer: Option<&str>| {
        b.inputs.push(GraphInput { encoding: Some(Encoding::Linear), ..input(name, class) });
        b.textures.insert(image.into(), TextureBinding { unorm: false, input: name.into(), layer: layer.map(Into::into) });
    };
    texture("base_map", "Test Base Map", InputClass::Texture, Some("Base"));
    texture("height_map", "Test Height Map", InputClass::Texture, Some("Base"));
    texture("detail_map", "Test Detail Map", InputClass::Texture, Some("Detail"));
    texture("table", "Test Table", InputClass::EngineTexture, None);
    b
}

fn meta() -> Meta {
    Meta {
        source: Source { spirv_hash: "synthetic-0000".into(), translator_version: "synthetic".into() },
        family: "Synthetic".into(),
        variant_key: "test".into(),
        lighting_type: LightingType::Standard,
    }
}

fn floats<const N: usize>(g: &mut Graph, names: [&str; N]) -> [NodeId; N] {
    names.map(|n| g.leaf(Kind::F, n))
}

fn read(g: &mut Graph, image: &str, u: NodeId, v: NodeId) -> [NodeId; 4] {
    let tex = g.tex(TexRead { image: image.into(), sampler: "sampler".into(), mode: TexMode::Auto, coords: 2 }, &[u, v], None);
    [0, 1, 2, 3].map(|c| g.tex_channel(tex, c))
}

fn rgb(v: [NodeId; 4]) -> [NodeId; 3] {
    [v[0], v[1], v[2]]
}

fn each(g: &mut Graph, op: S, a: [NodeId; 3], b: [NodeId; 3]) -> [NodeId; 3] {
    [0, 1, 2].map(|i| g.op(op, &[a[i], b[i]]))
}

fn dot(g: &mut Graph, a: [NodeId; 3], b: [NodeId; 3]) -> NodeId {
    let p = each(g, S::Mul, a, b);
    let sum = g.op(S::Add, &[p[0], p[1]]);
    g.op(S::Add, &[sum, p[2]])
}

/// The tidy graph of `surface`. It must be valid and equal to the scalar graph.
fn run(g: &Graph, surface: &Surface) -> (ShaderGraph, Report) {
    let b = bindings();
    let out = tidy(g, surface, &b, &meta()).expect("the tidy pass refused the graph");
    validate(&out).expect("the tidy graph is not valid");
    let report = check(g, surface, &b, &out, 40, 1e-4).expect("the evaluator refused the graph");
    assert!(report.equal(), "the tidy graph differs: {report:?}");
    (out, report)
}

/// How many times each operation is in the file (regions and top level).
fn census(graph: &ShaderGraph) -> HashMap<OpKind, usize> {
    let mut count = HashMap::new();
    for op in graph.regions.iter().flat_map(|r| &r.ops).chain(&graph.ops) {
        *count.entry(op.op).or_insert(0) += 1;
    }
    count
}

fn n(count: &HashMap<OpKind, usize>, kind: OpKind) -> usize {
    count.get(&kind).copied().unwrap_or(0)
}

#[test]
fn three_equal_scalar_operations_become_one_vector_operation() {
    let mut g = Graph::new();
    let [u, v] = floats(&mut g, ["uv.x", "uv.y"]);
    let colour = rgb(read(&mut g, "base_map", u, v));
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let albedo = each(&mut g, S::Mul, colour, tint);
    let (out, _) = run(&g, &Surface { albedo: Some(albedo), ..Surface::default() });
    let count = census(&out);
    assert_eq!(n(&count, OpKind::Vmul), 1);
    assert_eq!(n(&count, OpKind::Mul) + n(&count, OpKind::Combine) + n(&count, OpKind::Separate), 0, "{out:#?}");
}

#[test]
fn a_sum_of_three_products_is_a_dot_product() {
    let mut g = Graph::new();
    let normal = floats(&mut g, ["nrm.x", "nrm.y", "nrm.z"]);
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let smoothness = dot(&mut g, normal, tint);
    let (out, report) = run(&g, &Surface { smoothness: Some(smoothness), ..Surface::default() });
    assert_eq!(census(&out), HashMap::from([(OpKind::Dot, 1), (OpKind::Call, 1)]));
    assert_eq!((report.scalar_nodes, report.tidy_nodes), (11, 1));
}

#[test]
fn a_vector_divided_by_its_length_is_normalize() {
    let mut g = Graph::new();
    let normal = floats(&mut g, ["nrm.x", "nrm.y", "nrm.z"]);
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let v = each(&mut g, S::Add, normal, tint);
    let square = dot(&mut g, v, v);
    let (one, root) = (g.float(1.0), g.op(S::Sqrt, &[square]));
    let inverse = g.op(S::Div, &[one, root]);
    let unit = v.map(|x| g.op(S::Mul, &[x, inverse]));
    let (out, _) = run(&g, &Surface { normal: Some(unit), ..Surface::default() });
    assert_eq!(census(&out), HashMap::from([(OpKind::Vadd, 1), (OpKind::Normalize, 1), (OpKind::Call, 1)]));
}

#[test]
fn a_chain_of_constant_multiply_and_add_is_one_madd() {
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let (two, one, three, half) = (g.float(2.0), g.float(1.0), g.float(3.0), g.float(0.5));
    let a = g.op(S::Mul, &[amount, two]);
    let b = g.op(S::Add, &[a, one]);
    let c = g.op(S::Mul, &[b, three]);
    let d = g.op(S::Sub, &[c, half]);
    let (out, _) = run(&g, &Surface { smoothness: Some(d), ..Surface::default() });
    // An add rounds in f32: (x * 2 + 1) * 3 - 0.5 is two madds, x * 2 + 1
    // and then * 3 - 0.5, not x * 6 + 2.5.
    assert_eq!(census(&out), HashMap::from([(OpKind::Madd, 2), (OpKind::Call, 1)]));
    let ops = &out.regions[0].ops;
    assert_eq!(ops[0].args[1..], [Ref::Float(2.0), Ref::Float(1.0)]);
    assert_eq!(ops[1].args[1..], [Ref::Float(3.0), Ref::Float(-0.5)]);
}

#[test]
fn one_minus_one_minus_x_is_not_x() {
    // In f32, 1 - (1 - x) is 0 for 0 < x <= 2^-25: the inner add drops x. A
    // shader that compares it with 0 takes the other side when it is x.
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let one = g.float(1.0);
    let inner = g.op(S::Sub, &[one, amount]);
    let outer = g.op(S::Sub, &[one, inner]);
    let (out, _) = run(&g, &Surface { smoothness: Some(outer), ..Surface::default() });
    let ops: usize = census(&out).iter().filter(|(k, _)| **k != OpKind::Call).map(|(_, n)| n).sum();
    assert_eq!(ops, 2, "{out:#?}");
}

#[test]
fn booleans_become_floats_and_a_select_becomes_a_mix() {
    let mut g = Graph::new();
    let [amount, wear] = floats(&mut g, ["amount", "wear"]);
    let front = g.leaf(Kind::B, "front");
    let more = g.op(S::FGt, &[amount, wear]);
    let both = g.op(S::LAnd, &[more, front]);
    let back = g.op(S::LNot, &[front]);
    let either = g.op(S::LOr, &[both, back]);
    let (two, quarter) = (g.float(2.0), g.float(0.25));
    let double = g.op(S::Mul, &[amount, two]);
    let negative = g.op(S::Neg, &[wear]);
    let smoothness = g.select(either, double, negative);
    let discard = g.op(S::FLe, &[amount, quarter]);
    let alpha = g.op(S::Exp2, &[wear]);
    let surface = Surface { smoothness: Some(smoothness), alpha: Some(alpha), discard: Some(discard), ..Surface::default() };
    let (out, _) = run(&g, &surface);
    let count = census(&out);
    assert_eq!(n(&count, OpKind::Mix), 1);
    assert_eq!(n(&count, OpKind::Pow), 1);
}

/// A footprint read (WOR-2664) that feeds the discard is a `sample_level`
/// with its level, so that the material samples the mip the game discards with. A footprint read
/// that only feeds the colour stays a `sample`: the renderer filters it as it filters every other
/// texture.
#[test]
fn a_footprint_read_under_the_discard_is_a_sample_with_its_level() {
    let mut g = Graph::new();
    let [u, v, amount] = floats(&mut g, ["uv.x", "uv.y", "amount"]);
    let footprint = |g: &mut Graph, image: &str| {
        let read = TexRead { image: image.into(), sampler: "sampler".into(), mode: TexMode::Footprint, coords: 2 };
        g.tex(read, &[u, v], Some(amount))
    };
    let cover = footprint(&mut g, "base_map");
    let cover = g.tex_channel(cover, 0);
    let half = g.float(0.5);
    let discard = g.op(S::FLe, &[cover, half]);
    let detail = footprint(&mut g, "detail_map");
    let albedo = [0, 1, 2].map(|c| g.tex_channel(detail, c));
    let (out, _) = run(&g, &Surface { albedo: Some(albedo), discard: Some(discard), ..Surface::default() });
    let samples: Vec<(OpKind, &str, usize)> = out
        .regions
        .iter()
        .flat_map(|r| &r.ops)
        .chain(&out.ops)
        .filter(|op| op.op.is_sample())
        .map(|op| (op.op, op.texture.as_deref().unwrap(), op.args.len()))
        .collect();
    assert_eq!(samples.len(), 2, "{samples:?}");
    assert!(samples.contains(&(OpKind::SampleLevel, "Test Base Map", 2)), "{samples:?}");
    assert!(samples.contains(&(OpKind::Sample, "Test Detail Map", 1)), "{samples:?}");
}

#[test]
fn a_select_on_a_negated_condition_needs_no_not_node() {
    let mut g = Graph::new();
    let [amount, wear] = floats(&mut g, ["amount", "wear"]);
    let front = g.leaf(Kind::B, "front");
    // `amount <= wear` is "not `amount > wear`": the mix takes its values the other way round.
    let low = g.op(S::FLe, &[amount, wear]);
    let back = g.op(S::LNot, &[front]);
    let both = g.op(S::LAnd, &[low, back]);
    let smoothness = g.select(both, amount, wear);
    let (out, _) = run(&g, &Surface { smoothness: Some(smoothness), ..Surface::default() });
    // Not-a and not-b is not (a or b): one `max`, and no `1 - x`.
    assert_eq!(census(&out), HashMap::from([(OpKind::Gt, 1), (OpKind::Max, 1), (OpKind::Mix, 1), (OpKind::Call, 1)]));
}

#[test]
fn a_select_of_three_components_is_one_vector_mix() {
    let mut g = Graph::new();
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let shine = floats(&mut g, ["shine.x", "shine.y", "shine.z"]);
    let front = g.leaf(Kind::B, "front");
    let albedo = [0, 1, 2].map(|i| g.select(front, tint[i], shine[i]));
    let (out, _) = run(&g, &Surface { albedo: Some(albedo), ..Surface::default() });
    assert_eq!(census(&out), HashMap::from([(OpKind::Vmix, 1), (OpKind::Call, 1)]));
}

#[test]
fn material_data_enters_a_region_through_its_inputs() {
    let mut g = Graph::new();
    let [u, v, wear] = floats(&mut g, ["uv.x", "uv.y", "wear"]);
    let colour = read(&mut g, "base_map", u, v);
    let table = read(&mut g, "table", colour[3], wear);
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let albedo = each(&mut g, S::Mul, rgb(colour), tint);
    let smoothness = g.op(S::Mul, &[table[0], wear]);
    let reflectance = each(&mut g, S::Add, rgb(table), rgb(colour));
    let surface = Surface { albedo: Some(albedo), smoothness: Some(smoothness), reflectance: Some(reflectance), ..Surface::default() };
    // `run` validates the file: a region that reads material data directly is refused there.
    let (out, _) = run(&g, &surface);
    assert!(out.ops.iter().all(|op| matches!(op.op, OpKind::Call | OpKind::Sample)), "{:#?}", out.ops);
    let top: Vec<&str> = out.ops.iter().filter_map(|op| op.texture.as_deref()).collect();
    assert_eq!(top, ["Test Base Map"]);
    let in_regions: Vec<&str> = out.regions.iter().flat_map(|r| &r.ops).filter_map(|op| op.texture.as_deref()).collect();
    assert_eq!(in_regions, ["Test Table"]);
    let names: Vec<&str> = out.regions.iter().map(|r| r.name.as_str()).collect();
    assert!(names.contains(&"Base Color") && names.contains(&"Layer Base"), "{names:?}");
    let sockets: Vec<&str> = out.regions.iter().flat_map(|r| &r.inputs).map(|s| s.name.as_str()).collect();
    assert!(sockets.contains(&"Test Tint") && sockets.contains(&"Test Base Map Color"), "{sockets:?}");
}

#[test]
fn two_surface_values_with_equal_operations_keep_their_own_regions() {
    let mut g = Graph::new();
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let shine = floats(&mut g, ["shine.x", "shine.y", "shine.z"]);
    let [wear] = floats(&mut g, ["wear"]);
    let shared = tint.map(|x| g.op(S::Mul, &[x, wear]));
    // One region for what both values read, and one region for each value.
    let albedo = each(&mut g, S::Mul, shared, shine);
    let reflectance = each(&mut g, S::Add, shared, shine);
    let (out, _) = run(&g, &Surface { albedo: Some(albedo), reflectance: Some(reflectance), ..Surface::default() });
    let names: Vec<&str> = out.regions.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Inputs", "Base Color", "Reflectance"]);
}

#[test]
fn inputs_that_the_graph_does_not_read_are_not_in_the_file() {
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let (out, _) = run(&g, &Surface { smoothness: Some(amount), ..Surface::default() });
    let names: Vec<&str> = out.inputs.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["Test Amount"]);
    assert_eq!(out.outputs.smoothness, Some(Ref::Input { input: "Test Amount".into() }));
}

/// A search that reads a height map `steps` times: each step moves the
/// coordinates by the height that it read.
fn parallax(steps: usize) -> (Graph, Surface) {
    let mut g = Graph::new();
    let [mut u, mut v, dx, dy, amount, wear] = floats(&mut g, ["uv.x", "uv.y", "nrm.x", "nrm.y", "amount", "wear"]);
    let half = g.float(0.5);
    for _ in 0..steps {
        let height = read(&mut g, "height_map", u, v)[3];
        let depth = g.op(S::Sub, &[height, half]);
        let scale = g.op(S::Mul, &[depth, amount]);
        let (su, sv) = (g.op(S::Mul, &[dx, scale]), g.op(S::Mul, &[dy, scale]));
        (u, v) = (g.op(S::Add, &[u, su]), g.op(S::Add, &[v, sv]));
    }
    let colour = read(&mut g, "base_map", u, v);
    let smoothness = g.op(S::Mul, &[colour[3], wear]);
    (g, Surface { albedo: Some(rgb(colour)), smoothness: Some(smoothness), ..Surface::default() })
}

#[test]
fn the_parallax_step_is_one_region_that_is_called_for_each_step() {
    let (g, surface) = parallax(6);
    let (out, _) = run(&g, &surface);
    let reads = out.ops.iter().filter(|op| op.texture.as_deref() == Some("Test Height Map")).count();
    assert_eq!(reads, 6);
    let mut calls: HashMap<&str, usize> = HashMap::new();
    for op in &out.ops {
        if let Some(region) = &op.region {
            *calls.entry(region).or_insert(0) += 1;
        }
    }
    // The first step reads the mesh coordinates. The other five are equal.
    assert_eq!(calls.values().copied().max(), Some(5), "{calls:?}");
    let step = out.regions.iter().find(|r| calls[r.name.as_str()] == 5).expect("the step region");
    assert!(step.name.starts_with("Layer Base"), "{}", step.name);
    // The coordinates are a vector of two components: no `combine` puts them together.
    assert_eq!(n(&census(&out), OpKind::Combine), 0, "{step:#?}");
    let more = parallax(12);
    let (longer, _) = run(&more.0, &more.1);
    assert_eq!(longer.regions.len(), out.regions.len(), "more steps must not store more regions");
}

#[test]
fn what_has_no_blender_node_is_refused() {
    let b = bindings();
    let refused = |g: &Graph, root: NodeId| {
        let result = tidy(g, &Surface { smoothness: Some(root), ..Surface::default() }, &b, &meta());
        assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
    };
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "word");
    let (eight, mask) = (g.int(8), g.int(0xFF));
    let high = g.op(S::Shr, &[word, eight]);
    let field = g.op(S::BAnd, &[high, mask]);
    let integer = g.op(S::U2F, &[field]);
    refused(&g, integer);
    let [amount] = floats(&mut g, ["amount"]);
    let slope = g.deriv(Deriv::Dx, amount);
    refused(&g, slope);
    let unbound = g.leaf(Kind::F, "nobody.bound.this");
    refused(&g, unbound);
    let volume = g.tex(TexRead { image: "table".into(), sampler: "s".into(), mode: TexMode::Auto, coords: 3 }, &[amount, amount, amount], None);
    let texel = g.tex_channel(volume, 0);
    refused(&g, texel);
}

/// A texel fetch must not become a filtered sample.
#[test]
fn a_texel_fetch_is_refused() {
    let b = bindings();
    let refused = |g: &Graph, root: NodeId, what: &str| {
        let result = tidy(g, &Surface { smoothness: Some(root), ..Surface::default() }, &b, &meta());
        assert!(matches!(result, Err(Error::Unsupported(_))), "{what}: {result:?}");
    };
    let mut g = Graph::new();
    let [u, v] = floats(&mut g, ["uv.x", "uv.y"]);
    // Only the mode is different from a read that the pass accepts.
    let fetch = g.tex(TexRead { image: "base_map".into(), sampler: String::new(), mode: TexMode::Fetch, coords: 2 }, &[u, v], None);
    let texel = g.tex_channel(fetch, 0);
    refused(&g, texel, "texel fetch");
}

/// The check compares a filtered sample with a filtered sample. A texel fetch
/// that reaches it (the reads pass rewrites the fetches that it can, WOR-899,
/// and the tidy pass refuses the rest) is an error, also in a release build.
#[test]
fn the_check_refuses_a_texel_fetch() {
    let mut plain = Graph::new();
    let [u, v] = floats(&mut plain, ["uv.x", "uv.y"]);
    let read = |mode| TexRead { image: "base_map".into(), sampler: String::new(), mode, coords: 2 };
    let sample = plain.tex(read(TexMode::Auto), &[u, v], None);
    let texel = plain.tex_channel(sample, 0);
    let (out, _) = run(&plain, &Surface { smoothness: Some(texel), ..Surface::default() });
    let mut g = Graph::new();
    let [u, v] = floats(&mut g, ["uv.x", "uv.y"]);
    let fetch = g.tex(read(TexMode::Fetch), &[u, v], None);
    let texel = g.tex_channel(fetch, 0);
    let result = check(&g, &Surface { smoothness: Some(texel), ..Surface::default() }, &bindings(), &out, 4, 1e-4);
    assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
}

/// `amount * 5 - 2` and `wear * 3 - 1`: operands of both signs.
fn two_signed(g: &mut Graph) -> (NodeId, NodeId) {
    let [amount, wear] = floats(g, ["amount", "wear"]);
    let (five, two, three, one) = (g.float(5.0), g.float(2.0), g.float(3.0), g.float(1.0));
    let x = g.op(S::Mul, &[amount, five]);
    let y = g.op(S::Mul, &[wear, three]);
    (g.op(S::Sub, &[x, two]), g.op(S::Sub, &[y, one]))
}

#[test]
fn a_float_remainder_is_one_frem_with_the_sign_of_the_dividend() {
    let mut g = Graph::new();
    let (x, y) = two_signed(&mut g);
    let remainder = g.op(S::FRem, &[x, y]);
    let (out, _) = run(&g, &Surface { smoothness: Some(remainder), ..Surface::default() });
    assert_eq!(n(&census(&out), OpKind::Frem), 1);
    // The same remainder for each component of a vector: no vector operation exists, so three nodes.
    let tint = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let albedo = each(&mut g, S::FRem, tint, [y; 3]);
    let (out, _) = run(&g, &Surface { albedo: Some(albedo), ..Surface::default() });
    assert_eq!(n(&census(&out), OpKind::Frem), 3);
}

#[test]
fn exp_and_the_natural_logarithm_are_one_node_each() {
    let mut g = Graph::new();
    let (x, y) = two_signed(&mut g);
    let power = g.op(S::Exp, &[x]);
    let (out, _) = run(&g, &Surface { smoothness: Some(power), ..Surface::default() });
    assert_eq!(n(&census(&out), OpKind::Exp), 1);
    // A logarithm of a negative is not a number: the check sets such a trial aside.
    let logarithm = g.op(S::Log, &[y]);
    let (out, _) = run(&g, &Surface { smoothness: Some(logarithm), ..Surface::default() });
    let log = out.regions.iter().flat_map(|r| &r.ops).chain(&out.ops).find(|op| op.op == OpKind::Log).expect("a log operation");
    assert_eq!(log.args[1], Ref::Float(std::f64::consts::E as f32 as f64), "the base is e");
}

#[test]
fn the_check_finds_a_tidy_graph_that_is_wrong() {
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let two = g.float(2.0);
    let smoothness = g.op(S::Mul, &[amount, two]);
    let surface = Surface { smoothness: Some(smoothness), ..Surface::default() };
    let (mut out, _) = run(&g, &surface);
    let constant = out.regions[0].ops[0].args.iter_mut().find(|a| matches!(a, Ref::Float(_))).expect("the constant operand");
    *constant = Ref::Float(2.001);
    let report = check(&g, &surface, &bindings(), &out, 40, 1e-4).expect("the evaluator refused the graph");
    assert!(!report.equal() && !report.mismatches.is_empty(), "{report:?}");
}

#[test]
fn two_leaves_of_one_input_have_one_value_in_the_check() {
    // Two pixel inputs that the vertex shader fills with one value (for
    // example the depth, written two times) are one input of the graph.
    let mut b = bindings();
    b.leaves.insert("amount.again".into(), LeafBinding { input: "Test Amount".into(), component: None });
    let mut g = Graph::new();
    let [amount, again] = floats(&mut g, ["amount", "amount.again"]);
    let smoothness = g.op(S::Sub, &[amount, again]);
    let surface = Surface { smoothness: Some(smoothness), ..Surface::default() };
    let out = tidy(&g, &surface, &b, &meta()).expect("the tidy pass refused the graph");
    let report = check(&g, &surface, &b, &out, 40, 1e-4).expect("the evaluator refused the graph");
    assert!(report.equal(), "{report:?}");
}

/// `colour` as the G-buffer stores it: the luma, with these weights, and two chroma values.
fn stored_colour(g: &mut Graph, colour: [NodeId; 3], luma: [f32; 3]) -> [NodeId; 3] {
    let root = colour.map(|x| g.op(S::Sqrt, &[x]));
    let weights = luma.map(|k| g.float(k));
    let y = dot(g, root, weights);
    let zero = g.float(127.0 / 255.0);
    let mut chroma = |channel: NodeId, range: f32| {
        let (difference, range) = (g.op(S::Sub, &[channel, y]), g.float(range));
        let value = g.op(S::Div, &[difference, range]);
        let scaled = g.op(S::Mul, &[value, zero]);
        g.op(S::Add, &[scaled, zero])
    };
    [y, chroma(root[2], 1.772), chroma(root[0], 1.402)]
}

/// The three render targets of a shader that packs `albedo`, `normal`,
/// `smoothness` and `reflectance`. `luma` are the weights of its reflectance encode.
fn encode(g: &mut Graph, albedo: [NodeId; 3], normal: [NodeId; 3], smoothness: NodeId, reflectance: [NodeId; 3], luma: [f32; 3]) -> Targets {
    let (half, one) = (g.float(0.5), g.float(1.0));
    let length = {
        let square = dot(g, normal, normal);
        g.op(S::Sqrt, &[square])
    };
    let packed_normal = normal.map(|x| {
        let unit = g.op(S::Div, &[x, length]);
        let scaled = g.op(S::Mul, &[unit, half]);
        g.op(S::Add, &[scaled, half])
    });
    let [y, cb, cr] = stored_colour(g, reflectance, luma);
    let stored = albedo.map(|x| g.op(S::Sqrt, &[x]));
    // Lighting model 0 (dielectric): the reflectance is stored as a colour.
    let dielectric = g.float(0.0);
    Targets {
        normal: [packed_normal[0], packed_normal[1], packed_normal[2], dielectric],
        albedo: [stored[0], stored[1], stored[2], one],
        specular: [smoothness, y, cb, cr],
        emission: None,
        discard: g.boolean(false),
    }
}

/// Surface values that are positive, so that the encode takes no root of a negative.
fn plain_surface(g: &mut Graph) -> ([NodeId; 3], [NodeId; 3], NodeId, [NodeId; 3]) {
    let [u, v, wear] = floats(g, ["uv.x", "uv.y", "wear"]);
    let albedo = rgb(read(g, "base_map", u, v));
    let reflectance = rgb(read(g, "detail_map", u, v));
    let normal = floats(g, ["nrm.x", "nrm.y", "nrm.z"]);
    (albedo, normal, wear, reflectance)
}

#[test]
fn the_surface_values_are_taken_before_a_known_encode() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let (surface, forms) = standard(&mut g, &targets).unwrap();
    assert_eq!((forms.albedo, forms.normal, forms.reflectance), (Form::BeforeEncode, Form::BeforeEncode, Form::BeforeEncode));
    assert_eq!(surface.albedo, Some(albedo));
    assert_eq!(surface.reflectance, Some(reflectance));
    assert_eq!(surface.smoothness, Some(smoothness));
    let (out, _) = run(&g, &surface);
    // The normal of the mesh is not a unit vector, so the value before the encode is its normalize.
    assert_eq!(census(&out), HashMap::from([(OpKind::Normalize, 1), (OpKind::Sample, 2), (OpKind::Call, 1)]));
}

#[test]
fn an_encode_that_is_not_known_keeps_the_decode() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    // Other luma weights: the form does not fit, or its value is not the decoded value.
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.25, 0.5, 0.25]);
    let half = g.float(0.5);
    targets.albedo[0] = g.op(S::Mul, &[albedo[0], half]);
    let (surface, forms) = standard(&mut g, &targets).unwrap();
    assert_eq!((forms.albedo, forms.normal, forms.reflectance), (Form::Decode, Form::BeforeEncode, Form::Decode));
    assert_ne!(surface.reflectance, Some(reflectance));
    // The decode is larger, and still equal to the scalar graph.
    let (out, _) = run(&g, &surface);
    assert!(n(&census(&out), OpKind::Sqrt) > 0);
}

#[test]
fn a_cloth_surface_gives_its_cloth_amount() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    // Lighting model 4 (cloth): `EncodeGBuffer` in `common` writes the cloth
    // amount to the fourth channel of target 1, and the deferred pass reads
    // it there for that model (`DecodeGBufferLightingModelProperties`).
    let [amount] = floats(&mut g, ["amount"]);
    (targets.normal[3], targets.albedo[3]) = (g.float(4.0 / 255.0), amount);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    assert_eq!(surface.cloth, Some(amount));
    let (out, _) = run(&g, &surface);
    assert!(out.outputs.cloth.is_some());
    // Another lighting model: that channel holds another value (the self shadow of the sun).
    let targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    assert_eq!(surface.cloth, None);
}

/// A shader that selects cloth or metal for each pixel (the cloth layers of
/// `LayerBlend_V2`) has the cloth amount on cloth pixels and 0 (no sheen, the
/// standard lighting) on the others, where that channel is another value.
#[test]
fn a_cloth_or_metal_surface_gives_the_cloth_amount_on_cloth_pixels() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [x, amount] = floats(&mut g, ["wear", "amount"]);
    let half = g.float(0.5);
    let is_cloth = g.op(S::FLt, &[x, half]);
    let (cloth_model, metal_model) = (g.float(4.0 / 255.0), g.float(3.0 / 255.0));
    (targets.normal[3], targets.albedo[3]) = (g.select(is_cloth, cloth_model, metal_model), amount);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    let c = surface.cloth.expect("a cloth amount");
    struct At(f32);
    impl starbreaker_shadergraph::graph::Inputs for At {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            if name == "wear" { self.0.to_bits() } else { 0.6f32.to_bits() }
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            [0.5; 4]
        }
    }
    for (wear, want) in [(0.25f32, 0.6f32), (0.75, 0.0)] {
        let got = f32::from_bits(g.evaluate(&[c], &mut At(wear))[0]);
        assert_eq!(got, want, "wear {wear}");
    }
}

/// Lighting model 9 (skin) and 10 (teeth): `EncodeGBuffer` in `common` writes
/// the transmittance to `bufferC.z`, the place of the blue chroma. A shader
/// that selects skin or metal for each pixel (`HumanSkin_V2`) has the
/// transmittance on skin pixels and 0 on metal pixels.
#[test]
fn a_skin_surface_gives_its_transmittance() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [thin] = floats(&mut g, ["amount"]);
    (targets.normal[3], targets.specular[2]) = (g.float(9.0 / 255.0), thin);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    assert_eq!(surface.transmittance, Some(thin));
    let (out, _) = run(&g, &surface);
    assert!(out.outputs.transmittance.is_some());

    // Skin or metal for each pixel: a selection with the same condition.
    let [x] = floats(&mut g, ["wear"]);
    let half = g.float(0.5);
    let skin = g.op(S::FLt, &[x, half]);
    let (skin_model, metal_model) = (g.float(9.0 / 255.0), g.float(3.0 / 255.0));
    targets.normal[3] = g.select(skin, skin_model, metal_model);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    let t = surface.transmittance.expect("a transmittance");
    struct At(f32);
    impl starbreaker_shadergraph::graph::Inputs for At {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            if name == "wear" { self.0.to_bits() } else { 0.6f32.to_bits() }
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            [0.5; 4]
        }
    }
    for (metal, want) in [(0.25f32, 0.6f32), (0.75, 0.0)] {
        let got = f32::from_bits(g.evaluate(&[t], &mut At(metal))[0]);
        assert_eq!(got, want, "metal {metal}");
    }

    // A transmittance of 0 is no output; another model has none.
    targets.normal[3] = g.float(9.0 / 255.0);
    targets.specular[2] = g.float(0.0);
    assert_eq!(standard(&mut g, &targets).unwrap().0.transmittance, None);
    let targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    assert_eq!(standard(&mut g, &targets).unwrap().0.transmittance, None);
}

#[test]
fn a_surface_with_specular_weight_and_transmission_gives_both_outputs() {
    let mut g = Graph::new();
    let weight = floats(&mut g, ["tint.x", "tint.y", "tint.z"]);
    let transmission = floats(&mut g, ["shine.x", "shine.y", "shine.z"]);
    let surface = Surface { specular_weight: Some(weight), transmission: Some(transmission), ..Surface::default() };
    let (out, _) = run(&g, &surface);
    assert!(out.outputs.specular_weight.is_some());
    assert!(out.outputs.transmission.is_some());
    assert!(out.outputs.albedo.is_none());
}

/// A decal that the game blends onto the surface below
/// (`SetGBufferBlending`): the fourth channel of the normal and the
/// reflectance target is its opacity, and that of the colour target is the
/// opacity of its colour. They replace the lighting model, the self shadow
/// and the red chroma of the reflectance.
fn blend(t: &mut Targets, opacity: NodeId, colour_opacity: NodeId, reflectance_opacity: NodeId) {
    (t.normal[3], t.albedo[3], t.specular[3]) = (opacity, colour_opacity, reflectance_opacity);
}

#[test]
fn a_blended_decal_has_its_opacity_as_alpha_and_its_reflectance_before_the_encode() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [opacity, colour_opacity] = floats(&mut g, ["opacity", "DecalDiffuseOpacity"]);
    let colour_opacity = g.op(S::Mul, &[opacity, colour_opacity]);
    blend(&mut targets, opacity, colour_opacity, opacity);
    let (surface, forms) = blended(&mut g, &targets).unwrap();
    // Blender draws one surface: its alpha is the opacity of the colour.
    assert_eq!(surface.alpha, Some(colour_opacity));
    // The red chroma is not in the targets: the reflectance is its value before the encode.
    assert_eq!((forms.reflectance, surface.reflectance), (Form::BeforeEncode, Some(reflectance)));
    assert_eq!((surface.albedo, surface.smoothness), (Some(albedo), Some(smoothness)));
}

/// The UDIM tint modes of MeshDecal scale the reflectance opacity alone by
/// the tint map (`attribs.Opacity.z *= tintMap.g` on tiles above 3), so the
/// game blends normal, colour and reflectance each with its own opacity.
/// Blender draws one surface with one alpha: the colour opacity, as for a
/// colour opacity that is not the normal opacity.
#[test]
fn a_blended_decal_with_its_own_reflectance_opacity_has_the_colour_opacity_as_alpha() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [opacity, colour_opacity, tint] = floats(&mut g, ["opacity", "DecalDiffuseOpacity", "tintMap.g"]);
    let colour_opacity = g.op(S::Mul, &[opacity, colour_opacity]);
    let reflectance_opacity = g.op(S::Mul, &[opacity, tint]);
    blend(&mut targets, opacity, colour_opacity, reflectance_opacity);
    let (surface, forms) = blended(&mut g, &targets).unwrap();
    assert_eq!(surface.alpha, Some(colour_opacity));
    assert_eq!((forms.reflectance, surface.reflectance), (Form::BeforeEncode, Some(reflectance)));
}

#[test]
fn a_blended_decal_whose_reflectance_has_no_known_form_is_refused() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let [opacity] = floats(&mut g, ["opacity"]);
    // A reflectance encode that is not known: no value before the encode, and
    // the decode would read the opacity as the red chroma.
    let mut other = encode(&mut g, albedo, normal, smoothness, reflectance, [0.25, 0.5, 0.25]);
    blend(&mut other, opacity, opacity, opacity);
    assert!(blended(&mut g, &other).is_err());
}

/// A decal with a black reflectance (`MatSpecColor` 0): the compiler folds
/// the encode to a luma of 0 and a neutral blue chroma. There is no `sqrt`
/// form, but a luma of 0 has one reflectance: each channel is 0.
#[test]
fn a_blended_decal_with_a_luma_of_zero_has_a_black_reflectance() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [opacity] = floats(&mut g, ["opacity"]);
    blend(&mut targets, opacity, opacity, opacity);
    (targets.specular[1], targets.specular[2]) = (g.float(0.0), g.float(127.0 / 255.0));
    let (surface, forms) = blended(&mut g, &targets).unwrap();
    assert_eq!(forms.reflectance, Form::BeforeEncode);
    let black = surface.reflectance.unwrap().map(|c| g.const_bits(c).map(f32::from_bits));
    assert_eq!(black, [Some(0.0); 3]);
    // A luma of 0 with a chroma that is not neutral is not an encode: refused.
    targets.specular[2] = g.float(0.25);
    assert!(blended(&mut g, &targets).is_err());
}

/// A decal that keeps the reflectance of `LayerAttribs_Default` (1, 1, 1),
/// MeshDecal with a stencil only: the encode folds to a luma of 1 and the
/// blue chroma of white. `EncodeColorYCC` (`common`) has blue weights whose sum
/// is 0.0001, not 0, so the stored chroma is a little above the zero point.
/// The grey with this luma has this blue chroma.
#[test]
fn a_blended_decal_with_a_constant_grey_encode_has_that_grey() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [opacity] = floats(&mut g, ["opacity"]);
    blend(&mut targets, opacity, opacity, opacity);
    let midpoint = 127.0f32 / 255.0;
    for (luma, grey) in [(1.0f32, 1.0f32), (0.5, 0.25)] {
        let blue = (luma * (-0.1687f32 - 0.3312 + 0.5)) * midpoint + midpoint;
        (targets.specular[1], targets.specular[2]) = (g.float(luma), g.float(blue));
        let (surface, forms) = blended(&mut g, &targets).unwrap();
        assert_eq!(forms.reflectance, Form::BeforeEncode);
        let got = surface.reflectance.unwrap().map(|c| g.const_bits(c).map(f32::from_bits));
        assert_eq!(got, [Some(grey); 3], "luma {luma}");
    }
    // A blue chroma that no grey has: refused.
    targets.specular[2] = g.float(0.25);
    assert!(blended(&mut g, &targets).is_err());
}

/// A component of a vector can be an operand of another component of the
/// same vector (the green of the G-buffer decode is `luma + ... `, and red
/// and blue can be the same node). The second round of the vector pass knows
/// that the scalar is a component, and must not ask the vector for it while
/// it makes that vector.
#[test]
fn a_component_that_is_an_operand_of_its_own_vector_does_not_loop() {
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let (half, quarter) = (g.float(0.5), g.float(0.25));
    let a = g.op(S::Add, &[amount, half]);
    let b = g.op(S::Add, &[a, quarter]);
    let (out, _) = run(&g, &Surface { albedo: Some([a, b, a]), ..Surface::default() });
    assert!(n(&census(&out), OpKind::Add) + n(&census(&out), OpKind::Vadd) > 0);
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
    let s = decode(&mut g, &targets).unwrap();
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
    let shiny = g.op(S::FGt, &[x, quarter]);
    // Model 3 with geometry type 1 in the bits above it, or model 0.
    let (metal, plain) = (g.float((3 + 16) as f32 / 255.0), g.float(0.0));
    let model = g.select(shiny, metal, plain);
    let zero = g.float(0.0);
    let mut roots = vec![zero; 13];
    roots[3] = model;
    roots[12] = g.boolean(false);
    assert_eq!(lighting_models(&g, Targets::from_roots(&roots).unwrap().normal[3]), Some(vec![0, 3]));

    // A number that is computed is not known.
    roots[3] = g.op(S::Mul, &[x, quarter]);
    assert_eq!(lighting_models(&g, Targets::from_roots(&roots).unwrap().normal[3]), None);
}

/// `Illum` with `%TRANSMITTANCE_LIGHTING` selects metal (model 3) or
/// transmittance (model 11) for each pixel. For model 11 the chroma channels
/// hold the transmittance colour, which reads the SSS mask (`sssMap`); the
/// reflectance of model 11 is grey and never reads them. The decode selects
/// with the same condition, so the branch of model 11 in the chroma of the
/// metal reflectance is dead: only the light through the sheet reads the mask.
#[test]
fn a_value_of_one_lighting_model_drops_what_only_another_model_reads() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [u, v, spec] = floats(&mut g, ["uv.x", "uv.y", "spec"]);
    let quarter = g.float(0.25);
    let metal = g.op(S::FGt, &[spec, quarter]);
    let not_metal = g.op(S::LNot, &[metal]);
    let [mask, ..] = read(&mut g, "sssMap", u, v);
    let zero = g.float(0.0);
    for i in [2, 3] {
        let transmittance = g.select(not_metal, mask, zero);
        targets.specular[i] = g.select(metal, targets.specular[i], transmittance);
    }
    let (model_3, model_11) = (g.float(3.0 / 255.0), g.float(11.0 / 255.0));
    targets.normal[3] = g.select(metal, model_3, model_11);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    let reads_mask = |surface: &Surface| g.live(&surface.roots()).into_iter().any(|n| matches!(&g.node(n).op, Op::Tex(t) if t.image == "sssMap"));
    assert!(reads_mask(&surface), "the light through the sheet has its colour");
    assert!(!reads_mask(&Surface { translucency: None, ..surface }), "another surface value reads the SSS mask");
}

/// The targets of a thin sheet (model 11) with this transmittance: `EncodeGBuffer` in `common`
/// stores its luma in `bufferB.w` and its chroma where that of the reflectance is.
fn sheet_targets(g: &mut Graph, transmittance: [NodeId; 3]) -> Targets {
    let (albedo, normal, smoothness, reflectance) = plain_surface(g);
    let mut targets = encode(g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [y, cb, cr] = stored_colour(g, transmittance, [0.299, 0.587, 0.114]);
    (targets.albedo[3], targets.specular[2], targets.specular[3]) = (y, cb, cr);
    targets.normal[3] = g.float(11.0 / 255.0);
    targets
}

#[test]
fn a_thin_sheet_gives_the_colour_of_the_light_through_it() {
    let mut g = Graph::new();
    let [u, v] = floats(&mut g, ["uv.x", "uv.y"]);
    let transmittance = rgb(read(&mut g, "detail_map", u, v));
    let mut targets = sheet_targets(&mut g, transmittance);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    // The value before the encode, not the decode.
    assert_eq!(surface.translucency, Some(transmittance));
    assert_eq!((surface.transmittance, surface.coat, surface.cloth), (None, None, None));
    let (out, report) = run(&g, &surface);
    assert!(out.outputs.translucency.is_some());
    assert!(report.equal(), "{report:?}");

    // `TransmittanceColor` 0: no light goes through.
    let encoded = targets.albedo[3];
    targets.albedo[3] = g.float(0.0);
    assert_eq!(standard(&mut g, &targets).unwrap().0.translucency, None);
    // The game lights no other model from behind.
    targets.albedo[3] = encoded;
    for model in [0.0, 3.0, 5.0, 6.0, 9.0] {
        targets.normal[3] = g.float(model / 255.0);
        assert_eq!(standard(&mut g, &targets).unwrap().0.translucency, None, "model {model}");
    }
}

/// `Illum` with `%TRANSMITTANCE_LIGHTING` writes metal where the reflectance is high.
#[test]
fn no_light_goes_through_the_metal_pixels_of_a_sheet() {
    let mut g = Graph::new();
    let [u, v, x] = floats(&mut g, ["uv.x", "uv.y", "wear"]);
    let transmittance = rgb(read(&mut g, "detail_map", u, v));
    let mut targets = sheet_targets(&mut g, transmittance);
    let half = g.float(0.5);
    let is_metal = g.op(S::FGt, &[x, half]);
    let metal = g.float(3.0 / 255.0);
    targets.normal[3] = g.select(is_metal, metal, targets.normal[3]);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    let roots = surface.translucency.expect("the light through the sheet");
    struct At(f32);
    impl starbreaker_shadergraph::graph::Inputs for At {
        fn leaf(&mut self, _: Kind, _: &str) -> u32 {
            self.0.to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            [0.25, 0.5, 0.125, 1.0]
        }
    }
    for (wear, want) in [(0.25f32, [0.25f32, 0.5, 0.125]), (0.75, [0.0; 3])] {
        for (got, want) in g.evaluate(&roots, &mut At(wear)).into_iter().map(f32::from_bits).zip(want) {
            assert!((got - want).abs() < 2e-3, "wear {wear}: {got} {want}");
        }
    }
}

/// Lighting model 6 (grass): the deferred pass makes the reflectance from the albedo
/// (`GetApproxVegSpec` in `common`), by the share of the grass lighting in `bufferB.w`.
/// `Vegetation` writes the share 1.
#[test]
fn grass_shines_in_a_paler_tone_of_its_own_colour() {
    let mut g = Graph::new();
    let mut targets = skin_targets(&mut g, [0.04; 3], 0.5);
    targets.normal[3] = g.float(6.0 / 255.0);
    targets.albedo = [0.4f32, 0.5, 0.1, 1.0].map(|x| g.float(x));
    // The albedo is 0.16, 0.25, 0.01: a fifth of the way to 0.25.
    let blade = [0.178f32, 0.25, 0.058];
    for share in [1.0f32, 0.5, 0.0] {
        targets.albedo[3] = g.float(share);
        let (surface, _) = standard(&mut g, &targets).unwrap();
        assert_eq!(surface.translucency, None);
        assert_eq!(surface.grass.map(|x| f32::from_bits(g.const_bits(x).unwrap())), (share > 0.0).then_some(share));
        for (got, blade) in g.evaluate(&surface.reflectance.unwrap(), &mut Named(HashMap::new())).into_iter().map(f32::from_bits).zip(blade) {
            let want = 0.04 + (blade - 0.04) * share;
            assert!((got - want).abs() < 1e-4, "share {share}: {got} {want}");
        }
    }
}

#[test]
fn a_shader_that_never_discards_has_no_discard_value() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    assert_eq!(g.const_bits(targets.discard), Some(0));
    let (surface, _) = standard(&mut g, &targets).unwrap();
    assert_eq!(surface.discard, None);
    let (graph, report) = run(&g, &surface);
    assert!(graph.outputs.discard.is_none());
    assert!(report.equal(), "{report:?}");

    // A condition stays.
    let [amount] = floats(&mut g, ["amount"]);
    let quarter = g.float(0.25);
    let cut = g.op(S::FLt, &[amount, quarter]);
    let (surface, _) = standard(&mut g, &Targets { discard: cut, ..targets }).unwrap();
    assert_eq!(surface.discard, Some(cut));
}

/// A shader with the emission target: the emission is a surface value. It
/// has no encode. A surface that emits nothing has no emission value.
#[test]
fn the_emission_target_is_a_surface_value_when_it_is_not_zero() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let encoded = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    assert_eq!(standard(&mut g, &encoded).unwrap().0.emission, None);
    let zero = g.float(0.0);
    let dark = Targets { emission: Some([zero; 3]), ..encoded };
    assert_eq!(standard(&mut g, &dark).unwrap().0.emission, None);

    let [glow] = floats(&mut g, ["amount"]);
    let emission = [g.op(S::Mul, &[albedo[0], glow]), zero, g.op(S::Mul, &[albedo[2], glow])];
    let lit = Targets { emission: Some(emission), ..dark };
    let (surface, _) = standard(&mut g, &lit).unwrap();
    assert_eq!(surface.emission, Some(emission));
    let (graph, report) = run(&g, &surface);
    assert!(graph.outputs.emission.is_some());
    assert!(report.equal(), "{report:?}");

    // The roots of a shader with the emission target: three more before the discard condition.
    let mut roots = vec![zero; 16];
    roots[12..15].copy_from_slice(&emission);
    roots[15] = g.boolean(false);
    let targets = Targets::from_roots(&roots).unwrap();
    assert_eq!((targets.emission, targets.discard), (Some(emission), roots[15]));
    assert_eq!(Targets::from_roots(&roots[..13]).unwrap().emission, None);
    assert!(Targets::from_roots(&roots[..14]).is_err());
}

#[test]
fn a_surface_moves_to_another_graph_by_its_roots() {
    let surface = Surface { albedo: Some([4, 5, 6]), smoothness: Some(7), discard: Some(8), ..Surface::default() };
    assert_eq!(surface.roots(), vec![4, 5, 6, 7, 8]);
    let moved = surface.with_roots(&[10, 11, 12, 13, 14]).unwrap();
    assert_eq!(moved, Surface { albedo: Some([10, 11, 12]), smoothness: Some(13), discard: Some(14), ..Surface::default() });
    assert!(surface.with_roots(&[10, 11, 12, 13]).is_err());
    assert!(surface.with_roots(&[10, 11, 12, 13, 14, 15]).is_err());
}

/// The roots of a forward pass: the first target, the second target for a
/// dual-source blend, then the discard condition.
fn forward_roots(g: &mut Graph, dual: bool, second: [&str; 4]) -> Vec<NodeId> {
    let mut roots = floats(g, ["red", "green", "blue", "cover"]).to_vec();
    if dual {
        roots.extend(second.map(|name| g.leaf(Kind::F, name)));
    }
    roots.push(g.boolean(false));
    roots
}

#[test]
fn a_forward_pass_gives_the_light_that_it_adds_and_how_much_it_hides() {
    let mut g = Graph::new();
    let roots = forward_roots(&mut g, false, ["", "", "", ""]);
    let [r, gr, b, a] = [roots[0], roots[1], roots[2], roots[3]];

    // Additive: the colour is added, nothing is hidden.
    let s = unlit(&mut g, Blend::Additive, &roots).unwrap();
    assert_eq!(s.emission, Some([r, gr, b]));
    assert_eq!(s.alpha.and_then(|x| g.const_bits(x)), Some(0.0f32.to_bits()));
    assert_eq!((s.albedo, s.normal, s.discard), (None, None, None));

    // Premultiplied: the colour is the light already, the alpha hides.
    let s = unlit(&mut g, Blend::Premultiplied, &roots).unwrap();
    assert_eq!((s.emission, s.alpha), (Some([r, gr, b]), Some(a)));

    // Alpha blend: the light is the colour times the alpha.
    let s = unlit(&mut g, Blend::Alpha, &roots).unwrap();
    assert_eq!(s.alpha, Some(a));
    for (e, c) in s.emission.unwrap().iter().zip([r, gr, b]) {
        let node = g.node(*e);
        assert_eq!(node.op, starbreaker_shadergraph::graph::Op::Scalar(S::Mul));
        assert!(node.args.contains(&c) && node.args.contains(&a));
    }
}

#[test]
fn an_opaque_forward_pass_hides_all_that_is_behind_it() {
    // A pass with no blend state (Monitor) writes its colour in place of the
    // surface below. Its alpha target is not used.
    let mut g = Graph::new();
    let roots = forward_roots(&mut g, false, ["", "", "", ""]);
    let s = unlit(&mut g, Blend::Opaque, &roots).unwrap();
    assert_eq!(s.emission, Some([roots[0], roots[1], roots[2]]));
    assert_eq!(s.alpha.and_then(|x| g.const_bits(x)), Some(1.0f32.to_bits()));
}

#[test]
fn a_one_src_alpha_pass_keeps_emission_and_hides_by_one_minus_alpha() {
    let mut g = Graph::new();
    let roots = [0.2, 0.3, 0.4, 0.75].map(|v| g.float(v));
    let discard = g.boolean(false);
    let s = unlit(&mut g, Blend::OneSrcAlpha, &[roots[0], roots[1], roots[2], roots[3], discard]).unwrap();
    assert_eq!(s.emission, Some([roots[0], roots[1], roots[2]]));
    assert_eq!(s.alpha.and_then(|n| g.const_bits(n)), Some(0.25f32.to_bits()));
}

#[test]
fn a_dual_source_blend_hides_with_its_second_target_if_each_channel_is_equal() {
    let mut g = Graph::new();
    let roots = forward_roots(&mut g, true, ["hide", "hide", "hide", "unused"]);
    let s = unlit(&mut g, Blend::DualSource, &roots).unwrap();
    assert_eq!((s.emission, s.alpha), (Some([roots[0], roots[1], roots[2]]), Some(roots[4])));

    // An opacity for each colour channel has no form in the contract.
    let mut g = Graph::new();
    let roots = forward_roots(&mut g, true, ["hide red", "hide green", "hide blue", "unused"]);
    assert!(unlit(&mut g, Blend::DualSource, &roots).is_err());
    // The number of roots must fit the blend.
    assert!(unlit(&mut g, Blend::Additive, &roots).is_err());
}

#[test]
fn a_forward_pass_that_can_discard_keeps_the_condition() {
    let mut g = Graph::new();
    let mut roots = forward_roots(&mut g, false, ["", "", "", ""]);
    let [amount] = floats(&mut g, ["amount"]);
    let half = g.float(0.5);
    roots[4] = g.op(S::FLt, &[amount, half]);
    let s = unlit(&mut g, Blend::Premultiplied, &roots).unwrap();
    assert_eq!(s.discard, Some(roots[4]));
}

/// One input value for each leaf, by name.
struct Named(HashMap<&'static str, f32>);

impl starbreaker_shadergraph::graph::Inputs for Named {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        self.0[name].to_bits()
    }
    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

/// The targets of a skin shader that selects the lighting model for each
/// pixel, as `EncodeGBuffer` in the shader include `common` packs them:
/// model 3 (metal) stores the reflectance as luma and two chroma values;
/// model 9 (skin) stores the luma, the transmittance in `C.z`, and 0 in `C.w`.
fn skin_targets(g: &mut Graph, reflect: [f32; 3], transmittance: f32) -> Targets {
    let x = g.leaf(Kind::F, "metal");
    let half = g.float(0.5);
    let metal = g.op(S::FGt, &[x, half]);
    let root: Vec<f32> = reflect.iter().map(|c| c.sqrt()).collect();
    let mid = 127.0 / 255.0;
    let y = g.float(0.299 * root[0] + 0.587 * root[1] + 0.114 * root[2]);
    let cb = g.float((-0.1687 * root[0] - 0.3312 * root[1] + 0.5 * root[2]) * mid + mid);
    let cr = g.float((0.5 * root[0] - 0.4186 * root[1] - 0.0813 * root[2]) * mid + mid);
    let (t, zero, one) = (g.float(transmittance), g.float(0.0), g.float(1.0));
    let (m3, m9) = (g.float(3.0 / 255.0), g.float(9.0 / 255.0));
    let model = g.select(metal, m3, m9);
    let cz = g.select(metal, cb, t);
    let cw = g.select(metal, cr, zero);
    Targets {
        normal: [half, half, one, model],
        albedo: [half, half, half, zero],
        specular: [half, y, cz, cw],
        emission: None,
        discard: g.boolean(false),
    }
}

/// The deferred pass reads the reflectance as a colour for a lighting model
/// up to clear coat, and as grey (the luma squared) above it
/// (`DecodeGBufferReflectance` in `common`). For a shader that selects the
/// model for each pixel, the decode follows the same selection.
#[test]
fn the_reflectance_is_grey_for_a_lighting_model_above_clear_coat() {
    let reflect = [0.04f32, 0.09, 0.16];
    let mut g = Graph::new();
    let targets = skin_targets(&mut g, reflect, 0.2);
    let (surface, _) = standard(&mut g, &targets).expect("models 3 and 9 have a known decode");
    let roots = surface.reflectance.unwrap();
    let at = |g: &Graph, metal: f32| -> Vec<f32> {
        g.evaluate(&roots, &mut Named(HashMap::from([("metal", metal)]))).into_iter().map(f32::from_bits).collect()
    };
    for (got, want) in at(&g, 1.0).iter().zip(reflect) {
        assert!((got - want).abs() < 2e-3, "metal: {got} {want}");
    }
    let root: Vec<f32> = reflect.iter().map(|c| c.sqrt()).collect();
    let grey = (0.299 * root[0] + 0.587 * root[1] + 0.114 * root[2]).powi(2);
    for got in at(&g, 0.0) {
        assert!((got - grey).abs() < 1e-5, "skin: {got} {grey}");
    }
}

/// Lighting model 5 (clear coat): `EncodeGBuffer` in `common` writes the clear
/// coat amount to the fourth channel of target 1, and the reflectance as a
/// colour (the model is the bound of the colour decode).
#[test]
fn a_clear_coat_surface_gives_its_coat_amount_and_a_colour_reflectance() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [amount] = floats(&mut g, ["amount"]);
    (targets.normal[3], targets.albedo[3]) = (g.float(5.0 / 255.0), amount);
    let (surface, forms) = standard(&mut g, &targets).unwrap();
    assert_eq!((surface.coat, surface.cloth), (Some(amount), None));
    assert_eq!((forms.reflectance, surface.reflectance), (Form::BeforeEncode, Some(reflectance)));
    let (out, _) = run(&g, &surface);
    assert!(out.outputs.coat.is_some());
    // Model 6 is above clear coat: the stored colour is not its reflectance, and no coat.
    targets.normal[3] = g.float(6.0 / 255.0);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    assert_eq!(surface.coat, None);
    assert_ne!(surface.reflectance, Some(reflectance));
}

/// A shader that selects clear coat, cloth or metal for each pixel (the
/// layers of `HardSurface` and `LayerBlend_V2`) has the coat amount on clear
/// coat pixels and the cloth amount on cloth pixels, both from the same
/// channel, and 0 for each where the pixel has another model.
#[test]
fn a_clear_coat_cloth_or_metal_surface_gives_each_amount_on_its_own_pixels() {
    let mut g = Graph::new();
    let (albedo, normal, smoothness, reflectance) = plain_surface(&mut g);
    let mut targets = encode(&mut g, albedo, normal, smoothness, reflectance, [0.299, 0.587, 0.114]);
    let [x, amount] = floats(&mut g, ["wear", "amount"]);
    let (third, two_thirds) = (g.float(1.0 / 3.0), g.float(2.0 / 3.0));
    let (is_coat, is_cloth) = (g.op(S::FLt, &[x, third]), g.op(S::FLt, &[x, two_thirds]));
    let [coat_model, cloth_model, metal_model] = [5.0, 4.0, 3.0].map(|m| g.float(m / 255.0));
    let cloth_or_metal = g.select(is_cloth, cloth_model, metal_model);
    (targets.normal[3], targets.albedo[3]) = (g.select(is_coat, coat_model, cloth_or_metal), amount);
    let (surface, _) = standard(&mut g, &targets).unwrap();
    let roots = [surface.coat.expect("a coat amount"), surface.cloth.expect("a cloth amount")];
    struct At(f32);
    impl starbreaker_shadergraph::graph::Inputs for At {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            if name == "wear" { self.0.to_bits() } else { 0.6f32.to_bits() }
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            [0.5; 4]
        }
    }
    for (wear, want) in [(0.2f32, [0.6f32, 0.0]), (0.5, [0.0, 0.6]), (0.8, [0.0, 0.0])] {
        let got: Vec<f32> = g.evaluate(&roots, &mut At(wear)).into_iter().map(f32::from_bits).collect();
        assert_eq!(got, want, "wear {wear}");
    }
}

/// `log2` is a Logarithm node of base 2 (the blur level of the refraction
/// read of `GlassPBR`).
#[test]
fn a_base_2_logarithm_is_a_logarithm_node() {
    let b = bindings();
    let mut g = Graph::new();
    let [amount] = floats(&mut g, ["amount"]);
    let square = g.op(S::Mul, &[amount, amount]);
    let one = g.float(1.0);
    let positive = g.op(S::Add, &[square, one]);
    let logarithm = g.op(S::Log2, &[positive]);
    let surface = Surface { smoothness: Some(logarithm), ..Surface::default() };
    let out = tidy(&g, &surface, &b, &meta()).expect("log2 has a node");
    assert!(out.ops.iter().chain(out.regions.iter().flat_map(|r| &r.ops)).any(|op| op.op == OpKind::Log));
    let proof = starbreaker_shadergraph::tidy::check::check(&g, &surface, &b, &out, 64, 1e-4).expect("check");
    assert!(proof.mismatches.is_empty(), "{:?}", proof.mismatches.first());
}

/// Integer logic on a float of the mesh (paletteLib's tint entry of a
/// UDIM tile: `floor(uv)` to an integer, clamped, compared): Blender has no
/// integer node, and small integers are exact in a float, so each integer
/// operation is the float operation of the same value.
#[test]
fn integer_logic_on_a_mesh_float_is_float_math() {
    let mut g = Graph::new();
    let [u, v, amount] = floats(&mut g, ["uv.x", "uv.y", "amount"]);
    // Synthetic shader bounds: a mesh UV alone has no guaranteed interval.
    let (lo, hi) = (g.float(0.0), g.float(1.0));
    let u = g.op(S::Clamp, &[u, lo, hi]);
    let v = g.op(S::Clamp, &[v, lo, hi]);
    let [eight, four] = [g.float(8.0), g.float(4.0)];
    let wide = g.op(S::Mul, &[u, eight]);
    let wide = g.op(S::Sub, &[wide, four]);
    let floor = g.op(S::Floor, &[wide]);
    let tile = g.op(S::F2S, &[floor]);
    let [minus_four, zero, one, three, four_i] = [-4i32, 0, 1, 3, 4].map(|x| g.int(x as u32));
    let low = g.op(S::SLt, &[tile, minus_four]);
    let clamped = g.select(low, minus_four, tile);
    let high = g.op(S::SLt, &[three, clamped]);
    let clamped = g.select(high, three, clamped);
    let negative = g.op(S::INeg, &[clamped]);
    let wrapped = g.op(S::ISub, &[four_i, negative]);
    let ge = g.op(S::SGe, &[tile, zero]);
    let entry = g.select(ge, clamped, wrapped);
    let product = g.op(S::IMul, &[entry, one]);
    let is_one = g.op(S::IEq, &[product, one]);
    let picked = g.select(is_one, amount, u);
    // A conversion that is not of a whole number: towards zero.
    let six = g.float(6.0);
    let slope = g.op(S::Mul, &[v, six]);
    let slope = g.op(S::Sub, &[slope, four]);
    let truncated = g.op(S::F2S, &[slope]);
    let not_equal = g.op(S::INe, &[truncated, zero]);
    // An unsigned index times a float, back to an unsigned integer.
    let index = g.op(S::U2F, &[entry]);
    let scaled = g.op(S::Mul, &[index, v]);
    // Synthetic shader bound for the unsigned path. Bounds deliberately
    // do not infer correlations between the preceding signed selectors.
    let limit = g.float(16.0);
    let scaled = g.op(S::Clamp, &[scaled, lo, limit]);
    let unsigned = g.op(S::F2U, &[scaled]);
    let back = g.op(S::IAdd, &[unsigned, entry]);
    let back = g.op(S::S2F, &[back]);
    let back_t = g.op(S::S2F, &[truncated]);
    let sum = g.op(S::Add, &[picked, back]);
    let sum = g.op(S::Add, &[sum, back_t]);
    let gated = g.select(not_equal, sum, amount);
    run(&g, &Surface { smoothness: Some(gated), ..Surface::default() });
}

#[path = "tidy/proof.rs"]
mod proof;
