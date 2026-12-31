//! Evaluator of a contract graph, with the 32-bit float arithmetic of the Blender nodes.
//!
//! [`evaluate`] computes the surface values of a [`ShaderGraph`] for the input
//! values that a [`GraphInputs`] gives. [`flat_node_count`] counts the Blender
//! nodes that the renderer sees. [`Val`] is a float or a vector.
//!
//! One table ([`scalar`]) has the rule of each float operation. The vector
//! operations apply the same rule to each component.
//! The evaluator assumes a graph that passed `validate`. A bad graph gives
//! [`Error::Malformed`], not a panic.
//!
//! Where IEEE arithmetic gives no finite number, the table has the rule of
//! Blender's Math node: `x / 0` is 0, the root of a negative is 0, a negative
//! base with a fractional exponent is 0. These rules are written from the
//! behaviour of the nodes. This crate does not measure them. The add-on at the tag
//! `last-material-builder` has the comparison in Blender
//! (`blender_addon/tests/shader_graph_eval.py`).

use std::collections::HashMap;

use crate::{Error, GraphInput, InputClass, Op, OpKind, OpOutputs, Ref, Region, ShaderGraph};
use crate::{Signature, ValueType};

/// A value of the contract: a float or a vector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Val {
    F(f32),
    V([f32; 3]),
}

impl Val {
    /// The three components; a float is used for all three.
    pub fn vector(self) -> [f32; 3] {
        match self {
            Val::F(x) => [x; 3],
            Val::V(v) => v,
        }
    }

    /// The float; `None` for a vector.
    pub fn float(self) -> Option<f32> {
        match self {
            Val::F(x) => Some(x),
            Val::V(_) => None,
        }
    }
}

/// Concrete values for the inputs of a contract graph.
pub trait GraphInputs {
    /// The value of the non-texture graph input `name`, of type `value_type`.
    fn value(&mut self, name: &str, value_type: ValueType) -> Val;
    /// A read of the texture input `name` at `uv`: red, green, blue, alpha.
    fn sample(&mut self, name: &str, uv: [f32; 3]) -> [f32; 4];
}

