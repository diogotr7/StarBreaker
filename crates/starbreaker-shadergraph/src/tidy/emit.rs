//! The tidy graph as a contract file.
//!
//! [`write`] makes a [`ShaderGraph`] from a [`Tidy`] graph and the place of
//! each node ([`Parts`]). Each part becomes a [`Region`], and the top level
//! holds only the `call` of each part and the `sample` of each material
//! texture. A region reads material data through its inputs, as the contract
//! demands.
//!
//! The names inside a region do not depend on where it is used. So two parts
//! of one class with equal content (the steps of a parallax search) give equal regions:
//! the file stores the region one time and calls it from each place.

use std::collections::{BTreeSet, HashMap};

use super::ir::{Roots, TOp, TRef, Tidy};
use super::regions::{Parts, Place};
use super::{Bindings, Meta};
use crate::{
    CONTRACT_VERSION, Error, Op, OpKind, Ref, Region, RegionOutput, ShaderGraph, Socket, SurfaceOutputs, ValueType,
};

/// One result of a node.
type Value = (u32, u8);

/// What an input of a region carries.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Source {
    Input(String),
    Value(Value),
}

/// A part while its region is written.
struct Body {
    region: Region,
    sources: Vec<Source>,
    /// Node of the part to the id of its operation.
    ids: HashMap<u32, String>,
}

struct Writer<'a> {
    t: &'a Tidy,
    b: &'a Bindings,
    parts: &'a Parts,
    /// The top-level operand for each value that leaves its part or is a texture read.
    top: HashMap<Value, Ref>,
    /// Class name of the part and name of the output, for the names of the inputs that read it.
    labels: HashMap<Value, String>,
}

fn result_name(t: &Tidy, (n, out): Value) -> Option<String> {
    let names: &[&str] = match t.node(n).op {
        TOp::Sample(_) => &["color", "alpha"],
        TOp::Math(OpKind::Separate) => &["x", "y", "z"],
        _ => return None,
    };
    names.get(out as usize).map(|s| (*s).to_owned())
}

/// A texture read with only its coordinates is `sample`; one with a level
/// after them is `sample_level`.
fn sample_kind(operands: usize) -> OpKind {
    if operands == 2 { OpKind::SampleLevel } else { OpKind::Sample }
}

fn value_type(vector: bool) -> ValueType {
    if vector { ValueType::Vector } else { ValueType::Float }
}

fn constant(r: TRef) -> Option<Ref> {
    match r {
        TRef::F(x) => Some(Ref::Float(f32::from_bits(x) as f64)),
        TRef::V(v) => Some(Ref::Vector(v.map(|x| f32::from_bits(x) as f64))),
        TRef::N(..) => None,
    }
}

/// `name`, or `name 2`, `name 3` ... when it is taken.
fn unique(name: String, taken: &mut BTreeSet<String>) -> String {
    let mut out = name.clone();
    let mut k = 1;
    while !taken.insert(out.clone()) {
        k += 1;
        out = format!("{name} {k}");
    }
    out
}

impl Writer<'_> {
    fn is_material(&self, input: &str) -> bool {
        self.b.inputs.iter().any(|i| i.name == input && i.class.is_material_data())
    }

    /// An operand at the top level.
    fn top_ref(&self, r: TRef) -> Result<Ref, Error> {
        let TRef::N(n, out) = r else { return constant(r).ok_or_else(|| Error::Malformed("constant".into())) };
        if let TOp::Input { name, .. } = &self.t.node(n).op {
            return Ok(Ref::Input { input: name.clone() });
        }
        self.top.get(&(n, out)).cloned().ok_or_else(|| Error::Malformed(format!("node {n} is read before it is written")))
    }

    /// An operand in the region of `body`: an input of the region for all that comes from outside.
    fn region_ref(&self, r: TRef, part: u32, body: &mut Body, taken: &mut BTreeSet<String>) -> Ref {
        let TRef::N(n, out) = r else { return constant(r).unwrap_or(Ref::Float(0.0)) };
        let source = match &self.t.node(n).op {
            TOp::Input { name, .. } if !self.is_material(name) => return Ref::Input { input: name.clone() },
            TOp::Input { name, .. } => Source::Input(name.clone()),
            _ if self.parts.place[n as usize] == Place::Part(part) => {
                return Ref::Op { op: body.ids[&n].clone(), output: result_name(self.t, (n, out)) };
            }
            _ => Source::Value((n, out)),
        };
        let at = body.sources.iter().position(|s| *s == source).unwrap_or_else(|| {
            let name = match &source {
                Source::Input(name) => name.clone(),
                Source::Value(v) => self.labels.get(v).cloned().unwrap_or_else(|| "Value".to_owned()),
            };
            let socket = Socket { name: unique(name, taken), value_type: value_type(self.t.is_vector(r)) };
            body.region.inputs.push(socket);
            body.sources.push(source);
            body.sources.len() - 1
        });
        Ref::Socket { socket: body.region.inputs[at].name.clone() }
    }
}

