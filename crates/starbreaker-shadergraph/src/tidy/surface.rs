//! The surface values of a G-buffer shader, before the G-buffer encode, and
//! of a forward pass with no lighting ([`unlit`]).
//!
//! A G-buffer pixel shader packs the surface into three render targets. The
//! deferred pass of the engine unpacks them again. Both halves are nodes that
//! do nothing in Blender. [`standard`] gives the surface values of the
//! standard lighting type in two steps:
//!
//! 1. The decode, as the deferred pass does it ([`decode`]): always correct.
//! 2. For each value, the value that goes into a known encode form
//!    ([`Form::BeforeEncode`]). It replaces the decode only if it is equal to
//!    the decoded value on pseudo-random inputs. If no form fits, the decode
//!    stays: the graph is larger, not wrong.
//!
//! The known forms: albedo is stored as a square root; the normal as
//! `0.5 + 0.5 * n`; the reflectance as luma and chroma of the square roots.
//!
//! # Where the decode comes from
//!
//! This is the only decode of the G-buffer in the crate. Each formula and
//! each constant is the one of the game's own shader source: the shader
//! include `common`, function `DecodeGBuffer` and the functions that it
//! calls (read with the `shader_source` tool, game build 4.10):
//!
//! | Value | Function in `common` | Formula |
//! |---|---|---|
//! | normal | `DecodeGBufferNormal` | `normalize(bufferA.xyz * 2 - 1)` |
//! | lighting model | `DecodeGBufferLightingModel` | the low 4 bits of `bufferA.w * 255` |
//! | albedo | `DecodeGBufferAlbedo` | `bufferB.xyz ^ 2` |
//! | smoothness | `DecodeGBufferSmoothness` | `bufferC.x` |
//! | reflectance, lighting model up to clear coat | `DecodeColorYCC` | [`CHROMA_ZERO`], [`CHROMA_TO_RGB`], then `^ 2` |
//! | reflectance, lighting model above clear coat | `DecodeColorYYY` | `bufferC.y ^ 2`, grey |
//! | transmittance, lighting model 9 and 10 | `DecodeGBufferLightingModelProperties` | `bufferC.z`, as stored ([`SKIN_MODELS`]) |
//! | cloth amount, lighting model 4 | `DecodeGBufferLightingModelProperties` | `bufferB.w` ([`CLOTH_MODEL`]) |
//! | clear coat amount, lighting model 5 | `DecodeGBufferLightingModelProperties` | `bufferB.w` ([`CLEAR_COAT_MODEL`]) |
//! | reflectance, lighting model 6 | `DecodeGBufferLightingModelProperties` | from the albedo, by the share in `bufferB.w` ([`GRASS_MODEL`]) |
//! | share of the grass lighting, lighting model 6 | `DecodeGBufferLightingModelProperties` | `bufferB.w` ([`GRASS_MODEL`]) |
//! | transmittance colour, lighting model 11 | `DecodeGBufferLightingModelProperties` | `DecodeColorYCC` of `bufferB.w`, `bufferC.z`, `bufferC.w` ([`TRANSMITTANCE_MODEL`]) |
//!
//! The reflectance decode depends on the lighting model
//! (`DecodeGBufferReflectance`): above clear coat, `bufferC.z` and `bufferC.w`
//! hold other values (the transmittance of skin, the glint of hair). The
//! number of the clear coat model is a define that the decoded source does
//! not have. The shaders show that it is 5 ([`CLEAR_COAT_MODEL`]). A shader
//! can select the model for each pixel; the decode then follows the same
//! selection.
//!
//! The encode that the forms look for is `EncodeColorYCC` in the same
//! include ([`LUMA`]). The weights are the game's numbers (four digits), not
//! the longer ITU-R BT.601 numbers. If a later game build changes one, change
//! it here: the numeric proof of a form compares against this decode, so it
//! cannot find an error in this decode.

use super::Surface;
use crate::binding::Blend;
use crate::difftest::RandomInputs;
use crate::graph::{Graph, NodeId, Op, ScalarOp};

/// The scalars that a standard G-buffer shader writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Targets {
    /// Target 0: the packed normal, then the lighting model.
    pub normal: [NodeId; 4],
    /// Target 1: the packed albedo.
    pub albedo: [NodeId; 4],
    /// Target 2: smoothness, then luma and two chroma values of the reflectance.
    pub specular: [NodeId; 4],
    /// The emission target, if the shader has one: the colour that the
    /// surface emits. It has no encode.
    pub emission: Option<[NodeId; 3]>,
    /// Boolean node: true when the pixel is not drawn.
    pub discard: NodeId,
}

