//! Numeric source lookup and packed-field encoding for table bindings.
//! `Source` preserves absence separately from invalid authored vectors so only
//! missing data can use an absent or `if_missing` rule. [`diffuse_tint`] and
//! [`metal_tint`] are the engine's tints of a layer's colours.

use std::collections::BTreeMap;

use super::{Encode, FieldRule, MetalTint, f32_to_half};

/// The parameters of a layer material that select its tint ([`diffuse_tint`], [`metal_tint`]).
pub(super) const TINT_MODE: &str = "param.TintMode";
pub(super) const SHADING_MODEL: &str = "param.ShadingModel";

/// The packer's own limit for a metal (`0x1484b7a70`, LIVE 5.0).
const METAL_SPECULAR: f32 = 0.25;

pub(super) enum Source {
    Missing,
    Invalid,
    Value(f32),
}

impl Source {
    pub(super) fn value(self) -> Option<f32> {
        match self {
            Self::Value(value) => Some(value),
            Self::Missing | Self::Invalid => None,
        }
    }
}

/// `name` or `name.<index>` to a finite number, absence, or invalid data.
pub(super) fn source(sources: &BTreeMap<String, Vec<f32>>, name: &str) -> Source {
    let (values, index) = if let Some(values) = sources.get(name) {
        (values, 0)
    } else {
        let Some((base, index)) = name.rsplit_once('.') else { return Source::Missing };
        let Some(values) = sources.get(base) else { return Source::Missing };
        let Ok(index) = index.parse::<usize>() else { return Source::Invalid };
        (values, index)
    };
    if !values.iter().all(|v| v.is_finite()) { return Source::Invalid }
    match values.get(index) {
        Some(value) => Source::Value(*value),
        None => Source::Invalid,
    }
}

/// Encode fields only when their sources are valid. `if_missing` applies
/// solely to absent factors and cannot hide an invalid later factor.
pub(super) fn pack(fields: &[FieldRule], source: &dyn Fn(&str) -> Source) -> Option<u32> {
    let mut out = 0;
    for f in fields {
        let mut v = 1.0;
        let mut missing = false;
        for factor in &f.factors {
            match source(factor) {
                Source::Value(x) => v *= x,
                Source::Missing => missing = true,
                Source::Invalid => return None,
            }
        }
        if missing { v = f.if_missing.as_ref()?.value; }
        if let Some(constant) = &f.constant { v = constant.value; }
        // A rule can only make the field 0: a field that is 0 reads no mode.
        if v != 0.0 {
            if let Some(tint) = &f.diffuse_tint { v *= diffuse_tint(tint, source)?; }
            if let (Some(rule), Some(component)) = (&f.metal_tint, f.component) {
                v *= metal_tint(rule, usize::from(component), source)?;
            }
            for (name, off) in &f.zero_when {
                if source(name).value()? == *off { v = 0.0; }
            }
        }
        out |= encode(f.encode, f.width, v / f.divide.unwrap_or(1.0)) << f.shift;
    }
    Some(out)
}

/// The factor of one component of a diffuse colour
/// ([`FieldRule::diffuse_tint`]). `None`: a source that decides the factor
/// has no value.
fn diffuse_tint(tint: &str, source: &dyn Fn(&str) -> Source) -> Option<f32> {
    let tint = source(tint).value();
    // 1 is the factor with each mode, so it needs no mode (see `metal_tint`).
    if tint == Some(1.0) { return tint }
    let mode = source(TINT_MODE).value()?;
    if mode == 0.0 || mode == 1.0 { tint } else { Some(1.0) }
}

/// The factor of one component of a specular colour ([`MetalTint`]). `None`:
/// a source that decides the factor has no value. A layer with no tint has a
/// factor if its modes or its specular make the tint of no effect.
fn metal_tint(rule: &MetalTint, component: usize, source: &dyn Fn(&str) -> Source) -> Option<f32> {
    let colour = |name: &str| -> Option<[f32; 3]> {
        let channel = |i: u8| source(&format!("{name}.{i}")).value();
        Some([channel(0)?, channel(1)?, channel(2)?])
    };
    let largest = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
    let tint = colour(&rule.tint);
    // White gives 1 with each mode, so it needs no mode: a layer file of
    // another shader family has none (WOR-1114).
    if tint == Some([1.0; 3]) { return Some(1.0) }
    let mode = source(TINT_MODE).value()?;
    if mode != 0.0 && mode != 2.0 { return Some(1.0) }
    if source(SHADING_MODEL).value()? == 4.0 { return Some(tint?[component]) }
    if largest(colour(&rule.specular)?) <= METAL_SPECULAR { return Some(1.0) }
    let tint = tint?;
    Some(if largest(tint) > 0.0 { tint[component] / largest(tint) } else { 1.0 })
}

fn encode(rule: Encode, width: u32, v: f32) -> u32 {
    let max = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    let unorm = |x: f32| ((x.clamp(0.0, 1.0) * max as f32).round() as u32).min(max);
    match rule {
        Encode::Unorm => unorm(v),
        Encode::UnormSqrt => unorm(v.max(0.0).sqrt()),
        Encode::Half => f32_to_half(v),
        Encode::Uint => (v.max(0.0).round() as u32).min(max),
        Encode::Nonzero => (v != 0.0) as u32,
    }
}