/// The surface values of one evaluation: name (as in `SurfaceOutputs::values()`) and value,
/// for each value that the graph has, in the order of `SurfaceOutputs::values()`.
pub type SurfaceValues = Vec<(&'static str, Val)>;

fn bad(message: impl Into<String>) -> Error {
    Error::Malformed(message.into())
}

fn flag(x: bool) -> f32 {
    if x { 1.0 } else { 0.0 }
}

/// The rule of each float operation. `None`: not a float operation, or a wrong operand count.
fn scalar(kind: OpKind, args: &[f32]) -> Option<f32> {
    use OpKind::*;
    Some(match (kind, args) {
        (Add, &[a, b]) => a + b,
        (Sub, &[a, b]) => a - b,
        (Mul, &[a, b]) => a * b,
        (Div, &[a, b]) => if b == 0.0 { 0.0 } else { a / b },
        (Min, &[a, b]) => a.min(b),
        (Max, &[a, b]) => a.max(b),
        (Pow, &[a, b]) => if a < 0.0 && b != b.floor() { 0.0 } else { a.powf(b) },
        (Lt, &[a, b]) => flag(a < b),
        (Gt, &[a, b]) => flag(a > b),
        (Sqrt, &[a]) => if a > 0.0 { a.sqrt() } else { 0.0 },
        (Abs, &[a]) => a.abs(),
        (Floor, &[a]) => a.floor(),
        (Fract, &[a]) => a - a.floor(),
        (Sin, &[a]) => a.sin(),
        (Cos, &[a]) => a.cos(),
        (Sign, &[a]) => if a > 0.0 { 1.0 } else if a < 0.0 { -1.0 } else { 0.0 },
        // The sign of the dividend, as C `fmod`.
        (Frem, &[a, b]) => if b == 0.0 { 0.0 } else { a % b },
        (Exp, &[a]) => a.exp(),
        (Log, &[a, base]) => {
            let d = base.ln();
            if a > 0.0 && base > 0.0 && d != 0.0 { a.ln() / d } else { 0.0 }
        }
        // Cycles svm_math (NODE_MATH_COMPARE) uses FLT_EPSILON.
        (Compare, &[a, b, e]) => flag(a == b || (a - b).abs() <= e.max(f32::EPSILON)),
        (Madd, &[a, b, c]) => a * b + c,
        (Clamp, &[x, low, high]) => x.max(low).min(high),
        (Mix, &[a, b, t]) => a * (1.0 - t) + b * t,
        (Smoothstep, &[e0, e1, x]) => {
            if e1 == e0 {
                0.0
            } else {
                let t = ((x - e0) / (e1 - e0)).max(0.0).min(1.0);
                t * t * (3.0 - 2.0 * t)
            }
        }
        _ => return None,
    })
}

/// The float operation that a vector operation applies to each component.
fn component_kind(kind: OpKind) -> Option<OpKind> {
    use OpKind::*;
    Some(match kind {
        Vadd => Add,
        Vsub => Sub,
        Vmul => Mul,
        Vdiv => Div,
        Vmin => Min,
        Vmax => Max,
        Vabs => Abs,
        Vfloor => Floor,
        Vfract => Fract,
        Vmadd => Madd,
        Vmix => Mix,
        _ => return None,
    })
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    let mut s = a[0] * b[0];
    s += a[1] * b[1];
    s += a[2] * b[2];
    s
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let d = dot(v, v);
    if d > 0.0 {
        let k = 1.0 / d.sqrt();
        [v[0] * k, v[1] * k, v[2] * k]
    } else {
        [0.0; 3]
    }
}

fn coerce(value: Val, want: ValueType) -> Result<Val, Error> {
    match (value, want) {
        (Val::F(x), ValueType::Vector) => Ok(Val::V([x; 3])),
        (Val::V(_), ValueType::Float) => Err(bad("a vector where a float is needed")),
        _ => Ok(value),
    }
}

/// The result of one operation.
enum Res {
    One(Val),
    Named(Vec<(String, Val)>),
}

type Results = HashMap<String, Res>;
type Sockets = HashMap<String, Val>;

struct Ctx<'g, 'i> {
    graph: &'g ShaderGraph,
    inputs: &'i mut dyn GraphInputs,
    cache: HashMap<String, Val>,
}

/// The region `name` among the first `visible` regions: a region calls earlier regions only.
fn find_region<'g>(
    graph: &'g ShaderGraph,
    name: &str,
    visible: usize,
) -> Result<(usize, &'g Region), Error> {
    graph
        .regions
        .iter()
        .take(visible)
        .enumerate()
        .find(|(_, r)| r.name == name)
        .ok_or_else(|| bad(format!("unknown region '{name}'")))
}

fn input_type(input: &GraphInput) -> Option<ValueType> {
    if let Some(t) = input.value_type {
        return Some(t);
    }
    match input.class {
        InputClass::MeshAttribute => input.attribute.map(|a| a.value_type()),
        InputClass::PaletteEntry => input.part.map(|p| p.value_type()),
        _ => None,
    }
}