impl Targets {
    /// Luma and two chroma values of the reflectance.
    fn stored_reflectance(&self) -> [NodeId; 3] {
        [self.specular[1], self.specular[2], self.specular[3]]
    }

    /// Luma and two chroma values of the transmittance colour, for [`TRANSMITTANCE_MODEL`].
    fn stored_transmittance(&self) -> [NodeId; 3] {
        [self.albedo[3], self.specular[2], self.specular[3]]
    }
}

/// Where a surface value was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The value that the shader had before it packed it.
    BeforeEncode,
    /// The packed value, unpacked again.
    Decode,
}

/// The [`Form`] of each surface value that has an encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forms {
    pub albedo: Form,
    pub normal: Form,
    pub reflectance: Form,
}

/// Trials of the numeric comparison, how many of them must count, and its
/// relative tolerance. The tolerance is below the step of an 8-bit target
/// (1 / 255).
const TRIALS: u64 = 64;
const MIN_COUNTED: u64 = 8;
const TOLERANCE: f32 = 2e-3;

/// Luma weights of the reflectance encode (`EncodeColorYCC` in `common`).
pub const LUMA: [f32; 3] = [0.299, 0.587, 0.114];
/// Zero point of a chroma value in an 8-bit target (`midpoint` in
/// `DecodeColorYCC` in `common`).
pub const CHROMA_ZERO: f32 = 127.0 / 255.0;
/// `DecodeColorYCC` in `common`: red from the red difference, green from the
/// blue and from the red difference, blue from the blue difference.
pub const CHROMA_TO_RGB: [f32; 4] = [1.402, -0.3441, -0.7141, 1.772];

impl Targets {
    /// The targets of the roots of a G-buffer shader: the four scalars of
    /// target 0, of target 1 and of target 2, then the three scalars of the
    /// emission target if the shader has one, then the discard condition
    /// (13 or 16 roots).
    pub fn from_roots(roots: &[NodeId]) -> Result<Self, crate::Error> {
        let (emission, discard) = match roots.get(12..) {
            Some(&[discard]) => (None, discard),
            Some(&[r, g, b, discard]) => (Some([r, g, b]), discard),
            _ => {
                return Err(crate::Error::Malformed(format!("a G-buffer shader has 13 or 16 roots, not {}", roots.len())));
            }
        };
        let [n0, n1, n2, n3, a0, a1, a2, a3, s0, s1, s2, s3] = roots[..12] else { unreachable!() };
        Ok(Targets { normal: [n0, n1, n2, n3], albedo: [a0, a1, a2, a3], specular: [s0, s1, s2, s3], emission, discard })
    }
}

/// The lighting model in the low 4 bits of the value of `target0.w`.
fn model_number(bits: u32) -> u32 {
    (f32::from_bits(bits) * 255.0).round() as u32 & 0x0F
}

/// True if the deferred pass reads the reflectance of lighting model `model`
/// as a colour, false if as grey.
///
/// `DecodeGBufferReflectance` in `common` reads a colour for a model up to
/// `LIGHTINGMODEL_CLEARCOAT` ([`CLEAR_COAT_MODEL`]), and grey above it.
pub fn colour_reflectance(model: u32) -> bool {
    model <= CLEAR_COAT_MODEL
}

/// The lighting model numbers that a shader can write to `model`
/// (`target0.w`: the number divided by 255, with the geometry type in the
/// bits above it; `DecodeGBufferLightingModel` in `common`). In rising order:
/// the constant, or each constant of a selection between constants (a shader
/// can select the model for each pixel). `None` if the number is computed in
/// another way.
pub fn lighting_models(g: &Graph, model: NodeId) -> Option<Vec<u32>> {
    let mut models = std::collections::BTreeSet::new();
    let (mut stack, mut seen) = (vec![model], std::collections::HashSet::new());
    while let Some(n) = stack.pop() {
        if !seen.insert(n) {
            continue;
        }
        let node = g.node(n);
        match node.op {
            Op::Const(bits) => drop(models.insert(model_number(bits))),
            Op::Select => stack.extend(&node.args[1..]),
            _ => return None,
        }
    }
    Some(models.into_iter().collect())
}

