//! The variant of one material: constants, live inputs and the variant key.
//! Static affine UV bindings become mesh arithmetic and their coefficients
//! are recorded in the key.
//!
//! [`specialize`] takes the scalar graph of a shader and the values of one
//! material ([`Binding`]) and returns a [`Variant`]. Each material value is
//! one of:
//!
//! - **structural**: an integer that goes into integer logic (a compare, an
//!   index, a shift that is not a plain unpack). Blender has no integer
//!   nodes, so it becomes a constant and is part of the key.
//! - **live**: a float, or a bit field whose only use is the unpack to a
//!   float (`byte / 255`, half float, or the integer as a float). It stays an
//!   input: a leaf with the name `live:<input>` or `live:<input>.<x|y|z>`.
//!   [`Variant::live`] has its [`Live`] description and its value.
//! - **folded**: a live value that is exactly 0 in this material becomes a
//!   constant, and the graph folds. The key records it. A value that the
//!   add-on controls after import ([`Live::foldable`] is false) is never
//!   folded.
//!
//! Which of the first two a value is comes from how the graph uses it, not
//! from a table. The rule runs to a fixed point, because a constant index
//! turns `select(index, word 0, word 1) >> 16` into a plain field of one word.
//! Two exceptions come from the binding: a field that is the index of an
//! element of an image array is structural ([`Binding::structural`]), and the
//! read of that element becomes a 2-D read of its own image
//! ([`Binding::array_image`]); Blender has no image array. A float member
//! that holds a packed word and that the shader converts to an integer is
//! that word ([`Binding::packed_float`]). Bits of a word that the object gives
//! as a number stay an input also in integer logic ([`Binding::number_field`]):
//! the comparisons that the node writer has are enough for a small number.
//!
//! [`Variant::key`] is the hash that materials with the same graph share.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sha2::{Digest, Sha256};

use crate::Error;
use crate::contract::PalettePart;
use crate::difftest::RandomInputs;
use crate::graph::{Deriv, Graph, Inputs, Kind, NodeId, Op, ScalarOp, TexMode, TexRead};
use crate::unproven;

mod level;

/// Version of the rules in this module. A change that can give another graph
/// for the same shader and material gets a new number, so old graph files are
/// not reused.
pub const VARIANT_VERSION: u32 = 8;

/// Prefix of the leaf name of a live input in [`Variant::graph`].
pub const LIVE_PREFIX: &str = "live:";

/// How the shader makes a float from a material value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unpack {
    /// The value is a float already.
    Float,
    /// A bit field times 1/255.
    Unorm,
    /// A 16-bit field as a half float.
    Half,
    /// A bit field converted to a float, not scaled.
    Integer,
}

/// The contract class of a live input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveClass {
    Parameter,
    PackedField,
    Palette { entry: u32, part: PalettePart },
}

/// The graph input that a live value is, or is one component of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    /// Name of the graph input.
    pub name: String,
    /// The component (0 to 2) of a vector input; `None` for a float input.
    pub component: Option<u8>,
    pub class: LiveClass,
    /// False for a value that the add-on controls after import: it stays an
    /// input also when it is 0.
    pub foldable: bool,
    /// True: the shader reads the square root of the input (a field that
    /// stores a square root, which the shader squares).
    pub sqrt: bool,
}

impl Live {
    /// The name of the leaf in [`Variant::graph`].
    pub fn leaf(&self) -> String {
        match self.component {
            Some(c) => format!("{LIVE_PREFIX}{}.{}", self.name, ['x', 'y', 'z'][c as usize % 3]),
            None => format!("{LIVE_PREFIX}{}", self.name),
        }
    }
}

/// The values of one material, by the leaf names of the shader.
pub trait Binding {
    /// True for a leaf that is not material data (a mesh or a view value).
    /// It stays a leaf of the graph with its name.
    fn external(&self, leaf: &str) -> bool;

    /// A float leaf that is the same constant for all materials of the
    /// shader (a pixel input that the vertex shader sets to a constant). The
    /// caller must hash these into the key, see [`Variant::key`].
    fn constant(&self, _leaf: &str) -> Option<f32> {
        None
    }

    /// The two float leaves whose product a float leaf is (a mesh value
    /// times a product of uniforms that the vertex shader makes). The
    /// variant reads the two leaves in place of `leaf`.
    fn product(&self, _leaf: &str) -> Option<[String; 2]> {
        None
    }

    /// Static affine UV/UV2 coefficients and offset. Specialization records
    /// all five values in the variant key and emits ordinary graph arithmetic.
    fn uv_affine(&self, _leaf: &str) -> Option<[f32; 5]> {
        None
    }

    /// Affine UV coefficients that read texture matrix cells that move with
    /// time (WOR-1111). Specialization writes each cell as [`Binding::moving`]
    /// and records the coefficients and the expressions in the variant key.
    fn uv_affine_cells(&self, _leaf: &str) -> Option<crate::vertex::AffineCells> {
        None
    }

    /// The function of the view angle that a pixel input is (WOR-4065).
    /// Specialization writes it from the `view` inputs and records it in the
    /// variant key.
    fn facing(&self, _leaf: &str) -> Option<crate::vertex::FacingExpr> {
        None
    }

    /// The calculation that a pixel input is ([`crate::vertex::Component::OfObject`],
    /// WOR-4833). Specialization puts it in place of the input before all other
    /// rules, so its leaves take the rules of this binding, and records it in
    /// the variant key.
    fn of_object(&self, _leaf: &str) -> Option<crate::vertex::ObjectExpr> {
        None
    }

    /// The value of the picture grid that a pixel input is ([`crate::picture`]).
    /// Specialization puts it in place of the input with the calculations of
    /// [`Binding::of_object`], and records it in the variant key.
    fn picture(&self, _leaf: &str) -> Option<crate::picture::PictureInput> {
        None
    }

    /// The number that times the `view` input `view_dither` is this float leaf:
    /// the place of the pixel in a pattern of noise that the game makes from it.
    fn dither(&self, _leaf: &str) -> Option<f32> {
        None
    }

    /// The expression of the time of a uniform leaf that the material moves
    /// with time (a texture matrix cell that a TexMod animates).
    fn moving(&self, _leaf: &str) -> Option<crate::time::TimeExpr> {
        None
    }

