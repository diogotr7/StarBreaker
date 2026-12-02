//! Shader graphs in the decomposed export: the compiled shader of each
//! material, translated to a graph file that the Blender add-on makes node
//! groups from (`docs/shader-graph-contract.md`).
//!
//! - `select`: the shader cache: which compiled shader a material selects,
//!   and the parameter defaults from the shader source.
//! - `values`: the values of one material for the binding table.
//!
//! The translation itself is in the crate `starbreaker-shadergraph`.

pub(crate) mod select;
pub(crate) mod values;

#[cfg(test)]
mod tests;
