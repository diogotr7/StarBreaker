//! Loops that the translator cannot unroll, in a pixel shader of which the
//! caller takes only some outputs (WOR-4306).
//!
//! The number of steps of such a loop is not proven, so nothing that it
//! writes has a known value. [`crate::translate`] refuses the shader.
//! [`crate::translate_pixel`] gives an *unproven leaf* (name prefix
//! [`UNPROVEN_PREFIX`]) to each value and each memory slot that the loop can
//! write ([`Translator::unproven_loop`]) and goes on. The leaf name holds the
//! refusal of the loop. [`crate::variant::specialize`] returns that refusal if
//! a root still reads the leaf with the values of the material, so no variant
//! has one. A branch that is not taken drops a leaf; arithmetic does not
//! ([`Graph::op`] keeps `0 * leaf`).
//!
//! What a loop can write comes from its blocks, not from the steps that were
//! translated: a later step can take another branch. A loop that can discard
//! the pixel, leave the function or an outer construct, or write in a way that
//! is not followed here is refused at once.
//!
//! - [`is_unproven`], [`refusal`]: find the leaves in a graph.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rspirv::spirv::{GlslStd450Op, Op as SpvOp};

use crate::Error;
use crate::graph::{Graph, Kind, NodeId, Op};
use crate::memory::{Mem, MemPtr};
use crate::module::{Block, Inst};
use crate::translate::{Env, Translator, Val, snapshot};

/// Name prefix of an unproven leaf: `unproven:<place>|<refusal>`.
pub const UNPROVEN_PREFIX: &str = "unproven:";

/// True if `leaf` is the name of an unproven leaf.
pub fn is_unproven(leaf: &str) -> bool {
    leaf.starts_with(UNPROVEN_PREFIX)
}

/// The refusal of the first unproven leaf among `nodes`.
pub fn refusal(g: &Graph, nodes: &[NodeId]) -> Option<Error> {
    nodes.iter().find_map(|&n| match &g.node(n).op {
        // A shift or a mask of an integer leaf is a field of it.
        Op::Leaf(name) | Op::Field { leaf: name, .. } => {
            let (_, why) = name.strip_prefix(UNPROVEN_PREFIX)?.split_once('|')?;
            Some(Error::Unsupported(why.to_owned()))
        }
        _ => None,
    })
}

impl Translator<'_> {
    fn unproven_leaves(&mut self, kinds: &[Kind], place: &str, why: &str) -> Vec<NodeId> {
        // A loop in an unrolled loop runs more than once, with other values.
        let at = self.g.len();
        let name = |k: usize| format!("{UNPROVEN_PREFIX}{place}.{k}@{at}|{why}");
        kinds.iter().enumerate().map(|(k, &kind)| self.g.leaf(kind, &name(k))).collect()
    }

    /// The values and the memory after the loop at `header`, which is refused
    /// for the reason `why`: an unproven leaf for each that the loop can
    /// write. `env` and `before` are those before the loop, `stops` the labels
    /// where the enclosing constructs go on. An error if the translation is
    /// strict, or if the loop can do more than write values.
    pub(crate) fn unproven_loop(
        &mut self,
        header: &Block,
        merge: u32,
        env: &Env,
        before: &Mem,
        stops: &[u32],
        why: &str,
    ) -> Result<(Env, Mem), Error> {
        let refused = || Error::Unsupported(why.to_owned());
        let Some(known) = &mut self.unproven else { return Err(refused()) };
        if !known.iter().any(|(label, _)| *label == header.label) {
            known.push((header.label, why.to_owned()));
        }

        let m = self.m;
        let (mut labels, mut blocks, mut stack) = (BTreeSet::new(), Vec::new(), vec![header.label]);
        while let Some(label) = stack.pop() {
            if label == merge || !labels.insert(label) {
                continue;
            }
            let b = m.block_at(label)?;
            if stops.contains(&label) || matches!(b.term.op, SpvOp::Kill | SpvOp::Return) {
                return Err(refused());
            }
            stack.extend(&b.succ);
            blocks.push(b);
        }
        let insts = || blocks.iter().flat_map(|b| b.phis.iter().chain(&b.insts));
        let defs: BTreeMap<u32, &Inst> = insts().filter(|i| i.id != 0).map(|i| (i.id, i)).collect();

        let mut mem = (**before).clone();
        for ins in insts() {
            match ins.op {
                SpvOp::Store => {}
                SpvOp::FunctionCall => return Err(refused()),
                // These write through a pointer operand.
                SpvOp::ExtInst
                    if ins.args.get(1).is_some_and(|&f| f == GlslStd450Op::Modf as u32 || f == GlslStd450Op::Frexp as u32) =>
                {
                    return Err(refused());
                }
                // No result: an image write, a demote, a barrier, ...
                _ if ins.id == 0 => return Err(refused()),
                _ => continue,
            }
            let p = self.loop_pointer(env, &defs, ins.args[0]).ok_or_else(refused)?;
            let mut slots = mem.get(&p.var).ok_or_else(refused)?.to_vec();
            let written = if p.opaque { 0..slots.len() } else { p.off..p.off + m.flat_len(p.ty)? };
            let part = slots.get_mut(written).ok_or_else(refused)?;
            let kinds: Vec<Kind> = part.iter().map(|&s| self.g.node(s).kind).collect();
            part.copy_from_slice(&self.unproven_leaves(&kinds, &format!("mem%{}+{}", p.var, p.off), why));
            mem.insert(p.var, slots.into());
        }

        let out = snapshot(env);
        for (&id, ins) in &defs {
            if let Ok(kinds) = m.flat_kinds(ins.ty) {
                let leaves = self.unproven_leaves(&kinds, &format!("%{id}"), why);
                self.set(&out, id, Val::Scalars(leaves.into()))?;
                continue;
            }
            // A pointer or an image of the loop has no leaf: only the loop may read it.
            let reads = |i: &Inst| i.args.contains(&id);
            let after = m.blocks.values().filter(|b| !labels.contains(&b.label));
            if after.into_iter().any(|b| b.phis.iter().chain(&b.insts).any(reads) || reads(&b.term)) {
                return Err(refused());
            }
        }
        for phi in &m.block_at(merge)?.phis {
            let kinds = m.flat_kinds(phi.ty)?;
            let leaves = self.unproven_leaves(&kinds, &format!("%{}", phi.id), why);
            self.set(&out, phi.id, Val::Scalars(leaves.into()))?;
        }
        Ok((out, Rc::new(mem)))
    }

    /// Where the pointer `id` of a loop points to at any step: `opaque` (the
    /// whole variable) if an index is made in the loop (`defs`) or is not a
    /// constant. `None`: not a pointer into local memory that is followed.
    fn loop_pointer(&mut self, env: &Env, defs: &BTreeMap<u32, &Inst>, id: u32) -> Option<MemPtr> {
        let Some(ins) = defs.get(&id) else {
            let known = env.borrow().get(id as usize).cloned().flatten();
            return match known {
                Some(Val::Mem(p)) => Some(MemPtr { var: p.var, ty: p.ty, off: p.off, opaque: p.opaque, pick: p.pick }),
                _ => None,
            };
        };
        if !matches!(ins.op, SpvOp::AccessChain | SpvOp::InBoundsAccessChain) {
            return None;
        }
        let base = self.loop_pointer(env, defs, ins.args[0])?;
        let indices = &ins.args[1..];
        let fixed = !indices.iter().any(|i| defs.contains_key(i));
        let exact = if fixed { self.mem_access(env, &base, indices).ok() } else { None };
        Some(exact.unwrap_or(MemPtr { opaque: true, ..base }))
    }
}
