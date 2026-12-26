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
//!    and the material keeps the hand port. A colour that reads no light
//!    (the flags turn the lighting off) has no boundary: its normal is the
//!    mesh pixel input that fits the normal rule, the other roles are 0.
//! 2. **Classes.** A light term whose [`cut::cone`] reads the smoothness (by
//!    a path past the reflectance, which can read it too) is *specular*
//!    light, another light term is *diffuse* light. One exception: a diffuse
//!    model can read the roughness too (the Oren-Nayar diffuse of the
//!    `%TRANSMITTANCE_LIGHTING` light callback). The engine multiplies all
//!    diffuse light by one albedo, so a term that does not read the
//!    reflectance and has the coefficient of a term of the first kind is
//!    diffuse light. In each colour
//!    channel, the terms of one class must have one coefficient (numeric
//!    check on pseudo-random inputs): that is the `specular` weight and the
//!    `albedo`. A coefficient that reads the smoothness is left out: it holds
//!    a part of the reflection model (the environment Fresnel of a light
//!    probe, `mix(R, .., (1 - N.V)^5 / (40 - 39 s))`), which Blender's shader
//!    has itself. A class whose coefficients all read it is refused.
//! 3. **Behind.** The rest is light-free. Its reads of an image of
//!    [`Roles::behind`] (the refraction read of the picture behind the
//!    surface) are split out as for the light. Each read must give the same
//!    colour channel of the picture; the sum of their coefficients is the
//!    light of the reads, the `refraction` (reads at two blur levels with
//!    weights `1 - g` and `g` pass `1`). The blend share of the picture
//!    behind (`colour + (1 - opacity) * behind`) is the `transmission`,
//!    `1 - opacity`: that light passes straight through and is never bent.
//!    The two are apart because the add-on draws them apart. The rest of the
//!    rest is the `emission`. [`glass`] puts the other blends in the same
//!    form.
//!
//! A shader can light a default surface layer whose smoothness and
//! reflectance are constants (`UIMesh`): they fold into the light code, so
//! no boundary value has them. Then the table gives them
//! ([`RoleConstants`]), and the class of a term comes from its coefficient
//! ([`Roles::diffuse`]).
//!
//! A terminal `max(colour, 0)` is an outgoing-radiance range conversion,
//! also inside the half-float limit of the render target (`min(max(colour,
//! 0), 64512)`): the cut takes the material weights before it. Blender's light evaluation
//! supplies nonnegative radiance. Clamps inside the lighting remain terms.
//!
//! No rule here names a game value: the names are in the table.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::Surface;
use super::surface::equal_values;
use crate::bind::attribute_name;
use crate::binding::{Blend, MeshSource};
use crate::cut;
use crate::graph::{Graph, Kind, NodeId, Op, ScalarOp};
use crate::light::LightRule;

/// A rule that names a light-free value by the sources in its cone
/// ([`named_sources`]). A pattern matches a source with that name, or whose
/// name starts with it and then `.` or `[`. `mesh:<attribute>` matches a
/// pixel input that the vertex stage makes from that mesh attribute (for
/// example `mesh:normal`): the interpolator of an attribute changes with the
/// flags of the shader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    /// Each pattern must match a source of the value.
    pub with: Vec<String>,
    /// No pattern may match a source of the value.
    #[serde(default)]
    pub without: Vec<String>,
}

/// The sources of `n` ([`cut::sources`]), and `mesh:<attribute>` for each
/// leaf that `mesh` (the pixel inputs of the shader) says is a component of
/// that mesh attribute.
pub fn named_sources(
    g: &Graph,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    n: NodeId,
) -> std::collections::BTreeSet<String> {
    let mut out = cut::sources(g, witness, n);
    let attributes: Vec<String> = out
        .iter()
        .filter_map(|leaf| match mesh.get(leaf) {
            Some(MeshSource::Attribute { attribute, .. }) => Some(format!("mesh:{}", attribute_name(*attribute))),
            _ => None,
        })
        .collect();
    out.extend(attributes);
    out
}