    /// True: `leaf` is a packed word of the game that the shader declares
    /// as a float and reads by its bits (`asuint`), for example the object
    /// tint `matInfo.x` of a massive instance. The variant reads those bits
    /// as the integer word with the same name, so its fields take the word
    /// rules ([`Binding::value`] gives the same 32 bits for each kind).
    fn packed_word(&self, _leaf: &str) -> bool {
        false
    }

    /// The float `view` input that bits `shift .. shift + width` of the view
    /// word `leaf` are, read as a half float (the season at the camera,
    /// WOR-1269). The word must be a [`Binding::packed_word`] too. The
    /// variant reads that input in place of the unpack.
    fn view_field(&self, _leaf: &str, _shift: u32, _width: u32) -> Option<String> {
        None
    }

    /// The float input with the whole number that bits `shift .. shift + width`
    /// of the integer leaf `leaf` are, where the shader does integer logic with
    /// them: the object gives it, so it is no constant of the material (the
    /// number of a plant, WOR-4780). The same bits as a float ([`Unpack`]) stay
    /// the live value of [`Binding::live`].
    fn number_field(&self, _leaf: &str, _shift: u32, _width: u32) -> Option<String> {
        None
    }

    /// The float input that bits `shift .. shift + width` of the word `leaf`
    /// are when the shader reads them as the float `unpack`: each object has
    /// its own (the health of a plant, WOR-4833). The variant reads that input
    /// in place of the unpack.
    fn object_float(&self, _leaf: &str, _shift: u32, _width: u32, _unpack: Unpack) -> Option<String> {
        None
    }

    /// The float `view` input that the float view value `leaf` is (the
    /// exposure state of the frame, WOR-1547). The variant reads that input
    /// in place of the leaf.
    fn view_input(&self, _leaf: &str) -> Option<String> {
        None
    }

    /// The 32 bits of the material's value for `leaf` (a float by its bits, a
    /// whole integer word, a boolean as 0 or 1). `None`: the material has no
    /// value for it.
    fn value(&self, kind: Kind, leaf: &str) -> Option<u32>;

    /// Why the material has no value for `leaf`, when it knows (a texture
    /// matrix that a TexMod moves by a random offset). A refusal for the
    /// missing value gives it after the leaf name.
    fn no_value_reason(&self, _leaf: &str) -> Option<String> {
        None
    }

    /// The graph input of a live value: the float leaf `leaf`, or bits
    /// `shift .. shift + width` (`field`) of the integer leaf `leaf`.
    /// `Err` says why it has no input.
    fn live(&self, leaf: &str, field: Option<(u32, u32)>, unpack: Unpack) -> Result<Live, String>;

    /// The four channels of a texture that is the same at each point for
    /// this material (for example a damage map that is empty). `None`: the
    /// texture stays a read in the graph.
    fn constant_texture(&self, image: &str) -> Option<[f32; 4]>;

    /// The value of one channel of a texture that the game fills at run
    /// time, where that channel is the same at each point (the alpha of the
    /// picture behind a glass). `None`: the channel stays a read.
    fn constant_channel(&self, _image: &str, _channel: u8) -> Option<f32> {
        None
    }

    /// The value of each screen derivative, if the family assumes one.
    /// Blender has no screen derivative. `None`: the derivative stays in the
    /// graph. A derivative that sets the detail level of a texture read is
    /// dropped later in any case (Blender selects the level).
    fn derivative(&self) -> Option<f32> {
        None
    }

    /// The pixel input that is the screen derivative `which` of the pixel
    /// input `leaf`: for a position, the tangent frame of the surface (with
    /// [`Binding::derivative`]) or a mesh step. The graph has that input
    /// times [`Binding::derivative`], or the input itself when there is no
    /// such constant. `None`: the derivative is that constant, else it stays
    /// in the graph.
    fn derivative_input(&self, _which: Deriv, _leaf: &str) -> Option<String> {
        None
    }

    /// The pixel input that is the exact screen derivative `which` of the
    /// pixel input `leaf` for one pixel of the render (a UV set of a family
    /// with a `pixel_derivatives` rule, WOR-2102). A derivative of an
    /// expression of such leaves and constants through `+`, `-`, `*`, `/` by a
    /// constant and `fma` follows the chain rule, with no assumed value. Any
    /// other derivative takes [`Binding::derivative_input`].
    fn pixel_derivative(&self, _which: Deriv, _leaf: &str) -> Option<String> {
        None
    }

    /// True for an integer leaf whose fields are the index of an element of
    /// an image array. Such a field is a constant also when the shader only
    /// converts it to a float.
    fn structural(&self, _leaf: &str) -> bool {
        false
    }

    /// True for a float leaf that holds a packed integer word: the shader
    /// converts it to an integer and reads its fields. The conversion is then
    /// the integer leaf of the same name.
    fn packed_float(&self, _leaf: &str) -> bool {
        false
    }

    /// True for an input of the graph that an integer or boolean leaf of the
    /// shader reads as a flag: the leaf is 1 when the float is above 0.5, else 0.
    fn flag_input(&self, _leaf: &str) -> bool {
        false
    }

    /// The image of element `index` of the image array `image`. `None`: the
    /// read stays a read of the array.
    fn array_image(&self, _image: &str, _index: u32) -> Option<String> {
        None
    }
}

/// One live input component and its value.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveValue {
    pub live: Live,
    /// `None` only for a value that the material does not have and that is
    /// never folded (a palette entry: the material connects it).
    pub value: Option<f32>,
}

/// The graph of one material with its constants in place.
#[derive(Debug)]
pub struct Variant {
    pub graph: Graph,
    /// The roots that [`specialize`] got, in the same order.
    pub roots: Vec<NodeId>,
    /// Leaf name in `graph` to the live input. Only inputs that `roots` read.
    pub live: BTreeMap<String, LiveValue>,
    /// Structural values: `leaf` or `leaf[shift:width]` to the integer.
    pub structural: BTreeMap<String, u32>,
    /// Live values that the zero rule made constants: leaf name to the bits.
    pub folded: BTreeMap<String, u32>,
    /// Textures that are constants: image name to the bits of the channels.
    pub constant_textures: BTreeMap<String, [u32; 4]>,
    /// Texture channels that are constants (`<image>.<channel>`) to the
    /// bits: a rule of the table, or the blend channel of a missing layer.
    pub constant_channels: BTreeMap<String, u32>,
}

