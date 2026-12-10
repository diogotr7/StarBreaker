//! One SPIR-V module in the form that the translator and the interpreter read.
//!
//! The binary is parsed by `rspirv`. [`Module::parse`] keeps what a shader
//! stage needs: the type table ([`Type`]), constants ([`Const`]), debug names,
//! built-in decorations, global variables ([`Var`]) and the basic blocks
//! ([`Block`], [`Inst`]) of the entry function. The leaf-name helpers
//! ([`Module::var_name`], [`Module::member_label`], [`COMPONENTS`],
//! [`size_name`], [`gather_name`], and their inverse [`image_of_name`]) are
//! here so that both readers give an input the same name.
//! [`Module::stored_outputs`] says which output variables the function writes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rspirv::dr::{self, Operand};
use rspirv::spirv::{BuiltIn, Decoration, Op, StorageClass};

use crate::Error;
use crate::graph::Kind;

/// Component letters of a vector, as they appear in leaf names (`Name.x`).
pub const COMPONENTS: [char; 4] = ['x', 'y', 'z', 'w'];

/// Leaf name of one component of the size of texture `image`, in texels at
/// detail level 0. The last component of a texture array is its layer count.
pub fn size_name(image: &str, component: usize) -> String {
    format!("size({image}).{}", COMPONENTS[component])
}

/// Leaf name of one component of a texture gather of `image`
/// (`OpImageGather`), which only the last vertex probe reads
/// (`translate::translate_vertex_textures`, WOR-1335).
pub fn gather_name(image: &str, component: usize) -> String {
    format!("gather({image}).{}", COMPONENTS[component])
}

/// The texture that a [`size_name`] or [`gather_name`] leaf reads, or `None`
/// for any other leaf name.
pub fn image_of_name(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("size(").or_else(|| name.strip_prefix("gather("))?;
    Some(rest.rsplit_once(").")?.0)
}

/// One instruction. `args` holds the id and 32-bit literal operands in order,
/// and the bit mask of an image-operands word. Other operand kinds (memory
/// access, loop control, ...) are dropped.
#[derive(Debug, Clone)]
pub struct Inst {
    pub op: Op,
    /// Result type id, or 0.
    pub ty: u32,
    /// Result id, or 0.
    pub id: u32,
    pub args: Vec<u32>,
}

/// The merge declaration of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    Selection { merge: u32 },
    Loop { merge: u32, cont: u32 },
}

/// One basic block: phis, body, merge declaration and terminator.
#[derive(Debug, Clone)]
pub struct Block {
    pub label: u32,
    pub phis: Vec<Inst>,
    pub insts: Vec<Inst>,
    pub merge: Option<Merge>,
    pub term: Inst,
    /// Successor labels, in terminator order.
    pub succ: Vec<u32>,
}

/// A type declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Void,
    Bool,
    Int { width: u32, signed: bool },
    Float { width: u32 },
    Vector { elem: u32, count: u32 },
    Matrix { column: u32, count: u32 },
    Array { elem: u32, len: u32 },
    RuntimeArray { elem: u32 },
    Struct { members: Vec<u32> },
    Pointer { class: StorageClass, pointee: u32 },
    /// `arrayed`: a texture array (its size has one more component, the layers).
    Image { arrayed: bool },
    Sampler,
    SampledImage,
    /// A type that no reader here uses (function types, ...).
    Other(Op),
}

/// A module-level constant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Const {
    /// The 32 bits of an integer or float constant.
    Bits(u32),
    Bool(bool),
    Composite(Vec<u32>),
    /// `OpConstantNull` or `OpUndef`: both readers use zero.
    Zero,
    /// A constant that no reader here supports (64-bit, specialization).
    Other(Op),
}

/// A module-level variable.
#[derive(Debug, Clone, Copy)]
pub struct Var {
    pub class: StorageClass,
    /// The type the variable points to.
    pub pointee: u32,
}

/// A parsed module, reduced to its entry function.
#[derive(Debug)]
pub struct Module {
    types: HashMap<u32, Type>,
    consts: HashMap<u32, (u32, Const)>,
    names: HashMap<u32, String>,
    member_names: HashMap<(u32, u32), String>,
    builtins: HashMap<u32, BuiltIn>,
    locations: HashMap<u32, u32>,
    result_types: HashMap<u32, u32>,
    input_loads: HashSet<u32>,
    glsl_set: u32,
    /// Global variables by id.
    pub vars: BTreeMap<u32, Var>,
    /// Blocks of the entry function by label.
    pub blocks: HashMap<u32, Block>,
    /// Label of the first block of the entry function.
    pub entry: u32,
    /// Id bound of the module: every id is below it.
    pub bound: u32,
    /// Number of instructions in the entry function.
    pub inst_count: usize,
}