fn matches(pattern: &str, name: &str) -> bool {
    name.strip_prefix(pattern).is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
}

impl Signature {
    pub(crate) fn fits(&self, sources: &std::collections::BTreeSet<String>) -> bool {
        self.with.iter().all(|p| sources.iter().any(|s| matches(p, s)))
            && !self.without.iter().any(|p| sources.iter().any(|s| matches(p, s)))
    }
}

/// The role rules of a family. For each role, the first signature that fits
/// a boundary value is used.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    /// Three values.
    pub normal: Vec<Signature>,
    /// One value. Not used if `constants` has the smoothness.
    #[serde(default)]
    pub smoothness: Vec<Signature>,
    /// One value (grey) or three. A value that derives from the smoothness
    /// does not fit (the environment Fresnel reads both). Not used if
    /// `constants` has the reflectance.
    #[serde(default)]
    pub reflectance: Vec<Signature>,
    /// The roles that the lighting reads as constants of the shader.
    #[serde(default)]
    pub constants: RoleConstants,
    /// A constant factor of the smoothness that the compiler folds into each
    /// form that the lighting reads (`Eye`: `SmoothnessTex * 0.85`, read as
    /// `6 - 5.1 t` and `1 - min(0.85 t, ..)`), so no node is the smoothness.
    /// The smoothness is the role value times this.
    #[serde(default)]
    pub smoothness_scale: Option<RoleConstant>,
    /// With a constant smoothness, the class of a light term comes from its
    /// coefficient: a coefficient that fits one of these is diffuse light,
    /// another is specular light.
    #[serde(default)]
    pub diffuse: Vec<Signature>,
    /// The images of the picture behind the surface.
    #[serde(default)]
    pub behind: Vec<String>,
    /// The albedo of a light model that multiplies each light by it inside
    /// the light loop (`HairShading` of a `HairPBR` cap). Then each light
    /// term is diffuse light, and its weight is the albedo ([`albedo_role`]).
    /// The constants of the light model stay with the light. Needs constant
    /// roles for the smoothness and the reflectance.
    #[serde(default)]
    pub albedo: Vec<Signature>,
    /// The two-lobe hair rules of an opt-in prototype table: the export cuts
    /// the colour with [`super::hair::cut`] in place of [`cut`].
    #[serde(default)]
    pub hair: Option<super::hair::HairRoles>,
}

/// Roles that the lighting reads as constants of the shader (for example a
/// default of the engine's surface layer), not as boundary values. The
/// constant folds into the light code, so the graph does not show it: the
/// table gives the value, with a note that starts with "assumed".
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleConstants {
    #[serde(default)]
    pub smoothness: Option<RoleConstant>,
    /// Grey.
    #[serde(default)]
    pub reflectance: Option<RoleConstant>,
}

/// The value of a constant role, and why.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleConstant {
    pub value: f32,
    pub assumed: String,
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
    /// The blend share of the picture behind, `1 - opacity`, for each
    /// channel: the light that passes straight through. 0 with no opacity.
    pub transmission: [NodeId; 3],
    /// The sum of the coefficients of the reads of the picture behind, for
    /// each channel: the light that the surface bends on its way through.
    pub refraction: [NodeId; 3],
    pub emission: [NodeId; 3],
}

