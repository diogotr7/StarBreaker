//! Shader graph contract: the file that carries one translated shader variant
//! from the exporter to the Blender add-on.
//!
//! The format is specified in `docs/shader-graph-contract.md`. This crate owns
//! the Rust side: the serde types ([`ShaderGraph`] and its parts, in
//! `contract`) and the reader and validator ([`parse_graph`],
//! [`parse_graph_value`], [`validate`], [`ContractError`], in `validate`).
//! The add-on side is `blender_addon/starbreaker_addon/runtime/shader_graph.py`.
//! Both sides run the fixtures in `tests/fixtures/contract_v1`.

mod contract;
mod validate;

pub use contract::{
    CONTRACT_VERSION, Encoding, GraphInput, InputClass, LightingType, MeshAttribute, Op, OpKind,
    OpOutputs, PalettePart, Ref, Region, RegionOutput, ShaderGraph, Signature, Socket, Source,
    SurfaceOutputs, ValueType,
};
pub use validate::{ContractError, ErrorCode, parse_graph, parse_graph_value, validate};
