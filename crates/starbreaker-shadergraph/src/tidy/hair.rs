//! The two-lobe hair cut of a lit forward pass: the values that Blender needs
//! to light a hair surface with two hair reflection lobes and a diffuse lobe
//! (lighting type `hair_lobes`, an opt-in compatibility prototype).
//!
//! The old `Hair` cap pass lights each light with two Kajiya-Kay lobes, each
//! `pow(sqrt(max(1 - (T.H)^2, k)), e) * colour` on its own shifted tangent
//! `T`, sums them and multiplies the sum by the light. [`cut`] finds them by
//! structure, not by name:
//!
//! - The normal, each lobe's tangent and exponent are boundary values
//!   ([`cut::boundary`]) named by the table's signatures ([`HairRoles`]).
//! - A *lobe* is a lit `pow` whose exponent is that lobe's exponent node and
//!   whose base reads that lobe's tangent and not the other lobe's.
//! - A light term ([`cut::split`]) that reads lobes is specular light. From
//!   each lobe `pow`, the chain of products with light-free factors up to the
//!   node that adds the two lobes is the lobe's colour; the term's
//!   coefficient multiplies it. After that join, only light (and constants)
//!   may multiply the sum. Each term of one channel must give one colour per
//!   lobe (numeric check), and the colour must fit the table's signature.
//! - A light term without lobes is diffuse light; its coefficients must be one
//!   value per channel: the albedo. The light model's wrap of `N.L` stays with
//!   the light (Blender's diffuse lobe replaces it).
//! - The rest is the emission (the atmosphere's in-scatter in the game).
//!
//! [`surface`] puts the cut and the alpha of an alpha blend in the contract's
//! form. No rule here names a game value: the names are in the table.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::Surface;
use super::lit::{Signature, named_sources, role};
use super::surface::equal_values;
use crate::binding::{Blend, MeshSource};
use crate::cut;
use crate::graph::{Graph, NodeId, Op, ScalarOp};
use crate::light::LightRule;

/// The role rules of a two-lobe hair pass (a table's `lit.roles.hair`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HairRoles {
    /// Three values.
    pub normal: Vec<Signature>,
    /// The primary lobe, then the secondary lobe.
    pub lobes: [HairLobeRule; 2],
}

/// The rules of one lobe.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HairLobeRule {
    /// Three values: the lobe's shifted tangent.
    pub tangent: Vec<Signature>,
    /// One value: the lobe's Kajiya-Kay exponent.
    pub exponent: Vec<Signature>,
    /// The lobe's colour (the light-free factors of the lobe) must fit one.
    pub colour: Vec<Signature>,
}

/// The light-free parts of a two-lobe hair colour, on the graph of the shader.
/// Lobe 0 is the primary lobe, lobe 1 the secondary lobe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HairCut {
    pub normal: [NodeId; 3],
    pub tangent: [[NodeId; 3]; 2],
    pub exponent: [NodeId; 2],
    /// The colour of each lobe, with the coefficient of its light term.
    pub colour: [[NodeId; 3]; 2],
    /// The weight of the diffuse light.
    pub albedo: [NodeId; 3],
    pub rest: [NodeId; 3],
}

impl HairCut {
    /// All values, in a fixed order ([`HairCut::with_roots`]).
    pub fn roots(&self) -> Vec<NodeId> {
        let mut out = self.normal.to_vec();
        out.extend(self.tangent.iter().flatten());
        out.extend(self.exponent);
        out.extend(self.colour.iter().flatten());
        out.extend(self.albedo);
        out.extend(self.rest);
        out
    }

    /// The same parts, with the nodes `roots` in the order of
    /// [`HairCut::roots`] (of another graph).
    pub fn with_roots(&self, roots: &[NodeId]) -> Result<HairCut, String> {
        let [n0, n1, n2, t0, t1, t2, t3, t4, t5, e0, e1, c0, c1, c2, c3, c4, c5, a0, a1, a2, r0, r1, r2] = roots else {
            return Err(format!("the hair cut has {} values, not {}", self.roots().len(), roots.len()));
        };
        Ok(HairCut {
            normal: [*n0, *n1, *n2],
            tangent: [[*t0, *t1, *t2], [*t3, *t4, *t5]],
            exponent: [*e0, *e1],
            colour: [[*c0, *c1, *c2], [*c3, *c4, *c5]],
            albedo: [*a0, *a1, *a2],
            rest: [*r0, *r1, *r2],
        })
    }
}

const LOBE: [&str; 2] = ["primary", "secondary"];

/// The role value of `rules` that must be `N` boundary values.
fn role_n<const N: usize>(
    g: &Graph,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    boundary: &[NodeId],
    rules: &[Signature],
    what: &str,
) -> Result<[NodeId; N], String> {
    let fit = role(g, witness, mesh, boundary, rules, &[]).ok_or_else(|| format!("no boundary value fits the {what} rule"))?;
    fit.as_slice().try_into().map_err(|_| format!("the {what} rule fits {} base values, not {N}", fit.len()))
}

