//! Tidy pass on the user's own shaders: node counts, and the tidy graph
//! against the scalar graph, for each material of a decisions file.
//!
//! ```text
//! cargo run -p starbreaker-shadergraph --example tidy_survey -- <decisions.json>... \
//!     [--trials 40] [--tolerance 0.001] [--exact] [--write <directory>]
//! ```
//!
//! A decisions file is a list. Each item names one compiled pixel shader
//! (`spv`, a file path) and says what each of its inputs is for one
//! material: an integer that is a constant (`structural`), a float that is a
//! constant or an input with a name (`floats`, and `fields` for a bit field
//! that the shader unpacks to a float), a texture that is a constant
//! (`const_textures`), and which textures belong to the engine.
//!
//! **This is a stand-in.** The exporter step that reads the material values
//! makes these decisions itself, and gives each input its real class. Here
//! every mesh and view value is a `view` input, and every other value a
//! `parameter`. The node counts and the comparison do not depend on the class.
//! A read of a three-dimensional texture becomes one flat read, because the
//! contract has none: the real graph needs an atlas there and is larger.
//!
//! The default tolerance is a quarter of the step of an 8-bit render target.
//! The tidy pass folds chains of constant multiply and add into one node,
//! and that changes the rounding. `--exact` runs the pass without that step
//! and with tolerance 0: each value must then be bit-equal.
//!
//! One line for each material, then the medians. The exit code is 1 if a
//! tidy graph differs from its scalar graph. With `--write`, each contract
//! file is written to the directory: that is game-derived data, so keep it
//! outside the repository.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;

use serde::Deserialize;
use starbreaker_shadergraph::graph::{Graph, Kind, Node, NodeId, Op, ScalarOp, TexRead};
use starbreaker_shadergraph::tidy::check::check;
use starbreaker_shadergraph::tidy::surface::{Form, Targets, standard};
use starbreaker_shadergraph::tidy::{Bindings, LeafBinding, Meta, Surface, TextureBinding, emit, regions, tidy, vector};
use starbreaker_shadergraph::{
    Encoding, Error as GraphError, GraphInput, InputClass, LightingType, Module, OpKind, ShaderGraph, Source, ValueType, translate,
};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Const(f32),
    Live(String),
}

#[derive(Deserialize)]
struct Structural {
    leaf: String,
    shift: Option<u32>,
    width: Option<u32>,
    value: u32,
}

#[derive(Deserialize)]
struct Item {
    name: String,
    spv: String,
    unsupported: Option<String>,
    #[serde(default)]
    structural: Vec<Structural>,
    #[serde(default)]
    fields: HashMap<String, Decision>,
    #[serde(default)]
    floats: HashMap<String, Decision>,
    #[serde(default)]
    const_textures: HashMap<String, [f32; 4]>,
    #[serde(default)]
    engine_textures: Vec<String>,
    #[serde(default)]
    key: String,
    /// Node count of another tidy pass for the same material, for the comparison.
    python_tidy_nodes: Option<usize>,
}

/// Mark on the sampler name of a three-dimensional read that the survey made flat.
const MADE_FLAT: &str = " (3-D made flat)";

/// What a hook gets: the new graph, the node of the old graph, its operands in the new graph.
type Hook<'a> = &'a mut dyn FnMut(&mut Graph, &Graph, &Node, &[NodeId]) -> Option<NodeId>;

/// Copy the part of `g` below `roots`. `hook` can give another node for a node.
fn rebuild(g: &Graph, roots: &[NodeId], hook: Hook) -> (Graph, Vec<NodeId>) {
    let mut out = Graph::new();
    let mut new: HashMap<NodeId, NodeId> = HashMap::new();
    for n in g.live(roots) {
        let node = g.node(n);
        let a: Vec<NodeId> = node.args.iter().map(|x| new[x]).collect();
        let made = hook(&mut out, g, node, &a).unwrap_or_else(|| match &node.op {
            Op::Const(bits) => out.constant(node.kind, *bits),
            Op::Leaf(name) => out.leaf(node.kind, name),
            Op::Field { leaf, shift, width } => {
                let (word, by) = (out.leaf(Kind::I, leaf), out.int(*shift));
                let high = out.op(ScalarOp::Shr, &[word, by]);
                let mask = out.int(if *width >= 32 { u32::MAX } else { (1 << width) - 1 });
                out.op(ScalarOp::BAnd, &[high, mask])
            }
            Op::Tex(read) => out.tex(read.clone(), &a[..read.coords as usize], a.get(read.coords as usize).copied()),
            Op::TexChannel(c) => out.tex_channel(a[0], *c),
            Op::Select => out.select(a[0], a[1], a[2]),
            Op::Deriv(which) => out.deriv(*which, a[0]),
            Op::Scalar(op) => out.op(*op, &a),
        });
        new.insert(n, made);
    }
    (out, roots.iter().map(|r| new[r]).collect())
}

