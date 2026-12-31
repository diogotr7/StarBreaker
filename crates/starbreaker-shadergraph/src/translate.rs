//! SPIR-V entry function to a flat scalar graph: the control flow.
//!
//! [`translate`] executes the function symbolically and returns a
//! [`Translation`]: the graph, the scalars of each output variable, the
//! discard condition and [`Stats`].
//!
//! - A selection becomes `select(condition, a, b)` at its merge block.
//! - A loop is unrolled while its back-edge condition folds to a constant. A
//!   loop that does not end in [`MAX_UNROLL`] iterations is refused; the
//!   refusal names the inputs of a back-edge condition that does not fold
//!   ([`LOOP_TRIP_INPUTS`]). [`translate_pixel`] goes on past such a loop, with
//!   leaves that refuse only the values that read it (`unproven.rs`).
//! - `OpKill` becomes the discard condition.
//! - Function variables and outputs are memory (`memory.rs`). Each path has
//!   its own memory, and the memories are joined where the paths meet. An
//!   output has the value that the path to the return stored.
//! - A path that ends in `OpUnreachable` is not taken: it adds nothing.
//!
//! The instructions themselves are in `exec.rs`, `library.rs` and `image.rs`.
//! The function must be fully inlined: a function call is refused.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use rspirv::spirv::{Op as SpvOp, StorageClass};

use crate::Error;
use crate::graph::{Graph, NodeId, Op, ScalarOp};
use crate::light::LightRule;
use crate::memory::{Mem, MemPtr};
use crate::module::{Block, Merge, Module, Type};
use crate::unproven;

/// The largest number of iterations that a loop is unrolled to.
pub const MAX_UNROLL: usize = 64;

/// The words of the refusal of a loop whose back-edge condition does not fold
/// to a constant: its trip count depends on the inputs that follow (the leaf
/// names that the condition reads, sorted, then `)`). A loop whose condition
/// folds but runs past [`MAX_UNROLL`] has the plain refusal.
pub const LOOP_TRIP_INPUTS: &str = "loop whose trip count depends on the inputs (";

/// The refusal words of a loop over `leaves` ([`LOOP_TRIP_INPUTS`]).
pub fn loop_trip_refusal(leaves: &[&str]) -> String {
    format!("{LOOP_TRIP_INPUTS}{})", leaves.join(", "))
}

/// The leaves of a [`loop_trip_refusal`] in `reason` (which may have words
/// before it), in order. `None` for another refusal.
pub fn loop_trip_leaves(reason: &str) -> Option<Vec<&str>> {
    let (_, leaves) = reason.split_once(LOOP_TRIP_INPUTS)?;
    Some(leaves.strip_suffix(')').unwrap_or(leaves).split(", ").collect())
}

/// Counters of one translation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub loops: usize,
    /// Back edges taken, over all loops.
    pub iterations: usize,
    /// Derivative instructions executed (texture gradients not counted).
    pub derivatives: usize,
}

/// The result of [`translate`].
#[derive(Debug)]
pub struct Translation {
    pub graph: Graph,
    /// Output variable name to its scalars, in flat order.
    pub outputs: BTreeMap<String, Vec<NodeId>>,
    /// Boolean node: true when the pixel is discarded.
    pub discard: NodeId,
    pub stats: Stats,
    /// For a light leaf of an opaque light loop (`light.rs`): the value that
    /// the leaf has after one translated iteration of the loop. It is not
    /// the value of the leaf, but its cone shows what the loop reads for
    /// each light (the normal, the smoothness): the facts that `cut.rs` needs
    /// to name the lit terms.
    pub witness: BTreeMap<NodeId, NodeId>,
}

impl Translation {
    /// The output scalars in name order, then the discard condition.
    pub fn roots(&self) -> Vec<NodeId> {
        self.outputs.values().flatten().copied().chain([self.discard]).collect()
    }

    /// Number of derivative nodes that an output or the discard depends on.
    /// A derivative that only fed a texture gradient is not in the graph.
    pub fn live_derivatives(&self) -> usize {
        let live = self.graph.live(&self.roots());
        live.iter().filter(|&&n| matches!(self.graph.node(n).op, Op::Deriv(_))).count()
    }
}