impl Variant {
    /// The variant key: materials with the same key have the same graph.
    /// `spirv_hash` names the shader. A caller that adds more to the graph
    /// than this module knows (texture layouts, mesh bindings) must hash that
    /// into `spirv_hash` too.
    pub fn key(&self, spirv_hash: &str) -> String {
        let mut h = Sha256::new();
        h.update(format!("variant {VARIANT_VERSION}\n{spirv_hash}\n"));
        for (name, v) in &self.structural {
            h.update(format!("s {name} {v}\n"));
        }
        for (name, v) in &self.folded {
            h.update(format!("f {name} {v}\n"));
        }
        for (name, v) in &self.constant_textures {
            h.update(format!("t {name} {v:?}\n"));
        }
        for (name, v) in &self.constant_channels {
            h.update(format!("c {name} {v}\n"));
        }
        h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// True if one of `roots` (nodes of [`Variant::graph`]) is a finite
    /// number that is not 0 for one of `trials` seeds. Each live input has
    /// the value of the material (also an input that the add-on controls);
    /// the other inputs and the textures have the values of
    /// [`RandomInputs`]. False: with its own values the material gives 0
    /// (for example a screen with no glow emits nothing).
    pub fn emits(&self, roots: &[NodeId], trials: u64) -> bool {
        struct Material<'a> {
            live: &'a BTreeMap<String, LiveValue>,
            random: RandomInputs,
        }
        impl Inputs for Material<'_> {
            fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
                match self.live.get(name).and_then(|l| l.value) {
                    Some(v) => v.to_bits(),
                    None => self.random.leaf(kind, name),
                }
            }
            fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
                self.random.texture(read, coords, extra)
            }
        }
        (0..trials).any(|seed| {
            let mut inputs = Material { live: &self.live, random: RandomInputs { seed } };
            self.graph.evaluate(roots, &mut inputs).into_iter().map(f32::from_bits).any(|v| v.is_finite() && v != 0.0)
        })
    }
}

fn unsupported(why: impl Into<String>) -> Error {
    Error::Unsupported(why.into())
}

/// A node of the old graph in the new one.
#[derive(Clone, Copy)]
enum Mapped {
    Node(NodeId),
    /// A texture read that is a constant.
    Texel([f32; 4]),
}

/// What [`rebuild`] asks for each kind of node. `None` keeps the node.
trait Rules {
    fn leaf(&mut self, _out: &mut Graph, _kind: Kind, _name: &str) -> Result<Option<NodeId>, Error> {
        Ok(None)
    }
    fn field(&mut self, _out: &mut Graph, _leaf: &str, _shift: u32, _width: u32) -> Result<Option<NodeId>, Error> {
        Ok(None)
    }
    fn texture(&mut self, _image: &str) -> Option<[f32; 4]> {
        None
    }
    fn channel(&mut self, _image: &str, _channel: u8) -> Option<f32> {
        None
    }
    /// A read of an image array at an element that `coords` (nodes of `out`)
    /// make a constant, as a read of that element's image. `None` keeps it.
    fn array(&mut self, _out: &Graph, _read: &TexRead, _coords: &[NodeId]) -> Option<TexRead> {
        None
    }
    /// `args` are nodes of `out`.
    fn scalar(&mut self, _out: &mut Graph, _op: ScalarOp, _args: &[NodeId]) -> Result<Option<NodeId>, Error> {
        Ok(None)
    }
    /// The constant for each screen derivative ([`Binding::derivative`]).
    fn derivative(&mut self) -> Option<f32> {
        None
    }
    /// The input that is a screen derivative of `leaf` ([`Binding::derivative_input`]).
    fn derivative_input(&mut self, _which: Deriv, _leaf: &str) -> Option<String> {
        None
    }
    /// The exact pixel derivative of `leaf` ([`Binding::pixel_derivative`]).
    fn pixel_derivative(&mut self, _which: Deriv, _leaf: &str) -> Option<String> {
        None
    }
    /// True for a leaf that is the same at each pixel (material data, not a
    /// mesh or view value): its screen derivative is 0.
    fn uniform(&mut self, _leaf: &str) -> bool {
        false
    }
    /// The size of level 0 of `image` (width, height), if the material
    /// knows it: an implicit read of it then gets its explicit level
    /// ([`level::implicit_level`]).
    fn texture_size(&mut self, _image: &str) -> Option<(u32, u32)> {
        None
    }
}

/// The derivative `which` of node `n` of `out` when each leaf under it has a
/// pixel derivative ([`Binding::pixel_derivative`]) and each operation on the
/// way is linear in them: `None` otherwise.
fn pixel_derivative(out: &mut Graph, rules: &mut dyn Rules, which: Deriv, n: NodeId) -> Result<Option<NodeId>, Error> {
    if which == Deriv::Width {
        let (Some(dx), Some(dy)) = (pixel_derivative(out, rules, Deriv::Dx, n)?, pixel_derivative(out, rules, Deriv::Dy, n)?) else {
            return Ok(None);
        };
        let (dx, dy) = (out.op(ScalarOp::Abs, &[dx]), out.op(ScalarOp::Abs, &[dy]));
        return Ok(Some(out.op(ScalarOp::Add, &[dx, dy])));
    }
    // An integer node (`GetDimensions` of a texture) has derivative 0 when
    // it is uniform: its leaves have no pixel derivative.
    let node = out.node(n).clone();
    let zero = |out: &mut Graph, d: NodeId| out.const_bits(d) == Some(0.0f32.to_bits());
    let each = |out: &mut Graph, rules: &mut dyn Rules| -> Result<Option<Vec<NodeId>>, Error> {
        let mut ds = Vec::new();
        for &a in &node.args {
            match pixel_derivative(out, rules, which, a)? {
                Some(d) => ds.push(d),
                None => return Ok(None),
            }
        }
        Ok(Some(ds))
    };
    Ok(match &node.op {
        Op::Const(_) => Some(out.float(0.0)),
        Op::Leaf(name) => match rules.pixel_derivative(which, name) {
            Some(input) => Some(match rules.leaf(out, Kind::F, &input)? {
                Some(id) => id,
                None => out.leaf(Kind::F, &input),
            }),
            None if rules.uniform(name) => Some(out.float(0.0)),
            None => None,
        },
        Op::Scalar(op @ (ScalarOp::Add | ScalarOp::Sub | ScalarOp::Neg)) => match each(out, rules)? {
            Some(ds) => Some(out.op(*op, &ds)),
            None => None,
        },
        Op::Scalar(op @ (ScalarOp::Mul | ScalarOp::Fma)) => match each(out, rules)? {
            // d(a * b) = a * db + b * da; fma adds dc.
            Some(ds) => {
                let (a, b) = (node.args[0], node.args[1]);
                let mut sum = if *op == ScalarOp::Fma { ds[2] } else { out.float(0.0) };
                for (value, d) in [(a, ds[1]), (b, ds[0])] {
                    if !zero(out, d) {
                        let term = out.op(ScalarOp::Mul, &[value, d]);
                        sum = out.op(ScalarOp::Add, &[sum, term]);
                    }
                }
                Some(sum)
            }
            None => None,
        },
        Op::Scalar(ScalarOp::Div) if out.const_bits(node.args[1]).is_some() => {
            match pixel_derivative(out, rules, which, node.args[0])? {
                Some(d) => Some(out.op(ScalarOp::Div, &[d, node.args[1]])),
                None => None,
            }
        }
        // Any other operation of uniform values (`max(width, height)` of a
        // texture size) is uniform too.
        Op::Scalar(_) | Op::Select => match each(out, rules)? {
            Some(ds) if ds.iter().all(|&d| zero(out, d)) => Some(out.float(0.0)),
            _ => None,
        },
        _ => None,
    })
}

