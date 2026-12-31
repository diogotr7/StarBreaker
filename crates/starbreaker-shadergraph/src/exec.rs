//! SPIR-V to scalar graph: one instruction at a time.
//!
//! `Translator::exec` turns one instruction into graph nodes. A vector or a
//! matrix is a list of scalars (matrices column by column). A load of a
//! uniform or a stage input becomes named leaves. A load or a store of a
//! function variable or an output goes to the memory of the path
//! (`memory.rs`). The GLSL.std.450 set is in `library.rs`, the image
//! instructions are in `image.rs`. An instruction that is not in these tables
//! is refused with [`Error::Unsupported`].

use std::rc::Rc;

use rspirv::spirv::Op as SpvOp;

use crate::Error;
use crate::graph::{Deriv, Kind, NodeId, ScalarOp};
use crate::memory::{Mem, MemPtr};
use crate::module::{COMPONENTS, Const, Inst, Type};
use crate::translate::{Dialect, Env, Pointer, Translator, Val};

fn binary(op: SpvOp) -> Option<ScalarOp> {
    use ScalarOp::*;
    Some(match op {
        SpvOp::FAdd => Add,
        SpvOp::FSub => Sub,
        SpvOp::FMul => Mul,
        SpvOp::FDiv => Div,
        SpvOp::FRem => FRem,
        SpvOp::SDiv => SDiv,
        SpvOp::SRem => SRem,
        SpvOp::UMod => UMod,
        SpvOp::IAdd => IAdd,
        SpvOp::ISub => ISub,
        SpvOp::IMul => IMul,
        SpvOp::ShiftRightLogical => Shr,
        SpvOp::ShiftRightArithmetic => Sar,
        SpvOp::ShiftLeftLogical => Shl,
        SpvOp::BitwiseAnd => BAnd,
        SpvOp::BitwiseOr => BOr,
        SpvOp::BitwiseXor => BXor,
        SpvOp::FOrdLessThan => FLt,
        SpvOp::FOrdGreaterThan => FGt,
        SpvOp::FOrdLessThanEqual => FLe,
        SpvOp::FOrdGreaterThanEqual => FGe,
        SpvOp::FOrdEqual => FEq,
        SpvOp::FOrdNotEqual => FNe,
        SpvOp::IEqual => IEq,
        SpvOp::INotEqual => INe,
        SpvOp::ULessThan => ULt,
        SpvOp::ULessThanEqual => ULe,
        SpvOp::UGreaterThan => UGt,
        SpvOp::UGreaterThanEqual => UGe,
        SpvOp::SLessThan => SLt,
        SpvOp::SLessThanEqual => SLe,
        SpvOp::SGreaterThan => SGt,
        SpvOp::SGreaterThanEqual => SGe,
        SpvOp::LogicalOr => LOr,
        SpvOp::LogicalAnd => LAnd,
        _ => return None,
    })
}

fn unary(op: SpvOp) -> Option<ScalarOp> {
    use ScalarOp::*;
    Some(match op {
        SpvOp::FNegate => Neg,
        SpvOp::SNegate => INeg,
        SpvOp::ConvertUToF => U2F,
        SpvOp::ConvertSToF => S2F,
        SpvOp::ConvertFToU => F2U,
        SpvOp::ConvertFToS => F2S,
        SpvOp::LogicalNot => LNot,
        _ => return None,
    })
}

pub(crate) fn unsupported<T>(what: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Unsupported(what.to_string()))
}

pub(crate) type Scalars = Rc<[NodeId]>;

