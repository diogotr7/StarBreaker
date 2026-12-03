//! The texture reads of a variant as plain 2-D reads of the exported images.
//!
//! The shader reads its own textures. The export gives Blender images, and
//! an image is not always the shader's texture ([`TextureInput`]):
//!
//! - **Channels.** A channel of the shader's sampler can be another channel
//!   of the image (the gloss that is attached to a normal map is the alpha of
//!   the normal map's image), or the image does not have it.
//! - **Clamp sampler.** A Blender image node repeats. A read with a sampler
//!   that does not repeat keeps its coordinates inside the image.
//! - **3-D texture.** Blender has no 3-D image. The image is an atlas: the
//!   slices side by side along U. One read becomes two reads, one in each of
//!   the two nearest slices, and a mix.
//!
//! - **Dither.** A texel fetch of a dither texture (a texture of noise that
//!   the game gives for each pixel and frame) is one random number from 0 to
//!   1. It becomes the leaf [`VIEW_DITHER`], the `view` input of that name.
//!
//! [`plain_reads`] writes all of these into the scalar graph. After it, each
//! read has two coordinates and the name of the image's input, channels 0 to
//! 2 are the colour of the image, and channel 3 is its alpha. A writer of
//! contract files then needs to know nothing about a texture but its input.

use std::collections::{BTreeMap, HashMap};

use crate::Error;
use crate::contract::{Encoding, InputClass};
use crate::graph::{Graph, NodeId, Op, ScalarOp, TexMode, TexRead};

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
    /// A read with a sampler that does not repeat stays this far from the
    /// edges of the image, in U and in V: half a pixel, so that the filter
    /// does not reach the opposite edge. 0 if the size of the image is not
    /// the same for all materials of the graph.
    pub margin: [f32; 2],
    /// The shader's texture is 3-D with this width, height and depth. The
    /// image is an atlas: the slices side by side along U.
    pub volume: Option<[u32; 3]>,
    /// The material layer that the texture belongs to.
    pub layer: Option<String>,
}

fn unsupported(why: String) -> Error {
    Error::Unsupported(why)
}

/// The leaf and the `view` input that is the value of a dither texture: a
/// random number from 0 to 1 for each pixel (`docs/shader-graph-contract.md`).
pub const VIEW_DITHER: &str = "view_dither";

/// A texture read of the old graph in the new one.
enum Plain<'a> {
    One(NodeId, &'a TextureInput),
    /// The reads of two slices of an atlas, and the weight of the second.
    Two([NodeId; 2], NodeId, &'a TextureInput),
    /// A fetch of a dither texture: the leaf [`VIEW_DITHER`].
    Dither(NodeId),
}

/// `x` kept between `margin` and `1 - margin`.
fn inside(g: &mut Graph, x: NodeId, margin: f32) -> NodeId {
    let (low, high) = (g.float(margin), g.float(1.0 - margin));
    g.op(ScalarOp::Clamp, &[x, low, high])
}

fn plain<'a>(
    g: &mut Graph,
    read: &TexRead,
    args: &[NodeId],
    textures: &'a BTreeMap<String, TextureInput>,
    clamp_samplers: &[String],
) -> Result<Plain<'a>, Error> {
    // One texel with no filter, at integer positions: the contract has no such read.
    if read.mode == TexMode::Fetch {
        return Err(unsupported(format!("texture {} is read by a texel fetch", read.image)));
    }
    let t = textures.get(&read.image).ok_or_else(|| unsupported(format!("texture without a file: {}", read.image)))?;
    let (coords, extra) = args.split_at(read.coords as usize);
    let extra = extra.first().copied();
    let flat = TexRead { image: t.name.clone(), coords: 2, ..read.clone() };
    match (t.volume, coords) {
        (None, &[u, v]) => {
            let clamp = clamp_samplers.contains(&read.sampler);
            let (u, v) = if clamp { (inside(g, u, t.margin[0]), inside(g, v, t.margin[1])) } else { (u, v) };
            Ok(Plain::One(g.tex(flat, &[u, v], extra), t))
        }
        (Some([width, height, depth]), &[u, v, w]) if width > 0 && height > 0 && depth > 0 => {
            // The sampler of a volume filters and does not repeat. In a
            // slice: stay half a pixel inside, so the filter does not reach
            // the next slice. Between slices: the two nearest, and a mix.
            let u = inside(g, u, 0.5 / width as f32);
            let v = inside(g, v, 0.5 / height as f32);
            let (count, last) = (g.float(depth as f32), g.float(depth as f32 - 1.0));
            let (zero, one, half) = (g.float(0.0), g.float(1.0), g.float(-0.5));
            let z = g.op(ScalarOp::Fma, &[w, count, half]);
            let z = g.op(ScalarOp::Clamp, &[z, zero, last]);
            let low = g.op(ScalarOp::Floor, &[z]);
            let weight = g.op(ScalarOp::Sub, &[z, low]);
            let high = g.op(ScalarOp::Add, &[low, one]);
            let high = g.op(ScalarOp::Min, &[high, last]);
            let mut slice = |index: NodeId| {
                let x = g.op(ScalarOp::Add, &[index, u]);
                let x = g.op(ScalarOp::Div, &[x, count]);
                g.tex(flat.clone(), &[x, v], extra)
            };
            Ok(Plain::Two([slice(low), slice(high)], weight, t))
        }
        _ => Err(unsupported(format!("texture with {} coordinates: {}", coords.len(), read.image))),
    }
}