/// The nodes of the cone of `roots` (through witnesses) that read `target`.
fn readers(g: &Graph, witness: &BTreeMap<NodeId, NodeId>, roots: &[NodeId], target: NodeId) -> BTreeSet<NodeId> {
    let cone = cut::cone(g, witness, roots);
    let mut reach: BTreeSet<NodeId> = BTreeSet::from([target]);
    // A witness can come after its leaf: iterate to a fixed point.
    loop {
        let before = reach.len();
        for &n in &cone {
            let node = g.node(n);
            if !reach.contains(&n) && (node.args.iter().any(|a| reach.contains(a)) || witness.get(&n).is_some_and(|w| reach.contains(w))) {
                reach.insert(n);
            }
        }
        if reach.len() == before {
            return reach;
        }
    }
}

/// From a lobe `pow`, the products with light-free factors (the lobe's
/// colour) up to the first node that is not one, inside the cone of `term`.
/// Gives the last node of the chain and the factors.
fn chain(g: &Graph, lit: &[bool], users: &BTreeMap<NodeId, Vec<NodeId>>, pow: NodeId) -> (NodeId, Vec<NodeId>) {
    let mut at = pow;
    let mut factors = Vec::new();
    while let Some([user]) = users.get(&at).map(Vec::as_slice) {
        let node = g.node(*user);
        if node.op != Op::Scalar(ScalarOp::Mul) {
            break;
        }
        let other = if node.args[0] == at { node.args[1] } else { node.args[0] };
        if lit[other as usize] {
            break;
        }
        factors.push(other);
        at = *user;
    }
    (at, factors)
}

/// The cut of the two-lobe hair colour `colour` (the first render target).
/// An error says why the shader does not fit the rules. `mesh`: the pixel
/// inputs of the shader, for the `mesh:<attribute>` patterns.
pub fn cut(
    g: &mut Graph,
    light: &LightRule,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    roles: &HairRoles,
    colour: [NodeId; 3],
) -> Result<HairCut, String> {
    let colour = super::lit::without_range_conversion(g, colour);
    let lit = cut::lit_mask(g, light);
    let boundary = cut::boundary(g, &lit, witness, &colour);
    let normal = role_n::<3>(g, witness, mesh, &boundary, &roles.normal, "normal")?;
    let mut tangent = [[0; 3]; 2];
    let mut exponent = [0; 2];
    for (i, rule) in roles.lobes.iter().enumerate() {
        tangent[i] = role_n::<3>(g, witness, mesh, &boundary, &rule.tangent, &format!("{} lobe tangent", LOBE[i]))?;
        [exponent[i]] = role_n::<1>(g, witness, mesh, &boundary, &rule.exponent, &format!("{} lobe exponent", LOBE[i]))?;
    }
    // The lobes: lit pows with the lobe's exponent, on its own tangent.
    let all = cut::cone(g, witness, &colour);
    let mut pows: [BTreeSet<NodeId>; 2] = Default::default();
    for &n in &all {
        let node = g.node(n);
        if node.op != Op::Scalar(ScalarOp::Pow) || !lit[n as usize] {
            continue;
        }
        let Some(i) = exponent.iter().position(|&e| node.args[1] == e) else { continue };
        let base = g.live(&[node.args[0]]);
        let reads = |t: &[NodeId; 3]| t.iter().all(|x| base.contains(x));
        let any = |t: &[NodeId; 3]| t.iter().any(|x| base.contains(x));
        if !reads(&tangent[i]) {
            return Err(format!("a {} lobe does not read its tangent", LOBE[i]));
        }
        if any(&tangent[1 - i]) {
            return Err(format!("a {} lobe reads the tangent of the {} lobe", LOBE[i], LOBE[1 - i]));
        }
        pows[i].insert(n);
    }
    for i in 0..2 {
        if pows[i].is_empty() {
            return Err(format!("no lit pow reads the {} lobe exponent", LOBE[i]));
        }
    }
    let parts = cut::split(g, &lit, &colour);
    // Again: `split` adds nodes to the graph, which the first mask (one
    // entry for each node) does not cover.
    let lit = cut::lit_mask(g, light);
    let mut albedo = [0; 3];
    let mut lobe_colour = [[0; 3]; 2];
    for (c, part) in parts.iter().enumerate() {
        let (mut diffuse, mut specular): (Vec<NodeId>, [Vec<NodeId>; 2]) = Default::default();
        for (&term, &k) in &part.terms {
            let cone: BTreeSet<NodeId> = cut::cone(g, witness, &[term]).into_iter().collect();
            let here: [Vec<NodeId>; 2] = [0, 1].map(|i| pows[i].iter().copied().filter(|p| cone.contains(p)).collect());
            match (here[0].is_empty(), here[1].is_empty()) {
                (true, true) => {
                    diffuse.push(k);
                    continue;
                }
                (false, false) => {}
                _ => return Err(format!("a light term of colour channel {c} reads one lobe only")),
            }
            let mut users: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
            for &n in &cone {
                for &a in &g.node(n).args {
                    users.entry(a).or_default().push(n);
                }
            }
            for list in users.values_mut() {
                list.sort_unstable();
                list.dedup();
            }
            // Each pair of lobes (one per light kind) joins in one sum.
            let mut ends: [Vec<NodeId>; 2] = Default::default();
            for i in 0..2 {
                for &p in &here[i] {
                    let (end, factors) = chain(g, &lit, &users, p);
                    let mut value = k;
                    for f in factors {
                        value = g.op(ScalarOp::Mul, &[f, value]);
                    }
                    let sources = named_sources(g, &BTreeMap::new(), mesh, value);
                    if !roles.lobes[i].colour.iter().any(|r| r.fits(&sources)) {
                        return Err(format!("the {} lobe colour of colour channel {c} does not fit the colour rule", LOBE[i]));
                    }
                    ends[i].push(end);
                    specular[i].push(value);
                }
            }
            let joins: Vec<NodeId> = cone
                .iter()
                .copied()
                .filter(|&n| {
                    let node = g.node(n);
                    node.op == Op::Scalar(ScalarOp::Add)
                        && ends[0].iter().any(|e| node.args.contains(e))
                        && ends[1].iter().any(|e| node.args.contains(e))
                })
                .collect();
            if joins.is_empty() {
                return Err(format!("the two lobes of colour channel {c} do not join in one sum"));
            }
            // After the join, only light (or a constant) multiplies the sum.
            for &join in &joins {
                let after = readers(g, witness, &[term], join);
                for &n in &after {
                    let node = g.node(n);
                    if node.op != Op::Scalar(ScalarOp::Mul) {
                        continue;
                    }
                    for &a in &node.args {
                        if !after.contains(&a) && !lit[a as usize] && g.const_bits(a).is_none() {
                            return Err(format!("a light-free value multiplies the light after the lobes of colour channel {c}"));
                        }
                    }
                }
            }
        }
        if diffuse.is_empty() {
            return Err(format!("colour channel {c} has no diffuse light term"));
        }
        if !diffuse.iter().all(|&k| k == diffuse[0] || equal_values(g, &[diffuse[0]], &[k])) {
            return Err(format!("the diffuse terms of colour channel {c} have more than one coefficient"));
        }
        albedo[c] = diffuse[0];
        for i in 0..2 {
            let values = &specular[i];
            if values.is_empty() {
                return Err(format!("colour channel {c} has no {} lobe", LOBE[i]));
            }
            if !values.iter().all(|&v| v == values[0] || equal_values(g, &[values[0]], &[v])) {
                return Err(format!("the {} lobes of colour channel {c} have more than one colour", LOBE[i]));
            }
            lobe_colour[i][c] = values[0];
        }
    }
    let rest = [parts[0].rest, parts[1].rest, parts[2].rest];
    Ok(HairCut { normal, tangent, exponent, colour: lobe_colour, albedo, rest })
}

