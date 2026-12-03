//! The surface of a forward pass with lighting, from its lit colour: the
//! values that Blender needs to light the surface itself.
//!
//! The colour of a lit forward pass (`GlassPBR`) is, after
//! [`crate::translate_lit`] and [`cut::split`],
//! `sum(coefficient * light term) + rest`. This module names the parts:
//!
//! 1. **Roles** ([`Roles`], a rule of the family table). The lighting reads
//!    light-free values: the normal, the smoothness, the reflectance (the
//!    [`cut::boundary`]). A [`Signature`] names a role by the sources in the
//!    cone of the value. Of the boundary values that fit, the role value is
//!    the one that the others derive from (the smoothness, not `1 -
//!    smoothness`). For a scalar role that the lighting reads only in other
//!    forms, it is the latest value that fits and that each of them reads
//!    ([`scalar_role`]). No fit, or a wrong count: the shader is refused,
//!    and the material keeps the hand port.
//! 2. **Classes.** A light term whose [`cut::cone`] reads the smoothness is
//!    *specular* light, another light term is *diffuse* light. In each colour
//!    channel, the terms of one class must have one coefficient (numeric
//!    check on pseudo-random inputs): that is the `specular` weight and the
//!    `albedo`.
//! 3. **Behind.** The rest is light-free. Its reads of an image of
//!    [`Roles::behind`] (the refraction read of the picture behind the
//!    surface) are split out as for the light: their coefficient is the light
//!    that passes through. With the blend factor of a dual-source blend
//!    (`colour + (1 - opacity) * behind`), the `transmission` is that
//!    coefficient plus `1 - opacity`. The rest of the rest is the `emission`.
//!
//! No rule here names a game value: the names are in the table.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::surface::equal_values;
use crate::cut;
use crate::graph::{Graph, NodeId, ScalarOp};
use crate::light::LightRule;

/// A rule that names a light-free value by the sources in its cone
/// ([`cut::sources`]). A pattern matches a source with that name, or whose
/// name starts with it and then `.` or `[`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    /// Each pattern must match a source of the value.
    pub with: Vec<String>,
    /// No pattern may match a source of the value.
    #[serde(default)]
    pub without: Vec<String>,
}

fn matches(pattern: &str, name: &str) -> bool {
    name.strip_prefix(pattern).is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
}

impl Signature {
    fn fits(&self, sources: &std::collections::BTreeSet<String>) -> bool {
        self.with.iter().all(|p| sources.iter().any(|s| matches(p, s)))
            && !self.without.iter().any(|p| sources.iter().any(|s| matches(p, s)))
    }
}

/// The role rules of a family. For each role, the first signature that fits
/// a boundary value is used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    /// Three values.
    pub normal: Vec<Signature>,
    /// One value.
    pub smoothness: Vec<Signature>,
    /// One value (grey) or three.
    pub reflectance: Vec<Signature>,
    /// The images of the picture behind the surface.
    #[serde(default)]
    pub behind: Vec<String>,
}

/// The surface values of a lit forward pass (lighting type `glass`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LitSurface {
    pub normal: [NodeId; 3],
    pub smoothness: NodeId,
    pub reflectance: [NodeId; 3],
    /// The weight of the diffuse light. 0 if the shader has none.
    pub albedo: [NodeId; 3],
    /// The weight of the specular light. 0 if the shader has none.
    pub specular: [NodeId; 3],
    /// The light that passes through, for each channel.
    pub transmission: [NodeId; 3],
    pub emission: [NodeId; 3],
}

/// The role value for `rules` among the boundary values `boundary`: the
/// values that fit the first rule that fits any, less those that derive from
/// another one that fits. `None` if no rule fits.
pub fn role(
    g: &Graph,
    witness: &BTreeMap<NodeId, NodeId>,
    boundary: &[NodeId],
    rules: &[Signature],
) -> Option<Vec<NodeId>> {
    for rule in rules {
        let fit: Vec<NodeId> = boundary.iter().copied().filter(|&b| rule.fits(&cut::sources(g, witness, b))).collect();
        if fit.is_empty() {
            continue;
        }
        let base: Vec<NodeId> = fit.iter().copied().filter(|&b| !fit.iter().any(|&o| cut::derives(g, b, o))).collect();
        return Some(base);
    }
    None
}