/// Channel `channel` of the shader's texture, from the read of the image.
fn channel(g: &mut Graph, tex: NodeId, t: &TextureInput, channel: u8) -> NodeId {
    match t.channels[channel as usize % 4] {
        Channel::Color(c) => g.tex_channel(tex, c % 3),
        Channel::Alpha => g.tex_channel(tex, 3),
        Channel::Constant(v) => g.float(v),
    }
}

/// The part of `g` below `roots` with each texture read as plain 2-D reads
/// of its image in `textures` (by the name of the shader's texture), and the
/// roots in the new graph. A sampler in `clamp_samplers` does not repeat.
/// A texel fetch of a texture in `dither` is the leaf [`VIEW_DITHER`], in
/// channel 0 of a texture of one float.
///
/// A read with no plain form is refused with the reason: a texture with no
/// image, a texel fetch, a number of coordinates that does not fit the image.
pub fn plain_reads(
    g: &Graph,
    roots: &[NodeId],
    textures: &BTreeMap<String, TextureInput>,
    clamp_samplers: &[String],
    dither: &[String],
) -> Result<(Graph, Vec<NodeId>), Error> {
    let mut out = Graph::new();
    let mut new: HashMap<NodeId, NodeId> = HashMap::new();
    let mut reads: HashMap<NodeId, Plain> = HashMap::new();
    let lost = || Error::Malformed("a texture read is used as a value".into());
    for n in g.live(roots) {
        let node = g.node(n);
        let made = match &node.op {
            Op::Tex(read) if read.mode == TexMode::Fetch && dither.contains(&read.image) => {
                reads.insert(n, Plain::Dither(out.leaf(crate::graph::Kind::F, VIEW_DITHER)));
                continue;
            }
            Op::Tex(read) => {
                let args: Vec<NodeId> = node.args.iter().map(|x| new.get(x).copied().ok_or_else(lost)).collect::<Result<_, _>>()?;
                reads.insert(n, plain(&mut out, read, &args, textures, clamp_samplers)?);
                continue;
            }
            Op::TexChannel(c) => match reads.get(&node.args[0]).ok_or_else(|| Error::Malformed("a channel of no texture read".into()))? {
                Plain::One(tex, t) => channel(&mut out, *tex, t, *c),
                Plain::Two([low, high], weight, t) => {
                    let (low, high) = (channel(&mut out, *low, t, *c), channel(&mut out, *high, t, *c));
                    out.op(ScalarOp::Mix, &[low, high, *weight])
                }
                // A texture of one float reads (x, 0, 0, 1).
                Plain::Dither(leaf) => match c % 4 {
                    0 => *leaf,
                    3 => out.float(1.0),
                    _ => out.float(0.0),
                },
            },
            other => {
                let a: Vec<NodeId> = node.args.iter().map(|x| new.get(x).copied().ok_or_else(lost)).collect::<Result<_, _>>()?;
                match other {
                    Op::Const(bits) => out.constant(node.kind, *bits),
                    Op::Leaf(name) => out.leaf(node.kind, name),
                    Op::Field { leaf, shift, width } => out.bit_field(leaf, *shift, *width),
                    Op::Select => out.select(a[0], a[1], a[2]),
                    Op::Deriv(which) => out.deriv(*which, a[0]),
                    Op::Scalar(op) => out.op(*op, &a),
                    Op::Tex(_) | Op::TexChannel(_) => unreachable!("matched above"),
                }
            }
        };
        new.insert(n, made);
    }
    let roots = roots.iter().map(|r| new.get(r).copied().ok_or_else(lost)).collect::<Result<_, _>>()?;
    Ok((out, roots))
}
