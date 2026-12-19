//! Reference interpreter for the entry function of one SPIR-V module.
//!
//! [`interpret`] runs the function for one pixel with real control flow:
//! branches are taken and loops iterate. It is the yardstick for the
//! translator: for the same [`Inputs`], both must give the same outputs and
//! the same discard decision ([`Outcome`]).
//!
//! It is written from the SPIR-V and GLSL.std.450 specifications and shares
//! no arithmetic with the graph: each instruction is computed here and in
//! `value.rs`, on [`Value`]s that keep the shape of the SPIR-V type (the
//! translator uses flat scalar lists). It shares only the parsed [`Module`], the input names and
//! the [`Inputs`] trait.
//!
//! Where the specification leaves a result undefined, the choice is stated at
//! the instruction. A read of an array element that is out of range gives the
//! input of that name (`Name[7]` of a 3-element array): a value that is not
//! specified, and that the graph does not use. [`Outcome::out_of_range`]
//! counts these reads, because a result that depends on one is not defined.
//!
//! Function variables and outputs are memory: one [`Value`] for each
//! variable, zero before the first store. A pointer into it is the variable
//! and the indices of the access chains. A load that is out of range gives
//! zero, a store that is out of range does nothing, and both are counted.
//! The GLSL.std.450 set and the image instructions are in `interp/library.rs`.

use std::collections::{BTreeMap, HashMap};

use rspirv::spirv::{Op as SpvOp, StorageClass};

use crate::Error;
use crate::graph::{Inputs, Kind, TEST_DERIVATIVE};
use crate::module::{COMPONENTS, Const, Inst, Module, Type};
use crate::value::{Value, b2, bad, boolean, dot, each, f1, f2, fcmp, float, floats, parts, scmp, u2, ucmp, uint, vector};

mod library;

/// The largest number of instructions that one run executes.
pub const MAX_STEPS: usize = 4_000_000;

/// The result of one run.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub discarded: bool,
    /// Output variable name to the value stored.
    pub outputs: BTreeMap<String, Value>,
    /// Instructions executed.
    pub steps: usize,
    /// Access chains with an array index that is out of range.
    pub out_of_range: usize,
}

fn unsupported<T>(what: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Unsupported(what.to_string()))
}

/// The columns of a matrix value.
fn columns(m: &Value) -> Result<Vec<Vec<f32>>, Error> {
    parts(m)?.iter().map(floats).collect()
}

/// Matrix times vector: for each row, the dot product of the row and `x`.
fn times_vector(columns: &[Vec<f32>], x: &[f32]) -> Value {
    let rows = columns.first().map_or(0, Vec::len);
    vector((0..rows).map(|r| {
        let row: Vec<f32> = columns.iter().map(|column| column[r]).collect();
        dot(&row, x)
    }))
}

struct Interp<'a> {
    m: &'a Module,
    inputs: &'a mut dyn Inputs,
    env: HashMap<u32, Value>,
    /// Function variables and outputs by variable id.
    mem: HashMap<u32, Value>,
    out_of_range: usize,
}

