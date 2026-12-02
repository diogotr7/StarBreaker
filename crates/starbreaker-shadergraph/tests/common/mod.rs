//! Builds small SPIR-V fragment shaders for the tests, with `rspirv`.
//!
//! [`Frag`] declares the common types and the entry function. A test adds
//! variables and instructions through `b` (the `rspirv` builder) and calls
//! [`Frag::finish`] for the binary. Nothing here comes from a game shader.

#![allow(dead_code)]

use rspirv::binary::Assemble;
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{
    AddressingModel, Capability, Dim, ExecutionMode, ExecutionModel, FunctionControl, ImageFormat, MemoryModel,
    StorageClass, Word,
};
use starbreaker_shadergraph::Module;

pub struct Texture {
    pub image: Word,
    sampler: Word,
    pub image_ty: Word,
    sampler_ty: Word,
    sampled_ty: Word,
}

pub struct Frag {
    pub b: Builder,
    pub void: Word,
    pub float: Word,
    pub uint: Word,
    pub sint: Word,
    pub boolean: Word,
    pub vec2: Word,
    pub vec3: Word,
    pub vec4: Word,
    pub glsl: Word,
    interface: Vec<Word>,
    main: Word,
}

impl Frag {
    pub fn new() -> Self {
        let mut b = Builder::new();
        b.set_version(1, 3);
        b.capability(Capability::Shader);
        let glsl = b.ext_inst_import("GLSL.std.450");
        b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
        let void = b.type_void();
        let float = b.type_float(32, None);
        let uint = b.type_int(32, 0);
        let sint = b.type_int(32, 1);
        let boolean = b.type_bool();
        let vec2 = b.type_vector(float, 2);
        let vec3 = b.type_vector(float, 3);
        let vec4 = b.type_vector(float, 4);
        Frag { b, void, float, uint, sint, boolean, vec2, vec3, vec4, glsl, interface: Vec::new(), main: 0 }
    }

    pub fn variable(&mut self, name: &str, ty: Word, class: StorageClass) -> Word {
        let ptr = self.b.type_pointer(None, class, ty);
        let v = self.b.variable(ptr, None, class, None);
        self.b.name(v, name);
        if matches!(class, StorageClass::Input | StorageClass::Output) {
            self.interface.push(v);
        }
        v
    }

    pub fn input(&mut self, name: &str, ty: Word) -> Word {
        self.variable(name, ty, StorageClass::Input)
    }

    pub fn output(&mut self, name: &str, ty: Word) -> Word {
        self.variable(name, ty, StorageClass::Output)
    }

    /// A function-local variable of type `ty`. Call it in the first block.
    pub fn local(&mut self, ty: Word) -> Word {
        let ptr = self.b.type_pointer(None, StorageClass::Function, ty);
        self.b.variable(ptr, None, StorageClass::Function, None)
    }

    /// A pointer of class `class` to `ty`, for an access chain.
    pub fn pointer(&mut self, ty: Word, class: StorageClass) -> Word {
        self.b.type_pointer(None, class, ty)
    }

    /// A 2-D texture `name` and a sampler `<name>Sampler`, as two uniform variables.
    pub fn texture(&mut self, name: &str) -> Texture {
        self.texture_of(name, false)
    }

    /// As [`Frag::texture`]; `arrayed` makes it a 2-D texture array.
    pub fn texture_of(&mut self, name: &str, arrayed: bool) -> Texture {
        self.texture_with(name, self.float, arrayed)
    }

    /// As [`Frag::texture_of`]; `texel` is the scalar type of a channel.
    pub fn texture_with(&mut self, name: &str, texel: Word, arrayed: bool) -> Texture {
        let image_ty = self.b.type_image(texel, Dim::Dim2D, 0, arrayed as u32, 0, 1, ImageFormat::Unknown, None);
        let sampler_ty = self.b.type_sampler();
        let sampled_ty = self.b.type_sampled_image(image_ty);
        let image = self.variable(name, image_ty, StorageClass::UniformConstant);
        let sampler = self.variable(&format!("{name}Sampler"), sampler_ty, StorageClass::UniformConstant);
        Texture { image, sampler, image_ty, sampler_ty, sampled_ty }
    }

    /// Load the image and the sampler and combine them, in the current block.
    pub fn sampled(&mut self, t: &Texture) -> Word {
        let image = self.load(t.image_ty, t.image);
        let sampler = self.load(t.sampler_ty, t.sampler);
        self.b.sampled_image(t.sampled_ty, None, image, sampler).unwrap()
    }

    pub fn f(&mut self, v: f32) -> Word {
        self.b.constant_bit32(self.float, v.to_bits())
    }

    pub fn u(&mut self, v: u32) -> Word {
        self.b.constant_bit32(self.uint, v)
    }

    pub fn i(&mut self, v: i32) -> Word {
        self.b.constant_bit32(self.sint, v as u32)
    }

    /// Start the entry function and its first block. Returns the block label.
    pub fn begin(&mut self) -> Word {
        let fn_ty = self.b.type_function(self.void, []);
        self.main = self.b.begin_function(self.void, None, FunctionControl::NONE, fn_ty).unwrap();
        self.b.begin_block(None).unwrap()
    }

    /// Load a variable of type `ty`.
    pub fn load(&mut self, ty: Word, var: Word) -> Word {
        self.b.load(ty, None, var, None, []).unwrap()
    }

    pub fn store(&mut self, var: Word, value: Word) {
        self.b.store(var, value, None, []).unwrap();
    }

    /// A GLSL.std.450 instruction.
    pub fn ext(&mut self, ty: Word, op: rspirv::spirv::GlslStd450Op, args: &[Word]) -> Word {
        let operands: Vec<Operand> = args.iter().map(|&a| Operand::IdRef(a)).collect();
        self.b.ext_inst(ty, None, self.glsl, op as u32, operands).unwrap()
    }

    /// End the function (the current block must be terminated) and assemble.
    pub fn finish(mut self) -> Vec<u8> {
        self.b.end_function().unwrap();
        self.b.entry_point(ExecutionModel::Fragment, self.main, "main", &self.interface);
        self.b.execution_mode(self.main, ExecutionMode::OriginUpperLeft, []);
        self.b.module().assemble().iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    /// The same module as a vertex shader.
    pub fn vertex_module(mut self) -> Module {
        self.b.end_function().unwrap();
        self.b.entry_point(ExecutionModel::Vertex, self.main, "main", &self.interface);
        let bytes: Vec<u8> = self.b.module().assemble().iter().flat_map(|w| w.to_le_bytes()).collect();
        Module::parse(&bytes).expect("the test module parses")
    }

    /// A stage input or output with a link location.
    pub fn located(&mut self, name: &str, ty: Word, class: StorageClass, location: u32) -> Word {
        let v = self.variable(name, ty, class);
        self.b.decorate(v, rspirv::spirv::Decoration::Location, [Operand::LiteralBit32(location)]);
        v
    }

    pub fn module(self) -> Module {
        Module::parse(&self.finish()).expect("the test module parses")
    }
}