/// A pointer into input data: the leaf path so far, and the dynamic indices
/// in it (index node, length, whether it picks a vector component), marked
/// `[?k]` in the path.
#[derive(Debug)]
pub(crate) struct Pointer {
    pub ty: u32,
    pub path: String,
    pub dynamic: Vec<(NodeId, u32, bool)>,
}

/// The value of an id during translation.
#[derive(Debug, Clone)]
pub(crate) enum Val {
    Scalars(Rc<[NodeId]>),
    Ptr(Rc<Pointer>),
    /// A pointer into shader-local memory: a function variable or an output.
    Mem(Rc<MemPtr>),
    /// An image or sampler variable.
    Resource(Rc<str>),
    /// Image and sampler names.
    Sampled(Rc<str>, Rc<str>),
}

/// Values by id. Branches of one selection share the map; a loop iteration
/// and an exit from a loop get a copy.
pub(crate) type Env = Rc<RefCell<Vec<Option<Val>>>>;

pub(crate) fn snapshot(env: &Env) -> Env {
    Rc::new(RefCell::new(env.borrow().clone()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Label(u32),
    Kill,
    Return,
}

/// Control arriving at `target` from block `pred` under `cond`.
struct Arrival {
    target: Target,
    pred: u32,
    cond: NodeId,
    env: Env,
    mem: Mem,
}

fn memories(arrivals: &[Arrival]) -> Vec<(NodeId, Mem)> {
    arrivals.iter().map(|a| (a.cond, a.mem.clone())).collect()
}

pub(crate) struct Translator<'m> {
    pub m: &'m Module,
    pub g: Graph,
    pub stats: Stats,
    pub consts: HashMap<u32, Rc<[NodeId]>>,
    loop_defs: HashMap<u32, Rc<Vec<u32>>>,
    loop_merges: HashSet<u32>,
    /// The light sources of a translation that cuts away the lit part.
    pub light: Option<LightRule>,
    /// For each node: true if it is lit ([`Translator::is_lit`]).
    pub lit: Vec<bool>,
    /// See [`Translation::witness`].
    pub witness: BTreeMap<NodeId, NodeId>,
    /// What the translation takes that no graph of a material has.
    pub dialect: Dialect,
    /// The loops that got unproven leaves, by the label of the header, with
    /// the refusal of each. `None`: such a loop refuses the shader.
    pub unproven: Option<Vec<(u32, String)>>,
    /// The value of each integer input that is a constant here
    /// ([`translate_pixel_with_counts`]).
    pub counts: BTreeMap<String, u32>,
}

/// What a translation takes besides the instructions that a graph can have:
/// the probes of a vertex shader need less of a value than a material does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// Nothing.
    Graph,
    /// A texture gather is a value read from that texture
    /// ([`translate_vertex_textures`]).
    Gather,
    /// The number of the vertex picks an element of a local array
    /// ([`translate_vertex_number`]).
    VertexNumber,
}

/// Translate the entry function of `module`.
pub fn translate(module: &Module) -> Result<Translation, Error> {
    translate_with(module, None, Dialect::Graph, None)
}

/// [`translate`] for the last vertex probe
/// (`vertex::Probed::with_vertex_textures`, WOR-1335): an `OpImageGather`,
/// which no graph has, gives the inputs [`gather_name`]. The probe needs only
/// to know that a value is read from a texture, never the value; no binding
/// gives these inputs a value.
pub(crate) fn translate_vertex_textures(module: &Module) -> Result<Translation, Error> {
    translate_with(module, None, Dialect::Gather, None)
}

/// [`translate`] for the vertex shader of a grid of pictures
/// (`vertex::Probed::of_pictures`, WOR-4939): it makes the corners of its face
/// from a local array by the number of the vertex.
pub(crate) fn translate_vertex_number(module: &Module) -> Result<Translation, Error> {
    translate_with(module, None, Dialect::VertexNumber, None)
}

