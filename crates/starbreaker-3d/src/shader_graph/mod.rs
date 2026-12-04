//! Shader graphs in the decomposed export: the compiled shader of each
//! material, translated to a graph file that the Blender add-on makes node
//! groups from (`docs/shader-graph-contract.md`).
//!
//! [`ShaderGraphs`] holds the state of one export: the shader cache, the
//! binding tables, each compiled shader translated one time, the index of
//! earlier results and the report.
//!
//! - [`ShaderGraphs::annotate_sidecar`] adds `shader_graph` to each
//!   submaterial record of a material sidecar that has a graph, and writes
//!   the graph file `Data/ShaderGraphs/<variant key>.json` and the engine
//!   textures that the graph reads.
//! - [`ShaderGraphs::finish`] writes the index and the report.
//! - [`ShaderGraphs::variant`] is the variant of one material alone (for the
//!   survey example).
//!
//! A material with no graph is not an error of the export: the report gives
//! the reason, and the add-on uses its hand-made shader for it.
//!
//! Parts: `select` (the shader cache: which compiled shader a material
//! selects, what its inputs are from the vertex shaders, and the parameter
//! defaults), `values` (the values of a
//! material), `textures` (which image each texture reads), `record` (the
//! values in the sidecar, the index, the report). The translation itself is
//! in the crate `starbreaker-shadergraph`.

pub(crate) mod record;
pub(crate) mod select;
pub(crate) mod textures;
pub(crate) mod values;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use starbreaker_dds::{DdsFile, DxgiFormat, resolve_format};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::bind::{Sources, bindings};
use starbreaker_shadergraph::binding::{Blend, LitRule, MeshSource, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::{Graph, NodeId, Op};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::reads::{Channel, TextureInput, plain_reads};
use starbreaker_shadergraph::tidy::check::check;
use starbreaker_shadergraph::tidy::lit::{self, LitCut};
use starbreaker_shadergraph::tidy::surface::{Form, Targets, blended, lighting_models, standard, unlit};
use starbreaker_shadergraph::tidy::{Meta, TRANSLATOR_VERSION, tidy};
use starbreaker_shadergraph::variant::{VARIANT_VERSION, Variant, specialize};
use starbreaker_shadergraph::{CONTRACT_VERSION, Encoding, InputClass, LightingType, Module, OpKind, Source, translate, translate_lit};

use crate::decomposed::OutputFiles;
use crate::mtl::{MtlFile, ShaderFamily, SubMaterial};
use crate::pipeline::{P4kSiblingReader, datacore_path_to_p4k};
use record::{GraphStats, Index, IndexEntry, Report, WITHOUT_PARALLAX, graph_files, input_values, request_hash};
use values::with_parameter;
use textures::{DdsInfo, material_textures, volume_atlas};

/// The directory of the graph files and of the index, from the export root.
pub const GRAPH_DIR: &str = "Data/ShaderGraphs";
/// The field of a submaterial record that connects the material to its graph.
pub const SIDECAR_FIELD: &str = "shader_graph";
/// The report of an export, in its package directory.
pub const REPORT_FILE: &str = "shader_graphs.json";

/// What each pixel input of one compiled pixel shader is: leaf name to the
/// source. The export reads it from the vertex shaders of the family
/// (`starbreaker_shadergraph::vertex`). An input that is not in it has no
/// binding, and a material whose graph reads that input has no graph.
pub type MeshBinding = BTreeMap<String, MeshSource>;

/// The shader graph options of an export. There is no option yet.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ShaderGraphOptions {}

/// A material file of the game data, with the material of each layer, as
/// the export reads it. `path` is the path that a mesh or a paint names.
pub fn load_material_file(p4k: &MappedP4k, path: &str) -> Option<MtlFile> {
    crate::pipeline::try_load_mtl(p4k, &datacore_path_to_p4k(path))
}

/// One compiled shader as a scalar graph. The roots of a G-buffer shader:
/// the three G-buffer targets (four scalars each), the emission (three
/// scalars, 0 for a shader with no emission target) and the discard
/// condition. The roots of a forward pass: the four scalars of the first
/// target, of the second for a dual-source blend, then the discard condition.
/// The roots of a lit forward pass (a table with a [`LitRule`]): the values
/// of its cut ([`LitCut::roots`]), the first three scalars of the second
/// target, then the discard condition.
struct Translated {
    graph: Graph,
    roots: Vec<NodeId>,
    /// The cut of a lit forward pass.
    lit: Option<LitCut>,
}

/// The variant of one material, and what it was made from.
pub struct MaterialVariant {
    pub variant: Variant,
    /// SHA-256 of the SPIR-V, in hex.
    pub spirv_hash: String,
    pub family: String,
}

/// An engine texture in the export.
#[derive(Clone)]
struct EngineTexture {
    path: String,
    encoding: Encoding,
    /// Width and height of the texture (of one slice for a volume).
    size: [u32; 2],
    /// Depth of a volume texture.
    depth: Option<u32>,
}

/// The shader graph state of one export.
pub struct ShaderGraphs {
    source: select::ShaderSource,
    tables: Rc<Vec<Table>>,
    /// The binding of each compiled pixel shader, by the hash of its SPIR-V.
    mesh: HashMap<String, Result<Rc<MeshBinding>, String>>,
    /// Each compiled shader translated, by the hash of its SPIR-V and the
    /// blend of its pass (the blend decides which targets are roots).
    translated: HashMap<(String, Option<Blend>), Rc<Result<Translated, String>>>,
    /// The export root on disk, if the export writes to one: graph files of
    /// earlier exports are there.
    root: Option<PathBuf>,
    index: Index,
    report: Report,
    formats: HashMap<String, Option<DdsInfo>>,
    engine: HashMap<String, Result<EngineTexture, String>>,
    /// The time that the shader graphs took in this export.
    elapsed: std::time::Duration,
    /// The part of it for the read of the vertex shaders.
    vertex_elapsed: std::time::Duration,
}

/// How each new graph file is proven: [`check`] computes it and the scalar
/// graph on this number of pseudo-random inputs. A value passes when its
/// relative error is at most the tolerance: a quarter of the step of an 8-bit
/// render target. (The tidy pass folds chains of constant multiply and add
/// into one node, and that changes the rounding.)
const CHECK_TRIALS: u64 = 40;
const CHECK_TOLERANCE: f32 = 1e-3;

/// The render target of the emission in the G-buffer pass (`EmissiveRT` of
/// `pixout_gbuffer` in the shader include `FXStreamDefs`). A shader has it
/// only with the runtime flag for emission.
const EMISSION_TARGET: &str = "SV_TARGET4";

/// The stack that the translator gets: it recurses one time for each nested
/// construct of the shader.
const TRANSLATOR_STACK: usize = 256 << 20;

/// Run `work` on a thread with [`TRANSLATOR_STACK`].
pub(crate) fn on_translator_stack<T: Send>(work: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(TRANSLATOR_STACK)
            .spawn_scoped(scope, work)
            .map_err(|e| format!("translator thread: {e}"))?
            .join()
            .map_err(|_| "the translator stopped with an error".to_owned())?
    })
}