fn decided(g: &mut Graph, d: &Decision) -> NodeId {
    match d {
        Decision::Const(v) => g.float(*v),
        Decision::Live(name) => g.leaf(Kind::F, name),
    }
}

/// The bit field that `n` is, as the key of `Item::fields`.
fn field_key(g: &Graph, n: NodeId, raw: bool) -> Option<String> {
    match &g.node(n).op {
        Op::Field { leaf, shift, width } => Some(format!("{leaf}|{shift}|{width}|{}", raw as u8)),
        _ => None,
    }
}

/// The scalar graph of one material: the decisions of `item` put into the
/// translated shader. Returns the graph and the 12 target scalars plus the discard.
fn specialize(item: &Item, g: &Graph, roots: &[NodeId]) -> (Graph, Vec<NodeId>) {
    let words: HashMap<&str, u32> = item.structural.iter().filter(|s| s.shift.is_none()).map(|s| (s.leaf.as_str(), s.value)).collect();
    let fields: HashMap<(&str, u32, u32), u32> =
        item.structural.iter().filter_map(|s| Some(((s.leaf.as_str(), s.shift?, s.width?), s.value))).collect();
    // 1. Integers that are constants, floats by name, constant textures.
    let (g1, r1) = rebuild(g, roots, &mut |out, old, node, a| match &node.op {
        Op::Leaf(name) if node.kind == Kind::F => item.floats.get(name).map(|d| decided(out, d)),
        Op::Leaf(name) => words.get(name.as_str()).map(|&v| out.constant(node.kind, v)),
        Op::Field { leaf, shift, width } => {
            let mask = if *width >= 32 { u32::MAX } else { (1 << width) - 1 };
            let whole = words.get(leaf.as_str()).map(|w| (w >> shift) & mask);
            fields.get(&(leaf.as_str(), *shift, *width)).copied().or(whole).map(|v| out.int(v))
        }
        Op::TexChannel(c) => match &old.node(node.args[0]).op {
            Op::Tex(read) => item.const_textures.get(&read.image).map(|rgba| out.float(rgba[*c as usize])),
            _ => None,
        },
        // Stand-in for a three-dimensional table: one flat read. The exporter
        // step makes an atlas of it, which costs more nodes than this.
        Op::Tex(read) if read.coords == 3 => {
            let u = out.op(ScalarOp::Add, &[a[0], a[2]]);
            let sampler = format!("{}{MADE_FLAT}", read.sampler);
            Some(out.tex(TexRead { coords: 2, sampler, ..read.clone() }, &[u, a[1]], a.get(3).copied()))
        }
        _ => None,
    });
    // 2. A field that the shader unpacks to a float: a half float, or a byte times 1/255.
    let (g2, r2) = rebuild(&g1, &r1, &mut |out, _, node, a| {
        let key = match node.op {
            Op::Scalar(ScalarOp::Half) => field_key(out, a[0], false),
            Op::Scalar(ScalarOp::Mul) => (0..2).find_map(|i| {
                let byte = out.const_bits(a[i]).is_some_and(|c| (f32::from_bits(c) - 1.0 / 255.0).abs() < 1e-9);
                let converted = out.node(a[1 - i]);
                (byte && converted.op == Op::Scalar(ScalarOp::U2F)).then(|| field_key(out, converted.args[0], false))?
            }),
            _ => None,
        };
        item.fields.get(&key?).map(|d| decided(out, d))
    });
    // 3. A field that is converted but not scaled: the input is the integer as a float.
    let (g3, r3) = rebuild(&g2, &r2, &mut |out, _, node, a| {
        let key = if node.op == Op::Scalar(ScalarOp::U2F) { field_key(out, a[0], true) } else { None };
        item.fields.get(&key?).map(|d| decided(out, d))
    });
    (g3, r3)
}

