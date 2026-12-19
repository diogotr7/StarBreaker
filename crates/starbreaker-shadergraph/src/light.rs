//! The lit part of a forward shader: the values that depend on the lights of
//! the scene, and how the translator keeps them out of the graph.
//!
//! A forward pass with lighting (`GlassPBR`) computes the surface, lights it
//! with all lights of the scene, and then adds the light to the picture. The
//! compiled shader has no function call to cut at: all calls are inlined. So
//! the cut comes from data flow. [`LightRule`] names the resources of the
//! lights (a format rule of the family's table, as the binding table). Each
//! value that depends on one of them is *lit* ([`Translator::is_lit`]).
//!
//! In a translation with a [`LightRule`], the translator does not need to
//! give a lit value exactly: Blender lights the surface itself, so the lit
//! values are cut away later (`tidy::lit`). The translator gives an opaque
//! *light leaf* (name prefix [`LIGHT_PREFIX`]) in three places where it
//! cannot give the value:
//!
//! - A loop whose back-edge condition is not a constant and is lit (the loop
//!   over the lights of a screen tile): each value and each memory slot that
//!   the loop writes is a light leaf ([`Translator::opaque_loop`]). Its value
//!   after one iteration is kept as the leaf's witness
//!   ([`crate::Translation::witness`]).
//! - An instruction that the translator does not have, with a lit operand
//!   (for example a shadow compare read of a shadow map): its result is light
//!   leaves ([`Translator::opaque_result`]).
//! - An index into a local variable that is not a constant and is lit: a
//!   load through it gives light leaves, a store through it makes the whole
//!   variable light leaves (`memory.rs`).
//!
//! An unlit value never becomes a light leaf: a loop or an instruction that
//! is not lit is refused as before.

use std::collections::HashSet;

use serde::Deserialize;

use crate::Error;
use crate::graph::{NodeId, Op};
use crate::memory::Mem;
use crate::module::{Block, Inst};
use crate::translate::{Env, Translator, Val, snapshot};

/// Name prefix of a light leaf.
pub const LIGHT_PREFIX: &str = "light:";

/// The resources of the scene's lights in the shaders of one family: uniform
/// blocks, members of a block, and images (shadow maps, light probes), by
/// the name that the translator gives their leaves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightRule {
    /// A leaf or an image is lit if its name is one of these, or starts with
    /// one of these and then `.` or `[`.
    pub sources: Vec<String>,
}

impl LightRule {
    /// True if the leaf or image `name` is a light source.
    pub fn matches(&self, name: &str) -> bool {
        name.starts_with(LIGHT_PREFIX)
            || self.sources.iter().any(|s| {
                name.strip_prefix(s.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
            })
    }
}

impl LightRule {
    /// True if the node operation `op` reads a light source: a leaf, a bit
    /// field or a texture read of one.
    pub fn is_source(&self, op: &Op) -> bool {
        match op {
            Op::Leaf(name) | Op::Field { leaf: name, .. } => self.matches(name),
            Op::Tex(read) => self.matches(&read.image),
            _ => false,
        }
    }
}

impl Translator<'_> {
    /// True if the node `n` depends on a light source. Always false in a
    /// translation with no [`LightRule`].
    pub(crate) fn is_lit(&mut self, n: NodeId) -> bool {
        let Some(rule) = &self.light else { return false };
        // Nodes are made in order and an operand is older than its user, so
        // the taint of the new nodes follows from that of the old ones.
        for i in self.lit.len()..self.g.len() {
            let node = self.g.node(i as NodeId);
            let lit = rule.is_source(&node.op) || node.args.iter().any(|&a| self.lit[a as usize]);
            self.lit.push(lit);
        }
        self.lit[n as usize]
    }

    /// True if the value of the id `id` on this path is lit: a value with a
    /// lit scalar, an image of a light, a pointer into a light's block or
    /// with a lit index, or an opaque pointer into local memory.
    pub(crate) fn id_is_lit(&mut self, env: &Env, id: u32) -> bool {
        if self.light.is_none() {
            return false;
        }
        let Some(Some(val)) = env.borrow().get(id as usize).cloned() else { return false };
        let matches = |t: &Self, name: &str| t.light.as_ref().is_some_and(|r| r.matches(name));
        match val {
            Val::Scalars(x) => x.iter().any(|&n| self.is_lit(n)),
            Val::Resource(name) | Val::Sampled(name, _) => matches(self, &name),
            Val::Ptr(p) => matches(self, &p.path) || p.dynamic.iter().any(|&(i, ..)| self.is_lit(i)),
            Val::Mem(p) => p.opaque,
        }
    }