/// Run the entry function of `module` for one pixel.
pub fn interpret(module: &Module, inputs: &mut dyn Inputs) -> Result<Outcome, Error> {
    let mut it = Interp { m: module, inputs, env: HashMap::new(), mem: HashMap::new(), out_of_range: 0 };
    for (&id, var) in &module.vars {
        let name = module.var_name(id);
        let value = match (module.ty(var.pointee)?, var.class) {
            (Type::Image { .. } | Type::Sampler | Type::SampledImage, _) => Value::Resource(name),
            (_, StorageClass::Output) => {
                it.mem.insert(id, it.zero(var.pointee)?);
                Value::Local(id, Vec::new())
            }
            _ => Value::Ptr(var.pointee, name),
        };
        it.env.insert(id, value);
    }
    let (mut label, mut pred, mut steps) = (module.entry, 0, 0);
    let discarded = loop {
        let block = module.block_at(label)?;
        // All phis of a block read the values from before the block.
        let mut incoming = Vec::new();
        for phi in &block.phis {
            let Some(source) = phi.args.chunks(2).find(|c| c.get(1) == Some(&pred)) else {
                return bad(format!("phi %{} has no value for block %{pred}", phi.id));
            };
            incoming.push((phi.id, it.value(source[0])?));
        }
        it.env.extend(incoming);
        for ins in &block.insts {
            steps += 1;
            if steps > MAX_STEPS {
                return unsupported("run does not end");
            }
            if let Some(v) = it.step(ins)? {
                it.env.insert(ins.id, v);
            }
        }
        let t = &block.term;
        pred = label;
        label = match t.op {
            SpvOp::Branch => t.args[0],
            SpvOp::BranchConditional => t.args[if boolean(&it.value(t.args[0])?)? { 1 } else { 2 }],
            SpvOp::Switch => {
                let selector = uint(&it.value(t.args[0])?)?;
                let case = t.args[2..].chunks_exact(2).find(|c| c[0] == selector);
                case.map_or(t.args[1], |c| c[1])
            }
            SpvOp::Kill => break true,
            SpvOp::Return => break false,
            op => return unsupported(format!("terminator {op:?}")),
        };
    };
    let stored = module.stored_outputs();
    let outputs = stored.iter().filter_map(|id| Some((module.var_name(*id), it.mem.remove(id)?))).collect();
    Ok(Outcome { discarded, outputs, steps, out_of_range: it.out_of_range })
}