/// A binding for each leaf and texture of the graph, from its name alone.
fn bind(item: &Item, g: &Graph, roots: &[NodeId]) -> Bindings {
    let mut b = Bindings::default();
    let mut inputs: BTreeMap<String, GraphInput> = BTreeMap::new();
    let mut declare = |name: &str, class, value_type: Option<ValueType>| {
        let encoding = value_type.is_none().then_some(Encoding::Linear);
        let input = GraphInput { name: name.into(), class, value_type, encoding, attribute: None, entry: None, part: None };
        inputs.entry(name.into()).or_insert(input);
    };
    for n in g.live(roots) {
        match &g.node(n).op {
            Op::Leaf(leaf) => {
                let (name, class) = match leaf.strip_prefix("live:") {
                    Some(rest) => (rest, InputClass::Parameter),
                    None => (leaf.strip_prefix("in.var.").unwrap_or(leaf), InputClass::View),
                };
                let component = ["x", "y", "z"].iter().position(|c| name.strip_suffix(c).is_some_and(|base| base.ends_with('.')));
                let (input, value_type) = match component {
                    Some(_) => (&name[..name.len() - 2], ValueType::Vector),
                    None => (name, ValueType::Float),
                };
                declare(input, class, Some(value_type));
                b.leaves.insert(leaf.clone(), LeafBinding { input: input.into(), component: component.map(|c| c as u8) });
            }
            Op::Tex(read) => {
                let engine = item.engine_textures.contains(&read.image);
                declare(&read.image, if engine { InputClass::EngineTexture } else { InputClass::Texture }, None);
                let layer = read.image.rsplit_once('_').map(|(layer, _)| layer.to_owned());
                b.textures.insert(read.image.clone(), TextureBinding { input: read.image.clone(), layer: layer.filter(|_| !engine) });
            }
            _ => {}
        }
    }
    b.inputs = inputs.into_values().collect();
    b
}

struct Done {
    graph: ShaderGraph,
    line: String,
    equal: bool,
    tidy_nodes: usize,
    scalar_nodes: usize,
    before_encode: [bool; 3],
    volumes: usize,
}

/// The tidy pass without its pattern step (`peephole`), which changes the rounding.
fn without_patterns(g: &Graph, surface: &Surface, b: &Bindings, meta: &Meta) -> Result<ShaderGraph, GraphError> {
    let run = || {
        let (t, roots) = vector::vectorize(g, surface, b)?;
        let (t, roots) = t.compact(&roots);
        emit::write(&t, &roots, &regions::assign(&t, &roots, b), b, meta)
    };
    // The walk of the scalar graph is recursive: it gets the stack that `tidy` gives it.
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(scope, run);
        let worker = worker.map_err(|e| GraphError::Malformed(e.to_string()))?;
        worker.join().map_err(|_| GraphError::Malformed("the tidy pass stopped with a panic".into()))?
    })
}

fn survey(item: &Item, trials: u64, tolerance: f32, exact: bool) -> Result<Done, GraphError> {
    let bytes = std::fs::read(&item.spv).map_err(|e| GraphError::Parse(format!("{}: {e}", item.spv)))?;
    let t = translate(&Module::parse(&bytes)?)?;
    let target = |name: &str| -> Result<[NodeId; 4], GraphError> {
        let scalars = t.outputs.get(name).ok_or_else(|| GraphError::Unsupported(format!("no output {name}")))?;
        scalars.as_slice().try_into().map_err(|_| GraphError::Unsupported(format!("{name} has {} scalars", scalars.len())))
    };
    let targets = [target("out.var.SV_TARGET0")?, target("out.var.SV_TARGET1")?, target("out.var.SV_TARGET2")?];
    let roots: Vec<NodeId> = targets.iter().flatten().copied().chain([t.discard]).collect();
    let (mut g, r) = specialize(item, &t.graph, &roots);
    let four = |at: usize| [r[at], r[at + 1], r[at + 2], r[at + 3]];
    let (surface, forms) = standard(&mut g, &Targets { normal: four(0), albedo: four(4), specular: four(8), discard: r[12] });
    let bindings = bind(item, &g, &surface.roots());
    let made_flat = |n: &NodeId| matches!(&g.node(*n).op, Op::Tex(read) if read.sampler.ends_with(MADE_FLAT));
    let volumes = g.live(&surface.roots()).iter().filter(|n| made_flat(n)).count();
    let meta = Meta {
        source: Source { spirv_hash: "survey".into(), translator_version: env!("CARGO_PKG_VERSION").into() },
        family: "Survey".into(),
        variant_key: if item.key.is_empty() { "survey".into() } else { item.key.clone() },
        lighting_type: LightingType::Standard,
    };
    let graph = if exact { without_patterns(&g, &surface, &bindings, &meta)? } else { tidy(&g, &surface, &bindings, &meta)? };
    let report = check(&g, &surface, &bindings, &graph, trials, tolerance)?;
    let calls = graph.ops.iter().filter(|op| op.op == OpKind::Call).count();
    let reads = graph.ops.iter().filter(|op| op.op == OpKind::Sample).count();
    let before_encode = [forms.albedo, forms.normal, forms.reflectance].map(|f| f == Form::BeforeEncode);
    let line = format!(
        "scalar {:4} tidy {:4} other pass {:>4}  regions {:2} calls {:2} texture reads {:2} (3-D made flat {volumes})  inputs {:2}  worst {:.1e} set aside {}{}",
        report.scalar_nodes,
        report.tidy_nodes,
        item.python_tidy_nodes.map_or("-".into(), |n| n.to_string()),
        graph.regions.len(),
        calls,
        reads,
        graph.inputs.len(),
        report.worst_error,
        report.set_aside,
        report.mismatches.first().map_or(String::new(), |m| format!("  DIFFERENT {m}")),
    );
    Ok(Done { equal: report.equal(), tidy_nodes: report.tidy_nodes, scalar_nodes: report.scalar_nodes, before_encode, line, graph, volumes })
}

