//! Shader graphs in the decomposed export: the compiled shader of each
//! material, translated to a graph file that the Blender add-on makes node
//! groups from (`docs/shader-graph-contract.md`).
//!
//! [`ShaderGraphs`] holds the state of one export: the shader cache, the
//! binding tables, and each compiled shader translated one time.
//! [`ShaderGraphs::variant`] gives the variant of one material.
//!
//! - `select`: the shader cache: which compiled shader a material selects,
//!   and the parameter defaults from the shader source.
//! - `values`: the values of one material for the binding table.
//!
//! The translation itself is in the crate `starbreaker-shadergraph`.

pub(crate) mod record;
pub(crate) mod select;
pub(crate) mod textures;
pub(crate) mod values;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;

use sha2::{Digest, Sha256};
use starbreaker_shadergraph::binding::{MeshSource, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::{Graph, NodeId};
use starbreaker_shadergraph::variant::{Variant, specialize};
use starbreaker_shadergraph::{Module, translate};

use crate::mtl::SubMaterial;

/// What each pixel input of one compiled pixel shader is: leaf name to the
/// source. The key of [`MeshBindings`] is the SHA-256 of the SPIR-V, in hex.
pub type MeshBinding = BTreeMap<String, MeshSource>;
pub type MeshBindings = BTreeMap<String, MeshBinding>;

/// A material file of the game data, with the material of each layer, as
/// the export reads it. `path` is the path that a mesh or a paint names.
pub fn load_material_file(p4k: &starbreaker_p4k::MappedP4k, path: &str) -> Option<crate::mtl::MtlFile> {
    crate::pipeline::try_load_mtl(p4k, &crate::pipeline::datacore_path_to_p4k(path))
}

/// One compiled shader as a scalar graph: the three G-buffer targets (four
/// scalars each) and the discard condition are the roots.
struct Translated {
    graph: Graph,
    roots: Vec<NodeId>,
}

/// The variant of one material, and what it was made from.
pub struct MaterialVariant {
    pub variant: Variant,
    /// SHA-256 of the SPIR-V, in hex.
    pub spirv_hash: String,
    pub family: String,
}

/// The shader graph state of one export.
pub struct ShaderGraphs {
    source: select::ShaderSource,
    tables: Vec<Table>,
    mesh: MeshBindings,
    translated: HashMap<String, Rc<Result<Translated, String>>>,
}

/// The stack that the translator gets: it recurses one time for each nested
/// construct of the shader.
const TRANSLATOR_STACK: usize = 256 << 20;

fn translate_spirv(spirv: &[u8]) -> Result<Translated, String> {
    let work = || -> Result<Translated, String> {
        let module = Module::parse(spirv).map_err(|e| e.to_string())?;
        let t = translate(&module).map_err(|e| e.to_string())?;
        let mut roots = Vec::new();
        for target in 0..3 {
            let name = format!("SV_TARGET{target}");
            let scalars = t
                .outputs
                .iter()
                .find(|(output, _)| output.rsplit('.').next() == Some(name.as_str()))
                .map(|(_, scalars)| scalars)
                .filter(|scalars| scalars.len() == 4)
                .ok_or_else(|| format!("the shader does not write four values to {name}"))?;
            roots.extend(scalars);
        }
        roots.push(t.discard);
        Ok(Translated { graph: t.graph, roots })
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(TRANSLATOR_STACK)
            .spawn_scoped(scope, work)
            .map_err(|e| format!("translator thread: {e}"))?
            .join()
            .map_err(|_| "the translator stopped with an error".to_owned())?
    })
}

impl ShaderGraphs {
    /// Open the shader cache of the game data at `p4k`. `mesh` says what the
    /// pixel inputs of each compiled shader are.
    pub fn open(p4k: &Path, mesh: MeshBindings) -> Result<Self, String> {
        Ok(ShaderGraphs {
            source: select::ShaderSource::open(p4k)?,
            tables: tables()?,
            mesh,
            translated: HashMap::new(),
        })
    }

    /// The variant of `sub`, or the reason why it has none.
    /// `has_palette`: the object has a tint palette.
    /// `constant_textures`: textures that are a constant for this material.
    pub fn variant(
        &mut self,
        sub: &SubMaterial,
        has_palette: bool,
        constant_textures: BTreeMap<String, [f32; 4]>,
    ) -> Result<MaterialVariant, String> {
        let family = sub.shader.as_str();
        let table = self
            .tables
            .iter()
            .find(|t| t.family == family)
            .ok_or_else(|| format!("no binding table for the family {family}"))?;
        let flags = sub.decoded_string_gen_mask().tokens;
        let spirv = self.source.spirv(family, &table.gbuffer_entry, &flags)?;
        let spirv_hash: String = Sha256::digest(&spirv).iter().map(|b| format!("{b:02x}")).collect();
        let translated =
            self.translated.entry(spirv_hash.clone()).or_insert_with(|| Rc::new(translate_spirv(&spirv))).clone();
        let translated = translated.as_ref().as_ref().map_err(String::clone)?;
        let mut values = values::material_values(sub, &self.source, has_palette);
        values.mesh = self.mesh.get(&spirv_hash).cloned().unwrap_or_default();
        values.constant_textures = constant_textures;
        let binding = TableBinding::new(table, &values);
        let variant = specialize(&translated.graph, &translated.roots, &binding).map_err(|e| e.to_string())?;
        Ok(MaterialVariant { variant, spirv_hash, family: family.to_owned() })
    }
}