/// Translate the entry function of a forward shader with lighting. The
/// values that depend on the light sources of `light` can be light leaves
/// (`light.rs`); the other values are exact, as with [`translate`].
pub fn translate_lit(module: &Module, light: &LightRule) -> Result<Translation, Error> {
    translate_with(module, Some(light.clone()), Dialect::Graph, None)
}

/// Translate the pixel shader of a pass that the exporter takes some outputs
/// of. As [`translate`], or [`translate_lit`] with a `light`, but what a loop
/// writes that cannot be unrolled is an unproven leaf (`unproven.rs`).
/// [`crate::variant::specialize`] refuses the roots that read one; a caller
/// that uses the graph in another way must ask [`crate::unproven::refusal`].
pub fn translate_pixel(module: &Module, light: Option<&LightRule>) -> Result<Translation, Error> {
    translate_pixel_with_counts(module, light, &BTreeMap::new())
}

/// [`translate_pixel`], where each integer input that `counts` names is that
/// number: how often a loop runs is a value of the material (`loop_counts` of
/// the table, WOR-4939). The translation is then only for the materials with
/// those numbers.
pub fn translate_pixel_with_counts(
    module: &Module,
    light: Option<&LightRule>,
    counts: &BTreeMap<String, u32>,
) -> Result<Translation, Error> {
    translate_with(module, light.cloned(), Dialect::Graph, Some(counts))
}

/// `counts`: those of [`translate_pixel_with_counts`]; `None` for a strict
/// translation, which refuses a loop that is not proven.
fn translate_with(
    module: &Module,
    light: Option<LightRule>,
    dialect: Dialect,
    counts: Option<&BTreeMap<String, u32>>,
) -> Result<Translation, Error> {
    let mut t = Translator {
        m: module,
        g: Graph::new(),
        stats: Stats::default(),
        consts: HashMap::new(),
        loop_defs: HashMap::new(),
        loop_merges: module.blocks.values().filter_map(|b| match b.merge {
            Some(Merge::Loop { merge, .. }) => Some(merge),
            _ => None,
        }).collect(),
        light,
        lit: Vec::new(),
        witness: BTreeMap::new(),
        dialect,
        unproven: counts.map(|_| Vec::new()),
        counts: counts.cloned().unwrap_or_default(),
    };
    let env: Env = Rc::new(RefCell::new(vec![None; module.bound as usize]));
    let mut start = HashMap::new();
    for (&id, var) in &module.vars {
        let name: Rc<str> = module.var_name(id).into();
        let val = match (module.ty(var.pointee)?, var.class) {
            (Type::Image { .. } | Type::Sampler | Type::SampledImage, _) => Val::Resource(name),
            (_, StorageClass::Output) => {
                start.insert(id, t.zeros(var.pointee)?);
                Val::Mem(Rc::new(MemPtr { var: id, ty: var.pointee, off: 0, opaque: false, pick: None }))
            }
            _ => Val::Ptr(Rc::new(Pointer { ty: var.pointee, path: name.to_string(), dynamic: Vec::new() })),
        };
        t.set(&env, id, val)?;
    }
    let start: Mem = Rc::new(start);
    let always = t.g.boolean(true);
    let arrivals = t.run(module.entry, 0, always, &env, start.clone(), &[], false).map_err(|e| {
        // The first loop that is not proven is the refusal, as in a strict translation.
        match t.unproven.iter().flatten().next() {
            Some((_, why)) => Error::Unsupported(why.clone()),
            None => e,
        }
    })?;
    let mut discard = t.g.boolean(false);
    let mut returns = Vec::new();
    for a in arrivals {
        match a.target {
            Target::Kill => discard = t.g.op(ScalarOp::LOr, &[discard, a.cond]),
            Target::Return => returns.push((a.cond, a.mem)),
            Target::Label(_) => {}
        }
    }
    // A shader that always discards has no return: its outputs are not defined.
    let end = if returns.is_empty() { start } else { t.join(&returns) };
    let stored = module.stored_outputs();
    let outputs = stored.iter().filter_map(|id| Some((module.var_name(*id), end.get(id)?.to_vec()))).collect();
    Ok(Translation { graph: t.g, outputs, discard, stats: t.stats, witness: t.witness })
}