fn normalize(g: &mut Graph, v: [NodeId; 3]) -> [NodeId; 3] {
    let mut d = g.op(ScalarOp::Mul, &[v[0], v[0]]);
    for x in &v[1..] {
        let square = g.op(ScalarOp::Mul, &[*x, *x]);
        d = g.op(ScalarOp::Add, &[d, square]);
    }
    let (one, root) = (g.float(1.0), g.op(ScalarOp::Sqrt, &[d]));
    let inverse = g.op(ScalarOp::Div, &[one, root]);
    v.map(|x| g.op(ScalarOp::Mul, &[x, inverse]))
}

/// The colour that is stored as luma and two chroma values (`DecodeColorYCC`).
fn colour(g: &mut Graph, [y, blue, red]: [NodeId; 3]) -> [NodeId; 3] {
    let zero = g.float(CHROMA_ZERO);
    let chroma = [blue, red].map(|stored| {
        let offset = g.op(ScalarOp::Sub, &[stored, zero]);
        g.op(ScalarOp::Div, &[offset, zero])
    });
    // Luma and chroma to red, green, blue.
    let mut term = |x: NodeId, k: f32| {
        let k = g.float(k);
        g.op(ScalarOp::Mul, &[x, k])
    };
    let [red_red, green_blue, green_red, blue_blue] = CHROMA_TO_RGB;
    let (r, gb, gr, b) = (term(chroma[1], red_red), term(chroma[0], green_blue), term(chroma[1], green_red), term(chroma[0], blue_blue));
    let green = g.op(ScalarOp::Add, &[y, gb]);
    let rgb = [g.op(ScalarOp::Add, &[y, r]), g.op(ScalarOp::Add, &[green, gr]), g.op(ScalarOp::Add, &[y, b])];
    rgb.map(|x| g.op(ScalarOp::Mul, &[x, x]))
}

/// The reflectance for each lighting model that the select tree `n` of
/// `target0.w` can give: the same selection, with the decode of each model.
/// Each branch knows its condition ([`Graph::assume`]): a target can hold
/// another value for each model (the chroma of the reflectance for metal,
/// the transmittance colour for model 11), and the decode of one model must
/// not read what only the other model writes.
fn by_model(g: &mut Graph, n: NodeId, decoded: &[(u32, [NodeId; 3])]) -> Option<[NodeId; 3]> {
    let node = g.node(n).clone();
    match node.op {
        Op::Const(bits) => decoded.iter().find(|(m, _)| *m == model_number(bits)).map(|(_, v)| *v),
        Op::Select => {
            let c = node.args[0];
            let a = by_model(g, node.args[1], decoded)?.map(|x| g.assume(x, c, true));
            let b = by_model(g, node.args[2], decoded)?.map(|x| g.assume(x, c, false));
            Some([0, 1, 2].map(|i| g.select(c, a[i], b[i])))
        }
        _ => None,
    }
}

/// The reflectance as the deferred pass reads it for the lighting model of
/// each pixel. A model that is not a constant or a selection between
/// constants has the colour decode (the export refuses such a shader).
fn reflectance(g: &mut Graph, t: &Targets, albedo: [NodeId; 3]) -> Result<[NodeId; 3], crate::Error> {
    let Some(models) = lighting_models(g, t.normal[3]) else { return Ok(colour(g, t.stored_reflectance())) };
    let mut decoded = Vec::new();
    for model in models {
        let value = if colour_reflectance(model) {
            colour(g, t.stored_reflectance())
        } else {
            let y = t.specular[1];
            let grey = g.op(ScalarOp::Mul, &[y, y]);
            if model == GRASS_MODEL { grass_reflectance(g, albedo, grey, t.albedo[3]) } else { [grey; 3] }
        };
        decoded.push((model, value));
    }
    match decoded[..] {
        [(_, value)] => Ok(value),
        _ => by_model(g, t.normal[3], &decoded)
            .ok_or_else(|| crate::Error::Malformed("the lighting model selection changed".to_owned())),
    }
}

/// The reflectance that the deferred pass gives grass: a paler tone of the `albedo`
/// (`GetApproxVegSpec` in `common`) in place of the stored `grey`, by the grass `share`.
fn grass_reflectance(g: &mut Graph, albedo: [NodeId; 3], grey: NodeId, share: NodeId) -> [NodeId; 3] {
    let (zero, one, paler) = (g.float(0.0), g.float(1.0), g.float(GRASS_REFLECTANCE_GREY));
    let largest = g.op(ScalarOp::Max, &[albedo[0], albedo[1]]);
    let largest = g.op(ScalarOp::Max, &[largest, albedo[2]]);
    let share = g.op(ScalarOp::Clamp, &[share, zero, one]);
    albedo.map(|channel| {
        let own = g.op(ScalarOp::Mix, &[channel, largest, paler]);
        // All grass (`Vegetation` writes the constant 1): the stored value has no part.
        if share == one { own } else { g.op(ScalarOp::Mix, &[grey, own, share]) }
    })
}