fn median(v: &mut [usize]) -> usize {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

fn main() -> Result<(), Box<dyn Error>> {
    let (mut files, mut trials, mut tolerance, mut write, mut exact) = (Vec::new(), 40u64, 1e-3f32, None, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--trials" => trials = value()?.parse()?,
            "--tolerance" => tolerance = value()?.parse()?,
            "--write" => write = Some(value()?),
            "--exact" => (exact, tolerance) = (true, 0.0),
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        return Err("usage: tidy_survey <decisions.json>... [--trials N] [--tolerance X] [--exact] [--write <directory>]".into());
    }
    let (mut tidy_nodes, mut scalar_nodes, mut other, mut smaller) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let (mut different, mut refused, mut before_encode, mut with_volume) = (0, BTreeMap::<String, usize>::new(), [0usize; 3], 0);
    for file in &files {
        let items: Vec<Item> = serde_json::from_slice(&std::fs::read(file)?)?;
        for item in &items {
            if let Some(why) = &item.unsupported {
                println!("skip {:32} the decisions file has none: {why}", item.name);
                continue;
            }
            match survey(item, trials, tolerance, exact) {
                Ok(done) => {
                    println!("{} {:32} {}", if done.equal { "ok  " } else { "FAIL" }, item.name, done.line);
                    different += !done.equal as usize;
                    with_volume += (done.volumes > 0) as usize;
                    tidy_nodes.push(done.tidy_nodes);
                    scalar_nodes.push(done.scalar_nodes);
                    if let Some(n) = item.python_tidy_nodes {
                        other.push(n);
                        smaller += (done.tidy_nodes <= n) as usize;
                    }
                    for (count, hit) in before_encode.iter_mut().zip(done.before_encode) {
                        *count += hit as usize;
                    }
                    if let Some(dir) = &write {
                        std::fs::create_dir_all(dir)?;
                        let path = format!("{dir}/{}_{}.json", done.graph.variant_key, item.name);
                        std::fs::write(path, serde_json::to_string_pretty(&done.graph)?)?;
                    }
                }
                Err(e) => {
                    println!("not  {:32} {e}", item.name);
                    *refused.entry(e.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let done = tidy_nodes.len();
    println!("\n{done} tidy graphs, {different} differ from the scalar graph, {} not made", refused.values().sum::<usize>());
    println!(
        "median nodes: scalar {}, tidy {}, other pass {} ({} of {} materials: tidy is not larger)",
        median(&mut scalar_nodes),
        median(&mut tidy_nodes),
        median(&mut other),
        smaller,
        other.len()
    );
    println!("before the encode: albedo {}, normal {}, reflectance {} of {done}", before_encode[0], before_encode[1], before_encode[2]);
    println!("{with_volume} of {done} read a three-dimensional texture. The survey made it one flat read: their real count is larger.");
    for (why, count) in &refused {
        println!("not made, {count}: {why}");
    }
    std::process::exit((different > 0) as i32)
}