/// The role value for `rules` among the boundary values `boundary`: the
/// values that fit the first rule that fits any, less those that derive from
/// another one that fits. A value that derives from one of `not_from` (the
/// values of the roles before) does not fit. `None` if no rule fits.
/// `mesh`: the pixel inputs of the shader ([`named_sources`]).
pub fn role(
    g: &Graph,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    boundary: &[NodeId],
    rules: &[Signature],
    not_from: &[NodeId],
) -> Option<Vec<NodeId>> {
    let free = |b: NodeId| not_from.is_empty() || !g.live(&[b]).iter().any(|n| not_from.contains(n));
    for rule in rules {
        let fit: Vec<NodeId> =
            boundary.iter().copied().filter(|&b| free(b) && rule.fits(&named_sources(g, witness, mesh, b))).collect();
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
pub fn scalar_role(g: &Graph, mesh: &BTreeMap<String, MeshSource>, rules: &[Signature], base: &[NodeId]) -> Option<NodeId> {
    if let [one] = base {
        return Some(*one);
    }
    let rule = rules.iter().find(|r| base.iter().all(|&b| r.fits(&named_sources(g, &BTreeMap::new(), mesh, b))))?;
    let mut common: Option<std::collections::BTreeSet<NodeId>> = None;
    for &b in base {
        let cone: std::collections::BTreeSet<NodeId> = g.live(&[b]).into_iter().collect();
        common = Some(match common {
            None => cone,
            Some(c) => c.intersection(&cone).copied().collect(),
        });
    }
    common?.into_iter().rev().find(|&n| g.const_bits(n).is_none() && rule.fits(&named_sources(g, &BTreeMap::new(), mesh, n)))
}

/// The albedo of one colour channel for the rule `rules`: the latest node
/// that fits it and that each light term of `terms` (`term -> coefficient`)
/// reads, in the term (through the witnesses of light leaves) or in its
/// coefficient. A light model can multiply each light by the albedo inside
/// the light loop (`HairShading` of a `HairPBR` cap: `lerp(wrap(N.L),
/// KajiyaKay, 0.5) * hairColor * 0.5`), and the probe light by it outside
/// (`0.375 * hairColor`): the albedo is `hairColor`, the value that the
/// G-buffer pass of the other hair stores, and the factors are the light
/// model's. Only a light-free node (`lit` false) is the albedo. `None`: no
/// term, or no common node fits.
pub fn albedo_role(
    g: &Graph,
    lit: &[bool],
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    rules: &[Signature],
    terms: &BTreeMap<NodeId, NodeId>,
) -> Option<NodeId> {
    let mut common: Option<std::collections::BTreeSet<NodeId>> = None;
    for (&term, &coefficient) in terms {
        let cone: std::collections::BTreeSet<NodeId> = cut::cone(g, witness, &[term, coefficient]).into_iter().collect();
        common = Some(match common {
            None => cone,
            Some(c) => c.intersection(&cone).copied().collect(),
        });
    }
    let fits = |n: NodeId| {
        let sources = named_sources(g, &BTreeMap::new(), mesh, n);
        rules.iter().any(|r| r.fits(&sources))
    };
    let free = |n: NodeId| !lit.get(n as usize).copied().unwrap_or(false);
    common?.into_iter().rev().find(|&n| free(n) && g.const_bits(n).is_none() && fits(n))
}

/// True if `target` is in the [`cut::cone`] of `root` by a path that does
/// not go through a node of `past` (other than `target`).
fn reads(g: &Graph, witness: &BTreeMap<NodeId, NodeId>, root: NodeId, target: NodeId, past: &[NodeId]) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n == target {
            return true;
        }
        if past.contains(&n) || !seen.insert(n) {
            continue;
        }
        stack.extend(&g.node(n).args);
        stack.extend(witness.get(&n));
    }
    false
}

/// Each of `values` is equal to the first one, on pseudo-random inputs.
fn one_value(g: &Graph, values: &[NodeId]) -> bool {
    values.iter().all(|&v| v == values[0] || equal_values(g, &[values[0]], &[v]))
}

/// The light-free parts of a lit colour, on the graph of the shader: the
/// role values, and for each colour channel the coefficients of the diffuse
/// and of the specular light terms, and the rest. The values of a material
/// (`crate::variant::specialize` of [`LitCut::roots`]) come before
/// [`surface`]: an effect that the material turns off folds away there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LitCut {
    pub normal: [NodeId; 3],
    pub smoothness: NodeId,
    pub reflectance: [NodeId; 3],
    pub diffuse: [Vec<NodeId>; 3],
    pub specular: [Vec<NodeId>; 3],
    pub rest: [NodeId; 3],
}

impl LitCut {
    /// All values, in a fixed order ([`LitCut::with_roots`]).
    pub fn roots(&self) -> Vec<NodeId> {
        let mut out = self.normal.to_vec();
        out.push(self.smoothness);
        out.extend(self.reflectance);
        for c in 0..3 {
            out.extend(&self.diffuse[c]);
            out.extend(&self.specular[c]);
        }
        out.extend(self.rest);
        out
    }