/// The surface values as the deferred pass reads them from the targets.
pub fn decode(g: &mut Graph, t: &Targets) -> Result<Surface, crate::Error> {
    let albedo = [0, 1, 2].map(|i| g.op(ScalarOp::Mul, &[t.albedo[i], t.albedo[i]]));
    let (one, two) = (g.float(1.0), g.float(2.0));
    let signed = [0, 1, 2].map(|i| {
        let double = g.op(ScalarOp::Mul, &[t.normal[i], two]);
        g.op(ScalarOp::Sub, &[double, one])
    });
    let normal = normalize(g, signed);
    Ok(Surface {
        albedo: Some(albedo),
        normal: Some(normal),
        smoothness: Some(t.specular[0]),
        reflectance: Some(reflectance(g, t, albedo)?),
        emission: t.emission,
        alpha: None,
        discard: Some(t.discard),
        cloth: only_for(g, t, &[CLOTH_MODEL], t.albedo[3]),
        specular_weight: None,
        transmission: None,
        transmittance: only_for(g, t, &SKIN_MODELS, t.specular[2]),
        translucency: colour_only_for(g, t, &[TRANSMITTANCE_MODEL], |g| colour(g, t.stored_transmittance())),
        grass: only_for(g, t, &[GRASS_MODEL], t.albedo[3]),
        coat: only_for(g, t, &[CLEAR_COAT_MODEL], t.albedo[3]),
        ..Surface::default()
    })
}

/// `value` on each pixel of one of the lighting models `models`, 0 on each
/// pixel of another model: the same selection as the shader's model (a shader
/// can select the model for each pixel). `None` if the shader cannot write
/// one of `models`, or its model is not a constant or a selection between
/// constants.
///
/// The G-buffer keeps one channel for a value of several models: `bufferB.w`
/// is the cloth amount for cloth, the clear coat amount for clear coat, the
/// share of grass, the luma of the transmittance colour for model 11 and the
/// self shadow of the sun for the others; `bufferC.z` is the transmittance for
/// skin and a chroma for the others. So the value of one model must not be
/// read on the pixels of another, and 0 there is "none" for each of these.
fn only_for(g: &mut Graph, t: &Targets, models: &[u32], value: NodeId) -> Option<NodeId> {
    colour_only_for(g, t, models, |_| [value; 3]).map(|v| v[0])
}

/// [`only_for`] for a colour. `value` makes its nodes only if the shader can write one of `models`.
fn colour_only_for(g: &mut Graph, t: &Targets, models: &[u32], value: impl FnOnce(&mut Graph) -> [NodeId; 3]) -> Option<[NodeId; 3]> {
    let written = lighting_models(g, t.normal[3])?;
    if !written.iter().any(|m| models.contains(m)) {
        return None;
    }
    let (value, zero) = (value(g), g.float(0.0));
    let decoded: Vec<(u32, [NodeId; 3])> =
        written.iter().map(|&m| (m, if models.contains(&m) { value } else { [zero; 3] })).collect();
    match decoded[..] {
        [(_, v)] => Some(v),
        _ => by_model(g, t.normal[3], &decoded),
    }
}

/// The lighting models of skin and teeth (`LIGHTINGMODEL_SKIN`,
/// `LIGHTINGMODEL_TEETH`). The decoded source has the names, not the numbers;
/// `HumanSkin_V2` writes 9 for skin and 10 for teeth.
///
/// The transmittance of these models: `EncodeGBuffer` in `common` writes
/// `Transmittance.r` to `bufferC.z`, with no encode. The deferred pass reads
/// it as `exp((1 - saturate(4 * bufferC.z)) * (-8, -40, -64))`, the colour of
/// light through blood (`DecodeGBufferLightingModelProperties`). The output
/// is the stored value, not that colour: Blender's subsurface has no input
/// for the colour of thin regions, and the hand-made skin shader widens the
/// subsurface distance with the stored value. `HumanSkin_V2` selects skin or
/// metal for each pixel ([`only_for`]).
pub const SKIN_MODELS: [u32; 2] = [9, 10];