    /// Fresh light leaves for the scalars of type `ty`, named after `what`.
    pub(crate) fn light_leaves(&mut self, ty: u32, what: &str) -> Result<Vec<NodeId>, Error> {
        let kinds = self.m.flat_kinds(ty)?;
        Ok(kinds.iter().enumerate().map(|(k, &kind)| self.g.leaf(kind, &format!("{LIGHT_PREFIX}{what}.{k}"))).collect())
    }

    /// The result of an instruction that the translator does not have, if it
    /// is lit: light leaves. `None` if the translation has no [`LightRule`],
    /// the instruction has no result, or no operand is lit.
    pub(crate) fn opaque_result(&mut self, env: &Env, ins: &Inst) -> Result<Option<()>, Error> {
        if self.light.is_none() || ins.id == 0 || ins.ty == 0 {
            return Ok(None);
        }
        if !ins.args.clone().iter().any(|&a| self.id_is_lit(env, a)) {
            return Ok(None);
        }
        let leaves = self.light_leaves(ins.ty, &format!("%{}", ins.id))?;
        self.set(env, ins.id, Val::Scalars(leaves.into()))?;
        Ok(Some(()))
    }

    /// The values after a loop whose trip count depends on the lights: each
    /// id that the loop defines, each phi of its merge block, and each memory
    /// slot that the loop changed (`entry` before the loop, `after` after the
    /// iterations that were translated) is a light leaf.
    pub(crate) fn opaque_loop(
        &mut self,
        header: &Block,
        merge: u32,
        env: &Env,
        entry: &Mem,
        after: (&Env, &Mem),
    ) -> Result<(Env, Mem), Error> {
        let out = snapshot(env);
        let defs = self.loop_defs(header, merge)?;
        for &id in defs.iter() {
            let Some(Val::Scalars(x)) = after.0.borrow()[id as usize].clone() else { continue };
            // A phi of the header still has its value from before the
            // iteration (the accumulator's start): its witness is its value
            // from inside the loop, after the iteration.
            let inside = header.phis.iter().find(|p| p.id == id).and_then(|p| {
                p.args.chunks(2).map(|c| c[0]).find(|v| *v != id && defs.contains(v))
            });
            let once = match inside.and_then(|v| after.0.borrow().get(v as usize).cloned().flatten()) {
                Some(Val::Scalars(w)) if w.len() == x.len() => w,
                _ => x.clone(),
            };
            let v: Vec<NodeId> = (0..x.len())
                .map(|k| {
                    let kind = self.g.node(x[k]).kind;
                    let leaf = self.g.leaf(kind, &format!("{LIGHT_PREFIX}loop%{}.%{id}.{k}", header.label));
                    self.witness.insert(leaf, once[k]);
                    leaf
                })
                .collect();
            self.set(&out, id, Val::Scalars(v.into()))?;
        }
        let m = self.m;
        for phi in &m.block_at(merge)?.phis {
            let v = self.light_leaves(phi.ty, &format!("loop%{}.%{}", header.label, phi.id))?;
            // The witness of a phi: its first value that the iteration defines.
            let once = phi.args.chunks(2).find_map(|c| match after.0.borrow().get(c[0] as usize) {
                Some(Some(Val::Scalars(x))) if x.len() == v.len() => Some(x.clone()),
                _ => None,
            });
            for (&leaf, &w) in v.iter().zip(once.iter().flat_map(|x| x.iter())) {
                self.witness.insert(leaf, w);
            }
            self.set(&out, phi.id, Val::Scalars(v.into()))?;
        }
        let mut mem = (**entry).clone();
        let changed: HashSet<u32> = after
            .1
            .iter()
            .filter(|(var, slots)| entry.get(var).is_none_or(|before| !std::rc::Rc::ptr_eq(before, slots)))
            .map(|(&var, _)| var)
            .collect();
        for var in changed {
            let slots = &after.1[&var];
            let before = entry.get(&var);
            let v: Vec<NodeId> = slots
                .iter()
                .enumerate()
                .map(|(k, &s)| {
                    if before.and_then(|b| b.get(k)) == Some(&s) {
                        return s;
                    }
                    let kind = self.g.node(s).kind;
                    let leaf = self.g.leaf(kind, &format!("{LIGHT_PREFIX}loop%{}.mem%{var}.{k}", header.label));
                    self.witness.insert(leaf, s);
                    leaf
                })
                .collect();
            mem.insert(var, v.into());
        }
        Ok((out, std::rc::Rc::new(mem)))
    }
}