/// The contract file of a tidy graph. Every node of `t` must be live.
pub fn write(t: &Tidy, roots: &Roots, parts: &Parts, b: &Bindings, meta: &Meta) -> Result<ShaderGraph, Error> {
    let count = t.nodes.len() as u32;
    let names = parts.names(roots);
    // The values that are read outside their part.
    let mut leaves: Vec<BTreeSet<Value>> = vec![BTreeSet::new(); parts.parts.len()];
    let mut note = |r: TRef, reader: Option<Place>| {
        if let TRef::N(n, out) = r {
            if let Place::Part(p) = parts.place[n as usize] {
                if reader != Some(Place::Part(p)) {
                    leaves[p as usize].insert((n, out));
                }
            }
        }
    };
    for n in 0..count {
        t.node(n).args.iter().for_each(|&a| note(a, Some(parts.place[n as usize])));
    }
    roots.iter().for_each(|&(_, r, _)| note(r, None));

    // Parts and texture reads in an order where each comes after what it reads.
    let vertex = |n: u32| match parts.place[n as usize] {
        Place::Part(p) => Some(p),
        Place::Top => Some(parts.parts.len() as u32 + n),
        Place::Input => None,
    };
    let mut members: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut reads: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    for n in 0..count {
        let Some(v) = vertex(n) else { continue };
        members.entry(v).or_default().push(n);
        let before = t.node(n).args.iter().filter_map(|r| if let TRef::N(a, _) = r { vertex(*a) } else { None });
        reads.entry(v).or_default().extend(before.filter(|&a| a != v));
    }
    let mut waiting: BTreeSet<(u32, u32)> = members.iter().map(|(&v, nodes)| (nodes[0], v)).collect();
    let mut done: BTreeSet<u32> = BTreeSet::new();

    let mut w = Writer { t, b, parts, top: HashMap::new(), labels: HashMap::new() };
    let mut graph_ops: Vec<Op> = Vec::new();
    let mut regions: Vec<Region> = Vec::new();
    let mut stored: HashMap<String, String> = HashMap::new(); // content of a region to its name
    while !waiting.is_empty() {
        let Some(&(first, v)) = waiting.iter().find(|(_, v)| reads[v].iter().all(|a| done.contains(a))) else {
            return Err(Error::Malformed("the regions make a loop".into()));
        };
        waiting.remove(&(first, v));
        done.insert(v);
        let id = format!("n{}", graph_ops.len() + 1);
        let plain = |kind, args, texture, region| Op { id: id.clone(), op: kind, args, texture, region, label: None };
        if parts.place[first as usize] == Place::Top {
            let node = t.node(first);
            let TOp::Sample(texture) = &node.op else { return Err(Error::Malformed("a top-level node is no texture read".into())) };
            let args = node.args.iter().map(|&a| w.top_ref(a)).collect::<Result<Vec<_>, _>>()?;
            for (out, name) in ["color", "alpha"].into_iter().enumerate() {
                w.top.insert((first, out as u8), Ref::Op { op: id.clone(), output: Some(name.to_owned()) });
                w.labels.insert((first, out as u8), format!("{texture} {}", if out == 0 { "Color" } else { "Alpha" }));
            }
            graph_ops.push(plain(sample_kind(node.args.len()), args, Some(texture.clone()), None));
            continue;
        }
        let name = names[v as usize].clone();
        let mut body = Body {
            region: Region { name: name.clone(), inputs: Vec::new(), ops: Vec::new(), outputs: Vec::new() },
            sources: Vec::new(),
            ids: HashMap::new(),
        };
        let mut taken = BTreeSet::new();
        for &n in &members[&v] {
            let node = t.node(n);
            let args: Vec<Ref> = node.args.iter().map(|&a| w.region_ref(a, v, &mut body, &mut taken)).collect();
            let op_id = format!("n{}", body.region.ops.len() + 1);
            let (kind, texture) = match &node.op {
                TOp::Math(kind) => (*kind, None),
                TOp::Sample(texture) => (sample_kind(node.args.len()), Some(texture.clone())),
                TOp::Input { .. } => return Err(Error::Malformed("an input in a region".into())),
            };
            body.region.ops.push(Op { id: op_id.clone(), op: kind, args, texture, region: None, label: None });
            body.ids.insert(n, op_id);
        }
        // Outputs: a surface value has its name, the others a number.
        let class = parts.class_name(parts.parts[v as usize].0, roots);
        let (mut out_names, mut numbered) = (BTreeSet::new(), HashMap::new());
        let mut outputs: Vec<(Value, String)> = Vec::new();
        for &value in &leaves[v as usize] {
            let vector = t.is_vector(TRef::N(value.0, value.1));
            let root = roots.iter().find(|r| r.1 == TRef::N(value.0, value.1)).map(|r| r.0.to_owned());
            let name = root.unwrap_or_else(|| {
                let word = if vector { "Vector" } else { "Value" };
                let k: &mut u32 = numbered.entry(vector).or_insert(0);
                *k += 1;
                format!("{word} {k}")
            });
            let name = unique(name, &mut out_names);
            let op = body.ids.get(&value.0).cloned().ok_or_else(|| Error::Malformed("an output is not in its part".into()))?;
            let reference = Ref::Op { op, output: result_name(t, value) };
            body.region.outputs.push(RegionOutput { name: name.clone(), value_type: value_type(vector), value: reference });
            w.labels.insert(value, format!("{class} {name}"));
            outputs.push((value, name));
        }
        // A region with equal content is stored one time. Only for parts of one
        // class: a surface value is not made by the region of another one.
        let content = serde_json::to_string(&(&class, &body.region.inputs, &body.region.ops, &body.region.outputs))
            .map_err(|e| Error::Malformed(e.to_string()))?;
        let region_name = match stored.get(&content) {
            Some(existing) => existing.clone(),
            None => {
                stored.insert(content, name.clone());
                regions.push(body.region);
                name
            }
        };
        let mut args = Vec::with_capacity(body.sources.len());
        for source in &body.sources {
            args.push(match source {
                Source::Input(input) => Ref::Input { input: input.clone() },
                Source::Value((n, out)) => w.top_ref(TRef::N(*n, *out))?,
            });
        }
        for (value, name) in outputs {
            w.top.insert(value, Ref::Op { op: id.clone(), output: Some(name) });
        }
        graph_ops.push(plain(OpKind::Call, args, None, Some(region_name)));
    }

    let mut surface: HashMap<&str, Ref> = HashMap::new();
    for &(name, r, _) in roots {
        surface.insert(name, w.top_ref(r)?);
    }
    let used: BTreeSet<&str> = t
        .nodes
        .iter()
        .filter_map(|n| match &n.op {
            TOp::Input { name, .. } | TOp::Sample(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    Ok(ShaderGraph {
        contract_version: CONTRACT_VERSION,
        source: meta.source.clone(),
        family: meta.family.clone(),
        variant_key: meta.variant_key.clone(),
        inputs: b.inputs.iter().filter(|i| used.contains(i.name.as_str())).cloned().collect(),
        regions,
        ops: graph_ops,
        outputs: SurfaceOutputs {
            lighting_type: meta.lighting_type,
            albedo: surface.remove("albedo"),
            normal: surface.remove("normal"),
            smoothness: surface.remove("smoothness"),
            reflectance: surface.remove("reflectance"),
            emission: surface.remove("emission"),
            alpha: surface.remove("alpha"),
            discard: surface.remove("discard"),
            cloth: surface.remove("cloth"),
            specular_weight: surface.remove("specular_weight"),
            transmission: surface.remove("transmission"),
            refraction: surface.remove("refraction"),
            transmittance: surface.remove("transmittance"),
            translucency: surface.remove("translucency"),
            grass: surface.remove("grass"),
            coat: surface.remove("coat"),
            hair_tangent: surface.remove("hair_tangent"),
            hair_exponent: surface.remove("hair_exponent"),
            hair_colour: surface.remove("hair_colour"),
            hair_tangent_secondary: surface.remove("hair_tangent_secondary"),
            hair_exponent_secondary: surface.remove("hair_exponent_secondary"),
            hair_colour_secondary: surface.remove("hair_colour_secondary"),
        },
    })
}