/// The lighting model of cloth (`LIGHTINGMODEL_CLOTH`). The decoded source
/// has the name, not the number. A shader writes it when its cloth amount is
/// above 0 (`MaterialAttribs_WriteGBuffer` in `fragLib`); the `Cloth` shader
/// and the cloth layers of `HardSurface` write 4.
///
/// The cloth amount: `EncodeGBuffer` in `common` writes it to the fourth
/// channel of target 1 for this model. The cloth layers of `LayerBlend_V2`
/// select cloth or another model for each pixel ([`only_for`]): 0 there is no
/// sheen, which is the standard lighting of the material.
pub const CLOTH_MODEL: u32 = 4;

/// The lighting model of clear coat (`LIGHTINGMODEL_CLEARCOAT`). The decoded
/// source has the name, not the number. `MaterialAttribs_WriteGBuffer` in
/// `fragLib` writes it when the clear coat amount is above 0, and the shaders
/// write it as 5: the only model number that they write and that no other
/// name explains (`HardSurface`, `Layer`, `LayerBlend_V2`). It is also the
/// bound of [`colour_reflectance`]: `HardSurface` writes the reflectance
/// chroma with model 4 and `HairPBR` the glint in its place with model 7.
///
/// The clear coat amount: `EncodeGBuffer` in `common` writes it to the fourth
/// channel of target 1 for this model, as the cloth amount for cloth. The
/// deferred pass (`MergedTiledShading`) mixes the specular light of the
/// environment with a mirror reflection of the same normal, with weight
/// `amount * lerp(0.02, 1, Fresnel)`. 0 is no coat, so a shader that selects
/// clear coat or another model for each pixel gets 0 on the others
/// ([`only_for`]).
pub const CLEAR_COAT_MODEL: u32 = 5;

/// The lighting model of grass (`LIGHTINGMODEL_GRASS` in `layerLib`). `Vegetation` writes it
/// with `%USE_KAJIYA_KAY`.
///
/// `EncodeGBuffer` in `common` writes the share of the grass lighting to the fourth channel of
/// target 1. The deferred pass (`TiledDeferredShadingCS`) reads no transmittance for this model:
/// no light goes through the blade. It takes the reflectance from the albedo
/// (`DecodeGBufferLightingModelProperties`), so a blade shines in its own colour, and the grey
/// that the shader stored is not used where the share is 1.
///
/// The output `grass` is the share. The pass lights the blade by its normal alone, which points up
/// along the blade, and never asks which side of the flat face the light is on.
pub const GRASS_MODEL: u32 = 6;

/// How far `GetApproxVegSpec` in `common` takes the colour of a plant towards its largest channel.
const GRASS_REFLECTANCE_GREY: f32 = 0.2;

/// The lighting model of a thin sheet that light goes through, such as a leaf or a tarpaulin
/// (`LIGHTINGMODEL_TRANSMITTANCE` in `layerLib`). `Vegetation`, and `Illum` and `Organic` with
/// `%TRANSMITTANCE_LIGHTING`, write it.
///
/// `EncodeGBuffer` in `common` stores the transmittance as a colour, in the channels of
/// `Targets::stored_transmittance`. The deferred pass (`TiledDeferredShadingCS`) adds to the
/// diffuse light of the front, before it multiplies by the albedo:
///
/// - from the environment: `transmittance * irradiance(-N)`;
/// - from a lamp or the sun: `transmittance * t * (1 - (1 - t)^4)`, with
///   `t = saturate(dot(-N, L) + 0.2)` (`DiffuseThinTranslucency` in `ShadeLib`).
///
/// The output `translucency` is the transmittance, without the albedo.
pub const TRANSMITTANCE_MODEL: u32 = 11;