/// The four scalars that the shader writes to the render target `target`.
fn target(t: &starbreaker_shadergraph::Translation, target: usize) -> Result<&[NodeId], String> {
    let name = format!("SV_TARGET{target}");
    t.outputs
        .iter()
        .find(|(output, _)| output.rsplit('.').next() == Some(name.as_str()))
        .map(|(_, scalars)| scalars.as_slice())
        .filter(|scalars| scalars.len() == 4)
        .ok_or_else(|| format!("the shader does not write four values to {name}"))
}

/// Translate a compiled pixel shader. `blend`: the blend of a forward pass,
/// `None` for a G-buffer shader. `lit`: the rule of a forward pass with
/// lighting. Its colour is cut at the lighting before the values of a
/// material are known: the shadow code of the sun reads view data that
/// `specialize` does not take.
fn translate_spirv(spirv: &[u8], blend: Option<Blend>, lit: Option<&LitRule>) -> Result<Translated, String> {
    on_translator_stack(|| {
        let module = Module::parse(spirv).map_err(|e| e.to_string())?;
        if let Some(rule) = lit {
            if blend != Some(Blend::DualSource) {
                return Err(format!("a lit forward pass with the blend {blend:?} (only a dual-source blend is known)"));
            }
            let light = LightRule { sources: rule.light.clone() };
            let mut t = translate_lit(&module, &light).map_err(|e| e.to_string())?;
            let colour = target(&t, 0)?;
            let colour = [colour[0], colour[1], colour[2]];
            let opacity = target(&t, 1)?[..3].to_vec();
            let witness = std::mem::take(&mut t.witness);
            let cut = lit::cut(&mut t.graph, &light, &witness, &rule.roles, colour)
                .map_err(|e| format!("the lit colour does not fit the rules of the table: {e}"))?;
            let mut roots = cut.roots();
            roots.extend(opacity);
            roots.push(t.discard);
            return Ok(Translated { graph: t.graph, roots, lit: Some(cut) });
        }
        let mut t = translate(&module).map_err(|e| e.to_string())?;
        let mut roots = Vec::new();
        if let Some(blend) = blend {
            let targets = if blend == Blend::DualSource { 2 } else { 1 };
            for n in 0..targets {
                roots.extend(target(&t, n)?);
            }
            roots.push(t.discard);
            return Ok(Translated { graph: t.graph, roots, lit: None });
        }
        for n in 0..3 {
            roots.extend(target(&t, n)?);
        }
        // The emission target, if the shader has one. It has no encode.
        let emission = t.outputs.iter().find(|(output, _)| output.rsplit('.').next() == Some(EMISSION_TARGET));
        match emission.map(|(_, scalars)| scalars.as_slice()) {
            Some(&[r, g, b, _]) => roots.extend([r, g, b]),
            Some(_) => return Err(format!("the shader does not write four values to {EMISSION_TARGET}")),
            None => {
                let zero = t.graph.float(0.0);
                roots.extend([zero; 3]);
            }
        }
        roots.push(t.discard);
        Ok(Translated { graph: t.graph, roots, lit: None })
    })
}

