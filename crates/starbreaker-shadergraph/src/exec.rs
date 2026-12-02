//! SPIR-V to scalar graph: one instruction at a time.
//!
//! `Translator::exec` turns one instruction into graph nodes. A vector or a
//! matrix is a list of scalars (matrices column by column). A load of a
//! uniform or a stage input becomes named leaves; a texture read keeps its
//! coordinates and its level or bias, and drops explicit gradients. An
//! instruction that is not in the tables here is refused with
//! [`Error::Unsupported`].

use std::rc::Rc;

use rspirv::spirv::{GlslStd450Op as Gl, ImageOperands, Op as SpvOp};

use crate::Error;
use crate::graph::{Deriv, Kind, NodeId, ScalarOp, TexMode, TexRead};
use crate::module::{COMPONENTS, Const, Inst, Type};
use crate::translate::{Env, Pointer, Translator, Val};

fn binary(op: SpvOp) -> Option<ScalarOp> {
    use ScalarOp::*;
    Some(match op {
        SpvOp::FAdd => Add,
        SpvOp::FSub => Sub,
        SpvOp::FMul => Mul,
        SpvOp::FDiv => Div,
        SpvOp::IAdd => IAdd,
        SpvOp::ISub => ISub,
        SpvOp::IMul => IMul,
        SpvOp::ShiftRightLogical => Shr,
        SpvOp::ShiftRightArithmetic => Sar,
        SpvOp::ShiftLeftLogical => Shl,
        SpvOp::BitwiseAnd => BAnd,
        SpvOp::BitwiseOr => BOr,
        SpvOp::FOrdLessThan => FLt,
        SpvOp::FOrdGreaterThan => FGt,
        SpvOp::FOrdLessThanEqual => FLe,
        SpvOp::FOrdGreaterThanEqual => FGe,
        SpvOp::FOrdEqual => FEq,
        // The ordered form differs only when an operand is NaN.
        SpvOp::FOrdNotEqual | SpvOp::FUnordNotEqual => FNe,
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

/// A component-wise operation of the GLSL.std.450 set.
fn glsl(op: Gl) -> Option<ScalarOp> {
    use ScalarOp::*;
    Some(match op {
        Gl::FAbs => Abs,
        Gl::Sqrt => Sqrt,
        Gl::Floor => Floor,
        Gl::Fract => Fract,
        Gl::Sin => Sin,
        Gl::Cos => Cos,
        Gl::Exp2 => Exp2,
        Gl::Log2 => Log2,
        Gl::FSign => Sign,
        Gl::FMax | Gl::NMax => Max,
        Gl::FMin | Gl::NMin => Min,
        Gl::Pow => Pow,
        Gl::FMix => Mix,
        Gl::FClamp | Gl::NClamp => Clamp,
        Gl::SmoothStep => SmoothStep,
        Gl::Fma => Fma,
        _ => return None,
    })
}

fn unsupported<T>(what: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Unsupported(what.to_string()))
}

type Scalars = Rc<[NodeId]>;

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
            _ => out.push(self.g.leaf(self.m.scalar_kind(ty)?, path)),
        }
        Ok(())
    }

    /// Extend a pointer by the indices of an access chain.
    fn access(&mut self, env: &Env, base: &Pointer, indices: &[u32]) -> Result<Pointer, Error> {
        let (mut ty, mut path, mut dynamic) = (base.ty, base.path.clone(), base.dynamic.clone());
        for &i in indices {
            let index = self.scalar(env, i)?;
            let known = self.g.const_bits(index);
            let fixed = || known.ok_or_else(|| Error::Unsupported("dynamic index into a struct or a vector".into()));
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
                        None => {
                            dynamic.push((index, len));
                            format!("{path}[?{}]", dynamic.len() - 1)
                        }
                    };
                    ty = elem;
                }
                Type::Vector { elem, .. } => {
                    let c = *COMPONENTS.get(fixed()? as usize).ok_or_else(|| Error::Malformed("vector index".into()))?;
                    (path, ty) = (format!("{path}.{c}"), elem);
                }
                Type::Matrix { column, .. } => (path, ty) = (format!("{path}[{}]", fixed()?), column),
                t => return unsupported(format!("access into {t:?}")),
            }
        }
        Ok(Pointer { ty, path, dynamic })
    }

    /// Load through a pointer. A dynamic index into a fixed array reads every
    /// element and picks one by the index.
    fn load(&mut self, ty: u32, path: &str, dynamic: &[(NodeId, u32)]) -> Result<Vec<NodeId>, Error> {
        let Some((&(index, len), rest)) = dynamic.split_last() else {
            let mut out = Vec::new();
            self.leaves(ty, path, &mut out)?;
            return Ok(out);
        };
        let mark = format!("[?{}]", rest.len());
        let mut out: Option<Vec<NodeId>> = None;
        for e in 0..len {
            let vals = self.load(ty, &path.replace(&mark, &format!("[{e}]")), rest)?;
            let element = self.g.int(e);
            let hit = self.g.op(ScalarOp::IEq, &[index, element]);
            out = Some(match out {
                None => vals,
                Some(o) => vals.iter().zip(o).map(|(&v, o)| self.g.select(hit, v, o)).collect(),
            });
        }
        out.ok_or_else(|| Error::Malformed("array of length 0".into()))
    }

    fn dot(&mut self, x: &[NodeId], y: &[NodeId]) -> NodeId {
        let mut r = self.g.op(ScalarOp::Mul, &[x[0], y[0]]);
        for (&p, &q) in x[1..].iter().zip(&y[1..]) {
            let pq = self.g.op(ScalarOp::Mul, &[p, q]);
            r = self.g.op(ScalarOp::Add, &[r, pq]);
        }
        r
    }

    /// Apply `op` to each component of operands of the same length.
    fn map(&mut self, op: ScalarOp, v: &[Scalars]) -> Result<Vec<NodeId>, Error> {
        if v.iter().any(|x| x.len() != v[0].len()) {
            return Err(Error::Malformed(format!("{op:?}: operands of different sizes")));
        }
        Ok((0..v[0].len()).map(|c| {
            let args: Vec<NodeId> = v.iter().map(|x| x[c]).collect();
            self.g.op(op, &args)
        }).collect())
    }

    fn glsl(&mut self, code: u32, v: &[Scalars]) -> Result<Vec<NodeId>, Error> {
        let Some(op) = Gl::from_u32(code) else { return unsupported(format!("GLSL.std.450 {code}")) };
        if let Some(o) = glsl(op) {
            return self.map(o, v);
        }
        let x = &v[0];
        Ok(match op {
            Gl::Normalize => {
                let d = self.dot(x, x);
                let len = self.g.op(ScalarOp::Sqrt, &[d]);
                x.iter().map(|&c| self.g.op(ScalarOp::Div, &[c, len])).collect()
            }
            Gl::InverseSqrt => {
                let one = self.g.float(1.0);
                x.iter().map(|&c| {
                    let root = self.g.op(ScalarOp::Sqrt, &[c]);
                    self.g.op(ScalarOp::Div, &[one, root])
                }).collect()
            }
            Gl::Length => {
                let d = self.dot(x, x);
                vec![self.g.op(ScalarOp::Sqrt, &[d])]
            }
            Gl::Distance => {
                let d = self.map(ScalarOp::Sub, v)?;
                let dd = self.dot(&d, &d);
                vec![self.g.op(ScalarOp::Sqrt, &[dd])]
            }
            Gl::Cross => {
                let y = &v[1];
                [(1, 2), (2, 0), (0, 1)].iter().map(|&(i, j)| {
                    let l = self.g.op(ScalarOp::Mul, &[x[i], y[j]]);
                    let r = self.g.op(ScalarOp::Mul, &[x[j], y[i]]);
                    self.g.op(ScalarOp::Sub, &[l, r])
                }).collect()
            }
            Gl::UnpackHalf2x16 => {
                let sixteen = self.g.int(16);
                let high = self.g.op(ScalarOp::Shr, &[x[0], sixteen]);
                vec![self.g.op(ScalarOp::Half, &[x[0]]), self.g.op(ScalarOp::Half, &[high])]
            }
            op => return unsupported(format!("GLSL.std.450 {op:?}")),
        })
    }

    fn sample(&mut self, env: &Env, a: &[u32]) -> Result<Vec<NodeId>, Error> {
        let Val::Sampled(image, sampler) = self.val(env, a[0])? else {
            return Err(Error::Malformed("sample of a value that is not a sampled image".into()));
        };
        let coords = self.scalars(env, a[1])?;
        let operands = ImageOperands::from_bits_retain(a.get(2).copied().unwrap_or(0));
        // Explicit gradients are dropped: the renderer selects the detail level.
        let (mode, extra) = if operands == ImageOperands::LOD {
            (TexMode::Lod, Some(self.scalar(env, a[3])?))
        } else if operands == ImageOperands::BIAS {
            (TexMode::Bias, Some(self.scalar(env, a[3])?))
        } else if operands.is_empty() || operands == ImageOperands::GRAD {
            (TexMode::Auto, None)
        } else {
            return unsupported(format!("image operands {operands:?}"));
        };
        let read = TexRead { image: image.to_string(), sampler: sampler.to_string(), mode, coords: coords.len() as u8 };
        let t = self.g.tex(read, &coords, extra);
        Ok((0..4).map(|c| self.g.tex_channel(t, c)).collect())
    }

    /// Execute one instruction of a block body.
    pub(crate) fn exec(&mut self, env: &Env, ins: &Inst) -> Result<(), Error> {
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
            SpvOp::Bitcast => {
                let to = self.m.scalar_kind(ins.ty)?;
                let cast = if to == Kind::F { ScalarOp::Bits2F } else { ScalarOp::F2Bits };
                let x = self.scalars(env, a[0])?;
                x.iter().map(|&x| if self.g.node(x).kind == to { x } else { self.g.op(cast, &[x]) }).collect()
            }
            SpvOp::Load => match self.val(env, a[0])? {
                Val::Ptr(p) => self.load(p.ty, &p.path, &p.dynamic)?,
                Val::Resource(name) => return self.set(env, ins.id, Val::Resource(name)),
                other => return unsupported(format!("load from {other:?}")),
            },
            SpvOp::AccessChain | SpvOp::InBoundsAccessChain => {
                let Val::Ptr(base) = self.val(env, a[0])? else {
                    return unsupported("access chain into a variable that is not input data");
                };
                let p = self.access(env, &base, &a[1..])?;
                return self.set(env, ins.id, Val::Ptr(Rc::new(p)));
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
            SpvOp::VectorTimesScalar => {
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
                let Val::Out(name) = self.val(env, a[0])? else {
                    return unsupported("store to a variable that is not a stage output");
                };
                let value = self.scalars(env, a[1])?.to_vec();
                if self.outputs.insert(name.to_string(), value).is_some() {
                    return unsupported(format!("second store to output {name}"));
                }
                return Ok(());
            }
            op => return unsupported(format!("{op:?}")),
        };
        if r.len() != self.m.flat_len(ins.ty)? {
            return Err(Error::Malformed(format!("{:?} %{}: {} scalars", ins.op, ins.id, r.len())));
        }
        self.set(env, ins.id, Val::Scalars(r.into()))
    }
}