/// Copy the part of `g` that `roots` read into a new graph. The new graph
/// folds again, so a constant from `rules` removes what depended on it.
fn rebuild(g: &Graph, roots: &[NodeId], rules: &mut dyn Rules) -> Result<(Graph, Vec<NodeId>), Error> {
    let mut out = Graph::new();
    let mut map: HashMap<NodeId, Mapped> = HashMap::new();
    for n in g.live(roots) {
        let node = g.node(n);
        let node_of = |map: &HashMap<NodeId, Mapped>, x: &NodeId| match map[x] {
            Mapped::Node(id) => Ok(id),
            Mapped::Texel(_) => Err(Error::Malformed("a texture read is used as a value".into())),
        };
        let args: Result<Vec<NodeId>, Error> = match node.op {
            Op::TexChannel(_) => Ok(Vec::new()),
            _ => node.args.iter().map(|x| node_of(&map, x)).collect(),
        };
        let args = args?;
        let new = match &node.op {
            Op::Const(bits) => Mapped::Node(out.constant(node.kind, *bits)),
            Op::Leaf(name) => Mapped::Node(match rules.leaf(&mut out, node.kind, name)? {
                Some(id) => id,
                None => out.leaf(node.kind, name),
            }),
            Op::Field { leaf, shift, width } => Mapped::Node(match rules.field(&mut out, leaf, *shift, *width)? {
                Some(id) => id,
                None => out.bit_field(leaf, *shift, *width),
            }),
            Op::Tex(read) => {
                let (coords, extra) = args.split_at(read.coords as usize);
                let (read, coords) = match rules.array(&out, read, coords) {
                    Some(element) => (element, &coords[..2]),
                    None => (read.clone(), coords),
                };
                match rules.texture(&read.image) {
                    Some(texel) => Mapped::Texel(texel),
                    None => Mapped::Node(match level::implicit_level(&mut out, rules, &read, coords, extra.first().copied())? {
                        Some(level) => out.tex(TexRead { mode: TexMode::Footprint, ..read }, coords, Some(level)),
                        None => out.tex(read, coords, extra.first().copied()),
                    }),
                }
            }
            Op::TexChannel(c) => Mapped::Node(match map[&node.args[0]] {
                Mapped::Texel(texel) => out.float(texel[*c as usize]),
                Mapped::Node(tex) => {
                    let image = match &out.node(tex).op {
                        Op::Tex(read) => Some(read.image.clone()),
                        _ => None,
                    };
                    match image.and_then(|image| rules.channel(&image, *c)) {
                        Some(v) => out.float(v),
                        None => out.tex_channel(tex, *c),
                    }
                }
            }),
            Op::Select => Mapped::Node(out.select(args[0], args[1], args[2])),
            // The constant for a derivative must not hide what is not proven.
            Op::Deriv(which) if out.reads_unproven(args[0]) => Mapped::Node(out.deriv(*which, args[0])),
            Op::Deriv(which) => 'deriv: {
                if let Some(d) = pixel_derivative(&mut out, rules, *which, args[0])? {
                    break 'deriv Mapped::Node(d);
                }
                let input = match &out.node(args[0]).op {
                    Op::Leaf(name) => rules.derivative_input(*which, &name.clone()),
                    _ => None,
                };
                Mapped::Node(match (input, rules.derivative()) {
                    (Some(input), scale) => {
                        let input = match rules.leaf(&mut out, Kind::F, &input)? {
                            Some(id) => id,
                            None => out.leaf(Kind::F, &input),
                        };
                        match scale {
                            Some(v) => {
                                let scale = out.float(v);
                                out.op(ScalarOp::Mul, &[input, scale])
                            }
                            None => input,
                        }
                    }
                    (None, Some(v)) => out.float(v),
                    (None, None) => out.deriv(*which, args[0]),
                })
            }
            Op::Scalar(op) => Mapped::Node(match rules.scalar(&mut out, *op, &args)? {
                Some(id) => id,
                None => out.op(*op, &args),
            }),
        };
        map.insert(n, new);
    }
    let roots = roots
        .iter()
        .map(|r| match map[r] {
            Mapped::Node(id) => Ok(id),
            Mapped::Texel(_) => Err(Error::Malformed("a root is a texture read".into())),
        })
        .collect::<Result<_, _>>()?;
    Ok((out, roots))
}

/// An integer source: a whole leaf, or a bit field of one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Source {
    Leaf(String, Kind2),
    Field(String, u32, u32),
}

/// [`Kind`] without the float and texture kinds (it must be `Ord`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind2 {
    Int,
    Bool,
}

impl Source {
    fn leaf(&self) -> &str {
        match self {
            Source::Leaf(name, _) | Source::Field(name, ..) => name,
        }
    }

    fn label(&self) -> String {
        match self {
            Source::Leaf(name, _) => name.clone(),
            Source::Field(name, shift, width) => format!("{name}[{shift}:{width}]"),
        }
    }
}

