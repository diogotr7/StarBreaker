//! Shader-local memory of the translator: function variables and outputs.
//!
//! [`Mem`] holds the scalars of each variable on one path of the function.
//! The translator runs both arms of a branch, so each arm gets its own copy,
//! and `Translator::join` makes one memory where the paths meet: a variable
//! that differs becomes `select(condition of the path, ...)`.
//!
//! [`MemPtr`] is a pointer into a variable: a flat offset. Every index of an
//! access chain must be a constant in range (after loop unrolling, the index
//! of a loop counter is one). Another index is refused, except a lit index
//! in a translation with a light rule (`light.rs`): the pointer is then
//! opaque. A load through it gives light leaves, and a store through it makes
//! each scalar of the variable a light leaf.
//!
//! The vertex probe of a grid of pictures takes one more index
//! (`Dialect::VertexNumber`, WOR-4939): the shader picks the corner of its face
//! from a local array by the number of the vertex. A load there is a select
//! over the elements ([`Pick`]); a store there is refused.

use std::collections::HashMap;
use std::rc::Rc;

use crate::Error;
use crate::graph::{Kind, NodeId, ScalarOp};
use crate::module::Type;
use crate::translate::{Dialect, Env, Translator};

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
    /// The place is not known: an index was lit.
    pub opaque: bool,
    /// The element of an array that an index picks, when it is no constant.
    pub pick: Option<Pick>,
}

/// An index into a local array that is not a constant.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pick {
    index: NodeId,
    /// The elements of the array, and the scalars of each.
    count: u32,
    stride: usize,
}

const NOT_CONSTANT: &str = "index into a local variable that is not a constant in range";

impl Translator<'_> {
    /// Zero for each scalar of type `ty`: the value of memory before a store.
    /// SPIR-V does not define that value.
    pub(crate) fn zeros(&mut self, ty: u32) -> Result<Rc<[NodeId]>, Error> {
        Ok(self.m.flat_kinds(ty)?.iter().map(|&k| self.g.constant(k, 0)).collect())
    }

    /// Extend a pointer by the indices of an access chain.
    pub(crate) fn mem_access(&mut self, env: &Env, base: &MemPtr, indices: &[u32]) -> Result<MemPtr, Error> {
        let mut p = MemPtr { var: base.var, ty: base.ty, off: base.off, opaque: base.opaque, pick: base.pick };
        for &i in indices {
            let index = self.scalar(env, i)?;
            let count = match self.m.ty(p.ty)? {
                Type::Struct { members } => members.len() as u32,
                Type::Array { len: count, .. } | Type::Vector { count, .. } | Type::Matrix { count, .. } => *count,
                t => return Err(Error::Unsupported(format!("access into {t:?}"))),
            };
            let c = match self.g.const_bits(index).filter(|&c| c < count) {
                Some(c) => c,
                // Each element of an array has one type: element 0 gives it.
                None if self.is_lit(index) && matches!(self.m.ty(p.ty)?, Type::Array { .. }) => {
                    p.opaque = true;
                    0
                }
                None if self.dialect == Dialect::VertexNumber
                    && p.pick.is_none()
                    && self.g.const_bits(index).is_none()
                    && matches!(self.m.ty(p.ty)?, Type::Array { .. }) =>
                {
                    let stride = self.m.flat_len(self.m.member(p.ty, 0)?.1)?;
                    p.pick = Some(Pick { index, count, stride });
                    0
                }
                None => return Err(Error::Unsupported(NOT_CONSTANT.into())),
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
        if p.opaque {
            return self.light_leaves(p.ty, &format!("mem%{}@{}", p.var, self.g.len()));
        }
        let whole = self.variable(mem, p.var)?;
        let len = self.m.flat_len(p.ty)?;
        let at = |off: usize| {
            let part = whole.get(off..off + len).map(<[NodeId]>::to_vec);
            part.ok_or_else(|| Error::Malformed(format!("load past the end of %{}", p.var)))
        };
        let Some(Pick { index, count, stride }) = p.pick else { return at(p.off) };
        // SPIR-V does not define a load past the last element.
        let mut picked = at(p.off + (count as usize - 1) * stride)?;
        for k in (0..count - 1).rev() {
            let number = self.g.constant(Kind::I, k);
            let hit = self.g.op(ScalarOp::IEq, &[index, number]);
            let element = at(p.off + k as usize * stride)?;
            picked = element.iter().zip(&picked).map(|(&a, &b)| self.g.select(hit, a, b)).collect();
        }
        Ok(picked)
    }

    /// Store `value` where `p` points to.
    pub(crate) fn mem_store(&mut self, mem: &mut Mem, p: &MemPtr, value: &[NodeId]) -> Result<(), Error> {
        if p.pick.is_some() {
            return Err(Error::Unsupported(NOT_CONSTANT.into()));
        }
        if p.opaque {
            let kinds: Vec<_> = self.variable(mem, p.var)?.iter().map(|&s| self.g.node(s).kind).collect();
            let at = self.g.len();
            let name = |k: usize| format!("{}mem%{}@{at}.{k}", crate::light::LIGHT_PREFIX, p.var);
            let whole: Vec<NodeId> = kinds.iter().enumerate().map(|(k, &kind)| self.g.leaf(kind, &name(k))).collect();
            Rc::make_mut(mem).insert(p.var, whole.into());
            return Ok(());
        }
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