fn png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let image = image::RgbaImage::from_raw(width, height, rgba).ok_or("the image has the wrong size")?;
    let mut out = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out)
}

fn graph_path(variant_key: &str) -> String {
    format!("{GRAPH_DIR}/{variant_key}.json")
}

impl ShaderGraphs {
    /// Open the shader cache of the game data at `p4k`. `root` is the export
    /// root on disk, if the export writes to one: its index and its graph
    /// files are used again.
    pub fn open(p4k: &Path, root: Option<&Path>) -> Result<Self, String> {
        let start = std::time::Instant::now();
        let index = root
            .and_then(|root| std::fs::read(root.join(GRAPH_DIR).join("index.json")).ok())
            .map(|bytes| Index::parse(&bytes))
            .unwrap_or_default();
        Ok(ShaderGraphs {
            source: select::ShaderSource::open(p4k)?,
            tables: Rc::new(tables()?),
            mesh: HashMap::new(),
            translated: HashMap::new(),
            root: root.map(Path::to_path_buf),
            index,
            report: Report::default(),
            formats: HashMap::new(),
            engine: HashMap::new(),
            elapsed: start.elapsed(),
            vertex_elapsed: std::time::Duration::ZERO,
        })
        .inspect(|graphs: &ShaderGraphs| log::debug!("shader graphs: shader cache open in {:.2}s", graphs.elapsed.as_secs_f32()))
    }

    /// The state for an export with these options.
    pub(crate) fn for_export(p4k: &Path, _options: &ShaderGraphOptions, root: Option<&Path>) -> Result<Self, String> {
        Self::open(p4k, root)
    }

    /// What the inputs of the compiled pixel shader are, from the vertex
    /// shaders. A pixel shader whose vertex shaders do not agree has none.
    fn mesh_binding(&mut self, table: usize, compiled: &select::Compiled) -> Result<Rc<MeshBinding>, String> {
        if let Some(known) = self.mesh.get(&compiled.hash) {
            return known.clone();
        }
        let start = std::time::Instant::now();
        let table = &self.tables[table];
        let binding = self
            .source
            .pixel_inputs(&table.family, table.vertex_entry.as_deref(), compiled)
            .map(|inputs| Rc::new(table.pixel_sources(&inputs)));
        self.vertex_elapsed += start.elapsed();
        self.mesh.insert(compiled.hash.clone(), binding.clone());
        binding
    }

    /// The binding of the pixel shader that `sub` selects, with the SHA-256
    /// of that shader's SPIR-V in hex (for the survey example).
    pub fn material_mesh_binding(&mut self, sub: &SubMaterial) -> Result<(String, Rc<MeshBinding>), String> {
        let table = self.table(&sub.shader)?;
        let (compiled, _) = self.spirv(table, sub)?;
        Ok((compiled.hash.clone(), self.mesh_binding(table, &compiled)?))
    }

