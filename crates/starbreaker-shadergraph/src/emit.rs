//! The scalar graph of one variant as a contract file ([`ShaderGraph`]).
//!
//! [`emit`] writes one float operation for each scalar node, at the top
//! level, with no regions. It is the plain form: a valid file with the same
//! numbers as the scalar graph. Vector operations and regions are the work
//! of a later pass.
//!
//! - A live input of the variant becomes a `parameter`, `packed_field` or
//!   `palette_entry` input. A pixel input becomes the `mesh_attribute` that
//!   the vertex stage says it is ([`MeshSource`]). A leaf of the view becomes
//!   a `view` input.
//! - A condition is a float (1 or 0), `and` is a product, `or` a maximum, and
//!   a select is a mix.
//! - A texture read is a `sample`. [`TextureInput`] says how the channels of
//!   the exported image give the channels that the shader reads, and how a
//!   clamp sampler and a 3-D texture (an atlas of its slices) are read.
//! - What Blender has no node for is refused with the reason: an integer
//!   operation on a live value, a logarithm, a screen derivative that is not
//!   for a texture read, a pixel input or a texture with no binding.

use std::collections::{BTreeMap, HashMap};

use rspirv::spirv::BuiltIn;

use crate::Error;
use crate::binding::MeshSource;
use crate::contract::{
    CONTRACT_VERSION, Encoding, GraphInput, InputClass, LightingType, MeshAttribute, Op, OpKind, PalettePart, Ref,
    ShaderGraph, Source, SurfaceOutputs, ValueType,
};
use crate::graph::{self, Graph, Kind, NodeId, ScalarOp};
use crate::tidy::Surface;
use crate::variant::{LIVE_PREFIX, LiveClass, Variant};

/// The text of `source.translator_version`. A change to what [`emit`] writes
/// for the same variant gets a new text.
pub const TRANSLATOR_VERSION: &str = "flat-2";

/// Where one channel that the shader reads is in the exported image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Channel {
    /// A colour channel of the image (0 to 2), after the decode of the encoding.
    Color(u8),
    Alpha,
    /// The image does not have the channel.
    Constant(f32),
}

/// One texture of the shader and the image that the export gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureInput {
    /// Name of the graph input.
    pub name: String,
    /// `Texture` or `EngineTexture`.
    pub class: InputClass,
    pub encoding: Encoding,
    /// For each channel that the shader's sampler returns.
    pub channels: [Channel; 4],
    /// The sampler does not repeat: the coordinates stay this far from the
    /// edges of the image (half a pixel, in U and in V).
    pub clamp: Option<[f32; 2]>,
    /// The shader's texture is 3-D with this width, height and depth. The
    /// image is an atlas: the slices side by side along U.
    pub volume: Option<[u32; 3]>,
}

/// What [`emit`] writes a graph from.
pub struct Emit<'a> {
    pub family: &'a str,
    pub variant_key: &'a str,
    pub spirv_hash: &'a str,
    pub variant: &'a Variant,
    /// Nodes of `variant.graph`.
    pub surface: &'a Surface,
    /// Leaf name of a pixel input to what it is.
    pub mesh: &'a BTreeMap<String, MeshSource>,
    /// Shader texture name to its image.
    pub textures: &'a BTreeMap<String, TextureInput>,
    /// Prefixes of the leaves that are data of the view.
    pub view_prefixes: &'a [String],
    pub lighting_type: LightingType,
}

fn unsupported(why: impl Into<String>) -> Error {
    Error::Unsupported(why.into())
}

fn attribute_name(attribute: MeshAttribute) -> &'static str {
    match attribute {
        MeshAttribute::Uv => "uv",
        MeshAttribute::Uv2 => "uv2",
        MeshAttribute::Tangent => "tangent",
        MeshAttribute::Bitangent => "bitangent",
        MeshAttribute::Normal => "normal",
        MeshAttribute::Position => "position",
        MeshAttribute::Color => "color",
        MeshAttribute::ColorAlpha => "color_alpha",
        MeshAttribute::FrontFacing => "front_facing",
    }
}

