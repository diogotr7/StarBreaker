//! The surface values of a G-buffer shader, before the G-buffer encode.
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

use super::Surface;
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
    /// Boolean node: true when the pixel is not drawn.
    pub discard: NodeId,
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

/// Luma weights of the reflectance encode (ITU-R BT.601).
const LUMA: [f32; 3] = [0.299, 0.587, 0.114];
/// Zero point of a chroma value in an 8-bit target.
const CHROMA_ZERO: f32 = 127.0 / 255.0;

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

/// The surface values as the deferred pass reads them from the targets.
pub fn decode(g: &mut Graph, t: &Targets) -> Surface {
    let albedo = [0, 1, 2].map(|i| g.op(ScalarOp::Mul, &[t.albedo[i], t.albedo[i]]));
    let (one, two) = (g.float(1.0), g.float(2.0));
    let signed = [0, 1, 2].map(|i| {
        let double = g.op(ScalarOp::Mul, &[t.normal[i], two]);
        g.op(ScalarOp::Sub, &[double, one])
    });
    let normal = normalize(g, signed);
    let zero = g.float(CHROMA_ZERO);
    let chroma = [2, 3].map(|i| {
        let offset = g.op(ScalarOp::Sub, &[t.specular[i], zero]);
        g.op(ScalarOp::Div, &[offset, zero])
    });
    // Luma and chroma to red, green, blue (BT.601).
    let y = t.specular[1];
    let mut term = |x: NodeId, k: f32| {
        let k = g.float(k);
        g.op(ScalarOp::Mul, &[x, k])
    };
    let (r, gb, gr, b) = (term(chroma[1], 1.402), term(chroma[0], 0.344_136), term(chroma[1], 0.714_136), term(chroma[0], 1.772));
    let green = g.op(ScalarOp::Sub, &[y, gb]);
    let rgb = [g.op(ScalarOp::Add, &[y, r]), g.op(ScalarOp::Sub, &[green, gr]), g.op(ScalarOp::Add, &[y, b])];
    Surface {
        albedo: Some(albedo),
        normal: Some(normal),
        smoothness: Some(t.specular[0]),
        reflectance: Some(rgb.map(|x| g.op(ScalarOp::Mul, &[x, x]))),
        emission: None,
        alpha: None,
        discard: Some(t.discard),
    }
}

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

/// Reflectance: the luma is `0.299 sqrt(r) + 0.587 sqrt(g) + 0.114 sqrt(b)`.
fn reflectance_forms(g: &Graph, t: &Targets) -> Vec<[NodeId; 3]> {
    let mut parts = Vec::new();
    terms(g, t.specular[1], 1.0, &mut parts);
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
    let roots: Vec<NodeId> = want.iter().chain(got).copied().collect();
    let mut counted = 0;
    for seed in 0..TRIALS {
        let values: Vec<f32> = g.evaluate(&roots, &mut RandomInputs { seed }).into_iter().map(f32::from_bits).collect();
        let (w, x) = values.split_at(3);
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

/// The surface values of a standard G-buffer shader, before the encode
/// where a known form is proven, and which form each value has.
pub fn standard(g: &mut Graph, t: &Targets) -> (Surface, Forms) {
    let mut s = decode(g, t);
    let albedo = albedo_forms(g, t);
    let reflectance = reflectance_forms(g, t);
    let normal = normal_forms(g, t);
    let forms = Forms {
        albedo: select(g, &mut s.albedo, albedo),
        normal: select(g, &mut s.normal, normal),
        reflectance: select(g, &mut s.reflectance, reflectance),
    };
    (s, forms)
}