    /// The same parts, with the nodes `roots` in the order of
    /// [`LitCut::roots`] (of another graph).
    pub fn with_roots(&self, roots: &[NodeId]) -> Result<LitCut, String> {
        if roots.len() != self.roots().len() {
            return Err(format!("the cut has {} values, not {}", self.roots().len(), roots.len()));
        }
        let mut it = roots.iter().copied();
        let mut take = || it.next().unwrap_or_default();
        let normal = [take(), take(), take()];
        let smoothness = take();
        let reflectance = [take(), take(), take()];
        let (mut diffuse, mut specular) = (<[Vec<NodeId>; 3]>::default(), <[Vec<NodeId>; 3]>::default());
        for c in 0..3 {
            diffuse[c] = self.diffuse[c].iter().map(|_| take()).collect();
            specular[c] = self.specular[c].iter().map(|_| take()).collect();
        }
        let rest = [take(), take(), take()];
        Ok(LitCut { normal, smoothness, reflectance, diffuse, specular, rest })
    }
}

/// `colour` without its range conversion: a terminal `max(x, 0)`, and the
/// limit of the render target that [`cut::split`] goes through too, in any
/// order (see the module notes).
pub(crate) fn without_range_conversion(g: &Graph, colour: [NodeId; 3]) -> [NodeId; 3] {
    colour.map(|mut n| {
        loop {
            let args = &g.node(n).args;
            let constant = |i: usize| g.const_bits(args[i]).map(f32::from_bits);
            let bound = |i: usize| match &g.node(n).op {
                Op::Scalar(ScalarOp::Max) => constant(i) == Some(0.0),
                Op::Scalar(ScalarOp::Min) => constant(i).is_some_and(|v| v >= cut::RANGE_LIMIT),
                _ => false,
            };
            n = match (bound(0), bound(1)) {
                (true, _) => args[1],
                (_, true) => args[0],
                _ => return n,
            };
        }
    })
}