const COMPONENTS: [&str; 3] = ["x", "y", "z"];

/// The channels of one texture read.
enum Sampled {
    One { sample: String },
    /// Two slices of a volume, and the weight of the second.
    Two { samples: [String; 2], weight: Ref },
}

struct Writer<'a> {
    e: &'a Emit<'a>,
    inputs: Vec<GraphInput>,
    ops: Vec<Op>,
    /// Vector input name, or sample id, to its `separate` operation.
    separated: HashMap<String, String>,
    refs: HashMap<NodeId, Ref>,
    samples: HashMap<NodeId, (Sampled, &'a TextureInput)>,
}

impl<'a> Writer<'a> {
    fn push(&mut self, op: OpKind, args: Vec<Ref>) -> Ref {
        self.push_op(op, args, None)
    }

    fn push_op(&mut self, op: OpKind, args: Vec<Ref>, texture: Option<String>) -> Ref {
        let id = format!("n{}", self.ops.len());
        self.ops.push(Op { id: id.clone(), op, args, texture, region: None, label: None });
        Ref::Op { op: id, output: None }
    }

    fn id(r: &Ref) -> String {
        match r {
            Ref::Op { op, .. } => op.clone(),
            _ => unreachable!("push gives an operation"),
        }
    }

    /// One named result of the `separate` of `value`, made one time for `key`.
    fn component(&mut self, key: &str, value: Ref, component: u8) -> Ref {
        let op = match self.separated.get(key) {
            Some(op) => op.clone(),
            None => {
                let op = Self::id(&self.push(OpKind::Separate, vec![value]));
                self.separated.insert(key.to_owned(), op.clone());
                op
            }
        };
        Ref::Op { op, output: Some(COMPONENTS[component as usize % 3].to_owned()) }
    }

    /// Declare the input, or check that it is the same as before.
    fn declare(&mut self, input: GraphInput) -> Result<(), Error> {
        match self.inputs.iter().find(|i| i.name == input.name) {
            Some(known) if *known == input => Ok(()),
            Some(_) => Err(Error::Malformed(format!("two different inputs have the name {}", input.name))),
            None => {
                self.inputs.push(input);
                Ok(())
            }
        }
    }

    /// The reference of a value input, or of one component of a vector input.
    fn value_input(&mut self, mut input: GraphInput, component: Option<u8>) -> Result<Ref, Error> {
        let fixed = match (input.attribute, input.part) {
            (Some(a), _) => Some(a.value_type()),
            (_, Some(p)) => Some(p.value_type()),
            _ => None,
        };
        let ty = fixed.unwrap_or(if component.is_some() { ValueType::Vector } else { ValueType::Float });
        input.value_type = Some(ty);
        let name = input.name.clone();
        self.declare(input)?;
        let whole = Ref::Input { input: name.clone() };
        Ok(match (ty, component) {
            (ValueType::Vector, Some(c)) => self.component(&name, whole, c),
            (ValueType::Float, None | Some(0)) => whole,
            _ => return Err(Error::Malformed(format!("the input {name} is read as a float and as a vector"))),
        })
    }

