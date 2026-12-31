//! Shader graph: the contract file that carries one translated shader variant
//! to the code that makes its Blender nodes, and the translator that turns a compiled shader
//! (SPIR-V) into a flat scalar expression graph.
//!
//! The crate ships no game data. It reads SPIR-V that the caller supplies, for
//! example from the user's own shader cache through `starbreaker-shadercache`.
//!
//! # Contract
//!
//! The format is specified in `docs/shader-graph-contract.md`. This crate owns
//! the Rust side: the serde types ([`ShaderGraph`] and its parts, in
//! `contract`) and the reader and validator ([`parse_graph`],
//! [`parse_graph_value`], [`validate`], [`ContractError`], in `validate`).
//! `starbreaker-nodes` makes the materials from the files. The tests run the fixtures in
//! `tests/fixtures/contract_v18`.
//!
//! The contract is the public face of the crate, so its names are at the
//! crate root. The translator's types stay in their modules: [`graph::Op`] is
//! a scalar node of the translator, [`Op`] is an operation of the contract.
//!
//! # Translator
//!
//! ```no_run
//! use starbreaker_shadergraph::{Module, translate};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let spirv = std::fs::read("shader.spv")?;
//! let module = Module::parse(&spirv)?;
//! let t = translate(&module)?;
//! println!("{} nodes, {} outputs", t.graph.len(), t.outputs.len());
//! # Ok(())
//! # }
//! ```
//!
//! - [`module`]: the parsed SPIR-V module (types, constants, blocks).
//! - [`graph`]: the scalar graph, with sharing, folding and evaluation.
//! - [`fold`]: the scalar operation set and its arithmetic on constants.
//! - [`mod@translate`]: SPIR-V to graph. Branches become selects, loops are
//!   unrolled, `OpKill` becomes a discard condition. (`exec`, `library` and
//!   `image` hold the instructions, `memory` the function variables and the
//!   outputs.)
//! - [`unproven`]: the values of a loop that is not unrolled, in a pixel shader
//!   of which only some outputs are taken.
//! - [`interp`]: a reference interpreter with real control flow and its own
//!   arithmetic, on the values of [`value`]. (`interp/library.rs` holds its
//!   GLSL.std.450 and image instructions.)
//! - [`difftest`]: translator against interpreter on pseudo-random inputs.
//! - [`tidy`]: the scalar graph to a contract [`ShaderGraph`]: vector
//!   operations, named regions, and the surface values before the G-buffer
//!   encode.
//! - [`binding`]: the binding table of a family (which material attribute
//!   goes into which packed field), and the values of one material.
//! - [`reads`]: the texture reads of a variant as plain 2-D reads of the
//!   exported images (channel layout, clamp sampler, 3-D texture as an atlas).
//! - [`bind`]: which contract input each leaf and each texture of a variant
//!   is, for the tidy pass.
//! - [`variant`]: the graph of one material: structural values as constants,
//!   live inputs, and the variant key that materials share.
//! - [`vertex`]: what each input of a pixel shader is, from a probe of the
//!   vertex shaders that link to it.
//! - [`domain`]: the same for a pass with tessellation, from the domain
//!   shader that the vertex shader feeds.

pub mod bind;
pub mod binding;
mod contract;
pub mod cut;
pub mod domain;
pub mod difftest;
mod exec;
pub mod fold;
pub mod graph;
mod image;
pub mod interp;
mod library;
pub mod light;
mod memory;
pub mod module;
pub mod picture;
pub mod reads;
pub mod tidy;
pub mod time;
pub mod translate;
pub mod unproven;
mod validate;
pub mod value;
pub mod variant;
pub mod vertex;

pub use contract::{
    CONTRACT_VERSION, unpack_color, Encoding, GraphInput, InputClass, LightingType, MeshAttribute, Op, OpKind,
    OpOutputs, PalettePart, Ref, Region, RegionOutput, ShaderGraph, Signature, Socket, Source,
    SurfaceOutputs, ValueType,
};
pub use module::Module;
pub use translate::{Stats, Translation, translate, translate_lit, translate_pixel, translate_pixel_with_counts};
pub use validate::{ContractError, ErrorCode, parse_graph, parse_graph_value, validate};

/// Why a module was not translated or not interpreted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The bytes are not a SPIR-V module.
    #[error("not a SPIR-V module: {0}")]
    Parse(String),
    /// The module uses something that this crate does not have yet.
    #[error("not supported: {0}")]
    Unsupported(String),
    /// The module breaks a SPIR-V rule that the readers rely on.
    #[error("malformed module: {0}")]
    Malformed(String),
}