    fn table(&self, family: &str) -> Result<usize, String> {
        self.tables
            .iter()
            .position(|t| t.family == family)
            .ok_or_else(|| format!("no binding table for the family {family}"))
    }

/// The compiled pixel shader of the pass of `sub`, and the blend of that
    /// pass (`None` for a G-buffer pass).
    fn spirv(&self, table: usize, sub: &SubMaterial) -> Result<(Rc<select::Compiled>, Option<Blend>), String> {
        let table = &self.tables[table];
        let flags = sub.decoded_string_gen_mask().tokens;
        let pass = table
            .pass(&flags, sub.is_additive())
            .ok_or_else(|| format!("the family {} has no pass for the flags of the material", table.family))?;
        let mut runtime = table.runtime_flags.clone();
        runtime.extend(pass.runtime_flags);
        runtime.extend(table.alpha_test_flag.iter().filter(|_| sub.alpha_test > 0.0).cloned());
        Ok((self.source.spirv(&table.family, &pass.entry, &flags, &runtime)?, pass.blend))
    }

    fn specialized(
        &mut self,
        table: usize,
        sub: &SubMaterial,
        compiled: &select::Compiled,
        blend: Option<Blend>,
        mesh: &MeshBinding,
        has_palette: bool,
        constant_textures: BTreeMap<String, [f32; 4]>,
        texture_sizes: BTreeMap<String, (u32, u32)>,
    ) -> Result<Variant, String> {
        let lit = self.tables[table].lit.as_ref();
        let translated = self
            .translated
            .entry((compiled.hash.clone(), blend))
            .or_insert_with(|| Rc::new(translate_spirv(&compiled.spirv, blend, lit)))
            .clone();
        let translated = translated.as_ref().as_ref().map_err(String::clone)?;
        let mut values = values::material_values(sub, &self.source, has_palette);
        values.mesh = mesh.clone();
        values.constant_textures = constant_textures;
        values.texture_sizes = texture_sizes;
        let binding = TableBinding::new(&self.tables[table], &values);
        specialize(&translated.graph, &translated.roots, &binding).map_err(|e| e.to_string())
    }

    /// The variant of `sub`, or the reason why it has none.
    /// `has_palette`: the object has a tint palette.
    /// `constant_textures`: textures that are a constant for this material.
    /// `texture_sizes`: the size of level 0 of the file of each texture
    /// ([`ShaderGraphs::material_texture_sizes`]).
    pub fn variant(
        &mut self,
        sub: &SubMaterial,
        has_palette: bool,
        constant_textures: BTreeMap<String, [f32; 4]>,
        texture_sizes: BTreeMap<String, (u32, u32)>,
    ) -> Result<MaterialVariant, String> {
        let table = self.table(&sub.shader)?;
        let (compiled, blend) = self.spirv(table, sub)?;
        let mesh = self.mesh_binding(table, &compiled)?;
        let variant = self.specialized(table, sub, &compiled, blend, &mesh, has_palette, constant_textures, texture_sizes)?;
        Ok(MaterialVariant { variant, spirv_hash: compiled.hash.clone(), family: sub.shader.clone() })
    }

    /// The size of level 0 of the file of each texture of the material
    /// itself (not of its layers), by shader texture name. For a survey that
    /// has the material file and no export record.
    pub fn material_texture_sizes(&mut self, p4k: &MappedP4k, sub: &SubMaterial) -> BTreeMap<String, (u32, u32)> {
        let Ok(table) = self.table(&sub.shader) else { return BTreeMap::new() };
        let slots: Vec<serde_json::Value> = sub
            .texture_slots
            .iter()
            .map(|s| serde_json::json!({"slot": s.slot, "is_virtual": s.is_virtual, "source_path": s.path, "export_path": s.path}))
            .collect();
        let record = serde_json::json!({ "texture_slots": slots });
        let tables = self.tables.clone();
        material_textures(&tables[table], &record, &mut |source| self.format(p4k, source)).sizes
    }