    fn leaf(&mut self, name: &str) -> Result<Ref, Error> {
        let blank = |name: &str, class| GraphInput {
            name: name.to_owned(),
            class,
            value_type: None,
            encoding: None,
            attribute: None,
            entry: None,
            part: None,
        };
        if name.starts_with(LIVE_PREFIX) {
            let live = &self.e.variant.live.get(name).ok_or_else(|| Error::Malformed(format!("no input for {name}")))?.live;
            let mut input = blank(&live.name, InputClass::Parameter);
            match live.class {
                LiveClass::Parameter => {}
                LiveClass::PackedField => input.class = InputClass::PackedField,
                LiveClass::Palette { entry, part } => {
                    (input.class, input.entry, input.part) = (InputClass::PaletteEntry, Some(entry), Some(part));
                    if (part == PalettePart::Gloss) != live.component.is_none() {
                        return Err(Error::Malformed(format!("the palette input {} has the wrong type", live.name)));
                    }
                }
            }
            return self.value_input(input, live.component);
        }
        let front_facing = format!("builtin.{}", BuiltIn::FrontFacing as u32);
        let source = match self.e.mesh.get(name) {
            Some(MeshSource::Attribute { attribute, component }) => Some((*attribute, *component)),
            None if name == front_facing => Some((MeshAttribute::FrontFacing, 0)),
            _ => None,
        };
        if let Some((attribute, component)) = source {
            let mut input = blank(attribute_name(attribute), InputClass::MeshAttribute);
            input.attribute = Some(attribute);
            return self.value_input(input, Some(component));
        }
        if self.e.view_prefixes.iter().any(|p| name.starts_with(p.as_str())) {
            return match name.rsplit_once('.') {
                Some((base, c)) if COMPONENTS.contains(&c) => {
                    let component = COMPONENTS.iter().position(|x| *x == c).map(|i| i as u8);
                    self.value_input(blank(base, InputClass::View), component)
                }
                Some((_, "w")) => Err(unsupported(format!("fourth component of a view value: {name}"))),
                _ => self.value_input(blank(name, InputClass::View), None),
            };
        }
        Err(unsupported(format!("pixel input without a binding: {name}")))
    }

    fn scalar(&mut self, op: ScalarOp, a: Vec<Ref>) -> Result<Ref, Error> {
        use ScalarOp::*;
        let direct = match op {
            Add => OpKind::Add,
            Sub => OpKind::Sub,
            Mul | LAnd => OpKind::Mul,
            Div => OpKind::Div,
            Abs => OpKind::Abs,
            Min => OpKind::Min,
            Max | LOr => OpKind::Max,
            Sqrt => OpKind::Sqrt,
            Pow => OpKind::Pow,
            Floor => OpKind::Floor,
            Fract => OpKind::Fract,
            Sin => OpKind::Sin,
            Cos => OpKind::Cos,
            Sign => OpKind::Sign,
            Mix => OpKind::Mix,
            Clamp => OpKind::Clamp,
            SmoothStep => OpKind::Smoothstep,
            Fma => OpKind::Madd,
            FLt => OpKind::Lt,
            FGt => OpKind::Gt,
            _ => {
                let [x, y] = [a.first().cloned(), a.get(1).cloned()];
                let (x, y) = (x.unwrap_or(Ref::Float(0.0)), y.unwrap_or(Ref::Float(0.0)));
                let not = |w: &mut Self, r: Ref| w.push(OpKind::Sub, vec![Ref::Float(1.0), r]);
                return Ok(match op {
                    Neg => self.push(OpKind::Mul, vec![x, Ref::Float(-1.0)]),
                    Exp2 => self.push(OpKind::Pow, vec![Ref::Float(2.0), x]),
                    LNot => not(self, x),
                    // "Not greater" and "not less": the same as the shader for all numbers.
                    FLe => {
                        let gt = self.push(OpKind::Gt, vec![x, y]);
                        not(self, gt)
                    }
                    FGe => {
                        let lt = self.push(OpKind::Lt, vec![x, y]);
                        not(self, lt)
                    }
                    FEq => self.push(OpKind::Compare, vec![x, y, Ref::Float(0.0)]),
                    FNe => {
                        let eq = self.push(OpKind::Compare, vec![x, y, Ref::Float(0.0)]);
                        not(self, eq)
                    }
                    IAdd | ISub | IMul | INeg | SDiv | SRem | UMod | Shr | Shl | Sar | BAnd | BOr | IEq | INe | ULt | ULe | UGt | UGe | SLt
                    | SLe | SGt | SGe | U2F | S2F | F2U | F2S | Half | Bits2F | F2Bits => {
                        return Err(unsupported(format!("integer operation on a live value: {op:?}")));
                    }
                    // The contract has no operation for these: a remainder, an
                    // exponential, a logarithm, and each operation that a later
                    // translator adds.
                    _ => return Err(unsupported(format!("operation with no node: {op:?}"))),
                });
            }
        };
        Ok(self.push(direct, a))
    }