/// The contract surface of a two-lobe hair pass (lighting type
/// `hair_lobes`). `roots` are, after the values of the material, the nodes
/// of [`HairCut::roots`] of `cut`, then the alpha, then the discard
/// condition. Only an alpha blend (`alpha * colour + (1 - alpha) * behind`,
/// including SRC1_ALPHA) is taken: the light weights and the emission are
/// multiplied by the alpha, and `1 - alpha` passes through.
pub fn surface(g: &mut Graph, cut: &HairCut, blend: Blend, roots: &[NodeId]) -> Result<Surface, String> {
    if !matches!(blend, Blend::Alpha | Blend::Source1Alpha) {
        return Err(format!("a two-lobe hair pass with the blend {blend:?} is not taken"));
    }
    let [values @ .., alpha, discard] = roots else { return Err("a two-lobe hair pass has no alpha and discard".into()) };
    let mut v = cut.with_roots(values)?;
    let mut scale = |x: &mut NodeId| *x = g.op(ScalarOp::Mul, &[*x, *alpha]);
    v.albedo.iter_mut().for_each(&mut scale);
    v.colour.iter_mut().flatten().for_each(&mut scale);
    v.rest.iter_mut().for_each(&mut scale);
    let one = g.float(1.0);
    let through = g.op(ScalarOp::Sub, &[one, *alpha]);
    Ok(Surface {
        albedo: Some(v.albedo),
        normal: Some(v.normal),
        emission: Some(v.rest),
        discard: Some(*discard).filter(|&d| g.const_bits(d) != Some(0)),
        transmission: Some([through; 3]),
        hair_tangent: Some(v.tangent[0]),
        hair_exponent: Some(v.exponent[0]),
        hair_colour: Some(v.colour[0]),
        hair_tangent_secondary: Some(v.tangent[1]),
        hair_exponent_secondary: Some(v.exponent[1]),
        hair_colour_secondary: Some(v.colour[1]),
        ..Surface::default()
    })
}