/// `n` as a sum of terms `x * k`. `x` is `None` for a constant term.
fn terms(g: &Graph, n: NodeId, scale: f32, out: &mut Vec<(Option<NodeId>, f32)>) {
    let node = g.node(n);
    let constant = |x: NodeId| g.const_bits(x).map(f32::from_bits);
    let a = &node.args;
    match node.op {
        Op::Const(bits) => out.push((None, scale * f32::from_bits(bits))),
        Op::Scalar(ScalarOp::Add) => a.iter().for_each(|&x| terms(g, x, scale, out)),
        Op::Scalar(ScalarOp::Sub) => {
            terms(g, a[0], scale, out);
            terms(g, a[1], -scale, out);
        }
        Op::Scalar(ScalarOp::Mul) if constant(a[0]).is_some() => out.push((Some(a[1]), scale * constant(a[0]).unwrap_or(1.0))),
        Op::Scalar(ScalarOp::Mul) if constant(a[1]).is_some() => out.push((Some(a[0]), scale * constant(a[1]).unwrap_or(1.0))),
        Op::Scalar(ScalarOp::Fma) if constant(a[1]).is_some() => {
            out.push((Some(a[0]), scale * constant(a[1]).unwrap_or(1.0)));
            terms(g, a[2], scale, out);
        }
        _ => out.push((Some(n), scale)),
    }
}

/// The operand of `n` if `n` is `op(x)` or `op(x, y)`.
fn operands(g: &Graph, n: NodeId, op: ScalarOp) -> Option<&[NodeId]> {
    let node = g.node(n);
    (node.op == Op::Scalar(op)).then_some(node.args.as_slice())
}

/// Albedo: each channel of the target is `sqrt(x)`.
fn albedo_forms(g: &Graph, t: &Targets) -> Vec<[NodeId; 3]> {
    let x: Option<Vec<NodeId>> = t.albedo[..3].iter().map(|&c| operands(g, c, ScalarOp::Sqrt).map(|a| a[0])).collect();
    x.and_then(|x| x.try_into().ok()).into_iter().collect()
}

/// The colour (reflectance or transmittance) whose `luma` is
/// `0.299 sqrt(r) + 0.587 sqrt(g) + 0.114 sqrt(b)`.
fn colour_forms(g: &Graph, luma: NodeId) -> Vec<[NodeId; 3]> {
    let mut parts = Vec::new();
    terms(g, luma, 1.0, &mut parts);
    if parts.len() != 3 {
        return Vec::new();
    }
    let channel = |weight: f32| {
        let mut hit = parts.iter().filter(|(x, k)| (k - weight).abs() < 1e-4 && x.is_some_and(|x| operands(g, x, ScalarOp::Sqrt).is_some()));
        let (x, _) = hit.next()?;
        hit.next().is_none().then(|| operands(g, (*x)?, ScalarOp::Sqrt).map(|a| a[0]))?
    };
    let rgb: Option<Vec<NodeId>> = LUMA.iter().map(|&w| channel(w)).collect();
    rgb.and_then(|x| x.try_into().ok()).into_iter().collect()
}

/// Normal: each channel of the target is `0.5 + 0.5 * v`. The decode
/// normalizes, so a common divisor of `v` does nothing: `v = n / m` gives
/// `n`, which is often a unit vector already.
fn normal_forms(g: &mut Graph, t: &Targets) -> Vec<[NodeId; 3]> {
    let mut v = [0; 3];
    for (slot, &channel) in v.iter_mut().zip(&t.normal[..3]) {
        let mut parts = Vec::new();
        terms(g, channel, 1.0, &mut parts);
        let half = |k: f32| (k - 0.5).abs() < 1e-6;
        match parts[..] {
            [(None, c), (Some(x), k)] | [(Some(x), k), (None, c)] if half(c) && half(k) => *slot = x,
            _ => return Vec::new(),
        }
    }
    let mut out = Vec::new();
    let divided: Option<Vec<(NodeId, NodeId)>> = v.iter().map(|&x| operands(g, x, ScalarOp::Div).map(|a| (a[0], a[1]))).collect();
    if let Some(d) = divided.filter(|d| d.iter().all(|x| x.1 == d[0].1)) {
        let n = [d[0].0, d[1].0, d[2].0];
        out.push(n);
        out.push(normalize(g, n));
    }
    out.push(normalize(g, v));
    out
}

/// True if `got` gives the numbers of `want` on pseudo-random inputs. A trial
/// where the decoded value is not a number (the encode took the root of a
/// negative) is not counted; [`MIN_COUNTED`] trials must count.
fn equal(g: &Graph, want: &[NodeId; 3], got: &[NodeId; 3]) -> bool {
    equal_values(g, want, got)
}