/// The integer inputs that reach integer logic: these must be constants.
///
/// A word that a `select` only chooses is not judged while `strict` is off:
/// when the condition becomes a constant, the choice goes away and the word
/// shows its real use.
fn integer_sources(g: &Graph, roots: &[NodeId], binding: &dyn Binding, strict: bool) -> BTreeSet<Source> {
    let live = g.live(roots);
    let mut users: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for &n in &live {
        for &a in &g.node(n).args {
            users.entry(a).or_default().push(n);
        }
    }
    let chosen_by_select = |n: NodeId, user: NodeId| {
        let u = g.node(user);
        u.op == Op::Select && u.args[0] != n
    };
    let mut bad = Vec::new();
    for &n in &live {
        let node = g.node(n);
        let none = Vec::new();
        let us = users.get(&n).unwrap_or(&none);
        match (&node.op, node.kind) {
            (Op::Leaf(name), Kind::B) if !binding.external(name) => bad.push(n),
            (Op::Const(_), _) | (_, Kind::F | Kind::B | Kind::Tex) => {}
            (Op::Field { leaf, .. }, _)
                if !binding.structural(leaf)
                    && us.iter().all(|&u| matches!(g.node(u).op, Op::Scalar(ScalarOp::U2F | ScalarOp::Half))) => {}
            (Op::Leaf(_) | Op::Select, _) if !strict && us.iter().all(|&u| chosen_by_select(n, u)) => {}
            _ => bad.push(n),
        }
    }
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::new();
    while let Some(n) = bad.pop() {
        if !seen.insert(n) {
            continue;
        }
        let node = g.node(n);
        match (&node.op, node.kind) {
            (Op::Leaf(name), Kind::I) => drop(out.insert(Source::Leaf(name.clone(), Kind2::Int))),
            (Op::Leaf(name), Kind::B) => drop(out.insert(Source::Leaf(name.clone(), Kind2::Bool))),
            (Op::Field { leaf, shift, width }, _) => drop(out.insert(Source::Field(leaf.clone(), *shift, *width))),
            (Op::Select, _) if !strict => {} // the integers of its condition are judged on their own
            // Only through integers: a float that becomes an integer is not an input word.
            _ => bad.extend(node.args.iter().copied().filter(|&a| {
                matches!(g.node(a).kind, Kind::I | Kind::B) && !matches!(g.node(a).op, Op::Const(_))
            })),
        }
    }
    // An unproven leaf has no value: `specialize` refuses it if it is left.
    out.retain(|source| !unproven::is_unproven(source.leaf()));
    out
}

/// Puts the calculations of the vertex shader in place of the pixel inputs
/// ([`Binding::of_object`], [`Binding::picture`]).
struct OfObject<'a> {
    binding: &'a dyn Binding,
    key: &'a mut BTreeMap<String, u32>,
}

impl Rules for OfObject<'_> {
    fn leaf(&mut self, out: &mut Graph, _kind: Kind, name: &str) -> Result<Option<NodeId>, Error> {
        if let Some(picture) = self.binding.picture(name) {
            self.key.insert(format!("picture:{name}:{picture:?}"), 0);
            return Ok(Some(picture.emit(out)));
        }
        Ok(self.binding.of_object(name).map(|expr| {
            self.key.insert(format!("of_object:{name}:{expr:?}"), 0);
            expr.emit(out)
        }))
    }
}

struct Structural<'a> {
    binding: &'a dyn Binding,
    values: &'a BTreeMap<Source, u32>,
    /// The fields that are a number of the object ([`Binding::number_field`]).
    numbers: &'a BTreeSet<Source>,
    /// The nodes of those numbers in the new graph, each with its field.
    made: HashMap<NodeId, (String, u32, u32)>,
    textures: &'a mut BTreeMap<String, [u32; 4]>,
    channels: &'a mut BTreeMap<String, u32>,
    affine: &'a mut BTreeMap<String, u32>,
}

impl Structural<'_> {
    /// The UV of `name` as graph arithmetic: each coefficient is its base
    /// plus each moving cell's expression of the time times its weight.
    fn moving_affine(&mut self, out: &mut Graph, name: &str, a: &crate::vertex::AffineCells) -> Result<NodeId, Error> {
        let mut coefficients: Vec<NodeId> = a.base.iter().map(|v| out.float(*v)).collect();
        for (i, v) in a.base.iter().enumerate() {
            self.affine.insert(format!("uv_affine:{name}:{i}"), v.to_bits());
        }
        for (cell, weights) in &a.cells {
            let value = if let Some(expr) = self.binding.moving(cell) {
                // The expression is part of the key: its text holds each
                // constant exactly.
                self.affine.insert(format!("uv_affine:{name}:{cell}:{weights:?}:{expr:?}"), 0);
                expr.emit(out)
            } else if cell == crate::vertex::OBJECT_SIZE && self.binding.external(cell) {
                self.affine.insert(format!("uv_affine:{name}:{cell}:{weights:?}"), 0);
                out.leaf(Kind::F, cell)
            } else {
                return Err(unsupported(format!("moving texture matrix cell without a value: {cell}")));
            };
            for (i, w) in weights.iter().enumerate().filter(|(_, w)| **w != 0.0) {
                let weight = out.float(*w);
                let term = out.op(ScalarOp::Mul, &[value, weight]);
                coefficients[i] = out.op(ScalarOp::Add, &[coefficients[i], term]);
            }
        }
        if a.base.iter().chain(a.cells.values().flatten()).any(|v| !v.is_finite()) {
            return Err(unsupported(format!("nonfinite UV transform: {name}")));
        }
        let mut sum = coefficients[4];
        for (i, &c) in coefficients[..4].iter().enumerate() {
            if out.const_bits(c) == Some(0.0f32.to_bits()) {
                continue;
            }
            let attribute = if i < 2 { crate::MeshAttribute::Uv } else { crate::MeshAttribute::Uv2 };
            let mesh = out.leaf(Kind::F, &crate::bind::mesh_leaf(attribute, (i % 2) as u8));
            let term = out.op(ScalarOp::Mul, &[mesh, c]);
            sum = out.op(ScalarOp::Add, &[sum, term]);
        }
        Ok(sum)
    }
}