/// The scalar role value of the boundary values `base` that fit `rule`: the
/// one value if there is one; else the latest node that fits `rule` and is
/// in the cone of each of them. The lighting can read only forms of a value
/// (`(1 - s)^2` and `6 - 6 s` for the smoothness `s`), not the value.
fn scalar_role(g: &Graph, rules: &[Signature], base: &[NodeId]) -> Option<NodeId> {
    if let [one] = base {
        return Some(*one);
    }
    let rule = rules.iter().find(|r| base.iter().all(|&b| r.fits(&cut::sources(g, &BTreeMap::new(), b))))?;
    let mut common: Option<std::collections::BTreeSet<NodeId>> = None;
    for &b in base {
        let cone: std::collections::BTreeSet<NodeId> = g.live(&[b]).into_iter().collect();
        common = Some(match common {
            None => cone,
            Some(c) => c.intersection(&cone).copied().collect(),
        });
    }
    common?.into_iter().rev().find(|&n| g.const_bits(n).is_none() && rule.fits(&cut::sources(g, &BTreeMap::new(), n)))
}

/// Each of `values` is equal to the first one, on pseudo-random inputs.
fn one_value(g: &Graph, values: &[NodeId]) -> bool {
    values.iter().all(|&v| v == values[0] || equal_values(g, &[values[0]], &[v]))
}

/// The surface of a lit forward pass: `colour` is the lit colour of the
/// first render target, `opacity` the blend factor of a dual-source blend
/// (`None`: the colour hides what is behind). An error says why the shader
/// does not fit the rules.
pub fn lit(
    g: &mut Graph,
    light: &LightRule,
    witness: &BTreeMap<NodeId, NodeId>,
    roles: &Roles,
    colour: [NodeId; 3],
    opacity: Option<[NodeId; 3]>,
) -> Result<LitSurface, String> {
    let lit = cut::lit_mask(g, light);
    let boundary = cut::boundary(g, &lit, witness, &colour);
    let normal = role(g, witness, &boundary, &roles.normal).ok_or("no boundary value fits the normal rule")?;
    let normal: [NodeId; 3] =
        normal.as_slice().try_into().map_err(|_| format!("the normal rule fits {} base values, not 3", normal.len()))?;
    let base = role(g, witness, &boundary, &roles.smoothness).ok_or("no boundary value fits the smoothness rule")?;
    let smoothness = scalar_role(g, &roles.smoothness, &base)
        .ok_or_else(|| format!("the {} smoothness values have no common value that fits the rule", base.len()))?;
    let reflectance = match role(g, witness, &boundary, &roles.reflectance).as_deref() {
        Some(&[r, g_, b]) => [r, g_, b],
        Some(base) => {
            let r = scalar_role(g, &roles.reflectance, base)
                .ok_or_else(|| format!("the {} reflectance values have no common value that fits the rule", base.len()))?;
            [r; 3]
        }
        None => return Err("no boundary value fits the reflectance rule".into()),
    };

    let parts = cut::split(g, &lit, &colour);
    let zero = g.float(0.0);
    let one = g.float(1.0);
    let (mut albedo, mut specular) = ([zero; 3], [zero; 3]);
    for (c, part) in parts.iter().enumerate() {
        let (mut diffuse, mut glossy) = (Vec::new(), Vec::new());
        for (&term, &coefficient) in &part.terms {
            if cut::cone(g, witness, &[term]).contains(&smoothness) {
                glossy.push(coefficient);
            } else {
                diffuse.push(coefficient);
            }
        }
        for (class, coefficients, out) in [("diffuse", &diffuse, &mut albedo), ("specular", &glossy, &mut specular)] {
            if coefficients.is_empty() {
                continue;
            }
            if !one_value(g, coefficients) {
                return Err(format!("the {class} terms of colour channel {c} have more than one coefficient"));
            }
            out[c] = coefficients[0];
        }
    }

    let behind = cut::lit_mask(g, &LightRule { sources: roles.behind.clone() });
    let rests: Vec<NodeId> = parts.iter().map(|p| p.rest).collect();
    let rests = cut::split(g, &behind, &rests);
    let mut transmission = [zero; 3];
    let mut emission = [zero; 3];
    for (c, part) in rests.iter().enumerate() {
        let coefficients: Vec<NodeId> = part.terms.values().copied().collect();
        let through = match coefficients.first() {
            Some(&k) if one_value(g, &coefficients) => k,
            Some(_) => return Err(format!("the reads of the picture behind, colour channel {c}, have more than one coefficient")),
            None => zero,
        };
        transmission[c] = match opacity {
            Some(o) => {
                let blend = g.op(ScalarOp::Sub, &[one, o[c]]);
                g.op(ScalarOp::Add, &[through, blend])
            }
            None => through,
        };
        emission[c] = part.rest;
    }
    Ok(LitSurface { normal, smoothness, reflectance, albedo, specular, transmission, emission })
}