    fn sample(&mut self, t: &TextureInput, u: Ref, v: Ref) -> String {
        let uv = self.push(OpKind::Combine, vec![u, v, Ref::Float(0.0)]);
        Self::id(&self.push_op(OpKind::Sample, vec![uv], Some(t.name.clone())))
    }

    fn clamp(&mut self, x: Ref, margin: f64) -> Ref {
        self.push(OpKind::Clamp, vec![x, Ref::Float(margin), Ref::Float(1.0 - margin)])
    }

    fn texture(&mut self, node: NodeId, read: &graph::TexRead, coords: &[Ref]) -> Result<(), Error> {
        // One texel with no filter, at integer positions: the contract has no such read.
        if read.mode == graph::TexMode::Fetch {
            return Err(unsupported(format!("texture {} is read by a texel fetch", read.image)));
        }
        let t = self.e.textures.get(&read.image).ok_or_else(|| unsupported(format!("texture without a file: {}", read.image)))?;
        let input = GraphInput {
            name: t.name.clone(),
            class: t.class,
            value_type: None,
            encoding: Some(t.encoding),
            attribute: None,
            entry: None,
            part: None,
        };
        self.declare(input)?;
        let sampled = match (t.volume, coords) {
            (None, [u, v]) => {
                let (mut u, mut v) = (u.clone(), v.clone());
                if let Some([mu, mv]) = t.clamp {
                    (u, v) = (self.clamp(u, mu as f64), self.clamp(v, mv as f64));
                }
                Sampled::One { sample: self.sample(t, u, v) }
            }
            (Some([width, height, depth]), [u, v, w]) if width > 0 && height > 0 && depth > 0 => {
                // The sampler interpolates and does not repeat. In a slice:
                // stay half a pixel inside. Between slices: two reads.
                let depth = depth as f64;
                let u = self.clamp(u.clone(), 0.5 / width as f64);
                let v = self.clamp(v.clone(), 0.5 / height as f64);
                let z = self.push(OpKind::Madd, vec![w.clone(), Ref::Float(depth), Ref::Float(-0.5)]);
                let z = self.push(OpKind::Clamp, vec![z, Ref::Float(0.0), Ref::Float(depth - 1.0)]);
                let low = self.push(OpKind::Floor, vec![z.clone()]);
                let weight = self.push(OpKind::Sub, vec![z, low.clone()]);
                let high = self.push(OpKind::Add, vec![low.clone(), Ref::Float(1.0)]);
                let high = self.push(OpKind::Min, vec![high, Ref::Float(depth - 1.0)]);
                let slice = |w: &mut Self, index: Ref| {
                    let x = w.push(OpKind::Add, vec![index, u.clone()]);
                    let x = w.push(OpKind::Div, vec![x, Ref::Float(depth)]);
                    w.sample(t, x, v.clone())
                };
                Sampled::Two { samples: [slice(self, low), slice(self, high)], weight }
            }
            _ => return Err(unsupported(format!("texture with {} coordinates: {}", coords.len(), read.image))),
        };
        self.samples.insert(node, (sampled, t));
        Ok(())
    }

    fn sample_channel(&mut self, sample: &str, channel: Channel) -> Ref {
        match channel {
            Channel::Color(c) => {
                let color = Ref::Op { op: sample.to_owned(), output: Some("color".to_owned()) };
                self.component(sample, color, c)
            }
            Channel::Alpha => Ref::Op { op: sample.to_owned(), output: Some("alpha".to_owned()) },
            Channel::Constant(v) => Ref::Float(v as f64),
        }
    }

    fn channel(&mut self, tex: NodeId, channel: u8) -> Result<Ref, Error> {
        let (sampled, t) = self.samples.get(&tex).ok_or_else(|| Error::Malformed("a channel of no texture read".into()))?;
        let layout = t.channels[channel as usize % 4];
        Ok(match sampled {
            Sampled::One { sample } => {
                let sample = sample.clone();
                self.sample_channel(&sample, layout)
            }
            Sampled::Two { samples, weight } => {
                let (samples, weight) = (samples.clone(), weight.clone());
                let low = self.sample_channel(&samples[0], layout);
                let high = self.sample_channel(&samples[1], layout);
                self.push(OpKind::Mix, vec![low, high, weight])
            }
        })
    }