impl Rules for Structural<'_> {
    fn derivative(&mut self) -> Option<f32> {
        self.binding.derivative()
    }

    fn derivative_input(&mut self, which: Deriv, leaf: &str) -> Option<String> {
        self.binding.derivative_input(which, leaf)
    }

    fn pixel_derivative(&mut self, which: Deriv, leaf: &str) -> Option<String> {
        self.binding.pixel_derivative(which, leaf)
    }

    fn uniform(&mut self, leaf: &str) -> bool {
        !self.binding.external(leaf)
    }

    fn texture_size(&mut self, image: &str) -> Option<(u32, u32)> {
        let size = |c| self.binding.value(Kind::I, &crate::module::size_name(image, c));
        let (width, height) = (size(0)?, size(1)?);
        if width == 0 || height == 0 {
            return None;
        }
        // The level depends on the shape of the texture: the key records it.
        self.affine.insert(format!("texture_shape:{image}"), (height as f32 / width as f32).to_bits());
        Some((width, height))
    }

    fn leaf(&mut self, out: &mut Graph, kind: Kind, name: &str) -> Result<Option<NodeId>, Error> {
        if kind == Kind::F {
            if let Some(a) = self.binding.uv_affine_cells(name) {
                return self.moving_affine(out, name, &a).map(Some);
            }
            if let Some(expr) = self.binding.facing(name) {
                self.affine.insert(format!("facing:{name}:{expr:?}"), 0);
                return Ok(Some(expr.emit(out)));
            }
            // A uniform that the material moves with time, read by the pixel
            // shader itself: its expression of the time.
            if let Some(expr) = self.binding.moving(name) {
                self.affine.insert(format!("moving:{name}:{expr:?}"), 0);
                return Ok(Some(expr.emit(out)));
            }
            if let Some(coefficients) = self.binding.uv_affine(name) {
                if coefficients.iter().any(|v| !v.is_finite()) {
                    return Err(unsupported(format!("nonfinite UV transform: {name}")));
                }
                for (i, v) in coefficients.iter().enumerate() {
                    self.affine.insert(format!("uv_affine:{name}:{i}"), v.to_bits());
                }
                let mut sum = out.float(coefficients[4]);
                for (i, weight) in coefficients[..4].iter().enumerate().filter(|(_, v)| **v != 0.0) {
                    let attribute = if i < 2 { crate::MeshAttribute::Uv } else { crate::MeshAttribute::Uv2 };
                    let mesh = out.leaf(Kind::F, &crate::bind::mesh_leaf(attribute, (i % 2) as u8));
                    let factor = out.float(*weight);
                    let term = out.op(ScalarOp::Mul, &[mesh, factor]);
                    sum = out.op(ScalarOp::Add, &[sum, term]);
                }
                return Ok(Some(sum));
            }
            if let Some(input) = self.binding.view_input(name) {
                return Ok(Some(out.leaf(Kind::F, &input)));
            }
            if let Some(scale) = self.binding.dither(name) {
                self.affine.insert(format!("dither:{name}"), scale.to_bits());
                let (dither, scale) = (out.leaf(Kind::F, crate::reads::VIEW_DITHER), out.float(scale));
                return Ok(Some(out.op(ScalarOp::Mul, &[dither, scale])));
            }
            if let Some([a, b]) = self.binding.product(name) {
                let (a, b) = (out.leaf(Kind::F, &a), out.leaf(Kind::F, &b));
                return Ok(Some(out.op(ScalarOp::Mul, &[a, b])));
            }
            return Ok(self.binding.constant(name).map(|v| out.float(v)));
        }
        if self.binding.flag_input(name) {
            let (value, half) = (out.leaf(Kind::F, name), out.float(0.5));
            let set = out.op(ScalarOp::FGt, &[value, half]);
            if kind == Kind::B {
                return Ok(Some(set));
            }
            let (one, zero) = (out.int(1), out.int(0));
            return Ok(Some(out.select(set, one, zero)));
        }
        let key = Source::Leaf(name.to_owned(), if kind == Kind::B { Kind2::Bool } else { Kind2::Int });
        Ok(self.values.get(&key).map(|&v| out.constant(kind, v)))
    }

    fn field(&mut self, out: &mut Graph, leaf: &str, shift: u32, width: u32) -> Result<Option<NodeId>, Error> {
        let source = Source::Field(leaf.to_owned(), shift, width);
        if let Some(input) = self.binding.number_field(leaf, shift, width).filter(|_| self.numbers.contains(&source)) {
            // The bits can hold no other number, and the comparisons below
            // are right only for these.
            let (input, low, high) = (out.leaf(Kind::F, &input), out.float(0.0), out.float(((1u64 << width) - 1) as f32));
            let number = out.op(ScalarOp::Clamp, &[input, low, high]);
            let number = out.op(ScalarOp::F2U, &[number]);
            self.made.insert(number, (leaf.to_owned(), shift, width));
            return Ok(Some(number));
        }
        Ok(self.values.get(&source).map(|&v| out.int(v)))
    }

    fn channel(&mut self, image: &str, channel: u8) -> Option<f32> {
        let v = self.binding.constant_channel(image, channel)?;
        self.channels.insert(format!("{image}.{channel}"), v.to_bits());
        Some(v)
    }

    fn texture(&mut self, image: &str) -> Option<[f32; 4]> {
        let texel = self.binding.constant_texture(image)?;
        self.textures.insert(image.to_owned(), texel.map(f32::to_bits));
        Some(texel)
    }

    fn array(&mut self, out: &Graph, read: &TexRead, coords: &[NodeId]) -> Option<TexRead> {
        let [_, _, index] = coords else { return None };
        let index = f32::from_bits(out.const_bits(*index)?);
        if !(index >= 0.0 && index.fract() == 0.0) {
            return None;
        }
        let image = self.binding.array_image(&read.image, index as u32)?;
        Some(TexRead { image, coords: 2, ..read.clone() })
    }

    fn scalar(&mut self, out: &mut Graph, op: ScalarOp, args: &[NodeId]) -> Result<Option<NodeId>, Error> {
        // A half-float field of a view word that is a `view` input, or of a
        // word of the object. The unpack of the whole word reads its low 16 bits.
        if op == ScalarOp::Half {
            let node = out.node(args[0]);
            let field = match &node.op {
                Op::Field { leaf, shift, width } => Some((leaf.as_str(), *shift, *width)),
                Op::Leaf(leaf) if node.kind == Kind::I => Some((leaf.as_str(), 0, 16)),
                _ => None,
            };
            return Ok(match field.and_then(|(leaf, shift, width)| {
                self.binding.view_field(leaf, shift, width).or_else(|| self.binding.object_float(leaf, shift, width, Unpack::Half))
            }) {
                Some(input) => Some(out.leaf(Kind::F, &input)),
                None => None,
            });
        }
        // The bits of a number of the object that the shader reads as a float
        // are their own live value.
        if op == ScalarOp::U2F {
            return Ok(self.made.get(&args[0]).cloned().map(|(leaf, shift, width)| {
                let field = out.bit_field(&leaf, shift, width);
                out.op(ScalarOp::U2F, &[field])
            }));
        }
        // Blender has no unsigned comparison. For numbers without the sign bit
        // the signed one is the same.
        if let Some(signed) = match op {
            ScalarOp::ULt => Some(ScalarOp::SLt),
            ScalarOp::UGt => Some(ScalarOp::SGt),
            _ => None,
        } {
            let small = |n: &NodeId| self.made.contains_key(n) || out.const_bits(*n).is_some_and(|bits| bits <= i32::MAX as u32);
            let plain = args.iter().any(|n| self.made.contains_key(n)) && args.iter().all(small);
            return Ok(plain.then(|| out.op(signed, args)));
        }
        // A float member that holds a packed word, converted to an integer
        // (`packed_float`) or read by its bits (`packed_word`): the word. Its
        // fields are then the same as in a build that declares the member as
        // an integer.
        let packed = match op {
            ScalarOp::F2U => |b: &dyn Binding, name: &str| b.packed_float(name),
            ScalarOp::F2Bits => |b: &dyn Binding, name: &str| b.packed_word(name),
            _ => return Ok(None),
        };
        let node = out.node(args[0]);
        Ok(match &node.op {
            // The word folds as an integer leaf of the shader does.
            Op::Leaf(name) if node.kind == Kind::F && packed(self.binding, name) => {
                let name = name.clone();
                Some(self.leaf(out, Kind::I, &name)?.unwrap_or_else(|| out.leaf(Kind::I, &name)))
            }
            _ => None,
        })
    }
}