    /// The `shader_graph` record of `sub` as the export makes it, with a
    /// record of the material's own texture slots, or the reason why it has
    /// none. Nothing is written to disk. For the survey example.
    pub fn material_graph(&mut self, p4k: &MappedP4k, sub: &SubMaterial) -> Result<serde_json::Value, String> {
        let table = self.table(&sub.shader)?;
        let (compiled, blend) = self.spirv(table, sub)?;
        let mesh = self.mesh_binding(table, &compiled)?;
        let slots: Vec<serde_json::Value> = sub
            .texture_slots
            .iter()
            .map(|s| serde_json::json!({"slot": s.slot, "is_virtual": s.is_virtual, "source_path": s.path, "export_path": s.path}))
            .collect();
        let record = serde_json::json!({ "texture_slots": slots });
        let mut files = OutputFiles::new();
        match self.material(&mut files, p4k, table, sub, &record, &compiled, blend, &mesh)? {
            IndexEntry::Graph { graph, .. } => Ok(graph),
            IndexEntry::Refused { reason } => Err(reason),
        }
    }

    /// True if the file is there: written by this export, or by an earlier
    /// one to the same root.
    fn exists(&self, files: &OutputFiles, path: &str) -> bool {
        files.contains_key(path) || self.root.as_ref().is_some_and(|root| root.join(path).is_file())
    }

    /// The format of the source file of a material texture.
    fn format(&mut self, p4k: &MappedP4k, source: &str) -> Option<DdsInfo> {
        if let Some(known) = self.formats.get(source) {
            return *known;
        }
        let read = || {
            let dds = source.strip_suffix(".tif").map_or_else(|| source.to_owned(), |base| format!("{base}.dds"));
            let entry = p4k.entry_case_insensitive(&datacore_path_to_p4k(&dds))?;
            let header = DdsFile::headers_only(&p4k.read(entry).ok()?).ok()?;
            let format = resolve_format(&header.header.pixel_format, header.dxt10_header.as_ref()).ok();
            let size = (header.header.width, header.header.height);
            Some(DdsInfo { srgb: header.is_srgb(), signed: format == Some(DxgiFormat::BC5Snorm), size })
        };
        let info = read();
        self.formats.insert(source.to_owned(), info);
        info
    }