fn word(o: &Operand) -> Option<u32> {
    match o {
        Operand::IdRef(w) | Operand::LiteralBit32(w) | Operand::LiteralExtInstInteger(w) => Some(*w),
        Operand::ImageOperands(m) => Some(m.bits()),
        _ => None,
    }
}

fn inst(i: &dr::Instruction) -> Inst {
    Inst {
        op: i.class.opcode,
        ty: i.result_type.unwrap_or(0),
        id: i.result_id.unwrap_or(0),
        args: i.operands.iter().filter_map(word).collect(),
    }
}

fn malformed(what: impl Into<String>) -> Error {
    Error::Malformed(what.into())
}

impl Module {
    /// Parse a SPIR-V binary. The module must have one entry point.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let m = dr::load_bytes(bytes).map_err(|e| Error::Parse(e.to_string()))?;
        let bound = m.header.as_ref().map_or(0, |h| h.bound);
        let mut out = Module {
            types: HashMap::new(),
            consts: HashMap::new(),
            names: HashMap::new(),
            member_names: HashMap::new(),
            builtins: HashMap::new(),
            locations: HashMap::new(),
            result_types: HashMap::new(),
            input_loads: HashSet::new(),
            glsl_set: 0,
            vars: BTreeMap::new(),
            blocks: HashMap::new(),
            entry: 0,
            bound,
            inst_count: 0,
        };
        for i in &m.ext_inst_imports {
            if matches!(i.operands.as_slice(), [Operand::LiteralString(s)] if s == "GLSL.std.450") {
                out.glsl_set = i.result_id.unwrap_or(0);
            }
        }
        for i in &m.debug_names {
            match (i.class.opcode, i.operands.as_slice()) {
                (Op::Name, [Operand::IdRef(id), Operand::LiteralString(s)]) => {
                    out.names.insert(*id, s.clone());
                }
                (Op::MemberName, [Operand::IdRef(id), Operand::LiteralBit32(n), Operand::LiteralString(s)]) => {
                    out.member_names.insert((*id, *n), s.clone());
                }
                _ => {}
            }
        }
        for i in &m.annotations {
            if let [Operand::IdRef(id), Operand::Decoration(Decoration::BuiltIn), Operand::BuiltIn(b)] =
                i.operands.as_slice()
            {
                out.builtins.insert(*id, *b);
            }
            if let [Operand::IdRef(id), Operand::Decoration(Decoration::Location), Operand::LiteralBit32(n)] =
                i.operands.as_slice()
            {
                out.locations.insert(*id, *n);
            }
        }
        for i in &m.types_global_values {
            out.global(i)?;
        }
        let [entry] = m.entry_points.as_slice() else {
            return Err(malformed(format!("{} entry points, expected 1", m.entry_points.len())));
        };
        let entry_id = entry.operands.iter().find_map(|o| o.id_ref_any());
        let func = m
            .functions
            .iter()
            .find(|f| f.def.as_ref().and_then(|d| d.result_id) == entry_id)
            .ok_or_else(|| malformed("entry function not found"))?;
        for b in &func.blocks {
            let block = out.block(b)?;
            if out.entry == 0 {
                out.entry = block.label;
            }
            out.blocks.insert(block.label, block);
        }
        if out.entry == 0 {
            return Err(malformed("entry function has no blocks"));
        }
        Ok(out)
    }

    fn global(&mut self, i: &dr::Instruction) -> Result<(), Error> {
        let id = i.result_id.unwrap_or(0);
        let a: Vec<u32> = i.operands.iter().filter_map(word).collect();
        let arg = |n: usize| a.get(n).copied().ok_or_else(|| malformed(format!("{:?} %{id}: operand {n}", i.class.opcode)));
        let ty = match i.class.opcode {
            Op::TypeVoid => Type::Void,
            Op::TypeBool => Type::Bool,
            Op::TypeInt => Type::Int { width: arg(0)?, signed: arg(1)? != 0 },
            Op::TypeFloat => Type::Float { width: arg(0)? },
            Op::TypeVector => Type::Vector { elem: arg(0)?, count: arg(1)? },
            Op::TypeMatrix => Type::Matrix { column: arg(0)?, count: arg(1)? },
            Op::TypeArray => Type::Array { elem: arg(0)?, len: self.const_bits(arg(1)?)? },
            Op::TypeRuntimeArray => Type::RuntimeArray { elem: arg(0)? },
            Op::TypeStruct => Type::Struct { members: a.clone() },
            Op::TypePointer => match i.operands.first() {
                Some(Operand::StorageClass(class)) => Type::Pointer { class: *class, pointee: arg(0)? },
                _ => return Err(malformed(format!("pointer type %{id}"))),
            },
            // Operands: sampled type, dimension, depth, arrayed, ...
            Op::TypeImage => Type::Image { arrayed: arg(2)? != 0 },
            Op::TypeSampler => Type::Sampler,
            Op::TypeSampledImage => Type::SampledImage,
            Op::Variable => {
                let (Some(Operand::StorageClass(class)), Some(Type::Pointer { pointee, .. })) =
                    (i.operands.first(), self.types.get(&i.result_type.unwrap_or(0)))
                else {
                    return Err(malformed(format!("variable %{id}")));
                };
                self.vars.insert(id, Var { class: *class, pointee: *pointee });
                return Ok(());
            }
            op => {
                let value = match (op, i.operands.as_slice()) {
                    (Op::Constant, [Operand::LiteralBit32(v)]) => Const::Bits(*v),
                    (Op::ConstantTrue, _) => Const::Bool(true),
                    (Op::ConstantFalse, _) => Const::Bool(false),
                    (Op::ConstantComposite, _) => Const::Composite(a.clone()),
                    (Op::ConstantNull | Op::Undef, _) => Const::Zero,
                    (Op::Constant | Op::SpecConstant | Op::SpecConstantTrue | Op::SpecConstantFalse, _)
                    | (Op::SpecConstantComposite | Op::SpecConstantOp, _) => Const::Other(op),
                    _ if i.class.opname.starts_with("Type") => {
                        self.types.insert(id, Type::Other(op));
                        return Ok(());
                    }
                    _ => return Ok(()),
                };
                let ty = i.result_type.unwrap_or(0);
                self.consts.insert(id, (ty, value));
                self.result_types.insert(id, ty);
                return Ok(());
            }
        };
        self.types.insert(id, ty);
        Ok(())
    }

    fn block(&mut self, b: &dr::Block) -> Result<Block, Error> {
        let label = b.label.as_ref().and_then(|l| l.result_id).ok_or_else(|| malformed("block with no label"))?;
        let mut phis = Vec::new();
        let mut insts = Vec::new();
        let mut merge = None;
        let mut term = None;
        for i in &b.instructions {
            let ins = inst(i);
            self.inst_count += 1;
            if ins.id != 0 {
                self.result_types.insert(ins.id, ins.ty);
            }
            match ins.op {
                Op::Line | Op::NoLine => {}
                Op::Phi => phis.push(ins),
                Op::SelectionMerge => merge = Some(Merge::Selection { merge: ins.args[0] }),
                Op::LoopMerge => merge = Some(Merge::Loop { merge: ins.args[0], cont: ins.args[1] }),
                Op::Branch | Op::BranchConditional | Op::Switch | Op::Return | Op::Kill | Op::Unreachable => {
                    term = Some(ins)
                }
                op if term.is_some() => return Err(malformed(format!("{op:?} after the terminator of %{label}"))),
                Op::Load => {
                    if self.vars.get(&ins.args[0]).is_some_and(|v| v.class == StorageClass::Input) {
                        self.input_loads.insert(ins.id);
                    }
                    insts.push(ins);
                }
                _ => insts.push(ins),
            }
        }
        let term = term.ok_or_else(|| Error::Unsupported(format!("terminator of block %{label}")))?;
        let succ = match term.op {
            Op::Branch => vec![term.args[0]],
            Op::BranchConditional => vec![term.args[1], term.args[2]],
            Op::Switch => {
                let mut s = vec![term.args[1]];
                s.extend(term.args[2..].chunks(2).filter_map(|c| c.get(1)));
                s
            }
            _ => Vec::new(),
        };
        Ok(Block { label, phis, insts, merge, term, succ })
    }

    /// The declaration of type `id`.
    pub fn ty(&self, id: u32) -> Result<&Type, Error> {
        self.types.get(&id).ok_or_else(|| malformed(format!("%{id} is not a type")))
    }

    /// The constant `id` with its type id, if `id` is a constant.
    pub fn constant(&self, id: u32) -> Option<&(u32, Const)> {
        self.consts.get(&id)
    }

    /// The value of a 32-bit integer constant.
    pub fn const_bits(&self, id: u32) -> Result<u32, Error> {
        match self.consts.get(&id) {
            Some((_, Const::Bits(v))) => Ok(*v),
            _ => Err(malformed(format!("%{id} is not a 32-bit constant"))),
        }
    }

    /// The block with this label.
    pub fn block_at(&self, label: u32) -> Result<&Block, Error> {
        self.blocks.get(&label).ok_or_else(|| malformed(format!("%{label} is not a block")))
    }

    /// The output variables that a store instruction of the entry function
    /// writes to, directly or through access chains. Both readers report
    /// these outputs, and no others.
    pub fn stored_outputs(&self) -> BTreeSet<u32> {
        let insts = || self.blocks.values().flat_map(|b| &b.insts);
        let base: HashMap<u32, u32> = insts()
            .filter(|i| matches!(i.op, Op::AccessChain | Op::InBoundsAccessChain | Op::CopyObject) && !i.args.is_empty())
            .map(|i| (i.id, i.args[0]))
            .collect();
        let mut out = BTreeSet::new();
        for store in insts().filter(|i| i.op == Op::Store && !i.args.is_empty()) {
            let mut id = store.args[0];
            // A chain of access chains is shorter than the module.
            for _ in 0..self.bound {
                let Some(&b) = base.get(&id) else { break };
                id = b;
            }
            if self.vars.get(&id).is_some_and(|v| v.class == StorageClass::Output) {
                out.insert(id);
            }
        }
        out
    }

    /// The type id of a value id (an instruction result or a constant).
    pub fn type_of(&self, id: u32) -> Result<u32, Error> {
        self.result_types.get(&id).copied().ok_or_else(|| malformed(format!("%{id} has no type")))
    }

    /// True if `id` is a direct load of a stage input variable.
    pub fn is_input_load(&self, id: u32) -> bool {
        self.input_loads.contains(&id)
    }

    /// True if `id` is the import of the `GLSL.std.450` instruction set.
    pub fn is_glsl_set(&self, id: u32) -> bool {
        id != 0 && id == self.glsl_set
    }

    /// Leaf name of a variable: `builtin.<n>`, the debug name, or `_<id>`.
    pub fn var_name(&self, id: u32) -> String {
        if let Some(b) = self.builtins.get(&id) {
            return format!("builtin.{}", *b as u32);
        }
        self.names.get(&id).cloned().unwrap_or_else(|| format!("_{id}"))
    }

    /// The link location of a stage input or output variable.
    pub fn location(&self, id: u32) -> Option<u32> {
        self.locations.get(&id).copied()
    }

    /// Leaf label of struct member `index`: its debug name, or the index.
    pub fn member_label(&self, struct_ty: u32, index: u32) -> String {
        self.member_names.get(&(struct_ty, index)).cloned().unwrap_or_else(|| index.to_string())
    }

    /// True for a texture, a sampler or a texture with its sampler.
    pub fn is_resource(&self, id: u32) -> Result<bool, Error> {
        Ok(matches!(self.ty(id)?, Type::Image { .. } | Type::Sampler | Type::SampledImage))
    }

    /// The scalar kind of a 32-bit scalar type, or of a vector's components.
    pub fn scalar_kind(&self, id: u32) -> Result<Kind, Error> {
        match self.ty(id)? {
            Type::Bool => Ok(Kind::B),
            Type::Int { width: 32, .. } => Ok(Kind::I),
            Type::Float { width: 32 } => Ok(Kind::F),
            Type::Vector { elem, .. } => self.scalar_kind(*elem),
            t => Err(Error::Unsupported(format!("scalar of type {t:?}"))),
        }
    }

    /// The component type of vector type `id`, or `id` itself for a scalar.
    pub fn vector_elem(&self, id: u32) -> Result<u32, Error> {
        match self.ty(id)? {
            Type::Vector { elem, .. } => Ok(*elem),
            _ => Ok(id),
        }
    }

    /// The scalar kinds of a value of type `id`, in flat order (vector
    /// components, matrix columns, array elements, struct members).
    pub fn flat_kinds(&self, id: u32) -> Result<Vec<Kind>, Error> {
        Ok(match self.ty(id)? {
            Type::Bool | Type::Int { .. } | Type::Float { .. } => vec![self.scalar_kind(id)?],
            Type::Vector { elem, count } | Type::Matrix { column: elem, count } | Type::Array { elem, len: count } => {
                self.flat_kinds(*elem)?.repeat(*count as usize)
            }
            Type::Struct { members } => {
                let mut out = Vec::new();
                for m in members {
                    out.extend(self.flat_kinds(*m)?);
                }
                out
            }
            t => return Err(Error::Unsupported(format!("value of type {t:?}"))),
        })
    }

    /// Number of scalars in a value of type `id`.
    pub fn flat_len(&self, id: u32) -> Result<usize, Error> {
        Ok(self.flat_kinds(id)?.len())
    }

    /// Flat offset and type of member `index` of composite type `id`.
    pub fn member(&self, id: u32, index: u32) -> Result<(usize, u32), Error> {
        match self.ty(id)? {
            Type::Struct { members } => {
                let m = *members.get(index as usize).ok_or_else(|| malformed(format!("member {index} of %{id}")))?;
                let mut off = 0;
                for x in &members[..index as usize] {
                    off += self.flat_len(*x)?;
                }
                Ok((off, m))
            }
            Type::Vector { elem, .. } | Type::Matrix { column: elem, .. } | Type::Array { elem, .. } => {
                Ok((index as usize * self.flat_len(*elem)?, *elem))
            }
            t => Err(malformed(format!("member of {t:?}"))),
        }
    }
}