/// The live floats: float leaves, and fields with an unpack.
struct LiveRules<'a> {
    binding: &'a dyn Binding,
    /// Only the fields that are converted with no scale are left.
    integers: bool,
    live: &'a mut BTreeMap<String, LiveValue>,
    folded: &'a mut BTreeMap<String, u32>,
    /// Inputs that have no value or no rule, by the name of the leaf, with
    /// the reason. Each stays in the graph as it is. It is an error only if
    /// the graph still reads it when all constants are in place.
    refused: &'a mut BTreeMap<String, String>,
}

/// The refusal of a leaf that the material has no value for, with the
/// reason when the binding knows it ([`Binding::no_value_reason`]).
fn no_value(binding: &dyn Binding, leaf: &str) -> String {
    match binding.no_value_reason(leaf) {
        Some(why) => format!("input without a value: {leaf}: {why}"),
        None => format!("input without a value: {leaf}"),
    }
}

fn field_value(word: u32, shift: u32, width: u32) -> u32 {
    let mask = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    word.checked_shr(shift).unwrap_or(0) & mask
}

impl LiveRules<'_> {
    /// The node of a live value: its leaf, or a constant by the zero rule.
    /// `None` (and a note in `refused`) if it has no rule or no value.
    fn keep(&mut self, out: &mut Graph, live: Result<Live, String>, value: Option<f32>, source: &str) -> Option<NodeId> {
        let live = match live {
            Ok(live) if value.is_some() || !live.foldable => live,
            Ok(_) => {
                self.refused.insert(source.to_owned(), no_value(self.binding, source));
                return None;
            }
            Err(why) => {
                self.refused.insert(source.to_owned(), why);
                return None;
            }
        };
        let leaf = live.leaf();
        if let Some(v) = value.filter(|v| *v == 0.0 && live.foldable) {
            self.folded.insert(leaf, v.to_bits());
            return Some(out.float(v));
        }
        let id = out.leaf(Kind::F, &leaf);
        let id = if live.sqrt { out.op(ScalarOp::Sqrt, &[id]) } else { id };
        self.live.insert(leaf, LiveValue { live, value });
        Some(id)
    }

    fn unpacked(&mut self, out: &mut Graph, field: NodeId, unpack: Unpack) -> Option<NodeId> {
        let Op::Field { leaf, shift, width } = out.node(field).op.clone() else { return None };
        if unproven::is_unproven(&leaf) {
            return None;
        }
        if let Some(input) = self.binding.object_float(&leaf, shift, width, unpack) {
            return Some(out.leaf(Kind::F, &input));
        }
        let live = self.binding.live(&leaf, Some((shift, width)), unpack);
        let value = self.binding.value(Kind::I, &leaf).map(|word| {
            let bits = field_value(word, shift, width);
            match unpack {
                Unpack::Half => crate::fold::half_to_f32(bits),
                Unpack::Unorm => bits as f32 * (1.0 / 255.0),
                Unpack::Integer | Unpack::Float => bits as f32,
            }
        });
        self.keep(out, live, value, &leaf)
    }
}

impl Rules for LiveRules<'_> {
    fn leaf(&mut self, out: &mut Graph, kind: Kind, name: &str) -> Result<Option<NodeId>, Error> {
        let kept = name.starts_with(LIVE_PREFIX) || unproven::is_unproven(name);
        if self.integers || kind != Kind::F || kept || self.binding.external(name) {
            return Ok(None);
        }
        let live = self.binding.live(name, None, Unpack::Float);
        let value = self.binding.value(Kind::F, name).map(f32::from_bits);
        Ok(self.keep(out, live, value, name))
    }

    fn scalar(&mut self, out: &mut Graph, op: ScalarOp, args: &[NodeId]) -> Result<Option<NodeId>, Error> {
        let is_field = |g: &Graph, n: NodeId| matches!(g.node(n).op, Op::Field { .. });
        Ok(match op {
            ScalarOp::U2F if self.integers && is_field(out, args[0]) => self.unpacked(out, args[0], Unpack::Integer),
            ScalarOp::Half if !self.integers && is_field(out, args[0]) => self.unpacked(out, args[0], Unpack::Half),
            ScalarOp::Mul if !self.integers => {
                let mut unorm = None;
                for (scale, value) in [(args[0], args[1]), (args[1], args[0])] {
                    let byte = out.const_bits(scale).is_some_and(|b| (f32::from_bits(b) - 1.0 / 255.0).abs() < 1e-9);
                    let node = out.node(value);
                    if byte && node.op == Op::Scalar(ScalarOp::U2F) && is_field(out, node.args[0]) {
                        unorm = self.unpacked(out, node.args[0], Unpack::Unorm);
                    }
                }
                unorm
            }
            _ => None,
        })
    }
}