impl<'m> Translator<'m> {
    pub(crate) fn set(&self, env: &Env, id: u32, val: Val) -> Result<(), Error> {
        let mut e = env.borrow_mut();
        let slot = e.get_mut(id as usize).ok_or_else(|| Error::Malformed(format!("%{id} is above the id bound")))?;
        *slot = Some(val);
        Ok(())
    }

    /// Evaluate the phis of `block` for these arrivals, into `env`.
    fn phis(&mut self, block: &Block, arrivals: &[Arrival], env: &Env) -> Result<(), Error> {
        let mut new = Vec::new();
        for phi in &block.phis {
            let mut out: Option<Vec<NodeId>> = None;
            for a in arrivals.iter().rev() {
                let source = phi.args.chunks(2).find(|c| c.get(1) == Some(&a.pred)).ok_or_else(|| {
                    Error::Malformed(format!("phi %{} has no value for block %{}", phi.id, a.pred))
                })?;
                let v = self.scalars(&a.env, source[0])?;
                out = Some(match out {
                    None => v.to_vec(),
                    Some(o) => v.iter().zip(o).map(|(&x, o)| self.g.select(a.cond, x, o)).collect(),
                });
            }
            new.push((phi.id, out.unwrap_or_default()));
        }
        for (id, v) in new {
            self.set(env, id, Val::Scalars(v.into()))?;
        }
        Ok(())
    }

    /// Execute from `label`. Returns the arrivals at stop labels, the kills
    /// and the returns. `cond` is the path condition from the start of the
    /// enclosing construct. With `start`, the phis of the first block are
    /// already evaluated (a merge block, or a loop header in one iteration).
    fn run(
        &mut self,
        mut label: u32,
        mut pred: u32,
        mut cond: NodeId,
        env: &Env,
        mut mem: Mem,
        stops: &[u32],
        mut start: bool,
    ) -> Result<Vec<Arrival>, Error> {
        let m = self.m;
        let mut left = Vec::new(); // arrivals that left through an enclosing construct
        loop {
            let b = m.block_at(label)?;
            if !start {
                if stops.contains(&label) {
                    // An exit from a loop keeps the values of that moment.
                    let env = if self.loop_merges.contains(&label) { snapshot(env) } else { env.clone() };
                    left.push(Arrival { target: Target::Label(label), pred, cond, env, mem });
                    return Ok(left);
                }
                if let Some(Merge::Loop { merge, cont }) = b.merge {
                    let (away, after) = self.unroll(b, merge, cont, pred, cond, env, mem, stops)?;
                    left.extend(away);
                    if let Some((after, mem)) = after {
                        left.extend(self.run(merge, 0, cond, &after, mem, stops, true)?);
                    }
                    return Ok(left);
                }
                let always = self.g.boolean(true);
                let from = Arrival { target: Target::Label(label), pred, cond: always, env: env.clone(), mem: mem.clone() };
                self.phis(b, &[from], env)?;
            }
            start = false;
            for ins in &b.insts {
                match self.exec(env, &mut mem, ins) {
                    Err(Error::Unsupported(why)) => {
                        if self.opaque_result(env, ins)?.is_none() {
                            return Err(Error::Unsupported(why));
                        }
                    }
                    other => other?,
                }
            }
            let t = &b.term;
            let edges: Vec<(u32, NodeId)> = match t.op {
                SpvOp::Branch => {
                    (label, pred) = (t.args[0], b.label);
                    continue;
                }
                SpvOp::Kill => {
                    left.push(Arrival { target: Target::Kill, pred: b.label, cond, env: env.clone(), mem });
                    return Ok(left);
                }
                SpvOp::Return => {
                    left.push(Arrival { target: Target::Return, pred: b.label, cond, env: env.clone(), mem });
                    return Ok(left);
                }
                // Not taken when the shader runs: the path adds nothing.
                SpvOp::Unreachable => return Ok(left),
                SpvOp::BranchConditional => {
                    let c = self.scalar(env, t.args[0])?;
                    vec![(t.args[1], c), (t.args[2], self.g.op(ScalarOp::LNot, &[c]))]
                }
                SpvOp::Switch => {
                    let selector = self.scalar(env, t.args[0])?;
                    let mut edges = Vec::new();
                    let mut none = self.g.boolean(true);
                    for case in t.args[2..].chunks_exact(2) {
                        let literal = self.g.int(case[0]);
                        let hit = self.g.op(ScalarOp::IEq, &[selector, literal]);
                        edges.push((case[1], hit));
                        let miss = self.g.op(ScalarOp::LNot, &[hit]);
                        none = self.g.op(ScalarOp::LAnd, &[none, miss]);
                    }
                    edges.push((t.args[1], none));
                    edges
                }
                op => return Err(Error::Unsupported(format!("terminator {op:?}"))),
            };
            let merge = match b.merge {
                Some(Merge::Selection { merge }) if !stops.contains(&merge) => Some(merge),
                _ => None,
            };
            let inner: Vec<u32> = stops.iter().copied().chain(merge).collect();
            let mut here = Vec::new();
            let mut left_through_other_than_kill = false;
            for (target, c) in edges {
                if self.g.const_bits(c) == Some(0) {
                    continue; // dead edge
                }
                for mut a in self.run(target, b.label, c, env, mem.clone(), &inner, false)? {
                    if merge.is_some_and(|m| a.target == Target::Label(m)) {
                        here.push(a);
                    } else {
                        left_through_other_than_kill |= a.target != Target::Kill;
                        a.cond = self.g.op(ScalarOp::LAnd, &[cond, a.cond]);
                        left.push(a);
                    }
                }
            }
            let Some(merge) = merge.filter(|_| !here.is_empty()) else {
                return Ok(left);
            };
            if left_through_other_than_kill {
                let mut reach = self.g.boolean(false);
                for a in &here {
                    reach = self.g.op(ScalarOp::LOr, &[reach, a.cond]);
                }
                cond = self.g.op(ScalarOp::LAnd, &[cond, reach]);
            }
            // else: all paths join again (a discarded pixel does not matter afterwards)
            self.phis(m.block_at(merge)?, &here, env)?;
            mem = self.join(&memories(&here));
            (label, pred, start) = (merge, 0, true);
        }
    }