impl Interp<'_> {
    fn value(&mut self, id: u32) -> Result<Value, Error> {
        if let Some(v) = self.env.get(&id) {
            return Ok(v.clone());
        }
        let Some((ty, c)) = self.m.constant(id) else { return bad(format!("%{id} is used before it has a value")) };
        let v = match c {
            Const::Bits(bits) => match self.m.ty(*ty)? {
                Type::Float { width: 32 } => Value::F(f32::from_bits(*bits)),
                Type::Int { width: 32, .. } => Value::U(*bits),
                t => return unsupported(format!("constant of type {t:?}")),
            },
            Const::Bool(b) => Value::B(*b),
            Const::Composite(ids) => Value::Agg(ids.iter().map(|&i| self.value(i)).collect::<Result<_, _>>()?),
            // OpUndef has no defined value. Zero, as for OpConstantNull.
            Const::Zero => self.zero(*ty)?,
            Const::Other(op) => return unsupported(format!("constant {op:?}")),
        };
        self.env.insert(id, v.clone());
        Ok(v)
    }

    fn zero(&self, ty: u32) -> Result<Value, Error> {
        Ok(match self.m.ty(ty)? {
            Type::Float { width: 32 } => Value::F(0.0),
            Type::Int { width: 32, .. } => Value::U(0),
            Type::Bool => Value::B(false),
            Type::Vector { elem, count } | Type::Matrix { column: elem, count } | Type::Array { elem, len: count } => {
                Value::Agg(vec![self.zero(*elem)?; *count as usize])
            }
            Type::Struct { members } => Value::Agg(members.iter().map(|&m| self.zero(m)).collect::<Result<_, _>>()?),
            t => return unsupported(format!("zero of type {t:?}")),
        })
    }

    /// The input value of type `ty` stored under `path`.
    fn read(&mut self, ty: u32, path: &str) -> Result<Value, Error> {
        let m = self.m;
        Ok(match m.ty(ty)? {
            Type::Float { width: 32 } => Value::F(f32::from_bits(self.inputs.leaf(Kind::F, path))),
            Type::Int { width: 32, .. } => Value::U(self.inputs.leaf(Kind::I, path)),
            Type::Bool => Value::B(self.inputs.leaf(Kind::B, path) != 0),
            Type::Vector { elem, count } => {
                let c = COMPONENTS.iter().take(*count as usize);
                Value::Agg(c.map(|c| self.read(*elem, &format!("{path}.{c}"))).collect::<Result<_, _>>()?)
            }
            Type::Matrix { column: elem, count } | Type::Array { elem, len: count } => {
                Value::Agg((0..*count).map(|c| self.read(*elem, &format!("{path}[{c}]"))).collect::<Result<_, _>>()?)
            }
            Type::Struct { members } => {
                let each = members.iter().enumerate();
                let read = each.map(|(c, &t)| self.read(t, &format!("{path}.{}", m.member_label(ty, c as u32))));
                Value::Agg(read.collect::<Result<_, _>>()?)
            }
            t => return unsupported(format!("input of type {t:?}")),
        })
    }

    /// Load through a pointer into memory. Out of range: zero, and counted.
    fn load_local(&mut self, ty: u32, var: u32, path: &[u32]) -> Result<Value, Error> {
        let Some(mut at) = self.mem.get(&var) else { return bad(format!("variable %{var} is used before its declaration")) };
        for &i in path {
            match parts(at)?.get(i as usize) {
                Some(part) => at = part,
                None => {
                    self.out_of_range += 1;
                    return self.zero(ty);
                }
            }
        }
        Ok(at.clone())
    }

    /// Store through a pointer into memory. Out of range: nothing, and counted.
    fn store_local(&mut self, var: u32, path: &[u32], value: Value) -> Result<(), Error> {
        let Some(mut at) = self.mem.get_mut(&var) else { return bad(format!("variable %{var} is used before its declaration")) };
        for &i in path {
            let Value::Agg(inner) = at else { return bad("store into a value that is not a composite") };
            match inner.get_mut(i as usize) {
                Some(part) => at = part,
                None => {
                    self.out_of_range += 1;
                    return Ok(());
                }
            }
        }
        *at = value;
        Ok(())
    }

    fn access(&mut self, mut ty: u32, mut path: String, indices: &[u32]) -> Result<Value, Error> {
        for &id in indices {
            let i = uint(&self.value(id)?)?;
            let in_range = |count: u32| if i < count { Ok(()) } else { bad(format!("index {i} of {count}")) };
            match self.m.ty(ty)? {
                Type::Struct { members } => {
                    in_range(members.len() as u32)?;
                    (path, ty) = (format!("{path}.{}", self.m.member_label(ty, i)), members[i as usize]);
                }
                // One object is drawn. A runtime array, and an array indexed by
                // a stage input (the instance), hold that object's element.
                Type::RuntimeArray { elem } => (path, ty) = (format!("{path}[*]"), *elem),
                Type::Array { elem, .. } if self.m.is_input_load(id) => (path, ty) = (format!("{path}[*]"), *elem),
                Type::Array { elem, len } => {
                    self.out_of_range += (i >= *len) as usize;
                    (path, ty) = (format!("{path}[{i}]"), *elem);
                }
                // Past the end the result is undefined: counted, and read as
                // the last element so that the path names a leaf.
                Type::Matrix { column, count } => {
                    self.out_of_range += (i >= *count) as usize;
                    (path, ty) = (format!("{path}[{}]", i.min(count - 1)), *column);
                }
                Type::Vector { elem, count } => {
                    self.out_of_range += (i >= *count) as usize;
                    (path, ty) = (format!("{path}.{}", COMPONENTS[i.min(count - 1) as usize]), *elem);
                }
                t => return unsupported(format!("access into {t:?}")),
            }
        }
        Ok(Value::Ptr(ty, path))
    }

    /// Execute one instruction. Returns the result value, if it has one.
    fn step(&mut self, ins: &Inst) -> Result<Option<Value>, Error> {
        let a = &ins.args;
        // Instructions that do not take all operands as values.
        match ins.op {
            SpvOp::Load => {
                return Ok(Some(match self.value(a[0])? {
                    Value::Ptr(ty, path) => self.read(ty, &path)?,
                    Value::Local(var, path) => self.load_local(ins.ty, var, &path)?,
                    Value::Resource(name) => Value::Resource(name),
                    other => return unsupported(format!("load from {other:?}")),
                }));
            }
            SpvOp::AccessChain | SpvOp::InBoundsAccessChain => {
                return Ok(Some(match self.value(a[0])? {
                    Value::Ptr(ty, path) => self.access(ty, path, &a[1..])?,
                    Value::Local(var, mut path) => {
                        for &i in &a[1..] {
                            path.push(uint(&self.value(i)?)?);
                        }
                        Value::Local(var, path)
                    }
                    other => return unsupported(format!("access chain into {other:?}")),
                }));
            }
            SpvOp::Variable => {
                let Type::Pointer { pointee, .. } = *self.m.ty(ins.ty)? else { return bad("variable with no pointer type") };
                let start = match a.first() {
                    Some(&initializer) => self.value(initializer)?,
                    None => self.zero(pointee)?,
                };
                self.mem.insert(ins.id, start);
                return Ok(Some(Value::Local(ins.id, Vec::new())));
            }
            SpvOp::Store => {
                let Value::Local(var, path) = self.value(a[0])? else {
                    return unsupported("store to a variable that is not a function variable or a stage output");
                };
                let value = self.value(a[1])?;
                self.store_local(var, &path, value)?;
                return Ok(None);
            }
            SpvOp::CompositeExtract => {
                let mut v = self.value(a[0])?;
                for &i in &a[1..] {
                    v = parts(&v)?.get(i as usize).cloned().ok_or_else(|| Error::Malformed("extract index".into()))?;
                }
                return Ok(Some(v));
            }
            SpvOp::CompositeInsert => {
                fn insert(whole: &mut Value, path: &[u32], part: Value) -> Result<(), Error> {
                    let Some((&i, rest)) = path.split_first() else {
                        *whole = part;
                        return Ok(());
                    };
                    match whole {
                        Value::Agg(p) if (i as usize) < p.len() => insert(&mut p[i as usize], rest, part),
                        _ => bad("insert index"),
                    }
                }
                let mut whole = self.value(a[1])?;
                insert(&mut whole, &a[2..], self.value(a[0])?)?;
                return Ok(Some(whole));
            }
            SpvOp::VectorShuffle => {
                let (x, y) = (self.value(a[0])?, self.value(a[1])?);
                let both: Vec<&Value> = parts(&x)?.iter().chain(parts(&y)?).collect();
                // 0xFFFFFFFF selects no component: the value is undefined, zero here.
                let pick = |&i: &u32| both.get(i as usize).map_or(Value::F(0.0), |&v| v.clone());
                return Ok(Some(Value::Agg(a[2..].iter().map(pick).collect())));
            }
            SpvOp::ImageSampleImplicitLod | SpvOp::ImageSampleExplicitLod => return self.sample(a).map(Some),
            SpvOp::ImageFetch => return self.fetch(ins).map(Some),
            SpvOp::ImageQuerySizeLod => return self.size(ins).map(Some),
            SpvOp::ExtInst => {
                if !self.m.is_glsl_set(a[0]) {
                    return unsupported("extended instruction set that is not GLSL.std.450");
                }
                let v: Vec<Value> = a[2..].iter().map(|&i| self.value(i)).collect::<Result<_, _>>()?;
                return self.glsl(a[1], &v.iter().collect::<Vec<_>>()).map(Some);
            }
            _ => {}
        }
        // An operand that has no value is reported after the instruction is
        // known to be supported: an unknown instruction can have literal operands.
        let mut missing = None;
        let owned: Vec<Value> =
            a.iter().map(|&i| self.value(i).unwrap_or_else(|e| { missing.get_or_insert(e); Value::B(false) })).collect();
        let v: Vec<&Value> = owned.iter().collect();
        let result = match ins.op {
            SpvOp::FAdd => f2(&v, |x, y| x + y),
            SpvOp::FSub => f2(&v, |x, y| x - y),
            SpvOp::FMul => f2(&v, |x, y| x * y),
            SpvOp::FDiv => f2(&v, |x, y| x / y),
            // The remainder of the division rounded toward zero: the sign of x.
            SpvOp::FRem => f2(&v, |x, y| x % y),
            SpvOp::FNegate => f1(&v, |x| -x),
            SpvOp::IAdd => u2(&v, u32::wrapping_add),
            SpvOp::ISub => u2(&v, u32::wrapping_sub),
            SpvOp::IMul => u2(&v, u32::wrapping_mul),
            // A division by zero is undefined: zero here. The lowest integer
            // divided by -1 does not fit: the quotient wraps to the lowest
            // integer, and the remainder is zero.
            SpvOp::SDiv => u2(&v, |x, y| if y == 0 { 0 } else { (x as i32).wrapping_div(y as i32) as u32 }),
            SpvOp::SRem => u2(&v, |x, y| if y == 0 { 0 } else { (x as i32).wrapping_rem(y as i32) as u32 }),
            SpvOp::UMod => u2(&v, |x, y| if y == 0 { 0 } else { x % y }),
            SpvOp::SNegate => each(&v, &|x| Ok(Value::U(0u32.wrapping_sub(uint(x[0])?)))),
            // A shift by the width or more is undefined: the count is taken modulo 32.
            SpvOp::ShiftRightLogical => u2(&v, |x, n| x >> (n % 32)),
            SpvOp::ShiftRightArithmetic => u2(&v, |x, n| ((x as i32) >> (n % 32)) as u32),
            SpvOp::ShiftLeftLogical => u2(&v, |x, n| x << (n % 32)),
            SpvOp::BitwiseAnd => u2(&v, |x, y| x & y),
            SpvOp::BitwiseOr => u2(&v, |x, y| x | y),
            SpvOp::BitwiseXor => u2(&v, |x, y| x ^ y),
            // Ordered comparisons are false when an operand is NaN.
            SpvOp::FOrdLessThan => fcmp(&v, |x, y| x < y),
            SpvOp::FOrdGreaterThan => fcmp(&v, |x, y| x > y),
            SpvOp::FOrdLessThanEqual => fcmp(&v, |x, y| x <= y),
            SpvOp::FOrdGreaterThanEqual => fcmp(&v, |x, y| x >= y),
            SpvOp::FOrdEqual => fcmp(&v, |x, y| x == y),
            SpvOp::FOrdNotEqual => fcmp(&v, |x, y| !x.is_nan() && !y.is_nan() && x != y),
            SpvOp::FUnordNotEqual => fcmp(&v, |x, y| x.is_nan() || y.is_nan() || x != y),
            SpvOp::IEqual => ucmp(&v, |x, y| x == y),
            SpvOp::INotEqual => ucmp(&v, |x, y| x != y),
            SpvOp::ULessThan => ucmp(&v, |x, y| x < y),
            SpvOp::ULessThanEqual => ucmp(&v, |x, y| x <= y),
            SpvOp::UGreaterThan => ucmp(&v, |x, y| x > y),
            SpvOp::UGreaterThanEqual => ucmp(&v, |x, y| x >= y),
            SpvOp::SLessThan => scmp(&v, |x, y| x < y),
            SpvOp::SLessThanEqual => scmp(&v, |x, y| x <= y),
            SpvOp::SGreaterThan => scmp(&v, |x, y| x > y),
            SpvOp::SGreaterThanEqual => scmp(&v, |x, y| x >= y),
            SpvOp::LogicalOr => b2(&v, |x, y| x | y),
            SpvOp::LogicalAnd => b2(&v, |x, y| x & y),
            SpvOp::LogicalNot => each(&v, &|x| Ok(Value::B(!boolean(x[0])?))),
            SpvOp::ConvertUToF => each(&v, &|x| Ok(Value::F(uint(x[0])? as f32))),
            SpvOp::ConvertSToF => each(&v, &|x| Ok(Value::F(uint(x[0])? as i32 as f32))),
            // Round toward zero. A value that the type cannot hold is undefined:
            // the nearest value of the type here (Rust's conversion).
            SpvOp::ConvertFToU => each(&v, &|x| Ok(Value::U(float(x[0])?.trunc() as u32))),
            SpvOp::ConvertFToS => each(&v, &|x| Ok(Value::U(float(x[0])?.trunc() as i32 as u32))),
            SpvOp::Bitcast => {
                let to_float = self.m.scalar_kind(ins.ty)? == Kind::F;
                each(&v, &|x| Ok(match (x[0], to_float) {
                    (Value::U(bits), true) => Value::F(f32::from_bits(*bits)),
                    (Value::F(f), false) => Value::U(f.to_bits()),
                    (same, _) => same.clone(),
                }))
            }
            SpvOp::CopyObject | SpvOp::CopyLogical => Ok(owned[0].clone()),
            SpvOp::CompositeConstruct => {
                // A vector can be made from scalars and shorter vectors.
                let vector = matches!(self.m.ty(ins.ty)?, Type::Vector { .. });
                let flat = |p: &Value| match p {
                    Value::Agg(inner) if vector => inner.clone(),
                    other => vec![other.clone()],
                };
                Ok(Value::Agg(owned.iter().flat_map(flat).collect()))
            }
            SpvOp::VectorTimesScalar => {
                let s = float(v[1])?;
                Ok(vector(floats(v[0])?.iter().map(|x| x * s)))
            }
            SpvOp::MatrixTimesScalar => {
                let s = float(v[1])?;
                let scale = |column: &Value| Ok(vector(floats(column)?.iter().map(|x| x * s)));
                Ok(Value::Agg(parts(v[0])?.iter().map(scale).collect::<Result<_, Error>>()?))
            }
            SpvOp::MatrixTimesMatrix => {
                // Each column of the right matrix, multiplied by the left matrix.
                let left = columns(v[0])?;
                let through = |column: &Vec<f32>| times_vector(&left, column);
                Ok(Value::Agg(columns(v[1])?.iter().map(through).collect()))
            }
            SpvOp::Transpose => {
                let m = columns(v[0])?;
                let rows = m.first().map_or(0, Vec::len);
                Ok(Value::Agg((0..rows).map(|r| vector(m.iter().map(|column| column[r]))).collect()))
            }
            SpvOp::Dot => Ok(Value::F(dot(&floats(v[0])?, &floats(v[1])?))),
            SpvOp::VectorTimesMatrix => {
                let x = floats(v[0])?;
                let columns: Vec<Vec<f32>> = parts(v[1])?.iter().map(floats).collect::<Result<_, _>>()?;
                Ok(vector(columns.iter().map(|column| dot(&x, column))))
            }
            SpvOp::MatrixTimesVector => Ok(times_vector(&columns(v[0])?, &floats(v[1])?)),
            SpvOp::Select => match v[0] {
                Value::B(c) => Ok(if *c { owned[1].clone() } else { owned[2].clone() }),
                _ => each(&v, &|x| Ok(if boolean(x[0])? { x[1].clone() } else { x[2].clone() })),
            },
            SpvOp::Any => Ok(Value::B(parts(v[0])?.iter().map(boolean).collect::<Result<Vec<_>, _>>()?.contains(&true))),
            SpvOp::All => Ok(Value::B(!parts(v[0])?.iter().map(boolean).collect::<Result<Vec<_>, _>>()?.contains(&false))),
            // One pixel has no neighbours: a fixed stand-in value.
            SpvOp::DPdx | SpvOp::DPdxFine | SpvOp::DPdxCoarse | SpvOp::DPdy | SpvOp::DPdyFine | SpvOp::DPdyCoarse
            | SpvOp::Fwidth => f1(&v, |_| TEST_DERIVATIVE),
            SpvOp::SampledImage => match (v[0], v[1]) {
                (Value::Resource(image), Value::Resource(sampler)) => Ok(Value::Sampled(image.clone(), sampler.clone())),
                _ => bad("sampled image of values that are not resources"),
            },
            op => return unsupported(format!("{op:?}")),
        };
        match missing {
            Some(e) => Err(e),
            None => result.map(Some),
        }
    }
}