/// The constant of an integer input, or the reason why it has none.
fn structural_value(binding: &dyn Binding, source: &Source) -> Result<u32, String> {
    let leaf = source.leaf();
    // A view value with a constant of the table (`Eye`:
    // `g_RenderFeatureFlags`) folds as a material value does.
    if binding.external(leaf) && binding.constant(leaf).is_none() {
        return Err(format!("mesh or view input in integer logic: {leaf}"));
    }
    let kind = if matches!(source, Source::Leaf(_, Kind2::Bool)) { Kind::B } else { Kind::I };
    let word = binding.value(kind, leaf).ok_or_else(|| no_value(binding, leaf))?;
    Ok(match source {
        Source::Field(_, shift, width) => field_value(word, *shift, *width),
        Source::Leaf(..) => word,
    })
}

/// The variant of the material with the values of `binding`, for the part of
/// `graph` that `roots` read. Refused if they still read what a loop with no
/// proven number of steps writes (`unproven.rs`).
pub fn specialize(graph: &Graph, roots: &[NodeId], binding: &dyn Binding) -> Result<Variant, Error> {
    // 0. The calculations of the vertex shader, so that the steps below see
    //    their leaves.
    let mut affine = BTreeMap::new();
    let calculated = |n: &NodeId| matches!(&graph.node(*n).op, Op::Leaf(name) if binding.of_object(name).is_some() || binding.picture(name).is_some());
    let whole;
    let (graph, roots) = if graph.live(roots).iter().any(calculated) {
        whole = rebuild(graph, roots, &mut OfObject { binding, key: &mut affine })?;
        (&whole.0, &whole.1[..])
    } else {
        (graph, roots)
    };

    // 1. Structural values, to a fixed point.
    let mut structural: BTreeMap<Source, u32> = BTreeMap::new();
    let mut numbers: BTreeSet<Source> = BTreeSet::new();
    let is_number = |source: &Source| match source {
        Source::Field(leaf, shift, width) => binding.number_field(leaf, *shift, *width).is_some(),
        Source::Leaf(..) => false,
    };
    let mut constant_textures = BTreeMap::new();
    let mut constant_channels = BTreeMap::new();
    let mut rules =
        Structural { binding, values: &structural, numbers: &numbers, made: HashMap::new(), textures: &mut constant_textures, channels: &mut constant_channels, affine: &mut affine };
    let (mut g, mut r) = rebuild(graph, roots, &mut rules)?;
    // Integer inputs without a value, in the order they are found, with the
    // reason. A value of the same round can switch off the code that reads
    // one, so it is an error only if the graph still reads it when no search
    // finds a new value.
    let mut aside: Vec<(Source, String)> = Vec::new();
    let mut settled = false;
    for _ in 0..8 {
        // The shader masks a packed word: the rebuild itself made that field,
        // after the place where a field gets its value. One more pass does.
        if integer_sources(&g, &r, binding, true).iter().any(|source| structural.contains_key(source) || numbers.contains(source)) {
            let mut rules =
                Structural { binding, values: &structural, numbers: &numbers, made: HashMap::new(), textures: &mut constant_textures, channels: &mut constant_channels, affine: &mut affine };
            (g, r) = rebuild(&g, &r, &mut rules)?;
        }
        let mut found = false;
        let mut open = BTreeSet::new();
        for strict in [false, true] {
            open = integer_sources(&g, &r, binding, strict).into_iter().filter(|s| !structural.contains_key(s) && !numbers.contains(s)).collect();
            for source in &open {
                if is_number(source) {
                    numbers.insert(source.clone());
                    found = true;
                    continue;
                }
                match structural_value(binding, source) {
                    Ok(value) => {
                        structural.insert(source.clone(), value);
                        found = true;
                    }
                    Err(_) if aside.iter().any(|(s, _)| s == source) => {}
                    Err(why) => aside.push((source.clone(), why)),
                }
            }
            if found {
                break;
            }
        }
        if !found {
            // `open` is of the strict search, which finds all that the other one does.
            if let Some((_, why)) = aside.into_iter().find(|(source, _)| open.contains(source)) {
                return Err(unsupported(why));
            }
            settled = true;
            break;
        }
        let mut rules =
            Structural { binding, values: &structural, numbers: &numbers, made: HashMap::new(), textures: &mut constant_textures, channels: &mut constant_channels, affine: &mut affine };
        (g, r) = rebuild(graph, roots, &mut rules)?;
    }
    if !settled {
        return Err(unsupported("structural values did not settle"));
    }

    // 2. Live floats and the zero rule. Scaled fields first: a field that is
    //    left with a plain conversion is then the integer as a float.
    let (mut live, mut folded, mut refused) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for integers in [false, true] {
        let mut rules = LiveRules { binding, integers, live: &mut live, folded: &mut folded, refused: &mut refused };
        (g, r) = rebuild(&g, &r, &mut rules)?;
    }
    // Folding can remove the last use of an input: only what the graph still
    // reads is an input, and only that needs a value.
    if let Some(refused) = unproven::refusal(&g, &g.live(&r)) {
        return Err(refused);
    }
    let mut used = BTreeSet::new();
    for n in g.live(&r) {
        let node = g.node(n);
        let name = match &node.op {
            Op::Leaf(name) => name,
            Op::Field { leaf, .. } => leaf,
            _ => continue,
        };
        if let Some(why) = refused.get(name) {
            return Err(unsupported(why.clone()));
        }
        if node.kind == Kind::I {
            return Err(unsupported(format!("integer input that is not a constant: {name}")));
        }
        used.insert(name.clone());
    }
    live.retain(|leaf, _| used.contains(leaf));
    let mut structural: BTreeMap<_, _> = structural.into_iter().map(|(source, v)| (source.label(), v)).collect();
    structural.extend(affine);
    Ok(Variant { graph: g, roots: r, live, structural, folded, constant_textures, constant_channels })
}