    /// Export the engine texture at `path` (from the root of the game data).
    fn engine_texture(&mut self, files: &mut OutputFiles, p4k: &MappedP4k, path: &str) -> Result<EngineTexture, String> {
        if let Some(known) = self.engine.get(path) {
            return known.clone();
        }
        let mut export = || -> Result<EngineTexture, String> {
            let p4k_path = path.replace('/', "\\");
            let missing = || format!("engine texture that is not in the game data: {path}");
            let entry = p4k.entry_case_insensitive(&p4k_path).ok_or_else(missing)?;
            let bytes = p4k.read(entry).map_err(|e| format!("{path}: {e}"))?;
            let header = DdsFile::headers_only(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let encoding = if header.is_srgb() { Encoding::Srgb } else { Encoding::Linear };
            let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
            if { header.header.depth } > 1 {
                let atlas = volume_atlas(&bytes).map_err(|e| format!("{path}: {e}"))?;
                let out = format!("Data/{stem}_atlas.png");
                let image = png(atlas.width * atlas.depth, atlas.height, atlas.rgba)?;
                let out = crate::decomposed::insert_binary_file(files, out, image);
                let size = [atlas.width, atlas.height];
                return Ok(EngineTexture { path: out, encoding, size, depth: Some(atlas.depth) });
            }
            let reader = P4kSiblingReader { p4k, base_path: p4k_path };
            let dds = DdsFile::from_split(&bytes, &reader).map_err(|e| format!("{path}: {e}"))?;
            let (width, height) = dds.dimensions(0);
            let image = png(width, height, dds.decode_rgba(0).map_err(|e| format!("{path}: {e}"))?)?;
            let out = crate::decomposed::insert_binary_file(files, format!("Data/{stem}.png"), image);
            Ok(EngineTexture { path: out, encoding, size: [width, height], depth: None })
        };
        let result = export();
        self.engine.insert(path.to_owned(), result.clone());
        result
    }

    /// The result for one material: its `shader_graph` record. A material
    /// with parallax also gets the record of its graph without parallax
    /// ([`WITHOUT_PARALLAX`]): the same material with a parallax depth of 0.
    /// The add-on selects one of the two.
    fn material(
        &mut self,
        files: &mut OutputFiles,
        p4k: &MappedP4k,
        table: usize,
        sub: &SubMaterial,
        record: &serde_json::Value,
        compiled: &select::Compiled,
        blend: Option<Blend>,
        mesh: &MeshBinding,
    ) -> Result<IndexEntry, String> {
        let (mut graph, assumed) = self.graph_record(files, p4k, table, sub, record, compiled, blend, mesh)?;
        let mut no_flat = None;
        if let Some(depth) = self.tables[table].parallax_scale.clone() {
            let flat = with_parameter(sub, &depth, 0.0);
            match self.graph_record(files, p4k, table, &flat, record, compiled, blend, mesh) {
                // The shader of this material does not read the depth, or the depth is 0.
                Ok((flat, _)) if flat == graph => {}
                Ok((flat, _)) => graph[WITHOUT_PARALLAX] = flat,
                Err(reason) => no_flat = Some(reason),
            }
        }
        Ok(IndexEntry::Graph { graph, assumed, no_flat })
    }

    /// The `shader_graph` record of `sub` with no second graph. It writes
    /// the graph file if the export root does not have it.
    fn graph_record(
        &mut self,
        files: &mut OutputFiles,
        p4k: &MappedP4k,
        table: usize,
        sub: &SubMaterial,
        record: &serde_json::Value,
        compiled: &select::Compiled,
        blend: Option<Blend>,
        mesh: &MeshBinding,
    ) -> Result<(serde_json::Value, Vec<String>), String> {
        let tables = self.tables.clone();
        let mut textures = material_textures(&tables[table], record, &mut |source| self.format(p4k, source));
        // The record is for all objects that use the material file. An object
        // with no palette is the add-on's case: it has no value for the
        // palette inputs and uses its hand-made shader.
        let mut variant = self.specialized(table, sub, compiled, blend, mesh, true, textures.constants.clone(), textures.sizes.clone())?;
        // The textures with no file that the shader reads: the graph has the
        // assumed value of the binding table for each.
        let assumed: Vec<String> =
            textures.constants.keys().filter(|image| variant.constant_textures.contains_key(*image)).cloned().collect();
        // The cut of a lit forward pass: `specialized` made it.
        let cut = self.translated.get(&(compiled.hash.clone(), blend)).and_then(|t| t.as_ref().as_ref().ok()?.lit.clone());
        let table = &tables[table];
        let (lighting_type, surface, forms) = match (blend, cut, &table.lit) {
            (Some(blend), Some(cut), Some(rule)) => {
                let surface = lit::glass(&mut variant.graph, &cut, blend, &variant.roots, &rule.roles.behind)?;
                (LightingType::Glass, surface, None)
            }
            (Some(blend), _, _) => {
                let surface = unlit(&mut variant.graph, blend, &variant.roots).map_err(|e| e.to_string())?;
                (LightingType::Unlit, surface, None)
            }
            (None, _, _) => {
                let targets = Targets::from_roots(&variant.roots).map_err(|e| e.to_string())?;
                // A decal that the game blends onto the surface below writes no
                // lighting model: it is lit as the surface of lighting model 0.
                let decal_blend =
                    table.alpha_blend_flag.as_deref().is_some_and(|flag| self.source.has_runtime_flag(compiled, flag));
                let lighting_type = if decal_blend {
                    *table.lighting_models.get("0").ok_or("lighting model 0 has no lighting type")?
                } else {
                    // The shader can select the lighting model for each pixel. All the
                    // models that it can write must have one lighting type.
                    let models = lighting_models(&variant.graph, targets.normal[3])
                        .ok_or("the lighting model is not a constant")?;
                    let mut types = Vec::new();
                    for model in &models {
                        let lighting = table.lighting_models.get(&model.to_string());
                        types.push(*lighting.ok_or_else(|| format!("lighting model {model} has no lighting type"))?);
                    }
                    types.dedup();
                    let [lighting_type] = types[..] else {
                        return Err(format!("the lighting models {models:?} have more than one lighting type"));
                    };
                    lighting_type
                };
                // The surface values before the G-buffer encode, where that is proven.
                let (surface, forms) = if decal_blend {
                    blended(&mut variant.graph, &targets)?
                } else {
                    standard(&mut variant.graph, &targets).map_err(|e| e.to_string())?
                };
                (lighting_type, surface, Some(forms))
            }
        };

        // The textures that the graph reads. A dither texture has no file:
        // its read becomes the `view` input `view_dither` (`plain_reads`).
        let mut read: BTreeSet<String> = BTreeSet::new();
        for n in variant.graph.live(&surface.roots()) {
            if let Op::Tex(tex) = &variant.graph.node(n).op {
                if !table.dither_textures.contains_key(&tex.image) {
                    read.insert(tex.image.clone());
                }
            }
        }
        let engine: Vec<(String, String)> = read
            .iter()
            .filter(|image| !textures.inputs.contains_key(*image))
            .filter_map(|image| Some((image.clone(), table.engine_textures.get(image)?.clone())))
            .collect();
        for (image, path) in engine {
            let t = self.engine_texture(files, p4k, &path)?;
            let input = TextureInput {
                name: image.clone(),
                class: InputClass::EngineTexture,
                encoding: t.encoding,
                channels: [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha],
                // An engine texture is one image for all materials: half a pixel.
                margin: [0.5 / t.size[0] as f32, 0.5 / t.size[1] as f32],
                volume: t.depth.map(|depth| [t.size[0], t.size[1], depth]),
                layer: None,
            };
            textures.inputs.insert(image.clone(), input);
            textures.paths.insert(image, t.path.clone());
        }
        textures.inputs.retain(|image, _| read.contains(image));
        // Each read as plain 2-D reads of the exported image, then the inputs.
        let dither: Vec<String> = table.dither_textures.keys().cloned().collect();
        let (graph, roots) = plain_reads(&variant.graph, &surface.roots(), &textures.inputs, &table.clamp_samplers, &dither)
            .map_err(|e| e.to_string())?;
        let surface = surface.with_roots(&roots).map_err(|e| e.to_string())?;
        let sources =
            Sources { live: &variant.live, mesh, view_prefixes: &table.view_prefixes, textures: &textures.inputs };
        let inputs = bindings(&graph, &roots, &sources).map_err(|e| e.to_string())?;
        let spirv_hash = compiled.hash.as_str();
        let context =
            format!("{spirv_hash} {TRANSLATOR_VERSION} {lighting_type:?} {blend:?} {mesh:?} {:?} {table:?}", textures.inputs);
        let variant_key = variant.key(&context);
        let path = graph_path(&variant_key);
        if !self.exists(files, &path) {
            let meta = Meta {
                source: Source { spirv_hash: spirv_hash.to_owned(), translator_version: TRANSLATOR_VERSION.to_owned() },
                family: table.family.clone(),
                variant_key: variant_key.clone(),
                lighting_type,
            };
            let tidy_graph = tidy(&graph, &surface, &inputs, &meta).map_err(|e| e.to_string())?;
            // No file for a graph that does not give the numbers of the shader.
            let proof =
                check(&graph, &surface, &inputs, &tidy_graph, CHECK_TRIALS, CHECK_TOLERANCE).map_err(|e| e.to_string())?;
            if let Some(difference) = proof.mismatches.first() {
                return Err(format!("the tidy graph is not equal to the scalar graph: {difference}"));
            }
            let stats = GraphStats {
                scalar_nodes: proof.scalar_nodes,
                tidy_nodes: proof.tidy_nodes,
                regions: tidy_graph.regions.len(),
                texture_reads: tidy_graph.ops.iter().filter(|op| op.op == OpKind::Sample).count(),
                volume_textures: textures.inputs.values().filter(|t| t.volume.is_some()).count(),
                inputs: tidy_graph.inputs.len(),
                before_encode: forms
                    .map(|forms| [forms.albedo, forms.normal, forms.reflectance].map(|form| form == Form::BeforeEncode)),
                compared: proof.compared,
                set_aside: proof.set_aside,
                worst_error: proof.worst_error,
            };
            let value = serde_json::to_value(&tidy_graph).map_err(|e| e.to_string())?;
            let written = crate::decomposed::insert_json_file(files, path.clone(), value);
            if written != path {
                // The export keeps two different files of one path apart.
                // For a graph that is a defect: the key must give the content.
                return Err(format!("two different graphs have the variant key {variant_key}"));
            }
            self.report.graph(&table.family, &variant_key, stats);
        }
        for image in &read {
            if !textures.paths.contains_key(image) {
                return Err(format!("texture without a file: {image}"));
            }
        }
        let paths: BTreeMap<&String, &String> = textures.paths.iter().filter(|(image, _)| read.contains(*image)).collect();
        let graph = serde_json::json!({
            "variant_key": variant_key,
            "values": input_values(&variant.live),
            "textures": paths,
        });
        Ok((graph, assumed))
    }

    /// Add [`SIDECAR_FIELD`] to each submaterial record of the sidecar
    /// `value` that has a graph. `materials` are the materials of the
    /// records, in the same order. `sidecar` names the file in the report.
    pub(crate) fn annotate_sidecar(
        &mut self,
        files: &mut OutputFiles,
        p4k: &MappedP4k,
        sidecar: &str,
        value: &mut serde_json::Value,
        materials: &MtlFile,
    ) {
        let start = std::time::Instant::now();
        let Some(records) = value.get_mut("submaterials").and_then(|v| v.as_array_mut()) else { return };
        for (record, sub) in records.iter_mut().zip(&materials.materials) {
            if sub.shader_family() == ShaderFamily::NoDraw {
                continue;
            }
            let family = sub.shader.clone();
            let name = format!("{sidecar}: {}", sub.name);
            let prepared = self.table(&family).and_then(|table| {
                let (compiled, blend) = self.spirv(table, sub)?;
                let mesh = self.mesh_binding(table, &compiled)?;
                Ok((table, compiled, blend, mesh))
            });
            let (table, compiled, blend, mesh) = match prepared {
                Ok(p) => p,
                Err(reason) => {
                    self.report.refused(&family, &name, &reason, false);
                    continue;
                }
            };
            let context = format!(
                "{CONTRACT_VERSION} {VARIANT_VERSION} {TRANSLATOR_VERSION} {:?} {:?}",
                mesh,
                self.tables[table]
            );
            let request = request_hash(record, &compiled.hash, &context);
            let known = self.index.entries.get(&request).cloned();
            let cached = match &known {
                Some(IndexEntry::Refused { .. }) => true,
                // The graph file and the texture files must still be there.
                Some(IndexEntry::Graph { graph, .. }) => {
                    let (keys, textures) = graph_files(graph);
                    keys.iter().all(|key| self.exists(files, &graph_path(key)))
                        && textures.iter().all(|path| self.exists(files, path))
                }
                None => false,
            };
            let entry = match known.filter(|_| cached) {
                Some(entry) => entry,
                None => self
                    .material(files, p4k, table, sub, record, &compiled, blend, &mesh)
                    .unwrap_or_else(|reason| IndexEntry::Refused { reason }),
            };
            match &entry {
                IndexEntry::Graph { graph, assumed, no_flat } => {
                    let key = graph.get("variant_key").and_then(|v| v.as_str()).unwrap_or_default();
                    self.report.translated(&family, key, cached, assumed);
                    self.report.runtime_flags_missing(&family, &name, &compiled.missing_runtime);
                    if let Some(flat) = graph.get(WITHOUT_PARALLAX).and_then(|flat| flat.get("variant_key")) {
                        self.report.without_parallax(&family, flat.as_str().unwrap_or_default(), Ok(()));
                    }
                    if let Some(reason) = no_flat {
                        self.report.without_parallax(&family, &name, Err(reason));
                    }
                    if let Some(object) = record.as_object_mut() {
                        object.insert(SIDECAR_FIELD.to_owned(), graph.clone());
                    }
                }
                IndexEntry::Refused { reason } => self.report.refused(&family, &name, reason, cached),
            }
            self.index.entries.insert(request, entry);
        }
        self.elapsed += start.elapsed();
    }

    /// Write the index (for the next export to the same root) and the report
    /// of this export, and put the report in the log.
    pub(crate) fn finish(&self, files: &mut OutputFiles, report_path: String) {
        crate::decomposed::insert_json_file(files, format!("{GRAPH_DIR}/index.json"), self.index.to_json());
        crate::decomposed::insert_json_file(files, report_path, self.report.to_json());
        log::info!(
            "[timing][decomposed] shader graphs: {:.2}s ({:.2}s for {} pixel input bindings)",
            self.elapsed.as_secs_f32(),
            self.vertex_elapsed.as_secs_f32(),
            self.mesh.len()
        );
        for line in self.report.summary() {
            log::info!("{line}");
        }
    }
}