impl Translator<'_> {
    /// The scalars of a constant.
    fn constant(&mut self, id: u32) -> Result<Option<Scalars>, Error> {
        if let Some(v) = self.consts.get(&id) {
            return Ok(Some(v.clone()));
        }
        let Some((ty, value)) = self.m.constant(id) else { return Ok(None) };
        let kinds = self.m.flat_kinds(*ty)?;
        let v: Vec<NodeId> = match value {
            Const::Zero => kinds.iter().map(|&k| self.g.constant(k, 0)).collect(),
            Const::Bits(bits) => vec![self.g.constant(kinds[0], *bits)],
            Const::Bool(b) => vec![self.g.boolean(*b)],
            Const::Composite(parts) => {
                let mut v = Vec::new();
                for &p in parts {
                    v.extend(self.constant(p)?.ok_or_else(|| Error::Malformed(format!("%{p} in constant %{id}")))?.iter());
                }
                v
            }
            Const::Other(op) => return unsupported(format!("constant {op:?}")),
        };
        let v: Scalars = v.into();
        self.consts.insert(id, v.clone());
        Ok(Some(v))
    }

    pub(crate) fn val(&mut self, env: &Env, id: u32) -> Result<Val, Error> {
        if let Some(Some(v)) = env.borrow().get(id as usize) {
            return Ok(v.clone());
        }
        match self.constant(id)? {
            Some(v) => Ok(Val::Scalars(v)),
            None => Err(Error::Malformed(format!("%{id} is not defined on this path"))),
        }
    }

    pub(crate) fn scalars(&mut self, env: &Env, id: u32) -> Result<Scalars, Error> {
        match self.val(env, id)? {
            Val::Scalars(v) => Ok(v),
            other => Err(Error::Malformed(format!("%{id} is not a value: {other:?}"))),
        }
    }

    pub(crate) fn scalar(&mut self, env: &Env, id: u32) -> Result<NodeId, Error> {
        match *self.scalars(env, id)? {
            [x] => Ok(x),
            _ => Err(Error::Malformed(format!("%{id} is not a scalar"))),
        }
    }

    /// Leaves for a whole value of type `ty` stored at `path`.
    fn leaves(&mut self, ty: u32, path: &str, out: &mut Vec<NodeId>) -> Result<(), Error> {
        match self.m.ty(ty)?.clone() {
            Type::Vector { elem, count } => {
                let kind = self.m.scalar_kind(elem)?;
                for c in 0..count as usize {
                    out.push(self.g.leaf(kind, &format!("{path}.{}", COMPONENTS[c])));
                }
            }
            Type::Matrix { column: elem, count } | Type::Array { elem, len: count } => {
                for c in 0..count {
                    self.leaves(elem, &format!("{path}[{c}]"), out)?;
                }
            }
            Type::Struct { members } => {
                for (c, member) in members.iter().enumerate() {
                    self.leaves(*member, &format!("{path}.{}", self.m.member_label(ty, c as u32)), out)?;
                }
            }
            _ => {
                let kind = self.m.scalar_kind(ty)?;
                out.push(match self.counts.get(path) {
                    Some(&count) if kind == Kind::I => self.g.constant(kind, count),
                    _ => self.g.leaf(kind, path),
                });
            }
        }
        Ok(())
    }

    /// Extend a pointer by the indices of an access chain.
    fn access(&mut self, env: &Env, base: &Pointer, indices: &[u32]) -> Result<Pointer, Error> {
        let (mut ty, mut path, mut dynamic) = (base.ty, base.path.clone(), base.dynamic.clone());
        for &i in indices {
            let index = self.scalar(env, i)?;
            let known = self.g.const_bits(index);
            // SPIR-V indexes a struct by a constant only.
            let fixed = || known.ok_or_else(|| Error::Malformed("dynamic index into a struct".into()));
            // A dynamic index: every element, picked by the index at the load.
            let mut pick = |len: u32, vector: bool| {
                dynamic.push((index, len, vector));
                format!("[?{}]", dynamic.len() - 1)
            };
            match self.m.ty(ty)?.clone() {
                Type::Struct { members } => {
                    let c = fixed()?;
                    path = format!("{path}.{}", self.m.member_label(ty, c));
                    ty = *members.get(c as usize).ok_or_else(|| Error::Malformed(format!("member {c} of %{ty}")))?;
                }
                // One object is drawn: a runtime array is that object's element.
                Type::RuntimeArray { elem } => (path, ty) = (format!("{path}[*]"), elem),
                Type::Array { elem, len } => {
                    path = match known {
                        Some(c) => format!("{path}[{c}]"),
                        // Indexed by a stage input (the instance): this object's element.
                        None if self.m.is_input_load(i) => format!("{path}[*]"),
                        None => format!("{path}{}", pick(len, false)),
                    };
                    ty = elem;
                }
                Type::Vector { elem, count } => {
                    let c = match known {
                        Some(c) => format!(".{}", COMPONENTS.get(c as usize).ok_or_else(|| Error::Malformed("vector index".into()))?),
                        None => pick(count, true),
                    };
                    (path, ty) = (format!("{path}{c}"), elem);
                }
                Type::Matrix { column, count } => {
                    let c = match known {
                        Some(c) => format!("[{c}]"),
                        None => pick(count, false),
                    };
                    (path, ty) = (format!("{path}{c}"), column);
                }
                t => return unsupported(format!("access into {t:?}")),
            }
        }
        Ok(Pointer { ty, path, dynamic })
    }

    /// Load through a pointer. A dynamic index into a fixed array, a matrix
    /// or a vector reads every element and picks one by the index.
    fn load(&mut self, ty: u32, path: &str, dynamic: &[(NodeId, u32, bool)]) -> Result<Vec<NodeId>, Error> {
        let Some((&(index, len, vector), rest)) = dynamic.split_last() else {
            let mut out = Vec::new();
            self.leaves(ty, path, &mut out)?;
            return Ok(out);
        };
        let mark = format!("[?{}]", rest.len());
        let mut out: Option<Vec<NodeId>> = None;
        for e in 0..len {
            let element = if vector { format!(".{}", COMPONENTS[e as usize]) } else { format!("[{e}]") };
            let vals = self.load(ty, &path.replace(&mark, &element), rest)?;
            let element = self.g.int(e);
            let hit = self.g.op(ScalarOp::IEq, &[index, element]);
            out = Some(match out {
                None => vals,
                Some(o) => vals.iter().zip(o).map(|(&v, o)| self.g.select(hit, v, o)).collect(),
            });
        }
        out.ok_or_else(|| Error::Malformed("array of length 0".into()))
    }

    pub(crate) fn dot(&mut self, x: &[NodeId], y: &[NodeId]) -> NodeId {
        let mut r = self.g.op(ScalarOp::Mul, &[x[0], y[0]]);
        for (&p, &q) in x[1..].iter().zip(&y[1..]) {
            let pq = self.g.op(ScalarOp::Mul, &[p, q]);
            r = self.g.op(ScalarOp::Add, &[r, pq]);
        }
        r
    }

    /// Apply `op` to each component of operands of the same length.
    pub(crate) fn map(&mut self, op: ScalarOp, v: &[Scalars]) -> Result<Vec<NodeId>, Error> {
        if v.iter().any(|x| x.len() != v[0].len()) {
            return Err(Error::Malformed(format!("{op:?}: operands of different sizes")));
        }
        Ok((0..v[0].len()).map(|c| {
            let args: Vec<NodeId> = v.iter().map(|x| x[c]).collect();
            self.g.op(op, &args)
        }).collect())
    }

    /// Rows and columns of the matrix value `id`.
    fn shape(&self, id: u32) -> Result<(usize, usize), Error> {
        match self.m.ty(self.m.type_of(id)?)? {
            Type::Matrix { column, count } => Ok((self.m.flat_len(*column)?, *count as usize)),
            t => Err(Error::Malformed(format!("%{id} is not a matrix: {t:?}"))),
        }
    }

    /// Execute one instruction of a block body. `mem` is the memory of the path.
    pub(crate) fn exec(&mut self, env: &Env, mem: &mut Mem, ins: &Inst) -> Result<(), Error> {
        let a = &ins.args;
        let r: Vec<NodeId> = match ins.op {
            op if binary(op).is_some() => {
                let v = [self.scalars(env, a[0])?, self.scalars(env, a[1])?];
                self.map(binary(op).unwrap_or(ScalarOp::Add), &v)?
            }
            op if unary(op).is_some() => {
                let v = [self.scalars(env, a[0])?];
                self.map(unary(op).unwrap_or(ScalarOp::Neg), &v)?
            }
            // Unordered not-equal is true for a NaN: it is "not (ordered) equal".
            SpvOp::FUnordNotEqual => {
                let v = [self.scalars(env, a[0])?, self.scalars(env, a[1])?];
                self.map(ScalarOp::FEq, &v)?.iter().map(|&equal| self.g.op(ScalarOp::LNot, &[equal])).collect()
            }
            SpvOp::Bitcast => {
                let to = self.m.scalar_kind(ins.ty)?;
                let cast = if to == Kind::F { ScalarOp::Bits2F } else { ScalarOp::F2Bits };
                let x = self.scalars(env, a[0])?;
                x.iter().map(|&x| if self.g.node(x).kind == to { x } else { self.g.op(cast, &[x]) }).collect()
            }
            SpvOp::Load => match self.val(env, a[0])? {
                // An element of an array of textures or samplers (WOR-1135:
                // `Field3DTexture[i]` of `RParticleCommon`) is a resource named
                // by its path. A dynamic index has no one name.
                Val::Ptr(p) if p.dynamic.is_empty() && self.m.is_resource(p.ty)? => {
                    return self.set(env, ins.id, Val::Resource(p.path.as_str().into()));
                }
                Val::Ptr(p) => self.load(p.ty, &p.path, &p.dynamic)?,
                Val::Mem(p) => self.mem_load(mem, &p)?,
                Val::Resource(name) => return self.set(env, ins.id, Val::Resource(name)),
                other => return unsupported(format!("load from {other:?}")),
            },
            SpvOp::AccessChain | SpvOp::InBoundsAccessChain => {
                let p = match self.val(env, a[0])? {
                    Val::Ptr(base) => Val::Ptr(Rc::new(self.access(env, &base, &a[1..])?)),
                    Val::Mem(base) => Val::Mem(Rc::new(self.mem_access(env, &base, &a[1..])?)),
                    other => return unsupported(format!("access chain into {other:?}")),
                };
                return self.set(env, ins.id, p);
            }
            SpvOp::Variable => {
                let Type::Pointer { pointee, .. } = *self.m.ty(ins.ty)? else {
                    return Err(Error::Malformed(format!("variable %{} has no pointer type", ins.id)));
                };
                let start = match a.first() {
                    Some(&initializer) => self.scalars(env, initializer)?,
                    None => self.zeros(pointee)?,
                };
                Rc::make_mut(mem).insert(ins.id, start);
                let p = MemPtr { var: ins.id, ty: pointee, off: 0, opaque: false, pick: None };
                return self.set(env, ins.id, Val::Mem(Rc::new(p)));
            }
            SpvOp::CopyObject | SpvOp::CopyLogical => self.scalars(env, a[0])?.to_vec(),
            SpvOp::CompositeExtract => {
                let (mut off, mut ty) = (0, self.m.type_of(a[0])?);
                for &i in &a[1..] {
                    let (o, t) = self.m.member(ty, i)?;
                    (off, ty) = (off + o, t);
                }
                self.scalars(env, a[0])?[off..off + self.m.flat_len(ty)?].to_vec()
            }
            SpvOp::CompositeInsert => {
                let part = self.scalars(env, a[0])?;
                let mut whole = self.scalars(env, a[1])?.to_vec();
                let (mut off, mut ty) = (0, ins.ty);
                for &i in &a[2..] {
                    let (o, t) = self.m.member(ty, i)?;
                    (off, ty) = (off + o, t);
                }
                whole[off..off + part.len()].copy_from_slice(&part);
                whole
            }
            SpvOp::CompositeConstruct => {
                let mut v = Vec::new();
                for &i in a {
                    v.extend(self.scalars(env, i)?.iter());
                }
                v
            }
            SpvOp::VectorShuffle => {
                let both: Vec<NodeId> = [self.scalars(env, a[0])?, self.scalars(env, a[1])?].concat();
                // 0xFFFFFFFF selects no component: the value is undefined, zero here.
                let undefined = self.g.float(0.0);
                a[2..].iter().map(|&i| both.get(i as usize).copied().unwrap_or(undefined)).collect()
            }
            SpvOp::VectorTimesScalar | SpvOp::MatrixTimesScalar => {
                let s = self.scalar(env, a[1])?;
                self.scalars(env, a[0])?.iter().map(|&x| self.g.op(ScalarOp::Mul, &[x, s])).collect()
            }
            SpvOp::Dot => {
                let (x, y) = (self.scalars(env, a[0])?, self.scalars(env, a[1])?);
                vec![self.dot(&x, &y)]
            }
            SpvOp::VectorTimesMatrix => {
                // v * M: the dot product with each column
                let (v, mat) = (self.scalars(env, a[0])?, self.scalars(env, a[1])?);
                mat.chunks(v.len()).map(|column| self.dot(&v, column)).collect()
            }
            SpvOp::MatrixTimesVector => {
                // M * v: for each row, the sum of the columns scaled by v
                let (mat, v) = (self.scalars(env, a[0])?, self.scalars(env, a[1])?);
                let rows = mat.len() / v.len();
                (0..rows).map(|row| {
                    let r: Vec<NodeId> = (0..v.len()).map(|c| mat[c * rows + row]).collect();
                    self.dot(&r, &v)
                }).collect()
            }
            SpvOp::MatrixTimesMatrix => {
                // L * R: each column of R through L
                let (left, right) = (self.scalars(env, a[0])?, self.scalars(env, a[1])?);
                let (rows, columns) = self.shape(a[0])?;
                let mut out = Vec::new();
                for column in right.chunks(columns) {
                    for row in 0..rows {
                        let r: Vec<NodeId> = (0..columns).map(|c| left[c * rows + row]).collect();
                        out.push(self.dot(&r, column));
                    }
                }
                out
            }
            SpvOp::Transpose => {
                let (rows, columns) = self.shape(a[0])?;
                let x = self.scalars(env, a[0])?;
                (0..rows).flat_map(|r| (0..columns).map(move |c| c * rows + r)).map(|i| x[i]).collect()
            }
            SpvOp::Select => {
                let (c, x, y) = (self.scalars(env, a[0])?, self.scalars(env, a[1])?, self.scalars(env, a[2])?);
                (0..x.len()).map(|i| self.g.select(c[if c.len() == 1 { 0 } else { i }], x[i], y[i])).collect()
            }
            SpvOp::Any | SpvOp::All => {
                let op = if ins.op == SpvOp::Any { ScalarOp::LOr } else { ScalarOp::LAnd };
                let x = self.scalars(env, a[0])?;
                vec![x[1..].iter().fold(x[0], |r, &c| self.g.op(op, &[r, c]))]
            }
            SpvOp::DPdx | SpvOp::DPdxFine | SpvOp::DPdxCoarse | SpvOp::DPdy | SpvOp::DPdyFine | SpvOp::DPdyCoarse
            | SpvOp::Fwidth => {
                self.stats.derivatives += 1;
                let which = match ins.op {
                    SpvOp::DPdx | SpvOp::DPdxFine | SpvOp::DPdxCoarse => Deriv::Dx,
                    SpvOp::Fwidth => Deriv::Width,
                    _ => Deriv::Dy,
                };
                self.scalars(env, a[0])?.iter().map(|&x| self.g.deriv(which, x)).collect()
            }
            SpvOp::SampledImage => {
                let (Val::Resource(image), Val::Resource(sampler)) = (self.val(env, a[0])?, self.val(env, a[1])?) else {
                    return Err(Error::Malformed("sampled image of values that are not resources".into()));
                };
                return self.set(env, ins.id, Val::Sampled(image, sampler));
            }
            SpvOp::ImageSampleImplicitLod | SpvOp::ImageSampleExplicitLod => self.sample(env, a)?,
            SpvOp::ImageFetch => self.fetch(env, ins)?,
            SpvOp::ImageQuerySizeLod => self.size(env, ins)?,
            SpvOp::ImageGather if self.dialect == Dialect::Gather => self.gather(env, ins)?,
            SpvOp::ExtInst => {
                if !self.m.is_glsl_set(a[0]) {
                    return unsupported("extended instruction set that is not GLSL.std.450");
                }
                let mut v = Vec::new();
                for &i in &a[2..] {
                    v.push(self.scalars(env, i)?);
                }
                self.glsl(a[1], &v)?
            }
            SpvOp::Store => {
                let Val::Mem(p) = self.val(env, a[0])? else {
                    return unsupported("store to a variable that is not a function variable or a stage output");
                };
                let value = self.scalars(env, a[1])?;
                return self.mem_store(mem, &p, &value);
            }
            op => return unsupported(format!("{op:?}")),
        };
        if r.len() != self.m.flat_len(ins.ty)? {
            return Err(Error::Malformed(format!("{:?} %{}: {} scalars", ins.op, ins.id, r.len())));
        }
        self.set(env, ins.id, Val::Scalars(r.into()))
    }
}