/// [`equal`] for any number of values: `want[i]` is `got[i]` for each `i`.
pub(crate) fn equal_values(g: &Graph, want: &[NodeId], got: &[NodeId]) -> bool {
    assert_eq!(want.len(), got.len());
    let k = want.len();
    let roots: Vec<NodeId> = want.iter().chain(got).copied().collect();
    let mut counted = 0;
    for seed in 0..TRIALS {
        let values: Vec<f32> = g.evaluate(&roots, &mut RandomInputs { seed }).into_iter().map(f32::from_bits).collect();
        let (w, x) = values.split_at(k);
        if w.iter().any(|a| a.is_nan()) {
            continue;
        }
        if !w.iter().zip(x).all(|(a, b)| (a - b).abs() <= TOLERANCE * a.abs().max(1.0)) {
            return false;
        }
        counted += 1;
    }
    counted >= MIN_COUNTED
}

/// The first form that is equal to the decoded value, else the decoded value.
fn select(g: &Graph, decoded: &mut Option<[NodeId; 3]>, forms: Vec<[NodeId; 3]>) -> Form {
    let Some(want) = *decoded else { return Form::Decode };
    match forms.into_iter().find(|form| equal(g, &want, form)) {
        Some(form) => {
            *decoded = Some(form);
            Form::BeforeEncode
        }
        None => Form::Decode,
    }
}

/// The surface values of a forward pass with no lighting (lighting type
/// `unlit`), from its roots: the four scalars of the first render target,
/// for [`Blend::DualSource`] or [`Blend::Source1Alpha`] the four of the second, then the discard
/// condition. The values have one form for all blends: the light that the
/// surface adds (`emission`) and how much it hides of what is behind it
/// (`alpha`), so that the picture is `emission + (1 - alpha) * behind`.
///
/// A dual-source blend has an opacity for each colour channel. The contract
/// has one alpha, so the three must be equal on pseudo-random inputs.
pub fn unlit(g: &mut Graph, blend: Blend, roots: &[NodeId]) -> Result<Surface, crate::Error> {
    let want = if matches!(blend, Blend::DualSource | Blend::Source1Alpha) { 9 } else { 5 };
    if roots.len() != want {
        return Err(crate::Error::Malformed(format!("a {blend:?} forward shader has {want} roots, not {}", roots.len())));
    }
    let (c, discard) = ([roots[0], roots[1], roots[2]], roots[want - 1]);
    let (emission, alpha) = match blend {
        Blend::Opaque => (c, g.float(1.0)),
        Blend::Additive => (c, g.float(0.0)),
        Blend::Premultiplied => (c, roots[3]),
        Blend::OneSrcAlpha => {
            let one = g.float(1.0);
            (c, g.op(ScalarOp::Sub, &[one, roots[3]]))
        }
        Blend::Alpha => (c.map(|x| g.op(ScalarOp::Mul, &[x, roots[3]])), roots[3]),
        Blend::Source1Alpha => (c.map(|x| g.op(ScalarOp::Mul, &[x, roots[7]])), roots[7]),
        Blend::DualSource => {
            let o = [roots[4], roots[5], roots[6]];
            if !equal(g, &[o[0]; 3], &o) {
                return Err(crate::Error::Unsupported("the opacity of the dual-source blend is not the same for each colour channel".into()));
            }
            (c, o[0])
        }
    };
    Ok(Surface {
        albedo: None,
        normal: None,
        smoothness: None,
        reflectance: None,
        emission: Some(emission),
        alpha: Some(alpha),
        discard: Some(discard).filter(|&d| g.const_bits(d) != Some(0)),
        cloth: None,
        specular_weight: None,
        transmission: None,
        transmittance: None,
        coat: None,
        ..Surface::default()
    })
}

/// The surface values of a standard G-buffer shader, before the encode
/// where a known form is proven, and which form each value has. A shader
/// that never discards has no discard value, and a surface that emits
/// nothing has no emission value. An error if a lighting model of the
/// shader has no known decode.
pub fn standard(g: &mut Graph, t: &Targets) -> Result<(Surface, Forms), crate::Error> {
    let mut s = decode(g, t)?;
    s.discard = s.discard.filter(|&d| g.const_bits(d) != Some(0));
    s.emission = s.emission.filter(|e| e.iter().any(|&x| g.const_bits(x).map(f32::from_bits) != Some(0.0)));
    s.transmittance = s.transmittance.filter(|&x| g.const_bits(x).map(f32::from_bits) != Some(0.0));
    s.coat = s.coat.filter(|&x| g.const_bits(x).map(f32::from_bits) != Some(0.0));
    s.grass = s.grass.filter(|&x| g.const_bits(x).map(f32::from_bits) != Some(0.0));
    // A luma of 0 is black: no light goes through.
    let luma = only_for(g, t, &[TRANSMITTANCE_MODEL], t.albedo[3]);
    if luma.is_some_and(|y| g.const_bits(y).map(f32::from_bits) == Some(0.0)) {
        s.translucency = None;
    }
    let translucency = colour_forms(g, t.albedo[3]);
    select(g, &mut s.translucency, translucency);
    let albedo = albedo_forms(g, t);
    let reflectance = colour_forms(g, t.specular[1]);
    let normal = normal_forms(g, t);
    let forms = Forms {
        albedo: select(g, &mut s.albedo, albedo),
        normal: select(g, &mut s.normal, normal),
        reflectance: select(g, &mut s.reflectance, reflectance),
    };
    Ok((s, forms))
}

