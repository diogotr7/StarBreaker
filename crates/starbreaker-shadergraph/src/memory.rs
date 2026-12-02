//! Shader-local memory of the translator: function variables and outputs.
//!
//! [`Mem`] holds the scalars of each variable on one path of the function.
//! The translator runs both arms of a branch, so each arm gets its own copy,
//! and `Translator::join` makes one memory where the paths meet: a variable
//! that differs becomes `select(condition of the path, ...)`.
//!
//! [`MemPtr`] is a pointer into a variable: a flat offset, plus the array
//! indices that are not constants ([`Dynamic`]). A load through a dynamic
//! index reads every element and selects one. A store writes every element
//! under the condition that the index is that element. An index that is out
//! of range is not defined in SPIR-V: here a load gives element 0 and a store
//! writes nothing.

use std::collections::HashMap;
use std::rc::Rc;

use crate::Error;
use crate::graph::{NodeId, ScalarOp};
use crate::module::Type;
use crate::translate::{Env, Translator};

/// Variable id to its scalars, in flat order, on one path.
pub(crate) type Mem = Rc<HashMap<u32, Rc<[NodeId]>>>;

/// An index that is not a constant in range: element `index` of `len`
/// elements that are `stride` scalars apart.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dynamic {
    index: NodeId,
    stride: usize,
    len: u32,
}

/// A pointer into shader-local memory.
#[derive(Debug)]
pub(crate) struct MemPtr {
    pub var: u32,
    /// The type pointed to.
    pub ty: u32,
    /// Flat offset in the variable, with every dynamic index at element 0.
    pub off: usize,
    pub dynamic: Vec<Dynamic>,
}

impl Translator<'_> {
    /// Zero for each scalar of type `ty`: the value of memory before a store.
    /// SPIR-V does not define that value.
    pub(crate) fn zeros(&mut self, ty: u32) -> Result<Rc<[NodeId]>, Error> {
        Ok(self.m.flat_kinds(ty)?.iter().map(|&k| self.g.constant(k, 0)).collect())
    }

    /// Extend a pointer by the indices of an access chain.
    pub(crate) fn mem_access(&mut self, env: &Env, base: &MemPtr, indices: &[u32]) -> Result<MemPtr, Error> {
        let mut p = MemPtr { var: base.var, ty: base.ty, off: base.off, dynamic: base.dynamic.clone() };
        for &i in indices {
            let index = self.scalar(env, i)?;
            let known = self.g.const_bits(index);
            let (elem, len) = match self.m.ty(p.ty)?.clone() {
                Type::Struct { .. } => {
                    let c = known.ok_or_else(|| Error::Malformed("dynamic index into a struct".into()))?;
                    let (off, member) = self.m.member(p.ty, c)?;
                    (p.off, p.ty) = (p.off + off, member);
                    continue;
                }
                Type::Array { elem, len } => (elem, len),
                Type::Vector { elem, count } | Type::Matrix { column: elem, count } => (elem, count),
                t => return Err(Error::Unsupported(format!("access into {t:?}"))),
            };
            let stride = self.m.flat_len(elem)?;
            match known {
                Some(c) if c < len => p.off += c as usize * stride,
                // Also a constant that is out of range: an unrolled loop can
                // make one on a path that the shader never takes.
                _ => p.dynamic.push(Dynamic { index, stride, len }),
            }
            p.ty = elem;
        }
        Ok(p)
    }

    fn variable<'a>(&self, mem: &'a Mem, var: u32) -> Result<&'a Rc<[NodeId]>, Error> {
        mem.get(&var).ok_or_else(|| Error::Malformed(format!("variable %{var} is used before its declaration")))
    }

    /// The scalars that `p` points to.
    pub(crate) fn mem_load(&mut self, mem: &Mem, p: &MemPtr) -> Result<Vec<NodeId>, Error> {
        let whole = self.variable(mem, p.var)?.clone();
        let count = self.m.flat_len(p.ty)?;
        Ok(self.pick(&whole, p.off, count, &p.dynamic))
    }

    fn pick(&mut self, whole: &[NodeId], off: usize, count: usize, dynamic: &[Dynamic]) -> Vec<NodeId> {
        let Some((d, rest)) = dynamic.split_first() else {
            return whole[off..off + count].to_vec();
        };
        let mut out = self.pick(whole, off, count, rest);
        for e in 1..d.len {
            let element = self.pick(whole, off + e as usize * d.stride, count, rest);
            let number = self.g.int(e);
            let hit = self.g.op(ScalarOp::IEq, &[d.index, number]);
            out = element.iter().zip(out).map(|(&v, o)| self.g.select(hit, v, o)).collect();
        }
        out
    }

    /// Store `value` where `p` points to.
    pub(crate) fn mem_store(&mut self, mem: &mut Mem, p: &MemPtr, value: &[NodeId]) -> Result<(), Error> {
        let mut whole = self.variable(mem, p.var)?.to_vec();
        if p.off + value.len() > whole.len() {
            return Err(Error::Malformed(format!("store of {} scalars past the end of %{}", value.len(), p.var)));
        }
        let always = self.g.boolean(true);
        self.put(&mut whole, p.off, value, &p.dynamic, always);
        Rc::make_mut(mem).insert(p.var, whole.into());
        Ok(())
    }

    fn put(&mut self, whole: &mut [NodeId], off: usize, value: &[NodeId], dynamic: &[Dynamic], hit: NodeId) {
        let Some((d, rest)) = dynamic.split_first() else {
            for (slot, &v) in whole[off..].iter_mut().zip(value) {
                *slot = self.g.select(hit, v, *slot);
            }
            return;
        };
        for e in 0..d.len {
            let number = self.g.int(e);
            let here = self.g.op(ScalarOp::IEq, &[d.index, number]);
            let here = self.g.op(ScalarOp::LAnd, &[hit, here]);
            self.put(whole, off + e as usize * d.stride, value, rest, here);
        }
    }

    /// The memory where paths meet. Each path has its condition; the paths
    /// exclude each other. The last path is the one taken when no condition
    /// of an earlier path holds, as for a phi.
    pub(crate) fn join(&mut self, paths: &[(NodeId, Mem)]) -> Mem {
        let Some(((_, last), earlier)) = paths.split_last() else { return Mem::default() };
        let mut out = last.clone();
        for (cond, mem) in earlier.iter().rev() {
            if Rc::ptr_eq(mem, &out) {
                continue;
            }
            for (&var, x) in mem.iter() {
                let joined: Rc<[NodeId]> = match out.get(&var) {
                    Some(o) if Rc::ptr_eq(o, x) => continue,
                    Some(o) => x.iter().zip(o.iter()).map(|(&p, &q)| self.g.select(*cond, p, q)).collect(),
                    None => x.clone(),
                };
                Rc::make_mut(&mut out).insert(var, joined);
            }
        }
        out
    }
}
