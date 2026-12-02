//! Shader-local memory of the translator: function variables and outputs.
//!
//! [`Mem`] holds the scalars of each variable on one path of the function.
//! The translator runs both arms of a branch, so each arm gets its own copy,
//! and `Translator::join` makes one memory where the paths meet: a variable
//! that differs becomes `select(condition of the path, ...)`.
//!
//! [`MemPtr`] is a pointer into a variable: a flat offset. Every index of an
//! access chain must be a constant in range (after loop unrolling, the index
//! of a loop counter is one). Another index is refused: no shader in scope
//! has one, so there is no data to test it with.

use std::collections::HashMap;
use std::rc::Rc;

use crate::Error;
use crate::graph::NodeId;
use crate::module::Type;
use crate::translate::{Env, Translator};

/// Variable id to its scalars, in flat order, on one path.
pub(crate) type Mem = Rc<HashMap<u32, Rc<[NodeId]>>>;

/// A pointer into shader-local memory.
#[derive(Debug)]
pub(crate) struct MemPtr {
    pub var: u32,
    /// The type pointed to.
    pub ty: u32,
    /// Flat offset in the variable.
    pub off: usize,
}

impl Translator<'_> {
    /// Zero for each scalar of type `ty`: the value of memory before a store.
    /// SPIR-V does not define that value.
    pub(crate) fn zeros(&mut self, ty: u32) -> Result<Rc<[NodeId]>, Error> {
        Ok(self.m.flat_kinds(ty)?.iter().map(|&k| self.g.constant(k, 0)).collect())
    }

    /// Extend a pointer by the indices of an access chain.
    pub(crate) fn mem_access(&mut self, env: &Env, base: &MemPtr, indices: &[u32]) -> Result<MemPtr, Error> {
        let mut p = MemPtr { var: base.var, ty: base.ty, off: base.off };
        for &i in indices {
            let index = self.scalar(env, i)?;
            let count = match self.m.ty(p.ty)? {
                Type::Struct { members } => members.len() as u32,
                Type::Array { len: count, .. } | Type::Vector { count, .. } | Type::Matrix { count, .. } => *count,
                t => return Err(Error::Unsupported(format!("access into {t:?}"))),
            };
            let Some(c) = self.g.const_bits(index).filter(|&c| c < count) else {
                return Err(Error::Unsupported("index into a local variable that is not a constant in range".into()));
            };
            let (off, member) = self.m.member(p.ty, c)?;
            (p.off, p.ty) = (p.off + off, member);
        }
        Ok(p)
    }

    fn variable<'a>(&self, mem: &'a Mem, var: u32) -> Result<&'a Rc<[NodeId]>, Error> {
        mem.get(&var).ok_or_else(|| Error::Malformed(format!("variable %{var} is used before its declaration")))
    }

    /// The scalars that `p` points to.
    pub(crate) fn mem_load(&mut self, mem: &Mem, p: &MemPtr) -> Result<Vec<NodeId>, Error> {
        let whole = self.variable(mem, p.var)?;
        let part = whole.get(p.off..p.off + self.m.flat_len(p.ty)?);
        part.map(<[NodeId]>::to_vec).ok_or_else(|| Error::Malformed(format!("load past the end of %{}", p.var)))
    }

    /// Store `value` where `p` points to.
    pub(crate) fn mem_store(&mut self, mem: &mut Mem, p: &MemPtr, value: &[NodeId]) -> Result<(), Error> {
        let mut whole = self.variable(mem, p.var)?.to_vec();
        let Some(part) = whole.get_mut(p.off..p.off + value.len()) else {
            return Err(Error::Malformed(format!("store of {} scalars past the end of %{}", value.len(), p.var)));
        };
        part.copy_from_slice(value);
        Rc::make_mut(mem).insert(p.var, whole.into());
        Ok(())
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