/// The surface values of a decal that the game blends onto the surface below
/// (`SetGBufferBlending` in `common`, with the runtime flag of alpha blend).
/// The fourth channel of each target is then an opacity: the normal and the
/// reflectance target have the opacity, the colour target the opacity of the
/// colour. So the targets have no lighting model and no red chroma of the
/// reflectance (the engine keeps those of the surface below).
///
/// - The `alpha` is the opacity of the colour: Blender draws the decal as one
///   surface with one alpha. The game blends the normal with its own opacity,
///   which is larger where the material's colour opacity
///   (`DecalDiffuseOpacity`) is below 1, and the reflectance with another,
///   which the UDIM tint modes (`ETintModeType` 5 and 6) scale by the tint
///   map on tiles above 3. Those two opacities are not in the graph.
/// - The reflectance is its value before the encode, proven on the luma and
///   the blue chroma, or for a constant luma and blue chroma the grey that
///   has them. With no such form the decal is refused: the decode would read
///   the opacity as the red chroma.
pub fn blended(g: &mut Graph, t: &Targets) -> Result<(Surface, Forms), String> {
    let zero = g.float(CHROMA_ZERO);
    // `rgb` fits if its blue chroma, as the encode stores it, is the target's.
    let fits = |g: &mut Graph, rgb: &[NodeId; 3]| {
        let root = g.op(ScalarOp::Sqrt, &[rgb[2]]);
        let difference = g.op(ScalarOp::Sub, &[root, t.specular[1]]);
        let range = g.float(CHROMA_TO_RGB[3]);
        let chroma = g.op(ScalarOp::Div, &[difference, range]);
        let scaled = g.op(ScalarOp::Mul, &[chroma, zero]);
        let stored = g.op(ScalarOp::Add, &[scaled, zero]);
        equal(g, &[t.specular[2]; 3], &[stored; 3])
    };
    let reflectance = colour_forms(g, t.specular[1]).into_iter().find(|rgb| fits(g, rgb));
    // A constant reflectance folds to a constant luma and blue chroma, with no
    // `sqrt` left (black: `MatSpecColor` 0; white: the (1, 1, 1) of
    // `LayerAttribs_Default`). The luma weights sum to 1, so the grey of luma
    // `y` is `y ^ 2`. A fitting blue chroma gives grey only under the neutral
    // red-chroma assumption also used by `own` below. Red chroma is absent
    // from this target (the opacity is there), so it cannot be checked here.
    // For a luma of 0 the grey is the only reflectance.
    let reflectance = reflectance.or_else(|| {
        let luma = g.const_bits(t.specular[1]).map(f32::from_bits).filter(|y| *y >= 0.0)?;
        let grey = [g.float(luma * luma); 3];
        fits(g, &grey).then_some(grey)
    });
    let reflectance = reflectance.ok_or("the reflectance of a blended decal has no known form")?;
    // The other values as for a standard surface, with a neutral red chroma
    // in place of the opacity.
    let own = Targets { specular: [t.specular[0], t.specular[1], t.specular[2], zero], ..t.clone() };
    let (mut surface, mut forms) = standard(g, &own).map_err(|e| e.to_string())?;
    surface.reflectance = Some(reflectance);
    forms.reflectance = Form::BeforeEncode;
    surface.alpha = Some(t.albedo[3]);
    // The fourth channel of target 1 is the colour opacity, not a cloth amount.
    surface.cloth = None;
    // A decal keeps the transmittance of the surface below.
    surface.transmittance = None;
    surface.translucency = None;
    // The fourth channel of target 1 is the colour opacity, not a share of grass.
    surface.grass = None;
    // The fourth channel of target 1 is the colour opacity, not a coat amount.
    surface.coat = None;
    Ok((surface, forms))
}