    fn node(&mut self, g: &Graph, n: NodeId) -> Result<(), Error> {
        let node = g.node(n);
        let arg = |w: &Self, i: usize| w.refs.get(&node.args[i]).cloned().ok_or_else(|| Error::Malformed("an operand is not a value".into()));
        let r = match &node.op {
            graph::Op::Const(bits) => Ref::Float(match node.kind {
                Kind::F | Kind::Tex => {
                    let v = f32::from_bits(*bits);
                    if !v.is_finite() {
                        return Err(unsupported("a constant that is not finite"));
                    }
                    v as f64
                }
                Kind::I | Kind::B => *bits as f64,
            }),
            graph::Op::Leaf(name) => self.leaf(name)?,
            graph::Op::Field { leaf, .. } => return Err(unsupported(format!("integer operation on a live value: field of {leaf}"))),
            graph::Op::Tex(read) => {
                let coords: Vec<Ref> = (0..read.coords as usize).map(|i| arg(self, i)).collect::<Result<_, _>>()?;
                return self.texture(n, read, &coords);
            }
            graph::Op::TexChannel(c) => self.channel(node.args[0], *c)?,
            // `c ? a : b` with c 1 or 0.
            graph::Op::Select => {
                let (c, a, b) = (arg(self, 0)?, arg(self, 1)?, arg(self, 2)?);
                self.push(OpKind::Mix, vec![b, a, c])
            }
            graph::Op::Deriv(_) => return Err(unsupported("screen derivative that is not for a texture read")),
            graph::Op::Scalar(op) => {
                let args = (0..node.args.len()).map(|i| arg(self, i)).collect::<Result<_, _>>()?;
                self.scalar(*op, args)?
            }
        };
        self.refs.insert(n, r);
        Ok(())
    }

    fn vector(&mut self, nodes: [NodeId; 3]) -> Ref {
        let parts: Vec<Ref> = nodes.iter().map(|n| self.refs[n].clone()).collect();
        match parts.as_slice() {
            [Ref::Float(x), Ref::Float(y), Ref::Float(z)] => Ref::Vector([*x, *y, *z]),
            _ => self.push(OpKind::Combine, parts),
        }
    }
}

/// The contract file of a variant. The result is valid (`validate`).
pub fn emit(e: &Emit) -> Result<ShaderGraph, Error> {
    let g = &e.variant.graph;
    let mut w = Writer {
        e,
        inputs: Vec::new(),
        ops: Vec::new(),
        separated: HashMap::new(),
        refs: HashMap::new(),
        samples: HashMap::new(),
    };
    for n in g.live(&e.surface.roots()) {
        w.node(g, n)?;
    }
    let s = e.surface;
    let outputs = SurfaceOutputs {
        lighting_type: e.lighting_type,
        albedo: s.albedo.map(|v| w.vector(v)),
        normal: s.normal.map(|v| w.vector(v)),
        smoothness: s.smoothness.map(|n| w.refs[&n].clone()),
        reflectance: s.reflectance.map(|v| w.vector(v)),
        emission: s.emission.map(|v| w.vector(v)),
        alpha: s.alpha.map(|n| w.refs[&n].clone()),
        // A shader that never discards has no discard output.
        discard: s.discard.filter(|d| g.const_bits(*d) != Some(0)).map(|d| w.refs[&d].clone()),
    };
    let graph = ShaderGraph {
        contract_version: CONTRACT_VERSION,
        source: Source { spirv_hash: e.spirv_hash.to_owned(), translator_version: TRANSLATOR_VERSION.to_owned() },
        family: e.family.to_owned(),
        variant_key: e.variant_key.to_owned(),
        inputs: w.inputs,
        regions: Vec::new(),
        ops: w.ops,
        outputs,
    };
    crate::validate::validate(&graph).map_err(|err| Error::Malformed(format!("the graph is not valid: {err}")))?;
    Ok(graph)
}