/// The cut of the lit colour `colour` (the first render target): the roles
/// of `roles`, and the terms of the light of `light` by class. An error
/// says why the shader does not fit the rules. `mesh`: the pixel inputs of
/// the shader, for the `mesh:<attribute>` patterns ([`named_sources`]).
pub fn cut(
    g: &mut Graph,
    light: &LightRule,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    roles: &Roles,
    colour: [NodeId; 3],
) -> Result<LitCut, String> {
    // A terminal max(radiance, 0) is the output range conversion of the
    // forward shader (DisplayScreenPS after Reflectance_SingleColourBlend).
    // Blender's lighting produces nonnegative radiance itself. Extract the
    // material weights before this conversion, just as split goes through
    // the terminal half-float upper limit. Internal clamps stay in the model.
    let colour = without_range_conversion(g, colour);
    let lit = cut::lit_mask(g, light);
    let parts = cut::split(g, &lit, &colour);
    if parts.iter().all(|p| p.terms.is_empty()) {
        return unlit(g, mesh, roles, &parts);
    }
    let boundary = cut::boundary(g, &lit, witness, &colour);
    let normal = role(g, witness, mesh, &boundary, &roles.normal, &[]).ok_or("no boundary value fits the normal rule")?;
    let normal: [NodeId; 3] =
        normal.as_slice().try_into().map_err(|_| format!("the normal rule fits {} base values, not 3", normal.len()))?;
    let constant_smoothness = roles.constants.smoothness.as_ref().map(|c| c.value);
    if constant_smoothness.is_some() && roles.diffuse.is_empty() && roles.albedo.is_empty() {
        return Err("a constant smoothness needs the diffuse rule or the albedo rule of the table".into());
    }
    if !roles.albedo.is_empty() && (constant_smoothness.is_none() || roles.constants.reflectance.is_none()) {
        return Err("the albedo rule needs constant roles for the smoothness and the reflectance".into());
    }
    let smoothness = match constant_smoothness {
        Some(value) => g.float(value),
        None => {
            let base =
                role(g, witness, mesh, &boundary, &roles.smoothness, &[]).ok_or("no boundary value fits the smoothness rule")?;
            scalar_role(g, mesh, &roles.smoothness, &base)
                .ok_or_else(|| format!("the {} smoothness values have no common value that fits the rule", base.len()))?
        }
    };
    let reflectance = match (&roles.constants.reflectance, role(g, witness, mesh, &boundary, &roles.reflectance, &[]).as_deref()) {
        (Some(constant), _) => [g.float(constant.value); 3],
        (None, Some(&[r, g_, b])) => [r, g_, b],
        (None, Some(base)) => {
            let r = scalar_role(g, mesh, &roles.reflectance, base)
                .ok_or_else(|| format!("the {} reflectance values have no common value that fits the rule", base.len()))?;
            [r; 3]
        }
        (None, None) => return Err("no boundary value fits the reflectance rule".into()),
    };
    let (mut diffuse, mut specular) = (<[Vec<NodeId>; 3]>::default(), <[Vec<NodeId>; 3]>::default());
    for (c, part) in parts.iter().enumerate() {
        if !roles.albedo.is_empty() {
            // Each light term is diffuse light, and its weight is the albedo.
            if !part.terms.is_empty() {
                let albedo = albedo_role(g, &lit, witness, mesh, &roles.albedo, &part.terms)
                    .ok_or_else(|| format!("the light terms of colour channel {c} read no common value that fits the albedo rule"))?;
                diffuse[c].push(albedo);
            }
            continue;
        }
        let (mut model, mut found) = ([0usize; 2], [false; 2]);
        // The coefficients of the light terms that do not read the
        // smoothness: the engine multiplies all diffuse light by one albedo
        // (`(Diffuse + Ambient) * Albedo`).
        let albedo: Vec<NodeId> = match constant_smoothness {
            Some(_) => Vec::new(),
            None => part
                .terms
                .iter()
                .filter(|&(&term, &k)| g.const_bits(k).is_none() && !reads(g, witness, term, smoothness, &reflectance))
                .map(|(_, &k)| k)
                .collect(),
        };
        let is_albedo = |k: NodeId| albedo.iter().any(|&a| a == k || equal_values(g, &[a], &[k]));
        let reads_reflectance =
            |term: NodeId| reflectance.iter().any(|&r| g.const_bits(r).is_none() && reads(g, witness, term, r, &[]));
        for (&term, &coefficient) in &part.terms {
            if constant_smoothness.is_some() {
                // No smoothness value to follow: the coefficient names the class.
                let sources = named_sources(g, &BTreeMap::new(), mesh, coefficient);
                let class = usize::from(!roles.diffuse.iter().any(|rule| rule.fits(&sources)));
                [&mut diffuse, &mut specular][class][c].push(coefficient);
                continue;
            }
            // The reflectance can read the smoothness (a crack mask that
            // reads both): only a path past the reflectance counts.
            // A diffuse model can read the roughness too (the Oren-Nayar
            // diffuse of a light callback): a term under the albedo that
            // does not read the reflectance is diffuse light.
            let rough = reads(g, witness, term, smoothness, &reflectance);
            let class = usize::from(rough && !(is_albedo(coefficient) && !reads_reflectance(term)));
            found[class] = true;
            // A coefficient that reads the smoothness holds a part of the
            // reflection model (the environment Fresnel of a light probe),
            // not a surface value: Blender's shader has its own.
            if reads(g, &BTreeMap::new(), coefficient, smoothness, &reflectance) {
                model[class] += 1;
                continue;
            }
            [&mut diffuse, &mut specular][class][c].push(coefficient);
        }
        for (class, name) in [(0, "diffuse"), (1, "specular")] {
            if found[class] && [&diffuse, &specular][class][c].is_empty() {
                return Err(format!("each {name} coefficient of colour channel {c} reads the smoothness ({})", model[class]));
            }
        }
    }
    let rest = [parts[0].rest, parts[1].rest, parts[2].rest];
    // The classes above follow the node that the forms read; the surface
    // gets the smoothness with the folded factor.
    let smoothness = match &roles.smoothness_scale {
        Some(k) => {
            let k = g.float(k.value);
            g.op(ScalarOp::Mul, &[smoothness, k])
        }
        None => smoothness,
    };
    Ok(LitCut { normal, smoothness, reflectance, diffuse, specular, rest })
}