impl Ctx<'_, '_> {
    fn resolve(&mut self, r: &Ref, results: &Results, sockets: &Sockets) -> Result<Val, Error> {
        match r {
            Ref::Float(x) => Ok(Val::F(*x as f32)),
            Ref::Vector(v) => Ok(Val::V([v[0] as f32, v[1] as f32, v[2] as f32])),
            Ref::Op { op, output } => match (results.get(op), output) {
                (Some(Res::One(v)), None) => Ok(*v),
                (Some(Res::Named(list)), Some(name)) => list
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| *v)
                    .ok_or_else(|| bad(format!("op '{op}' has no output '{name}'"))),
                (Some(_), _) => Err(bad(format!("wrong use of the output of op '{op}'"))),
                (None, _) => Err(bad(format!("unknown op '{op}'"))),
            },
            Ref::Input { input } => {
                if let Some(v) = self.cache.get(input) {
                    return Ok(*v);
                }
                let found = self.graph.inputs.iter().find(|i| &i.name == input);
                if found.is_some_and(|i| i.class.is_texture()) {
                    return Err(bad(format!("texture '{input}' used as a value")));
                }
                let t = found
                    .and_then(input_type)
                    .ok_or_else(|| bad(format!("input '{input}' is not a value")))?;
                let v = self.inputs.value(input, t);
                self.cache.insert(input.clone(), v);
                Ok(v)
            }
            Ref::Socket { socket } => sockets
                .get(socket)
                .copied()
                .ok_or_else(|| bad(format!("unknown socket '{socket}'"))),
        }
    }

    fn run_ops(&mut self, ops: &[Op], sockets: &Sockets, visible: usize) -> Result<Results, Error> {
        let mut results = Results::new();
        for op in ops {
            let res = self.exec(op, &results, sockets, visible)?;
            results.insert(op.id.clone(), res);
        }
        Ok(results)
    }

    fn exec(&mut self, op: &Op, results: &Results, sockets: &Sockets, visible: usize) -> Result<Res, Error> {
        let Signature::Fixed(types, outputs) = op.op.signature() else {
            return self.call(op, results, sockets, visible);
        };
        if op.args.len() != types.len() {
            return Err(bad(format!("op '{}': wrong operand count", op.id)));
        }
        let mut args = Vec::with_capacity(types.len());
        for (r, t) in op.args.iter().zip(types) {
            let v = self.resolve(r, results, sockets)?;
            args.push(coerce(v, *t)?);
        }
        let float = |i: usize| args.get(i).and_then(|v| v.float());
        let vector = |i: usize| args.get(i).map(|v| v.vector());
        let missing = || bad(format!("op '{}': wrong operands", op.id));
        let one = |v: Val| -> Result<Res, Error> { Ok(Res::One(v)) };
        match op.op {
            OpKind::Separate => {
                let v = vector(0).ok_or_else(missing)?;
                let names = ["x", "y", "z"];
                Ok(Res::Named(names.iter().zip(v).map(|(n, x)| (n.to_string(), Val::F(x))).collect()))
            }
            // The reference reader has one level per texture: it ignores the
            // level of `sample_level`.
            OpKind::Sample | OpKind::SampleLevel => {
                let uv = vector(0).ok_or_else(missing)?;
                let name = op.texture.as_deref().ok_or_else(missing)?;
                if !self.graph.inputs.iter().any(|i| i.name == name && i.class.is_texture()) {
                    return Err(bad(format!("unknown texture '{name}'")));
                }
                let [r, g, b, a] = self.inputs.sample(name, uv);
                Ok(Res::Named(vec![("color".into(), Val::V([r, g, b])), ("alpha".into(), Val::F(a))]))
            }
            OpKind::Combine => match (float(0), float(1), float(2)) {
                (Some(x), Some(y), Some(z)) => one(Val::V([x, y, z])),
                _ => Err(missing()),
            },
            OpKind::Dot => match (vector(0), vector(1)) {
                (Some(a), Some(b)) => one(Val::F(dot(a, b))),
                _ => Err(missing()),
            },
            OpKind::Normalize => one(Val::V(normalize(vector(0).ok_or_else(missing)?))),
            OpKind::Scale => match (vector(0), float(1)) {
                (Some(v), Some(f)) => one(Val::V([v[0] * f, v[1] * f, v[2] * f])),
                _ => Err(missing()),
            },
            kind => match (component_kind(kind), outputs) {
                (Some(base), _) => {
                    let mut out = [0.0; 3];
                    for (i, slot) in out.iter_mut().enumerate() {
                        let comps: Vec<f32> = args.iter().map(|v| v.vector()[i]).collect();
                        *slot = scalar(base, &comps).ok_or_else(missing)?;
                    }
                    one(Val::V(out))
                }
                (None, OpOutputs::One(_)) => {
                    let floats: Option<Vec<f32>> = args.iter().map(|v| v.float()).collect();
                    let x = floats.and_then(|f| scalar(kind, &f)).ok_or_else(missing)?;
                    one(Val::F(x))
                }
                _ => Err(missing()),
            },
        }
    }

    fn call(&mut self, op: &Op, results: &Results, sockets: &Sockets, visible: usize) -> Result<Res, Error> {
        let name = op.region.as_deref().ok_or_else(|| bad(format!("call '{}' has no region", op.id)))?;
        let (index, region) = find_region(self.graph, name, visible)?;
        if op.args.len() != region.inputs.len() {
            return Err(bad(format!("call '{}': wrong operand count", op.id)));
        }
        let mut inner = Sockets::new();
        for (r, socket) in op.args.iter().zip(&region.inputs) {
            let v = self.resolve(r, results, sockets)?;
            inner.insert(socket.name.clone(), coerce(v, socket.value_type)?);
        }
        let inner_results = self.run_ops(&region.ops, &inner, index)?;
        let mut named = Vec::with_capacity(region.outputs.len());
        for out in &region.outputs {
            let v = self.resolve(&out.value, &inner_results, &inner)?;
            named.push((out.name.clone(), coerce(v, out.value_type)?));
        }
        Ok(Res::Named(named))
    }
}