    /// Ids defined inside the loop (header up to, not including, the merge).
    pub(crate) fn loop_defs(&mut self, header: &Block, merge: u32) -> Result<Rc<Vec<u32>>, Error> {
        if let Some(d) = self.loop_defs.get(&header.label) {
            return Ok(d.clone());
        }
        let mut seen = HashSet::new();
        let mut stack = vec![header.label];
        let mut ids = Vec::new();
        while let Some(x) = stack.pop() {
            if x == merge || !seen.insert(x) {
                continue;
            }
            let b = self.m.block_at(x)?;
            stack.extend(&b.succ);
            ids.extend(b.phis.iter().chain(&b.insts).map(|i| i.id).filter(|&id| id != 0));
        }
        let ids = Rc::new(ids);
        self.loop_defs.insert(header.label, ids.clone());
        Ok(ids)
    }

    /// Unroll the loop at `header`. Returns the arrivals elsewhere, and the
    /// values after the loop (`None` if no path reaches the merge block).
    #[allow(clippy::too_many_arguments)]
    fn unroll(
        &mut self,
        header: &Block,
        merge: u32,
        cont: u32,
        pred: u32,
        cond: NodeId,
        env: &Env,
        mem: Mem,
        stops: &[u32],
    ) -> Result<(Vec<Arrival>, Option<(Env, Mem)>), Error> {
        self.stats.loops += 1;
        let always = self.g.boolean(true);
        let mut exits = Vec::new();
        let mut away = Vec::new();
        let before = mem.clone();
        // Once unproven, always unproven: an outer loop does not try it again.
        let known = self.unproven.iter().flatten().find(|(label, _)| *label == header.label);
        if let Some(why) = known.map(|(_, why)| why.clone()) {
            return self.unproven_loop(header, merge, env, &before, stops, &why).map(|after| (Vec::new(), Some(after)));
        }
        let mut entry = Arrival { target: Target::Label(header.label), pred, cond: always, env: env.clone(), mem };
        let body_stops: Vec<u32> = stops.iter().copied().chain([merge, cont, header.label]).collect();
        let cont_stops: Vec<u32> = stops.iter().copied().chain([merge, header.label]).collect();
        for iteration in 0.. {
            if iteration == MAX_UNROLL {
                let why = if self.g.const_bits(entry.cond).is_some() {
                    "loop does not fold to a constant trip count".to_owned()
                } else if let Some(Error::Unsupported(why)) = unproven::refusal(&self.g, &self.g.live(&[entry.cond])) {
                    // The count depends on a loop before: its refusal has the inputs.
                    why
                } else {
                    let mut leaves: Vec<&str> = (self.g.live(&[entry.cond]).into_iter())
                        .filter_map(|n| match &self.g.node(n).op {
                            Op::Leaf(name) => Some(name.as_str()),
                            _ => None,
                        })
                        .collect();
                    leaves.sort_unstable();
                    leaves.dedup();
                    loop_trip_refusal(&leaves)
                };
                return self.unproven_loop(header, merge, env, &before, stops, &why).map(|after| (Vec::new(), Some(after)));
            }
            let e = snapshot(&entry.env);
            let from =
                Arrival { target: entry.target, pred: entry.pred, cond: always, env: entry.env.clone(), mem: entry.mem.clone() };
            self.phis(header, &[from], &e)?;
            let (to_cont, mut arrivals): (Vec<_>, Vec<_>) = self
                .run(header.label, 0, entry.cond, &e, entry.mem.clone(), &body_stops, true)?
                .into_iter()
                .partition(|a| a.target == Target::Label(cont));
            if to_cont.len() > 1 {
                let why = "loop with several continue edges";
                return self.unproven_loop(header, merge, env, &before, stops, why).map(|after| (Vec::new(), Some(after)));
            }
            for a in to_cont {
                arrivals.extend(self.run(cont, a.pred, a.cond, &a.env, a.mem, &cont_stops, false)?);
            }
            let mut next = Vec::new();
            for a in arrivals {
                if a.target == Target::Label(merge) {
                    exits.push(a);
                } else if a.target == Target::Label(header.label) {
                    if self.g.const_bits(a.cond) != Some(0) {
                        next.push(a);
                    }
                } else {
                    away.push(a);
                }
            }
            match next.len() {
                0 => break,
                // The loop over the lights: its trip count depends on them.
                1 if self.g.const_bits(next[0].cond).is_none() && self.is_lit(next[0].cond) => {
                    if !away.is_empty() {
                        return Err(Error::Unsupported("a loop over the lights that leaves the function".into()));
                    }
                    let a = next.remove(0);
                    let after = self.opaque_loop(header, merge, env, &before, (&a.env, &a.mem))?;
                    return Ok((Vec::new(), Some(after)));
                }
                1 => entry = next.remove(0),
                _ => {
                    let why = "loop with several back edges";
                    return self.unproven_loop(header, merge, env, &before, stops, why).map(|after| (Vec::new(), Some(after)));
                }
            }
            self.stats.iterations += 1;
        }
        for a in &mut away {
            a.cond = self.g.op(ScalarOp::LAnd, &[cond, a.cond]);
        }
        if exits.is_empty() {
            return Ok((away, None));
        }
        // A value made in the loop and read after it: the value of the exit taken.
        let out = snapshot(env);
        for &id in self.loop_defs(header, merge)?.iter() {
            let mut v: Option<Vec<NodeId>> = None;
            for a in exits.iter().rev() {
                let Some(Val::Scalars(x)) = a.env.borrow()[id as usize].clone() else { continue };
                v = Some(match v {
                    None => x.to_vec(),
                    Some(o) => x.iter().zip(o).map(|(&p, q)| self.g.select(a.cond, p, q)).collect(),
                });
            }
            if let Some(v) = v {
                self.set(&out, id, Val::Scalars(v.into()))?;
            }
        }
        self.phis(self.m.block_at(merge)?, &exits, &out)?;
        let mem = self.join(&memories(&exits));
        Ok((away, Some((out, mem))))
    }
}