/// The cut of a colour that reads no light: the flags of the material turn
/// the lighting of the pass off (`GlassPBR` `%SCREENSPACE_LIGHTING`:
/// `LightingResult lighting = 0`). The colour is the rest; it has no light
/// terms, and the smoothness and the reflectance are 0, as nothing reads
/// them. The normal is the pixel input of the mesh that fits the normal
/// rule, for the refraction of the add-on. No such input: refused.
fn unlit(g: &mut Graph, mesh: &BTreeMap<String, MeshSource>, roles: &Roles, parts: &[cut::Linear]) -> Result<LitCut, String> {
    let inputs: Vec<NodeId> = mesh
        .iter()
        .filter(|(_, source)| matches!(source, MeshSource::Attribute { .. }))
        .map(|(name, _)| g.leaf(Kind::F, name))
        .collect();
    let normal = role(g, &BTreeMap::new(), mesh, &inputs, &roles.normal, &[])
        .ok_or("the colour reads no light, and no pixel input of the mesh fits the normal rule")?;
    let normal: [NodeId; 3] = normal
        .as_slice()
        .try_into()
        .map_err(|_| format!("the colour reads no light, and the normal rule fits {} pixel inputs, not 3", normal.len()))?;
    let zero = g.float(0.0);
    Ok(LitCut {
        normal,
        smoothness: zero,
        reflectance: [zero; 3],
        diffuse: Default::default(),
        specular: Default::default(),
        rest: [parts[0].rest, parts[1].rest, parts[2].rest],
    })
}

/// The surface of a lit forward pass from its cut (after the values of the
/// material). `behind` names the images of the picture behind the surface;
/// `opacity` is the blend factor of a dual-source blend (`None`: the colour
/// hides what is behind).
pub fn surface(
    g: &mut Graph,
    cut: &LitCut,
    behind: &[String],
    opacity: Option<[NodeId; 3]>,
) -> Result<LitSurface, String> {
    let zero = g.float(0.0);
    let one = g.float(1.0);
    let (mut albedo, mut specular) = ([zero; 3], [zero; 3]);
    for c in 0..3 {
        for (class, coefficients, out) in
            [("diffuse", &cut.diffuse[c], &mut albedo), ("specular", &cut.specular[c], &mut specular)]
        {
            if coefficients.is_empty() {
                continue;
            }
            if !one_value(g, coefficients) {
                return Err(format!("the {class} terms of colour channel {c} have more than one coefficient"));
            }
            out[c] = coefficients[0];
        }
    }
    let mask = cut::lit_mask(g, &LightRule { sources: behind.to_vec() });
    let rests = cut::split(g, &mask, &cut.rest);
    let mut transmission = [zero; 3];
    let mut refraction = [zero; 3];
    let mut emission = [zero; 3];
    for (c, part) in rests.iter().enumerate() {
        // Each read of the picture behind gives this channel of it. Reads
        // at more than one blur level (the glare of `GlassPBR`) are a sum
        // with weights: the light that passes is the sum of the weights.
        let mut through = zero;
        for (&term, &k) in &part.terms {
            let node = g.node(term);
            let read = node.args.first().map(|&r| &g.node(r).op);
            let fits = node.op == Op::TexChannel(c as u8)
                && matches!(read, Some(Op::Tex(r)) if behind.iter().any(|b| *b == r.image));
            if !fits {
                let args: Vec<String> = node
                    .args
                    .iter()
                    .map(|&x| {
                        let s: Vec<String> = cut::sources(g, &BTreeMap::new(), x).into_iter().take(4).collect();
                        format!("{:?} <- [{}]", g.node(x).op, s.join(" "))
                    })
                    .collect();
                return Err(format!(
                    "colour channel {c} reads the picture behind as {:?}, not as its channel {c} (operands: {})",
                    node.op,
                    args.join("; ")
                ));
            }
            through = g.op(ScalarOp::Add, &[through, k]);
        }
        refraction[c] = through;
        if let Some(o) = opacity {
            transmission[c] = g.op(ScalarOp::Sub, &[one, o[c]]);
        }
        emission[c] = part.rest;
    }
    Ok(LitSurface {
        normal: cut.normal,
        smoothness: cut.smoothness,
        reflectance: cut.reflectance,
        albedo,
        specular,
        transmission,
        refraction,
        emission,
    })
}