/// Compute the surface outputs of `graph`.
pub fn evaluate(graph: &ShaderGraph, inputs: &mut dyn GraphInputs) -> Result<SurfaceValues, Error> {
    let mut ctx = Ctx { graph, inputs, cache: HashMap::new() };
    let no_sockets = Sockets::new();
    let results = ctx.run_ops(&graph.ops, &no_sockets, graph.regions.len())?;
    let mut values = SurfaceValues::new();
    for (name, value_type, value) in graph.outputs.values() {
        if let Some(r) = value {
            let v = ctx.resolve(r, &results, &no_sockets)?;
            values.push((name, coerce(v, value_type)?));
        }
    }
    Ok(values)
}

fn count_nodes(graph: &ShaderGraph, ops: &[Op], visible: usize) -> Result<usize, Error> {
    let mut total = 0usize;
    for op in ops {
        if op.op == OpKind::Call {
            let name = op.region.as_deref().ok_or_else(|| bad(format!("call '{}' has no region", op.id)))?;
            let (index, region) = find_region(graph, name, visible)?;
            total = total.saturating_add(count_nodes(graph, &region.ops, index)?);
        } else {
            total = total.saturating_add(1);
        }
    }
    Ok(total)
}

/// Number of Blender nodes that the renderer sees for `graph`: each top-level operation
/// that is not a `call` counts 1; a `call` counts the nodes of its region (the same rule,
/// recursively), each time it is called.
pub fn flat_node_count(graph: &ShaderGraph) -> Result<usize, Error> {
    count_nodes(graph, &graph.ops, graph.regions.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        values: HashMap<String, Val>,
        asked: HashMap<String, usize>,
        samples: Vec<(String, [f32; 3])>,
    }

    impl GraphInputs for Fake {
        fn value(&mut self, name: &str, _: ValueType) -> Val {
            *self.asked.entry(name.to_string()).or_default() += 1;
            self.values.get(name).copied().unwrap_or(Val::F(0.0))
        }
        fn sample(&mut self, name: &str, uv: [f32; 3]) -> [f32; 4] {
            self.samples.push((name.to_string(), uv));
            [uv[0] + 1.0, uv[1], uv[2], 0.5]
        }
    }

    const INPUTS: &str = r#"[
        {"name": "Test Mask", "class": "parameter", "type": "float"},
        {"name": "Test UV", "class": "mesh_attribute", "type": "vector", "attribute": "uv"},
        {"name": "Test Map", "class": "texture", "encoding": "srgb"}]"#;

    fn build(regions: &str, ops: &str, outputs: &str) -> ShaderGraph {
        let text = format!(
            r#"{{"contract_version": 17, "source": {{"spirv_hash": "t", "translator_version": "t"}},
            "family": "Test", "variant_key": "t", "inputs": {INPUTS}, "regions": {regions},
            "ops": {ops}, "outputs": {{"lighting_type": "standard", {outputs}}}}}"#
        );
        crate::parse_graph(&text).expect("test graph is valid")
    }

    fn run(graph: &ShaderGraph) -> HashMap<&'static str, Val> {
        evaluate(graph, &mut Fake::default()).expect("evaluates").into_iter().collect()
    }

    fn one_op(op: &str, args: &[&str], out: &str) -> Val {
        let ops = format!(r#"[{{"id": "r", "op": "{op}", "args": [{}]}}]"#, args.join(","));
        run(&build("[]", &ops, &format!(r#""{out}": {{"op": "r"}}"#)))[out]
    }

    fn f(op: &str, args: &[f64]) -> f32 {
        let args: Vec<String> = args.iter().map(|x| format!("{x:?}")).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        one_op(op, &args, "smoothness").float().expect("float")
    }

    #[test]
    fn float_operations() {
        let cases: &[(&str, &[f64], f32)] = &[
            ("add", &[1.5, 2.0], 3.5),
            ("sub", &[1.5, 2.0], -0.5),
            ("mul", &[2.0, 3.0], 6.0),
            ("div", &[6.0, 3.0], 2.0),
            ("div", &[1.0, 0.0], 0.0),
            ("min", &[1.0, 2.0], 1.0),
            ("max", &[1.0, 2.0], 2.0),
            ("pow", &[2.0, 3.0], 8.0),
            ("pow", &[-8.0, 0.5], 0.0),
            ("pow", &[-2.0, 2.0], 4.0),
            ("lt", &[1.0, 2.0], 1.0),
            ("lt", &[2.0, 1.0], 0.0),
            ("gt", &[2.0, 1.0], 1.0),
            ("sqrt", &[9.0], 3.0),
            ("sqrt", &[-4.0], 0.0),
            ("abs", &[-2.5], 2.5),
            ("floor", &[-1.5], -2.0),
            ("fract", &[-1.25], 0.75),
            ("sin", &[0.0], 0.0),
            ("cos", &[0.0], 1.0),
            ("sign", &[-3.0], -1.0),
            ("sign", &[0.0], 0.0),
            ("sign", &[3.0], 1.0),
            ("frem", &[7.5, 2.0], 1.5),
            ("frem", &[-7.5, 2.0], -1.5),
            ("frem", &[7.5, -2.0], 1.5),
            ("frem", &[-7.5, -2.0], -1.5),
            ("frem", &[1.0, 0.0], 0.0),
            ("exp", &[0.0], 1.0),
            ("exp", &[-1.0], (-1.0f32).exp()),
            ("log", &[8.0, 2.0], 8.0f32.ln() / 2.0f32.ln()),
            ("log", &[0.0, 2.0], 0.0),
            ("log", &[-1.0, 2.0], 0.0),
            ("log", &[2.0, -1.0], 0.0),
            ("log", &[2.0, 1.0], 0.0),
            ("compare", &[1.0, 1.0, 0.0], 1.0),
            // Synthetic values: Compare uses FLT_EPSILON, not 1e-5.
            ("compare", &[0.0, f32::EPSILON as f64, 0.0], 1.0),
            ("compare", &[0.0, (f32::EPSILON * 2.0) as f64, 0.0], 0.0),
            ("compare", &[1.0, 1.5, 0.1], 0.0),
            ("compare", &[1.0, 1.5, 0.5], 1.0),
            ("madd", &[2.0, 3.0, 4.0], 10.0),
            ("clamp", &[5.0, 0.0, 1.0], 1.0),
            ("mix", &[1.0, 3.0, 0.5], 2.0),
            ("mix", &[0.0, 10.0, 2.0], 20.0),
            ("smoothstep", &[1.0, 1.0, 5.0], 0.0),
            ("smoothstep", &[0.0, 1.0, 0.5], 0.5),
            ("smoothstep", &[0.0, 2.0, 3.0], 1.0),
        ];
        for (op, args, want) in cases {
            assert_eq!(f(op, args), *want, "{op} {args:?}");
        }
    }

    #[test]
    fn vector_operations() {
        let v = |op: &str, args: &[&str]| one_op(op, args, "albedo").vector();
        assert_eq!(v("vadd", &["[1.0, 2.0, 3.0]", "1.0"]), [2.0, 3.0, 4.0]);
        assert_eq!(v("vdiv", &["[1.0, 2.0, 3.0]", "[0.0, 2.0, 1.0]"]), [0.0, 1.0, 3.0]);
        assert_eq!(v("vmix", &["[0.0, 0.0, 0.0]", "[2.0, 4.0, 6.0]", "0.5"]), [1.0, 2.0, 3.0]);
        assert_eq!(v("scale", &["[1.0, 2.0, 3.0]", "2.0"]), [2.0, 4.0, 6.0]);
        assert_eq!(v("normalize", &["[0.0, 0.0, 0.0]"]), [0.0; 3]);
        let n = v("normalize", &["[3.0, 0.0, 4.0]"]);
        assert!((n[0] - 0.6).abs() < 1e-6 && n[1] == 0.0 && (n[2] - 0.8).abs() < 1e-6);
        let d = one_op("dot", &["[1.0, 2.0, 3.0]", "[4.0, 5.0, 6.0]"], "smoothness");
        assert_eq!(d, Val::F(32.0));

        let ops = r#"[{"id": "s", "op": "separate", "args": [[1.0, 2.0, 3.0]]},
            {"id": "c", "op": "combine", "args": [{"op": "s", "output": "z"},
            {"op": "s", "output": "x"}, {"op": "s", "output": "y"}]}]"#;
        let g = build("[]", ops, r#""albedo": {"op": "c"}"#);
        assert_eq!(run(&g)["albedo"], Val::V([3.0, 1.0, 2.0]));
    }

    #[test]
    fn regions_call_and_nest() {
        let regions = r#"[
            {"name": "Test Twice", "inputs": [{"name": "X", "type": "float"}],
             "ops": [{"id": "m", "op": "mul", "args": [{"socket": "X"}, 2.0]}],
             "outputs": [{"name": "R", "type": "float", "value": {"op": "m"}}]},
            {"name": "Test Outer", "inputs": [{"name": "Y", "type": "float"}],
             "ops": [{"id": "c", "op": "call", "args": [{"socket": "Y"}], "region": "Test Twice"},
                     {"id": "a", "op": "add", "args": [{"op": "c", "output": "R"}, 1.0]}],
             "outputs": [{"name": "R", "type": "float", "value": {"op": "a"}}]}]"#;
        let ops = r#"[{"id": "c1", "op": "call", "args": [3.0], "region": "Test Outer"},
            {"id": "c2", "op": "call", "args": [5.0], "region": "Test Outer"}]"#;
        let outputs = r#""smoothness": {"op": "c1", "output": "R"}, "alpha": {"op": "c2", "output": "R"}"#;
        let r = run(&build(regions, ops, outputs));
        assert_eq!(r["smoothness"], Val::F(7.0));
        assert_eq!(r["alpha"], Val::F(11.0));
    }

    #[test]
    fn sample_and_input_cache() {
        let ops = r#"[{"id": "s", "op": "sample", "args": [{"input": "Test UV"}], "texture": "Test Map"},
            {"id": "a", "op": "add", "args": [{"input": "Test Mask"}, {"input": "Test Mask"}]}]"#;
        let outputs = r#""albedo": {"op": "s", "output": "color"}, "alpha": {"op": "s", "output": "alpha"},
            "smoothness": {"op": "a"}"#;
        let g = build("[]", ops, outputs);
        let mut fake = Fake::default();
        fake.values.insert("Test UV".into(), Val::V([0.25, 0.5, 0.75]));
        fake.values.insert("Test Mask".into(), Val::F(1.5));
        let r: HashMap<_, _> = evaluate(&g, &mut fake).expect("evaluates").into_iter().collect();
        assert_eq!(fake.samples, vec![("Test Map".to_string(), [0.25, 0.5, 0.75])]);
        assert_eq!(r["albedo"], Val::V([1.25, 0.5, 0.75]));
        assert_eq!(r["alpha"], Val::F(0.5));
        assert_eq!(r["smoothness"], Val::F(3.0));
        assert_eq!(fake.asked["Test Mask"], 1);
        assert_eq!(fake.asked["Test UV"], 1);
    }

    #[test]
    fn node_count_counts_each_call() {
        let regions = r#"[{"name": "Test Three", "inputs": [{"name": "X", "type": "float"}],
            "ops": [{"id": "a1", "op": "add", "args": [{"socket": "X"}, 1.0]},
                    {"id": "a2", "op": "add", "args": [{"op": "a1"}, 1.0]},
                    {"id": "a3", "op": "add", "args": [{"op": "a2"}, 1.0]}],
            "outputs": [{"name": "R", "type": "float", "value": {"op": "a3"}}]}]"#;
        let ops = r#"[{"id": "t1", "op": "add", "args": [1.0, 2.0]},
            {"id": "t2", "op": "add", "args": [{"op": "t1"}, 1.0]},
            {"id": "c1", "op": "call", "args": [{"op": "t2"}], "region": "Test Three"},
            {"id": "c2", "op": "call", "args": [{"op": "c1", "output": "R"}], "region": "Test Three"}]"#;
        let g = build(regions, ops, r#""smoothness": {"op": "c2", "output": "R"}"#);
        assert_eq!(flat_node_count(&g), Ok(8));
        assert_eq!(run(&g)["smoothness"], Val::F(10.0));
    }

    #[test]
    fn unknown_reference_is_an_error() {
        let ops = r#"[{"id": "a", "op": "add", "args": [1.0, 2.0]}]"#;
        let mut g = build("[]", ops, r#""smoothness": {"op": "a"}"#);
        g.ops[0].args[0] = Ref::Op { op: "missing".into(), output: None };
        let result = evaluate(&g, &mut Fake::default());
        assert!(matches!(result, Err(Error::Malformed(_))));
    }
}