/// The number of opacity roots of a lit forward pass with `blend`
/// ([`glass`]): the three opacities of the second render target for a
/// dual-source colour blend, else one opacity (the second target's alpha
/// for SRC1_ALPHA; the first target's alpha for the other scalar blends).
pub fn opacity_roots(blend: Blend) -> usize {
    if blend == Blend::DualSource { 3 } else { 1 }
}

/// The contract surface of a lit forward pass (lighting type `glass`).
/// `roots` are, after the values of the material, the nodes of
/// [`LitCut::roots`] of `cut`, then the [`opacity_roots`] of the blend, then
/// the discard condition. The `alpha` is not given: the light that passes is
/// in `transmission` (the blend share) and `refraction` (the reads of the
/// picture behind). A refraction that is 0 in each channel is no value.
///
/// Each blend is `k * colour + (1 - o) * behind` ([`Blend`]): an alpha blend
/// has `k = o = alpha`, including SRC1_ALPHA, so the weights and the emission are multiplied by
/// the alpha; the others have `k = 1`, and `o` is 1 (opaque), 0 (additive),
/// the alpha (premultiplied), `1 - alpha` (`ONE, SRC_ALPHA`) or the opacity
/// of each channel (dual source).
pub fn glass(g: &mut Graph, cut: &LitCut, blend: Blend, roots: &[NodeId], behind: &[String]) -> Result<Surface, String> {
    let n = cut.roots().len();
    let extra = opacity_roots(blend);
    if roots.len() != n + extra + 1 {
        return Err(format!("a lit forward pass has {} roots, not {}", roots.len(), n + extra + 1));
    }
    let mut values = cut.with_roots(&roots[..n])?;
    let alpha = roots[n];
    let discard = roots[n + extra];
    let (zero, one) = (g.float(0.0), g.float(1.0));
    let opacity = match blend {
        Blend::Opaque => [one; 3],
        Blend::Additive => [zero; 3],
        Blend::Premultiplied | Blend::Alpha | Blend::Source1Alpha => [alpha; 3],
        Blend::OneSrcAlpha => [g.op(ScalarOp::Sub, &[one, alpha]); 3],
        Blend::DualSource => [roots[n], roots[n + 1], roots[n + 2]],
    };
    if matches!(blend, Blend::Alpha | Blend::Source1Alpha) {
        let mut scale = |x: &mut NodeId| *x = g.op(ScalarOp::Mul, &[*x, alpha]);
        for c in 0..3 {
            values.diffuse[c].iter_mut().for_each(&mut scale);
            values.specular[c].iter_mut().for_each(&mut scale);
            scale(&mut values.rest[c]);
        }
    }
    let s = surface(g, &values, behind, Some(opacity))?;
    Ok(Surface {
        albedo: Some(s.albedo),
        normal: Some(s.normal),
        smoothness: Some(s.smoothness),
        reflectance: Some(s.reflectance),
        emission: Some(s.emission),
        alpha: None,
        discard: Some(discard).filter(|&d| g.const_bits(d) != Some(0)),
        cloth: None,
        specular_weight: Some(s.specular),
        transmission: Some(s.transmission),
        refraction: Some(s.refraction).filter(|r| r.iter().any(|&x| g.const_bits(x).map(f32::from_bits) != Some(0.0))),
        transmittance: None,
        coat: None,
        ..Surface::default()
    })
}
