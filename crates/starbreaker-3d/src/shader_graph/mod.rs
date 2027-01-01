//! Shader graphs in the decomposed export: the compiled shader of each
//! material, translated to a graph file that `starbreaker-nodes` makes node groups from
//! (`docs/shader-graph-contract.md`).
//!
//! [`ShaderGraphs`] holds the state of one export: the shader cache, the
//! binding tables, each compiled shader translated one time, the index of
//! earlier results and the report. The index key needs no shader cache
//! ([`record::request_hash`]): an export whose materials are all in the index
//! does not open it. The graphs of the other materials of a sidecar are made
//! on worker threads.
//!
//! - [`ShaderGraphs::annotate_sidecar`] adds `shader_graph` to each
//!   submaterial record of a material sidecar that has a graph, and writes
//!   the graph file `Data/ShaderGraphs/<variant key>.json` and the engine
//!   textures that the graph reads.
//! - [`ShaderGraphs::finish`] writes the index and the report.
//! - [`ShaderGraphs::variant`] is the variant of one material alone (for the
//!   survey example).
//! - [`ShaderGraphs::material_graph_inventory`] retains exporter provenance
//!   alongside survey graphs, without treating assumptions as acceptance.
//!
//! A material with no graph is not an error of the export: the report gives the reason, and
//! `blend_assembly/hand_made.rs` says what its slot gets. A material whose graph needs data that
//! the game does not have (`missing_data`) gets the sidecar field `missing_data` with its cause
//! instead, and its material has the shared missing-data group. A material whose pass only marks
//! the stencil buffer gets the sidecar field `stencil_only` (`stencil`): its material is invisible,
//! as NoDraw.
//!
//! Parts: `select` (the shader cache: which compiled shader a material
//! selects, what its inputs are from the vertex shaders, and the parameter
//! defaults), `drawn` (the target channels that a surface value reads),
//! `passes` (selected techniques, per-module vertex bindings and
//! composition of alpha and colour), `values` (the values of a
//! material), `textures` (which image each texture reads), `record` (the
//! values in the sidecar, the index, the report), `hair_lobes` (the two-lobe cut of the
//! old `Hair` family), `stencil` (the
//! stencil-only rule), `relief_decal` (relief decals and their opacity). The translation
//! itself is in the crate `starbreaker-shadergraph`.

pub mod missing_data;
pub(crate) mod record;
mod glass_video;
pub(crate) mod select;
pub(crate) mod textures;
pub(crate) mod values;
mod drawn;
mod hair_lobes;
mod passes;
pub(crate) mod pass_opacity;
mod per_triangle;
mod pictures;
pub(crate) mod relief_decal;
pub mod stencil;
mod texmod;
pub(crate) use pass_opacity::{takes_cover, takes_cover_with};
pub use texmod::texture_matrix;
pub(crate) use texmod::texture_matrix_in_time;
pub(crate) use values::glow_factor;

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod texture_missing_tests;
#[cfg(test)]
mod missing_layer_file_tests;
#[cfg(test)]
mod missing_data_tests;
#[cfg(test)]
mod empty_slot_tests;
#[cfg(test)]
mod cull_back_tests;
#[cfg(test)]
mod input_provenance_audit;
#[cfg(test)]
mod texmod_tests;
#[cfg(test)]
mod tiling_tests;
#[cfg(test)]
mod attribute_tests;
#[cfg(test)]
mod illum_transparent_tests;
#[cfg(test)]
mod passes_fixture;
#[cfg(test)]
mod drawn_tests;
#[cfg(test)]
mod source1_alpha_tests;
#[cfg(test)]
mod hair_tests;
#[cfg(test)]
mod stencil_tests;
#[cfg(test)]
mod unproven_tests;
#[cfg(test)]
mod object_value_tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;

use starbreaker_dds::{DdsFile, DxgiFormat, resolve_format};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::{EXT_PAK, VULKAN_PAK, pak_entry};
use starbreaker_shadergraph::bind::{Sources, bindings};
use starbreaker_shadergraph::binding::{Blend, LitRule, MaterialValues, MeshSource, Table, TableBinding, declaration_default, failed_load_default, table_of};
use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, Op};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::reads::{Channel, PictureGrid, TextureInput, plain_reads};
use starbreaker_shadergraph::tidy::check::check;
use starbreaker_shadergraph::tidy::hair::{self, HairCut};
use starbreaker_shadergraph::tidy::lit::{self, LitCut};
use starbreaker_shadergraph::tidy::surface::{Form, Targets, blended, lighting_models, standard, unlit};
use starbreaker_shadergraph::tidy::{Meta, Surface, TRANSLATOR_VERSION, tidy};
use starbreaker_shadergraph::variant::{Binding, VARIANT_VERSION, Variant};
use starbreaker_shadergraph::vertex::OBJECT_SIZE;
use starbreaker_shadergraph::vertex::Assumption;
use starbreaker_shadergraph::{CONTRACT_VERSION, Encoding, InputClass, LightingType, Module, Source, cut, translate_pixel_with_counts, unproven};

use crate::decomposed::env_probes::encode_cube;
use crate::decomposed::{OutputFiles, replace_extension};
use crate::mtl::{MtlFile, ShaderFamily, SubMaterial, TextureSlotBinding};
use crate::pipeline::{P4kSiblingReader, datacore_path_to_p4k, texture_p4k_path};
use missing_data::MissingCause;
use pictures::{object_to_world, picture_grid};
use record::{GraphClass, GraphStats, Index, IndexEntry, Report, WITHOUT_PARALLAX, graph_files, input_values, request_hash};
use hair_lobes::hair_cut;
use passes::{Pixel, Selected};
use values::with_parameter;
use textures::{DdsInfo, NoFormat, DefaultTexel, EmptySlot, NotOneValue, MaterialTextures, layer_slot_averages, layer_slot_source, material_textures, uniform_cube_texel, uniform_texel, volume_atlas};

/// The directory of the graph files and of the index, from the export root.
pub const GRAPH_DIR: &str = "Data/ShaderGraphs";
/// The index of the graph files, in [`GRAPH_DIR`].
pub const INDEX_FILE: &str = "index.json";
/// The field of a submaterial record that connects the material to its graph.
pub const SIDECAR_FIELD: &str = "shader_graph";
/// The report of an export, in its package directory.
pub const REPORT_FILE: &str = "shader_graphs.json";

/// What each pixel input of one compiled pixel shader is: leaf name to the
/// source. The export reads it from the vertex shaders of the family
/// (`starbreaker_shadergraph::vertex`). An input that is not in it has no
/// binding, and a material whose graph reads that input has no graph.
pub type MeshBinding = BTreeMap<String, MeshSource>;

/// What the binding of each pixel input assumes of the material: the
/// uniforms whose probe value it holds for
/// (`starbreaker_shadergraph::vertex::assumed`, WOR-975).
pub type MeshAssumed = BTreeMap<String, Vec<Assumption>>;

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
/// target (or its alpha for SRC1_ALPHA), then the discard condition. A lit
/// rule with hair roles has the values of its [`HairCut::roots`] in place of
/// the lit cut's.
struct Translated {
    graph: Graph,
    roots: Vec<NodeId>,
    /// The cut of a lit forward pass.
    lit: Option<LitCut>,
    /// The two-lobe hair cut of a lit forward pass (the hair prototype).
    hair: Option<HairCut>,
}

/// The variant of one material, and what it was made from.
pub struct MaterialVariant {
    pub variant: Variant,
    /// SHA-256 of one SPIR-V module, or the ordered pair identity in hex.
    pub spirv_hash: String,
    pub family: String,
}

/// An engine texture in the export.
#[derive(Clone)]
struct EngineTexture {
    path: String,
    encoding: Encoding,
    channels: [Channel; 4],
    /// Width and height of the texture (of one slice for a volume).
    size: [u32; 2],
    /// Depth of a volume texture.
    depth: Option<u32>,
    /// The image is the six faces of a cube map, each `size` pixels.
    cube: bool,
    /// The image is the pictures of a texture array, each `size` pixels.
    grid: Option<PictureGrid>,
}

/// The output files of an export, shared by the worker threads.
type Files<'a, 'b> = Mutex<&'a mut OutputFiles<'b>>;

/// The part of the state of one export that the worker threads share.
struct Shared {
    /// The shader cache. An export opens it at the first material that is
    /// not in the index.
    source: OnceLock<Result<select::ShaderSource, String>>,
    tables: Vec<Table>,
    /// The export root on disk, if the export writes to one: graph files of
    /// earlier exports are there.
    root: Option<PathBuf>,
    formats: Mutex<HashMap<String, Result<DdsInfo, NoFormat>>>,
    engine: Mutex<HashMap<String, Result<EngineTexture, String>>>,
    /// The engine's default texture of an empty slot, by file, as a constant.
    defaults: Mutex<HashMap<String, Result<DefaultTexel, NotOneValue>>>,
    /// The names of the files of each directory of the export root that was
    /// looked in. One read of a directory is faster than a check of each of
    /// its files.
    on_disk: Mutex<HashMap<PathBuf, Arc<HashSet<std::ffi::OsString>>>>,
}

/// What the work on one material that is not in the index starts from.
struct Prepared {
    table: usize,
    selected: Selected,
    pixel: Pixel,
    alpha: Option<Pixel>,
    translated: Arc<Result<Translated, String>>,
    /// The loop counts of the material that the translation has as numbers.
    loop_counts: LoopCounts,
}

/// The value of each parameter in `loop_counts` of the table.
type LoopCounts = BTreeMap<String, u32>;

/// A graph file that one material's work wrote, with its variant key.
type NewGraph = (String, GraphStats);

/// The shader graph state of one export.
pub struct ShaderGraphs {
    shared: Shared,
    /// For each binding table: the part of the index key that is the same
    /// for all its materials (versions, table, shader cache files).
    contexts: Vec<String>,
    /// The binding of each compiled pixel shader, by its binding table, SPIR-V
    /// hash, generation flags and vertex entry. The table index covers the
    /// family, domain entry, vertex instance rules and pixel sources: tables
    /// stay fixed for the lifetime of these in-memory caches. One pixel shader can have
    /// more than one vertex shader: a flag that only the vertex shader uses
    /// is not in the key of the pixel shader. The third part: the inputs that
    /// a geometry shader makes for each triangle (`Pixel::per_triangle`); the
    /// fourth: those that a vertex shader reads from a texture
    /// (`Pixel::vertex_textures`).
    #[allow(clippy::type_complexity)]
    mesh: HashMap<
        (usize, String, u64, Option<String>),
        Result<(Arc<MeshBinding>, Arc<MeshAssumed>, Arc<BTreeSet<String>>, Arc<BTreeMap<String, Vec<String>>>), String>,
    >,
    /// Each compiled shader translated, by its binding table (including lit
    /// rules and alpha input namespace), the hash of its SPIR-V, the blend
    /// of its pass (the blend decides which targets are roots) and, for a lit
    /// pass, its pixel inputs (the role rules name mesh attributes): the
    /// actual pixel bindings of both modules (for the mesh role signatures).
    /// Last, the loop counts of the material.
    translated: HashMap<(usize, String, Option<Blend>, Option<String>, LoopCounts), Arc<Result<Translated, String>>>,
    index: Index,
    report: Report,
    /// The number of worker threads (the export's `threads`: 0 for all
    /// cores, 1 for none), and the threads, made at the first material that
    /// is not in the index.
    threads: usize,
    pool: OnceLock<Option<rayon::ThreadPool>>,
    /// The time that the shader graphs took in this export.
    elapsed: std::time::Duration,
    /// The part of it for the shader cache open.
    open_elapsed: std::time::Duration,
    /// The part of it for the read of the vertex shaders.
    vertex_elapsed: std::time::Duration,
    /// The part of it for the graphs of the materials on the worker threads.
    graphs_elapsed: std::time::Duration,
}

/// The stack of each worker thread of the material work (specialize, tidy,
/// check). That work ran on the main thread (8 MiB) before; the rayon default
/// (2 MiB) is too small for it.
const WORKER_STACK: usize = 64 << 20;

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
/// An HLSL semantic has no case: the `Eye` pass `EyePS` writes `SV_Target0`.
fn target(t: &starbreaker_shadergraph::Translation, target: usize) -> Result<&[NodeId], String> {
    let name = format!("SV_TARGET{target}");
    t.outputs
        .iter()
        .find(|(output, _)| output.rsplit('.').next().is_some_and(|n| n.eq_ignore_ascii_case(&name)))
        .map(|(_, scalars)| scalars.as_slice())
        .filter(|scalars| scalars.len() == 4)
        .ok_or_else(|| format!("the shader does not write four values to {name}"))
}

/// Opacity roots for a lit pass. SRC1_ALPHA uses the second alpha even
/// when the first alpha is a valid float containing depth metadata.
fn forward_opacity(t: &starbreaker_shadergraph::Translation, blend: Blend) -> Result<Vec<NodeId>, String> {
    match blend {
        Blend::DualSource => Ok(target(t, 1)?[..3].to_vec()),
        Blend::Source1Alpha => Ok(vec![target(t, 1)?[3]]),
        _ => Ok(vec![target(t, 0)?[3]]),
    }
}

/// Forward output roots before material binding, followed by the discard.
fn forward_roots(t: &mut starbreaker_shadergraph::Translation, blend: Blend) -> Result<Vec<NodeId>, String> {
    let targets = if matches!(blend, Blend::DualSource | Blend::Source1Alpha) { 2 } else { 1 };
    let mut roots = Vec::new();
    // A shader that always discards writes no target: the game draws nothing.
    if t.graph.const_bits(t.discard) == Some(1) {
        let zero = t.graph.float(0.0);
        roots.extend(std::iter::repeat_n(zero, 4 * targets));
    } else if blend == Blend::Source1Alpha {
        let zero = t.graph.float(0.0);
        roots.extend(&target(t, 0)?[..3]);
        // These channels never enter this blend equation. Keep their root
        // slots, but do not bind depth metadata or undefined second RGB.
        roots.extend([zero; 4]);
        roots.push(target(t, 1)?[3]);
    } else {
        for n in 0..targets {
            roots.extend(target(t, n)?);
        }
    }
    roots.push(t.discard);
    Ok(roots)
}

/// Translate a compiled pixel shader. `blend`: the blend of a forward pass,
/// `None` for a G-buffer shader. `lit`: the rule of a forward pass with
/// lighting, and the pixel inputs of the shader (its role rules name mesh
/// attributes). Its colour is cut at the lighting before the values of a
/// material are known: the shadow code of the sun reads view data that
/// `specialize` does not take. `counts`: the loop counts of the material.
fn translate_spirv(
    spirv: &[u8],
    blend: Option<Blend>,
    lit: Option<(&LitRule, &MeshBinding)>,
    counts: &LoopCounts,
) -> Result<Translated, String> {
    on_translator_stack(|| {
        // The lit cut is made only for a forward pass. A lit material with no
        // blend is refused: the G-buffer path would drop its light.
        if lit.is_some() && blend.is_none() {
            return Err("a lit material without a forward blend has no lit cut".into());
        }
        let module = Module::parse(spirv).map_err(|e| e.to_string())?;
        if let (Some((rule, mesh)), Some(blend)) = (lit, blend) {
            let light = LightRule { sources: rule.light.clone() };
            let mut t = translate_pixel_with_counts(&module, Some(&light), counts).map_err(|e| e.to_string())?;
            let first = target(&t, 0)?.to_vec();
            let colour = [first[0], first[1], first[2]];
            // The cut picks the roles by what the lighting reads, and leaves
            // the light out: both could hide a loop that is not proven.
            if let Some(refused) = unproven::refusal(&t.graph, &cut::cone(&t.graph, &t.witness, &colour)) {
                return Err(refused.to_string());
            }
            let opacity = forward_opacity(&t, blend)?;
            let mask = cut::lit_mask(&t.graph, &light);
            // An opacity that the blend does not use is not drawn (`drawn`).
            let asked: &[NodeId] = if drawn::blends_by_opacity(blend) { &opacity } else { &[] };
            if asked.iter().chain([&t.discard]).any(|&n| mask[n as usize]) {
                return Err("the opacity or the discard of a lit forward pass reads light".into());
            }
            let witness = std::mem::take(&mut t.witness);
            let (mut roots, lit, hair) = match &rule.roles.hair {
                Some(roles) => {
                    let cut = hair_cut(&mut t.graph, &light, &witness, mesh, roles, colour)?;
                    (cut.roots(), None, Some(cut))
                }
                None => {
                    let cut = lit::cut(&mut t.graph, &light, &witness, mesh, &rule.roles, colour)
                        .map_err(|e| format!("the lit colour does not fit the rules of the table: {e}"))?;
                    (cut.roots(), Some(cut), None)
                }
            };
            roots.extend(opacity);
            roots.push(t.discard);
            return Ok(Translated { graph: t.graph, roots, lit, hair });
        }
        let mut t = translate_pixel_with_counts(&module, None, counts).map_err(|e| e.to_string())?;
        let mut roots = Vec::new();
        if let Some(blend) = blend {
            let roots = forward_roots(&mut t, blend)?;
            return Ok(Translated { graph: t.graph, roots, lit: None, hair: None });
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
        Ok(Translated { graph: t.graph, roots, lit: None, hair: None })
    })
}

/// Seeds of the emission test of [`screen_emission`].
const EMISSION_TRIALS: u64 = 16;

/// A blank screen can retain its G-buffer surface when the material has
/// no emissive image and the selected pass omits the image branch. A screen
/// that can sample an image still needs a supported value that lights it.
///
/// `Ok(Some(reason))`: that value is missing, and the image is the render
/// target of each object. A target that no UI draws into has all channels 0
/// (WOR-1416), and 0 times any glow is 0: the graph is right for that object,
/// and an object with a UI has missing data ([`missing_data::UI_SIDECAR_FIELD`]).
fn screen_emission(table: &Table, variant: &Variant, sub: &SubMaterial, flags: &[String]) -> Result<Option<String>, String> {
    let Some(rule) = &table.screen_emission else { return Ok(None) };
    let emission = Targets::from_roots(&variant.roots).map_err(|e| e.to_string())?.emission;
    let slot = &table.material_textures[&rule.texture].slot;
    let image = sub.texture_slots.iter().find(|t| t.slot.eq_ignore_ascii_case(slot) && !t.path.trim().is_empty());
    let image_branch = flags.iter().any(|flag| flag.eq_ignore_ascii_case(&rule.generation_flag));
    let zero = emission.is_none_or(|roots| roots.iter().all(|&root| {
        variant.graph.const_bits(root).is_some_and(|bits| f32::from_bits(bits) == 0.0)
    }));
    if (image.is_none() && !image_branch && zero) || emission.is_some_and(|e| variant.emits(&e, EMISSION_TRIALS)) {
        return Ok(None);
    }
    let reason = format!("no emission with the values of the material: {}", rule.missing_glow);
    if image.is_some_and(|t| t.path.eq_ignore_ascii_case(textures::RENDER_TO_TEXTURE)) {
        return Ok(Some(reason));
    }
    Err(reason)
}

fn png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    crate::pipeline::encode_png_rgba(width, height, rgba).ok_or_else(|| "the image has the wrong size".to_owned())
}

/// The shader family that the game draws only as a projector. Its shader's
/// `technique General` pairs `ProjectedDecalVS` with `ProjectedDecalPS` on a
/// decal proxy box, and the shader cache has no other pass but its debug
/// pass: the game draws no Decal material on a mesh. The exporter composes the projector records of
/// the family (`blend_assembly/projected_decal_material.rs`; the owner's rule on WOR-1078, the
/// route chosen on WOR-1119).
pub(crate) const PROJECTOR_FAMILY: &str = "Decal";

/// The refusal of a material whose family has no binding table. A material of
/// the [`PROJECTOR_FAMILY`] on a mesh has no compiled shader of a mesh pass,
/// and a family of which the shader cache has no shader at all
/// (`in_cache: false`; WOR-1133: `Shield_FromConcept2`, `Shield_UVWVolume`)
/// is not in the game data, so each gets the shared missing-data graph
/// (cause `shader_variant`); any other such family stays a refusal.
fn no_table_reason(family: &str, in_cache: bool) -> String {
    if family == PROJECTOR_FAMILY {
        return format!(
            "{}mesh pass of {family}{} (the family draws only as a projector: technique General has only ProjectedDecalPS)",
            select::NO_ENTRY,
            select::FOR_THE_FLAGS
        );
    }
    if !in_cache {
        return format!(
            "{}shader of the family {family}{} (the cache has no shader of the family for any flags)",
            select::NO_ENTRY,
            select::FOR_THE_FLAGS
        );
    }
    format!("no binding table for the family {family}")
}

pub(crate) fn graph_path(variant_key: &str) -> String {
    format!("{GRAPH_DIR}/{variant_key}.json")
}

impl Shared {
    /// The shader cache, opened at the first call.
    fn source(&self, p4k: &MappedP4k) -> Result<&select::ShaderSource, String> {
        self.source.get_or_init(|| select::ShaderSource::open(p4k)).as_ref().map_err(String::clone)
    }

    /// The shader cache, if it is open.
    fn opened(&self) -> Result<&select::ShaderSource, String> {
        self.source.get().ok_or("the shader cache is not open")?.as_ref().map_err(String::clone)
    }

    /// The binding table of `sub` ([`table_of`]).
    fn table(&self, sub: &SubMaterial) -> Result<usize, String> {
        table_of(&self.tables, &sub.shader, &sub.string_gen_mask).ok_or_else(|| no_table_reason(&sub.shader, true))
    }

    /// As [`Shared::table`], and a family with no table that the shader cache
    /// does not have either gets that reason ([`no_table_reason`]). Opens the
    /// cache only for a family with no table.
    fn table_in_cache(&self, p4k: &MappedP4k, sub: &SubMaterial) -> Result<usize, String> {
        self.table(sub).map_err(|reason| match self.source(p4k) {
            Ok(source) if !source.has_family(&sub.shader) => no_table_reason(&sub.shader, false),
            _ => reason,
        })
    }

    /// The generation flags of `sub` as the engine has them: those of the
    /// material file with the texture rules of the family
    /// ([`select::engine_flags`]). The slot of a texture is that of the
    /// binding table (not an attached image).
    fn flags(&self, source: &select::ShaderSource, table: usize, sub: &SubMaterial) -> Vec<String> {
        self.flags_with_glass_gate(source, table, sub).0
    }

    fn flags_with_glass_gate(
        &self,
        source: &select::ShaderSource,
        table: usize,
        sub: &SubMaterial,
    ) -> (Vec<String>, bool) {
        let table = &self.tables[table];
        let slot = |name: &str| table.material_textures.get(name).filter(|t| !t.attached).map(|t| t.slot.clone());
        let has = |slot: &str| sub.texture_slots.iter().any(|t| t.slot.eq_ignore_ascii_case(slot) && !t.path.trim().is_empty());
        let raw = sub.decoded_string_gen_mask().tokens;
        let emissive = |name: &String| glass_video::names_flag(name, glass_video::EMISSIVE);
        // The DecalOverlay dependency can set the flag even when the regular
        // texture rules do not resolve its source declaration.
        let empty = table.family == glass_video::FAMILY
            && !raw.iter().any(emissive)
            && glass_video::empty_emissive_slot(table, &has);
        let (flags, input) = source.engine_flags_with_input(&table.family, raw, slot, has);
        let gate_off = empty && !input.iter().any(emissive) && !flags.iter().any(emissive);
        (flags, gate_off)
    }

    /// The refusal `reason` of `sub` with why its family's shader source
    /// does not walk ([`with_source_reason`]), with the flags of its defaults.
    fn with_source_reason(&self, reason: String, source: &select::ShaderSource, table: usize, sub: &SubMaterial) -> String {
        let flags = self.flags(source, table, sub).into_iter().collect();
        with_source_reason(reason, source.source_error(&sub.shader, &flags))
    }

    /// The values of `sub` with its flags as the engine has them.
    fn values(&self, source: &select::ShaderSource, table: usize, sub: &SubMaterial, has_palette: bool) -> MaterialValues {
        let flags = self.flags(source, table, sub).into_iter().collect();
        let mut values = values::material_values_with_flags(sub, &flags, source, has_palette);
        values::fill_missing_layer_files(&mut values, sub, &self.tables[table]);
        values.cover = sub.cover.is_some() && self.tables[table].cover.as_ref().is_some_and(|rule| flags.contains(&rule.flag));
        values
    }

    /// The value of each loop count of the table for `sub`. One without a
    /// value is not there: the translation refuses the loop and names it.
    fn loop_counts(&self, source: &select::ShaderSource, table: usize, sub: &SubMaterial) -> LoopCounts {
        let t = &self.tables[table];
        if t.loop_counts.is_empty() {
            return LoopCounts::new();
        }
        let values = self.values(source, table, sub, false);
        let binding = TableBinding::new(t, &values);
        t.loop_counts.keys().filter_map(|leaf| Some((leaf.clone(), binding.value(Kind::I, leaf)?))).collect()
    }

    /// True if the game blends the G-buffer pass `compiled` of `sub` onto the
    /// surface below. The blend comes from a runtime flag of the object, or
    /// from a generation flag of the material (`decal_flag`).
    fn decal_blend(&self, source: &select::ShaderSource, table: usize, sub: &SubMaterial, compiled: &select::Compiled) -> bool {
        let t = &self.tables[table];
        t.alpha_blend_flag.as_deref().is_some_and(|flag| source.has_runtime_flag(compiled, flag))
            || t.decal_flag.as_ref().is_some_and(|flag| self.flags(source, table, sub).contains(flag))
    }

    /// The variant of `sub`, and the binding of its pixel inputs
    /// ([`Shared::material_mesh`]).
    fn specialized(
        &self,
        source: &select::ShaderSource,
        table: usize,
        sub: &SubMaterial,
        prepared: &Prepared,
        has_palette: bool,
        constant_textures: BTreeMap<String, [f32; 4]>,
        texture_sizes: BTreeMap<String, (u32, u32)>,
        texture_averages: BTreeMap<String, Option<f32>>,
    ) -> Result<(Variant, MeshBinding), String> {
        let runtime_loop =
            |e: String| missing_data::runtime_loop(&e, &self.tables[table].runtime_values).unwrap_or(e);
        let translated = prepared.translated.as_ref().as_ref().map_err(|e| runtime_loop(e.clone()))?;
        let mut values = self.values(source, table, sub, has_palette);
        values.constant_textures = constant_textures;
        values.texture_sizes = texture_sizes;
        values.texture_averages = texture_averages;
        let (mut mesh, mut failures) = self.material_mesh(source, table, &prepared.pixel, &values);
        if let Some(alpha) = &prepared.alpha {
            let (extra_mesh, extra_failures) = self.material_mesh(source, table, alpha, &values);
            mesh.extend(extra_mesh.into_iter().map(|(k, v)| (passes::alpha_leaf(&self.tables[table].stage_input_prefix, &k), v)));
            failures.extend(extra_failures.into_iter().map(|(k, v)| (passes::alpha_leaf(&self.tables[table].stage_input_prefix, &k), v)));
        }
        values.mesh = mesh;
        let binding = TableBinding::new(&self.tables[table], &values);
        // An input that only a channel reads that is not drawn does not refuse.
        let pass = match prepared.selected.blend {
            Some(blend) => drawn::Pass::Forward(blend),
            None if self.decal_blend(source, table, sub, &prepared.selected.colour) => {
                drawn::Pass::Decal { relief: relief_decal::is_relief_multiply(sub) }
            }
            None => drawn::Pass::GBuffer,
        };
        let drawn = drawn::Drawn::new(translated, pass, &binding)?;
        // A value of each triangle that the graph still reads (WOR-1122).
        let prefix = &self.tables[table].stage_input_prefix;
        let mut triangle: BTreeSet<String> = prepared.pixel.per_triangle.as_ref().clone();
        if let Some(alpha) = &prepared.alpha {
            triangle.extend(alpha.per_triangle.iter().map(|leaf| passes::alpha_leaf(prefix, leaf)));
        }
        if let Some(leaf) = per_triangle::reads(&translated.graph, &drawn.roots, &binding, &triangle) {
            return Err(per_triangle::reason(&leaf));
        }
        // A value that a vertex shader reads from a texture that the engine
        // binds at run time, which the graph still reads (WOR-1335).
        let alpha_textures = prepared.alpha.as_ref().map(|alpha| alpha.vertex_textures.as_ref());
        if let Some(reason) = per_triangle::vertex_texture_refusal(
            &translated.graph,
            &drawn.roots,
            &binding,
            &prepared.pixel.vertex_textures,
            alpha_textures,
            prefix,
        ) {
            return Err(reason);
        }
        // A value that the engine sets at run time (`Table::runtime_values`).
        let runtime = &self.tables[table].runtime_values;
        let runtime_leaves: BTreeSet<String> = runtime.keys().cloned().collect();
        if let Some(leaf) = per_triangle::reads(&translated.graph, &drawn.roots, &binding, &runtime_leaves) {
            return Err(format!("{}{leaf} ({})", missing_data::RUNTIME_VALUE, runtime[&leaf]));
        }
        let variant = drawn.variant(&translated.graph, &binding).map_err(|e| runtime_loop(e.to_string()))?;
        // The exporter writes the mesh steps only for a material that the
        // table's rule names (`Table::mesh_steps`): any other graph that
        // reads them would read nothing.
        let steps_written = self.tables[table].mesh_steps.as_ref().is_some_and(|rule| rule.applies(&sub.string_gen_mask));
        if !steps_written {
            let reads_step = variant.graph.live(&variant.roots).into_iter().any(|n| match &variant.graph.node(n).op {
                Op::Leaf(leaf) => starbreaker_shadergraph::bind::parse_mesh_leaf(leaf).is_some_and(|(a, _)| a.is_step()),
                _ => false,
            });
            if reads_step {
                return Err("not supported: a screen derivative of the mesh in a variant that the table's mesh_steps rule does not name (the exporter writes no mesh steps for it)".to_owned());
            }
        }
        // The same for the unpacked vertex colour (`Table::packed_color`).
        if !self.tables[table].packed_color.as_ref().is_some_and(|rule| sub.packs_vertex_color(rule)) {
            let is_unpacked = |leaf: &str| {
                matches!(values.mesh.get(leaf), Some(MeshSource::Attribute { attribute, .. }) if attribute.is_unpacked_color())
            };
            if variant.graph.live(&variant.roots).into_iter().any(|n| matches!(&variant.graph.node(n).op, Op::Leaf(leaf) if is_unpacked(leaf))) {
                return Err("not supported: a packed vertex colour in a material that the table's packed_color rule does not name (the exporter writes no unpacked colour for it)".to_owned());
            }
        }
        // The material makes the pixel derivatives from the UV metric, which the exporter writes
        // only for a family with `Table::pixel_derivatives`.
        if self.tables[table].pixel_derivatives.is_none() {
            let reads_pixel = variant.graph.live(&variant.roots).into_iter().any(|n| match &variant.graph.node(n).op {
                Op::Leaf(leaf) => starbreaker_shadergraph::bind::parse_mesh_leaf(leaf).is_some_and(|(a, _)| a.is_pixel()),
                _ => false,
            });
            if reads_pixel {
                return Err("not supported: a pixel derivative of the UV set in a family whose table has no pixel_derivatives rule (the exporter writes no UV metric for it)".to_owned());
            }
        }
        // The material has no graph only if its graph still reads an input
        // with no binding.
        if !failures.is_empty() || !triangle.is_empty() {
            for n in variant.graph.live(&variant.roots) {
                if let Op::Leaf(leaf) = &variant.graph.node(n).op {
                    if let Some(why) = failures.get(leaf) {
                        return Err(why.clone());
                    }
                    if triangle.contains(leaf) {
                        return Err(per_triangle::reason(leaf));
                    }
                }
            }
        }
        Ok((variant, values.mesh))
    }

    /// The binding of the pixel inputs for the material `values` (WOR-975):
    /// that of the pixel shader (`pixel.mesh`), except for an input whose
    /// name assumes a uniform value that the material does not have
    /// ([`TableBinding::assumption_failures`]). The vertex shaders are probed
    /// again with the material's own values, and such an input gets what they
    /// give it then. An input that has no binding then is not in the binding,
    /// and is in the second map with the reason.
    fn material_mesh(
        &self,
        source: &select::ShaderSource,
        table: usize,
        pixel: &Pixel,
        values: &MaterialValues,
    ) -> (MeshBinding, BTreeMap<String, String>) {
        let mut mesh = pixel.mesh.as_ref().clone();
        let t = &self.tables[table];
        let binding = TableBinding::new(t, values);
        let mut failures = binding.assumption_failures(&pixel.assumed);
        if failures.is_empty() {
            return (mesh, failures);
        }
        let uniform = |kind: Kind, leaf: &str| binding.vertex_value(kind, leaf);
        // A texture matrix cell that the material moves with time stays a
        // symbol of the affine UV proof (WOR-1111).
        // So does the size of the object, if the table has a rule for it.
        let moving = |leaf: &str| binding.moving(leaf).is_some() || (leaf == OBJECT_SIZE && t.is_object_value(leaf));
        let (entry, domain) = (pixel.vertex_entry.as_deref(), t.domain_entry.as_deref());
        let again = source.pixel_inputs_with(&t.family, entry, domain, &t.vertex_instance, select::MeshRule::of(t), &pixel.compiled, &uniform, &moving, &|leaf| t.object_word_bits(leaf));
        let (inputs, sources) = match again {
            Ok(inputs) => {
                let sources = t.pixel_sources(&inputs);
                (inputs, sources)
            }
            Err(e) => {
                for (leaf, why) in failures.iter_mut() {
                    for key in [leaf.clone(), format!("{leaf}*mesh"), format!("{leaf}*uniforms")] {
                        mesh.remove(&key);
                    }
                    *why = format!("{why}, and with the material's values: {e}");
                }
                return (mesh, failures);
            }
        };
        failures.retain(|leaf, why| {
            // An input is one leaf, or two for a mesh value times uniforms
            // (`Table::mesh_sources`).
            let keys = [leaf.clone(), format!("{leaf}*mesh"), format!("{leaf}*uniforms")];
            let unavailable = pixel.assumed.get(leaf).is_some_and(|assumptions| assumptions.iter().any(|a| {
                t.material_attributes.contains_key(&a.leaf) && binding.value(a.kind, &a.leaf).is_none() && !moving(&a.leaf)
            }));
            let mut found = false;
            for key in &keys {
                mesh.remove(key);
                if !unavailable && let Some(s) = sources.get(key) {
                    mesh.insert(key.clone(), s.clone());
                    found = true;
                }
            }
            if !found && !unavailable {
                let now = inputs.get(leaf).map_or("nothing".to_owned(), |c| format!("{c:?}"));
                *why = format!("{why}, and with the material's values it is {now}, which has no binding");
            }
            !found
        });
        (mesh, failures)
    }

    /// The refusal `reason` with why the layer has no value, if it is a
    /// value of a layer with no value (`input without a value: <leaf>`).
    fn with_layer_reason(
        &self,
        reason: String,
        p4k: &MappedP4k,
        source: &select::ShaderSource,
        table: usize,
        sub: &SubMaterial,
        record: &serde_json::Value,
    ) -> String {
        let Some((_, leaf)) = reason.split_once("input without a value: ") else { return reason };
        // A reason after the leaf (`Binding::no_value_reason`) already says
        // why; a leaf name has no ": ".
        if leaf.contains(": ") {
            return reason;
        }
        let values = self.values(source, table, sub, true);
        let Some(layer) = TableBinding::new(&self.tables[table], &values).leaf_layer(leaf.trim()) else { return reason };
        let in_game_data = |path: &str| p4k.entry_case_insensitive(&datacore_path_to_p4k(path)).is_some();
        // The parameters that the word reads and that the layer's shader
        // (with its defaults) does not have.
        let word = leaf.trim().rsplit('.').next().unwrap_or_default();
        let sources = values.layers.get(&layer).map(|l| &l.sources);
        let no_param: BTreeSet<String> = self.tables[table]
            .layer_words
            .get(word)
            .into_iter()
            .flatten()
            .flat_map(|f| f.sources())
            .filter_map(|name| name.strip_prefix("param."))
            .filter(|name| sources.is_some_and(|s| !s.contains_key(&format!("param.{name}"))))
            .map(str::to_owned)
            .collect();
        let no_param: Vec<String> = no_param.into_iter().collect();
        // A texture of the layer material whose header average the word reads
        // (`texture_average.<slot>`) and which the game data does not have.
        let no_file = self.tables[table]
            .layer_words
            .get(word)
            .into_iter()
            .flatten()
            .flat_map(|f| &f.factors)
            .filter_map(|name| name.strip_prefix("texture_average."))
            .filter_map(|slot| layer_slot_source(record, &layer, slot))
            .find(|path| matches!(self.format(p4k, path), Err(NoFormat::NotInGameData)));
        let why = values::layer_reason(sub, &layer, &in_game_data, &no_param, no_file);
        format!("{reason} ({why})")
    }

    /// True if the file is there: written by this export, or by an earlier
    /// one to the same root.
    fn exists(&self, files: &Files, path: &str) -> bool {
        if files.lock().unwrap().contains_key(path) {
            return true;
        }
        let Some(root) = &self.root else { return false };
        let Some((parent, name)) = path.rsplit_once('/') else { return false };
        if starbreaker_common::export_path::validate(path).is_err() {
            return false;
        }
        let dir = root.join(parent);
        let known = self.on_disk.lock().unwrap().get(&dir).cloned();
        let names = if let Some(names) = known {
            names
        } else {
            let Ok(directory) = starbreaker_common::export_path::directory(root, parent, false) else {
                return false;
            };
            let names: HashSet<_> = std::fs::read_dir(directory)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
                .map(|entry| entry.file_name())
                .collect();
            let names = Arc::new(names);
            self.on_disk.lock().unwrap().insert(dir, names.clone());
            names
        };
        names.contains(std::ffi::OsStr::new(name))
    }

    /// The format of the source file of a material texture, or why it has
    /// none: the game data does not have the file, or its header is not one
    /// of a texture.
    fn format(&self, p4k: &MappedP4k, source: &str) -> Result<DdsInfo, NoFormat> {
        if let Some(known) = self.formats.lock().unwrap().get(source) {
            return known.clone();
        }
        let read = || {
            let entry = p4k
                .entry_case_insensitive(&texture_p4k_path(source))
                .ok_or(NoFormat::NotInGameData)?;
            let bytes = p4k.read(entry).map_err(|e| NoFormat::Refused(format!("{source}: {e}")))?;
            let header = DdsFile::headers_only(&bytes).map_err(|e| NoFormat::Refused(format!("{source}: {e}")))?;
            Ok(DdsInfo::of(&header))
        };
        let info = read();
        self.formats.lock().unwrap().insert(source.to_owned(), info.clone());
        info
    }

    /// The engine's default texture `file` (from the root of the game data)
    /// as one constant ([`uniform_texel`]), or why it is not one.
    fn default_texel(&self, p4k: &MappedP4k, file: &str) -> Result<DefaultTexel, NotOneValue> {
        if let Some(known) = self.defaults.lock().unwrap().get(file) {
            return known.clone();
        }
        let read = || -> Result<DefaultTexel, NotOneValue> {
            let refused = |e: String| NotOneValue::Refused(format!("{file}: {e}"));
            let p4k_path = file.replace('/', "\\");
            let entry = p4k
                .entry_case_insensitive(&p4k_path)
                .ok_or_else(|| refused("the file is not in the game data".to_owned()))?;
            let bytes = p4k.read(entry).map_err(|e| refused(e.to_string()))?;
            let dds = DdsFile::from_split(&bytes, &P4kSiblingReader { p4k, base_path: p4k_path.clone() })
                .map_err(|e| refused(e.to_string()))?;
            if dds.is_cubemap() {
                let channels = uniform_cube_texel(&dds).map_err(|e| refused(e.to_string()))?.ok_or(NotOneValue::CubeMap)?;
                return Ok(DefaultTexel { file: file.to_owned(), channels, size: dds.dimensions(0) });
            }
            let pf = &dds.header.pixel_format;
            let uncompressed = { pf.four_cc } == [0; 4] && dds.dxt10_header.is_none();
            // The channels that the format has; a channel with no mask in an
            // uncompressed image has no defined read.
            let (channels, signed) = if uncompressed {
                let masks = [{ pf.r_bit_mask }, { pf.g_bit_mask }, { pf.b_bit_mask }];
                if masks.contains(&0) {
                    return Err(refused("an uncompressed format with no red, green and blue masks".to_owned()));
                }
                (4, false)
            } else {
                match resolve_format(pf, dds.dxt10_header.as_ref()).map_err(|e| refused(e.to_string()))? {
                    DxgiFormat::BC4Unorm => (1, false),
                    DxgiFormat::BC4Snorm => (1, true),
                    DxgiFormat::BC5Unorm => (2, false),
                    DxgiFormat::BC5Snorm => (2, true),
                    DxgiFormat::BC1Unorm | DxgiFormat::BC1UnormSrgb | DxgiFormat::BC3Unorm
                    | DxgiFormat::BC3UnormSrgb | DxgiFormat::BC7Unorm | DxgiFormat::BC7UnormSrgb => (4, false),
                    other => return Err(NotOneValue::Image(format!("the format {other:?} has no constant read"))),
                }
            };
            let rgba = dds.decode_rgba(0).map_err(|e| refused(e.to_string()))?;
            let channels = uniform_texel(&rgba, channels, dds.is_srgb(), signed).map_err(NotOneValue::Image)?;
            Ok(DefaultTexel { file: file.to_owned(), channels, size: dds.dimensions(0) })
        };
        let texel = read();
        self.defaults.lock().unwrap().insert(file.to_owned(), texel.clone());
        texel
    }

    /// What the engine binds to the empty slot of each texture of `sub`, by
    /// shader texture name: the default texture of the `TexUsage` that the
    /// texture's declaration states ([`declaration_default`]; for an entry of
    /// `sub` whose file is empty or does not load, [`failed_load_default`]),
    /// with the material's flags: its one value, or
    /// its image when it is not one value, or when the add-on edits the slot
    /// after import (`SubMaterial::editable`). With no shader cache, no
    /// texture has an engine slot.
    fn empty_slots<'a>(
        &'a self,
        p4k: &'a MappedP4k,
        source: Option<&select::ShaderSource>,
        table: usize,
        sub: &SubMaterial,
    ) -> impl FnMut(&str) -> EmptySlot + 'a {
        let slots = source.map(|source| source.texture_slots(&self.tables[table].family, &self.flags(source, table, sub)));
        let kept = sub.editable.texture_slots.clone();
        let entries: Vec<String> = sub.authored_textures.iter().map(|t| t.slot.clone()).collect();
        move |name: &str| {
            let Some((slot, usage)) =
                slots.as_ref().and_then(|d| Some((d.slots.get(name)?, d.usages.get(name).map(String::as_str))))
            else {
                return EmptySlot::Unknown("the shader declares no engine slot for it".to_owned());
            };
            let has_entry = self.tables[table]
                .material_textures
                .get(name)
                .is_some_and(|rule| entries.iter().any(|e| e.eq_ignore_ascii_case(&rule.slot)));
            let default = if has_entry { failed_load_default(slot, usage) } else { declaration_default(usage) };
            match self.default_texel(p4k, default.file) {
                // A slot that the add-on edits after import keeps its read:
                // the default image is bound, so a pattern can replace it.
                Ok(_) if kept.iter().any(|k| k.eq_ignore_ascii_case(slot)) => EmptySlot::Image(default.file.to_owned()),
                Ok(texel) => EmptySlot::Default(texel),
                Err(NotOneValue::Image(_)) => EmptySlot::Image(default.file.to_owned()),
                Err(NotOneValue::CubeMap) => EmptySlot::Unknown(format!(
                    "the engine default {} of ${slot} is a cube map with more than one value, and the graph samples 2-D images",
                    default.file
                )),
                Err(NotOneValue::Refused(why)) => {
                    EmptySlot::Unknown(format!("the engine default of ${slot} does not read: {why}"))
                }
            }
        }
    }

    /// Export the engine texture at `path` (from the root of the game data).
    /// One thread exports it; the others wait for it.
    fn engine_texture(&self, files: &Files, p4k: &MappedP4k, path: &str) -> Result<EngineTexture, String> {
        let mut engine = self.engine.lock().unwrap();
        if let Some(known) = engine.get(path) {
            // Inventory calls can share this cache and use separate output maps.
            if known.as_ref().map_or(true, |texture| files.lock().unwrap().contains_key(&texture.path)) {
                return known.clone();
            }
        }
        let export = || -> Result<EngineTexture, String> {
            let p4k_path = path.replace('/', "\\");
            let missing = || format!("engine texture that is not in the game data: {path}");
            let entry = p4k.entry_case_insensitive(&p4k_path).ok_or_else(missing)?;
            let bytes = p4k.read(entry).map_err(|e| format!("{path}: {e}"))?;
            let header = DdsFile::headers_only(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let (encoding, channels) = DdsInfo::of(&header).read();
            if { header.header.depth } > 1 {
                let atlas = volume_atlas(&bytes).map_err(|e| format!("{path}: {e}"))?;
                let out = engine_output_path(path, true);
                let image = png(atlas.width * atlas.depth, atlas.height, atlas.rgba)?;
                let out = crate::decomposed::insert_binary_file(&mut files.lock().unwrap(), out, image);
                let size = [atlas.width, atlas.height];
                return Ok(EngineTexture { path: out, encoding, channels, size, depth: Some(atlas.depth), cube: false, grid: None });
            }
            let reader = P4kSiblingReader { p4k, base_path: p4k_path };
            let dds = DdsFile::from_split(&bytes, &reader).map_err(|e| format!("{path}: {e}"))?;
            if dds.array_size() > 1 {
                let (grid, rgba) = picture_grid(&dds).map_err(|e| format!("{path}: {e}"))?;
                let [width, height] = grid.picture;
                let image = png(width * grid.columns, height * grid.rows, rgba)?;
                let out = crate::decomposed::insert_binary_file(&mut files.lock().unwrap(), engine_output_path(path, true), image);
                return Ok(EngineTexture { path: out, encoding, channels, size: grid.picture, depth: None, cube: false, grid: Some(grid) });
            }
            let (width, height) = dds.dimensions(0);
            if let Some((face, rgb)) = dds.decode_bc6h_cube_faces(0).map_err(|e| format!("{path}: {e}"))? {
                let image = encode_cube(face, &rgb).ok_or_else(|| format!("{path}: its faces have no image"))?;
                let out = replace_extension(&engine_output_path(path, false), ".exr");
                let out = crate::decomposed::insert_binary_file(&mut files.lock().unwrap(), out, image);
                return Ok(EngineTexture { path: out, encoding: Encoding::Linear, channels, size: [face, face], depth: None, cube: true, grid: None });
            }
            let image = png(width, height, dds.decode_rgba(0).map_err(|e| format!("{path}: {e}"))?)?;
            let out = crate::decomposed::insert_binary_file(&mut files.lock().unwrap(), engine_output_path(path, false), image);
            Ok(EngineTexture { path: out, encoding, channels, size: [width, height], depth: None, cube: false, grid: None })
        };
        let result = export();
        engine.insert(path.to_owned(), result.clone());
        result
    }

    /// The result for one material: its `shader_graph` record, and the graph
    /// files that this call wrote. A material with parallax also gets the
    /// record of its graph without parallax ([`WITHOUT_PARALLAX`]): the same
    /// material with a parallax depth of 0. The add-on selects one of the
    /// two. The second graph is made only when the first one is (not at the
    /// same time): it must not write a graph file for a material that has
    /// no graph.
    fn material(
        &self,
        files: &Files,
        p4k: &MappedP4k,
        source: &select::ShaderSource,
        sub: &SubMaterial,
        record: &serde_json::Value,
        prepared: &Prepared,
    ) -> Result<(IndexEntry, Vec<NewGraph>), String> {
        // A pass that only marks the stencil buffer has no graph (`stencil`).
        if let Ok(translated) = prepared.translated.as_ref() {
            let family = &self.tables[prepared.table].family;
            let tags = || source.effect_script(family, &self.flags(source, prepared.table, sub));
            if let Some(reason) = stencil::stencil_only(translated, tags) {
                return Err(reason);
            }
        }
        let (mut graph, assumed, written) = self.graph_record(files, p4k, source, sub, record, prepared)?;
        let mut new: Vec<NewGraph> = written.into_iter().collect();
        let mut no_flat = None;
        if let Some(depth) = self.tables[prepared.table].parallax_scale.as_ref() {
            let flat = with_parameter(sub, depth, 0.0);
            match self.graph_record(files, p4k, source, &flat, record, prepared) {
                // The shader of this material does not read the depth, or the depth is 0.
                Ok((flat, _, _)) if flat == graph => {}
                Ok((flat, _, written)) => {
                    graph[WITHOUT_PARALLAX] = flat;
                    new.extend(written);
                }
                Err(reason) => no_flat = Some(reason),
            }
        }
        let mut missing_runtime = prepared.selected.colour.missing_runtime.clone();
        if let Some(alpha) = &prepared.selected.alpha {
            missing_runtime.extend(alpha.missing_runtime.iter().cloned());
            missing_runtime.sort();
            missing_runtime.dedup();
        }
        let reduced_generation_key = std::iter::once(&prepared.selected.colour)
            .chain(prepared.selected.alpha.as_ref())
            .find(|shader| shader.inactive_video_removed)
            .map(|shader| format!("removed %{}: selected {:#x}", glass_video::VIDEO, shader.key));
        Ok((IndexEntry::Graph { graph, assumed, no_flat, missing_runtime, reduced_generation_key }, new))
    }

    /// The `shader_graph` record of `sub` with no second graph. It writes
    /// the graph file if the export root does not have it, and then gives
    /// its variant key and its proof.
    fn graph_record(
        &self,
        files: &Files,
        p4k: &MappedP4k,
        source: &select::ShaderSource,
        sub: &SubMaterial,
        record: &serde_json::Value,
        prepared: &Prepared,
    ) -> Result<(serde_json::Value, Vec<String>, Option<NewGraph>), String> {
        let Prepared { table, selected, translated, loop_counts, .. } = prepared;
        let (table, blend) = (*table, selected.blend);
        let compiled = &selected.colour;
        let mut empty = self.empty_slots(p4k, Some(source), table, sub);
        let mut textures = material_textures(&self.tables[table], record, &mut |source| self.format(p4k, source), &mut empty);
        textures::missing_layer_files(&mut textures, &self.tables[table], sub, &mut |file| self.default_texel(p4k, file));
        // The record is for all objects that use the material file. An object with no palette has
        // no value for the palette inputs: `blend_assembly/scene_materials.rs` handles it.
        let (mut variant, mesh) = self.specialized(
            source,
            table,
            sub,
            prepared,
            true,
            textures.constants.clone(),
            textures.sizes.clone(),
            layer_slot_averages(Some(&self.tables[table]), record, &mut |source| self.format(p4k, source)),
        )
        .map_err(|e| with_size_reason(e, &textures))
        .map_err(|e| self.with_layer_reason(e, p4k, source, table, sub, record))?;
        // The textures with no file that the shader reads: the graph has the
        // assumed value of the binding table for each. The engine's default
        // texture of an empty slot is not an assumed value.
        let mut assumed: Vec<String> = textures
            .constants
            .keys()
            .filter(|image| variant.constant_textures.contains_key(*image) && !textures.defaults.contains_key(*image))
            .cloned()
            .collect();
        // The layers that the material does not have and that the graph reads:
        // the graph has the copy of the binding table for each.
        assumed.extend(missing_layers_read(&self.tables[table], &self.values(source, table, sub, true), &variant));
        // The cut of a lit forward pass: the translation made it.
        let made = translated.as_ref().as_ref().ok();
        let (cut, lobes) = (made.and_then(|t| t.lit.clone()), made.and_then(|t| t.hair.clone()));
        let flags = self.flags(source, table, sub);
        let decal_blend = self.decal_blend(source, table, sub, compiled);
        let table = &self.tables[table];
        // Part of the graph's key: a relief decal and another decal can have
        // the same variant, and only the relief decal's graph has this alpha.
        let mut relief_alpha = None;
        let (lighting_type, surface, forms) = match (blend, cut, lobes, &table.lit) {
            // The opt-in two-lobe hair prototype: the opacity root is the
            // alpha of the blend (target-one alpha for SRC1_ALPHA).
            (Some(blend), _, Some(cut), Some(_)) => {
                let surface = hair::surface(&mut variant.graph, &cut, blend, &variant.roots)?;
                (LightingType::HairLobes, surface, None)
            }
            (Some(blend), Some(cut), _, Some(rule)) => {
                let surface = lit::glass(&mut variant.graph, &cut, blend, &variant.roots, &rule.roles.behind)?;
                (LightingType::Glass, surface, None)
            }
            (Some(blend), _, _, _) => {
                let surface = unlit(&mut variant.graph, blend, &variant.roots).map_err(|e| e.to_string())?;
                (LightingType::Unlit, surface, None)
            }
            (None, _, _, _) => {
                let targets = Targets::from_roots(&variant.roots).map_err(|e| e.to_string())?;
                // A decal that the game blends onto the surface below writes no
                // lighting model: it is lit as the surface of lighting model 0.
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
                    mixed_lighting_type(&types)
                        .ok_or_else(|| format!("the lighting models {models:?} have more than one lighting type"))?
                };
                // The surface values before the G-buffer encode, where that is proven.
                let (surface, forms) = if decal_blend {
                    let (mut surface, forms) = blended(&mut variant.graph, &targets)?;
                    relief_alpha = relief_decal::own_opacity(sub, &targets);
                    surface.alpha = relief_alpha.or(surface.alpha);
                    (surface, forms)
                } else {
                    standard(&mut variant.graph, &targets).map_err(|e| e.to_string())?
                };
                let surface = if table.pictures.is_some() {
                    Surface { normal: surface.normal.map(|normal| object_to_world(&mut variant.graph, normal)), ..surface }
                } else {
                    surface
                };
                (lighting_type, surface, Some(forms))
            }
        };

        // The textures that the graph reads. A dither texture has no file:
        // its read becomes the `view` input `view_dither` (`plain_reads`).
        let mut read: BTreeSet<String> = BTreeSet::new();
        let mut by_direction: BTreeSet<String> = BTreeSet::new();
        // The textures that a point sampler reads, and those that a filter reads.
        let (mut by_point, mut filtered) = (BTreeSet::new(), BTreeSet::new());
        for n in variant.graph.live(&surface.roots()) {
            if let Op::Tex(tex) = &variant.graph.node(n).op {
                if !table.dither_textures.contains_key(&tex.image) {
                    read.insert(tex.image.clone());
                    if tex.coords == 3 {
                        by_direction.insert(tex.image.clone());
                    }
                    let point = tex.coords == 2 && table.point_samplers.contains(&tex.sampler);
                    if point { &mut by_point } else { &mut filtered }.insert(tex.image.clone());
                }
            }
        }
        // The engine textures of the table, and the engine default of an
        // empty slot that is an image (WOR-1287).
        let engine: Vec<(String, String)> = read
            .iter()
            .filter_map(|image| {
                if textures.inputs.contains_key(image) && !textures.images.contains_key(image) {
                    return None;
                }
                let path = table.engine_textures.get(image).or_else(|| textures.images.get(image))?;
                Some((image.clone(), path.clone()))
            })
            .collect();
        for (image, path) in engine {
            let t = self.engine_texture(files, p4k, &path)?;
            if textures.inputs.contains_key(&image) {
                // A failed layer load already describes how to read the substitute.
                textures.paths.insert(image, t.path);
                continue;
            }
            // The empty slot of a texture slot that the add-on edits
            // (`SubMaterial::editable`): the default is the material's own
            // image, a sample of each material, which a pattern replaces
            // (a face choice, WOR-1671). Other engine images are one image for
            // all materials of the graph.
            let own = !table.engine_textures.contains_key(&image)
                && table.material_textures.get(&image).is_some_and(|rule| {
                    sub.editable.texture_slots.iter().any(|slot| slot.eq_ignore_ascii_case(&rule.slot))
                });
            let input = TextureInput {
                unorm: false,
                name: image.clone(),
                class: if own { InputClass::Texture } else { InputClass::EngineTexture },
                encoding: t.encoding,
                channels: t.channels,
                // An engine texture is one image for all materials: half a
                // pixel. The images of a material's own texture differ in size
                // between materials: no margin (as `textures::resolve`).
                margin: if own { [0.0, 0.0] } else { [0.5 / t.size[0] as f32, 0.5 / t.size[1] as f32] },
                volume: t.depth.map(|depth| [t.size[0], t.size[1], depth]),
                cube: t.cube.then_some(t.size[0]),
                grid: t.grid,
                points: None,
                layer: None,
            };
            textures.inputs.insert(image.clone(), input);
            textures.paths.insert(image, t.path.clone());
        }
        // The material's own cube maps that the graph reads by a direction
        // (the room pictures of an interior window, WOR-4623), and its own arrays
        // of pictures (a plant from each direction, WOR-4939).
        for image in &by_direction {
            let Some(source) = textures.sources.get(image) else { continue };
            let Ok(info) = self.format(p4k, source) else { continue };
            if !info.cube && info.pictures == 1 {
                continue;
            }
            let t = self.engine_texture(files, p4k, &texture_p4k_path(source))?;
            if !t.cube && t.grid.is_none() {
                continue;
            }
            let input = TextureInput {
                unorm: t.grid.is_some() && info.unorm,
                name: image.clone(),
                class: InputClass::Texture,
                encoding: t.encoding,
                channels: if t.cube { [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Constant(1.0)] } else { t.channels },
                margin: [0.0, 0.0],
                volume: None,
                cube: t.cube.then_some(t.size[0]),
                grid: t.grid,
                points: None,
                layer: None,
            };
            textures.inputs.insert(image.clone(), input);
            textures.paths.insert(image.clone(), t.path);
        }
        // The material's own images that only point samplers read (the packed
        // room layout of an interior window): one texel for each read, at full
        // size, because a smaller mip or a filter mixes packed numbers.
        for image in by_point.difference(&filtered) {
            let Some(source) = textures.sources.get(image) else { continue };
            let Ok(info) = self.format(p4k, source) else { continue };
            if info.cube {
                continue;
            }
            let t = self.engine_texture(files, p4k, &texture_p4k_path(source))?;
            let Some(input) = textures.inputs.get_mut(image).filter(|_| t.depth.is_none()) else { continue };
            input.unorm = info.unorm;
            input.encoding = t.encoding;
            input.points = Some(t.size);
            textures.paths.insert(image.clone(), t.path);
        }
        textures.inputs.retain(|image, _| read.contains(image));
        if let Some(image) = read.iter().find(|image| !textures.inputs.contains_key(*image)) {
            if let Some(why) = table.runtime_textures.get(image) {
                return Err(format!("texture without a file: {image} {}{why})", missing_data::RUNTIME_TEXTURE));
            }
            return Err(format!("texture without a file: {image} ({})", no_file_reason(&textures, image)));
        }
        let unlit_ui = if blend.is_none() { screen_emission(table, &variant, sub, &flags)? } else { None };
        // Each read as plain 2-D reads of the exported image, then the inputs.
        let dither: Vec<String> = table.dither_textures.keys().cloned().collect();
        let (graph, roots) = plain_reads(&variant.graph, &surface.roots(), &textures.inputs, &table.clamp_samplers, &dither)
            .map_err(|e| e.to_string())?;
        let surface = surface.with_roots(&roots).map_err(|e| e.to_string())?;
        let sources =
            Sources { live: &variant.live, mesh: &mesh, view_prefixes: &table.view_prefixes, textures: &textures.inputs };
        let inputs = bindings(&graph, &roots, &sources).map_err(|e| e.to_string())?;
        let spirv_hash = selected.hash.as_str();
        let mut context =
            format!("{spirv_hash} {TRANSLATOR_VERSION} {lighting_type:?} {blend:?} {mesh:?} {:?} {table:?}", textures.inputs);
        if relief_alpha.is_some() {
            context += " relief alpha";
        }
        // The graph does not read a loop count, so its variant does not name it.
        if !loop_counts.is_empty() {
            context += &format!(" {loop_counts:?}");
        }
        let variant_key = variant.key(&context);
        let path = graph_path(&variant_key);
        let mut written = None;
        if !self.exists(files, &path) {
            let meta = Meta {
                source: Source { spirv_hash: spirv_hash.to_owned(), translator_version: TRANSLATOR_VERSION.to_owned() },
                family: table.family.clone(),
                variant_key: variant_key.clone(),
                lighting_type,
            };
            // A graph that does not give the shader's numbers because its math
            // is undefined with the material's values is missing data (WOR-1199).
            let undefined = |why: String| missing_data::with_undefined_math(&graph, &surface.roots(), why);
            let tidy_graph = tidy(&graph, &surface, &inputs, &meta).map_err(|e| undefined(e.to_string()))?;
            // No file for a graph that does not give the numbers of the shader.
            let proof = check(&graph, &surface, &inputs, &tidy_graph, CHECK_TRIALS, CHECK_TOLERANCE)
                .map_err(|e| undefined(e.to_string()))?;
            if let Some(difference) = proof.mismatches.first() {
                return Err(undefined(format!("the tidy graph is not equal to the scalar graph: {difference}")));
            }
            if !proof.equal() {
                return Err(undefined(format!(
                    "the tidy graph has only {} valid proof trials of {} ({} set aside)",
                    proof.compared, proof.trials, proof.set_aside
                )));
            }
            let stats = GraphStats {
                class: GraphClass::of(lighting_type),
                scalar_nodes: proof.scalar_nodes,
                tidy_nodes: proof.tidy_nodes,
                regions: tidy_graph.regions.len(),
                texture_reads: tidy_graph.ops.iter().filter(|op| op.op.is_sample()).count(),
                volume_textures: textures.inputs.values().filter(|t| t.volume.is_some()).count(),
                inputs: tidy_graph.inputs.len(),
                before_encode: forms
                    .map(|forms| [forms.albedo, forms.normal, forms.reflectance].map(|form| form == Form::BeforeEncode)),
                compared: proof.compared,
                set_aside: proof.set_aside,
                worst_error: proof.worst_error,
            };
            let value = serde_json::to_value(&tidy_graph).map_err(|e| e.to_string())?;
            let mut files = files.lock().unwrap();
            // Another thread can have made the same graph in the meantime. The
            // insert keeps one file for equal content, so it also checks that.
            let had = files.contains_key(&path);
            let written_path = crate::decomposed::insert_json_file(&mut files, path.clone(), value);
            if written_path != path {
                // The export keeps two different files of one path apart.
                // For a graph that is a defect: the key must give the content.
                return Err(format!("two different graphs have the variant key {variant_key}"));
            }
            if !had {
                written = Some((variant_key.clone(), stats));
            }
        }
        let paths: BTreeMap<&String, &String> = textures.paths.iter().filter(|(image, _)| read.contains(*image)).collect();
        let mut graph = serde_json::json!({
            "variant_key": variant_key,
            "values": input_values(&variant.live),
            "textures": paths,
        });
        // For each image read from a texture slot that the add-on edits: the
        // slot (`TexSlot9`) and the engine's default image, what the slot
        // shows when the add-on takes the pattern away (a character's tattoo
        // off, WOR-1670), or fills with a face choice's pattern (WOR-1671).
        let mut slot_defaults = BTreeMap::new();
        for image in read.iter().filter(|image| textures.inputs.get(*image).is_some_and(|t| t.class == InputClass::Texture)) {
            let Some(rule) = table.material_textures.get(image) else { continue };
            let Some(slot) = sub.editable.texture_slots.iter().find(|slot| slot.eq_ignore_ascii_case(&rule.slot)) else {
                continue;
            };
            if let EmptySlot::Image(file) = empty(image) {
                let path = self.engine_texture(files, p4k, &file)?.path;
                slot_defaults.insert(image.clone(), serde_json::json!({"slot": slot, "image": path}));
            }
        }
        if !slot_defaults.is_empty() {
            graph["slot_defaults"] = serde_json::json!(slot_defaults);
        }
        if let Some(reason) = unlit_ui {
            graph[missing_data::UI_SIDECAR_FIELD] = MissingCause::RuntimeValue.record(&reason);
        }
        Ok((graph, assumed, written))
    }
}

/// Why the texture `image` has no input: the reason of the slot, or no slot
/// rule in the binding table.
fn no_file_reason(textures: &MaterialTextures, image: &str) -> String {
    if let Some(reason) = textures.missing.get(image) {
        reason.clone()
    } else if textures.inputs.contains_key(image) {
        "the texture has an input but no image size".to_owned()
    } else if textures.constants.contains_key(image) {
        match textures.no_default.get(image) {
            Some(why) => format!("the slot is empty, the binding table's assumed value has no image size, and {why}"),
            None => "the slot is empty, and the binding table's assumed value has no image size".to_owned(),
        }
    } else {
        "the binding table has no slot for it".to_owned()
    }
}

/// The image path in the export root, for a regular texture or a volume atlas.
fn engine_output_path(path: &str, atlas: bool) -> String {
    let path = path.replace('\\', "/");
    let path = path.split_once('/').filter(|(root, _)| root.eq_ignore_ascii_case("Data")).map_or(path.as_str(), |(_, rest)| rest);
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let suffix = if atlas { "_atlas" } else { "" };
    format!("Data/{stem}{suffix}.png")
}

/// The refusal `reason` with why the family's shader source gives no
/// defaults or texture declarations (`source_error`,
/// [`select::ShaderSource::source_error`]), if it is an input with no value
/// or a texture with no file: with no source, each parameter that the
/// material file does not author has no value (WOR-1462).
fn with_source_reason(reason: String, source_error: Option<String>) -> String {
    let no_value = reason.contains("input without a value: ") || reason.starts_with("texture without a file: ");
    match source_error {
        Some(why) if no_value => format!("{reason} ({why})"),
        _ => reason,
    }
}

/// The refusal `reason` with the reason of the texture if it is the size of a
/// texture with no file (`size(<image>)`).
fn with_size_reason(reason: String, textures: &MaterialTextures) -> String {
    let image = reason.split_once("size(").and_then(|(_, rest)| rest.split_once(')')).map(|(image, _)| image);
    match image {
        Some(image) if !textures.sizes.contains_key(image) => format!("{reason} ({})", no_file_reason(textures, image)),
        _ => reason,
    }
}

/// The one lighting type of a shader that can write the lighting models of
/// `types` (one for each model). `None` if they do not mix.
///
/// `cloth` and `clear_coat` are the standard lighting plus one layer (sheen,
/// coat) with an amount, and the amount is 0 on each pixel of another model
/// (`only_for` in `tidy::surface`). Each of these groups has the coat (`starbreaker-nodes`), so
/// standard, clear coat and cloth mix as the largest of them: cloth, else clear coat (WOR-932,
/// WOR-934).
fn mixed_lighting_type(types: &[LightingType]) -> Option<LightingType> {
    use LightingType::{ClearCoat, Cloth, Standard};
    let rank = |t: &LightingType| [Standard, ClearCoat, Cloth].iter().position(|x| x == t);
    match types {
        [] => None,
        [first, rest @ ..] if rest.iter().all(|t| t == first) => Some(*first),
        _ if types.iter().all(|t| rank(t).is_some()) => types.iter().max_by_key(|t| rank(t)).copied(),
        _ => None,
    }
}

/// The layers that `values` does not have, whose rule is assumed (not the
/// engine's), and that `variant` reads (a word, the image indices or the
/// blend channel of the layer), as `layer <name>`.
fn missing_layers_read(table: &Table, values: &MaterialValues, variant: &Variant) -> Vec<String> {
    let binding = TableBinding::new(table, values);
    let copied = binding.copied_layers();
    let leaves = variant.live.keys().chain(variant.structural.keys()).chain(variant.folded.keys());
    let mut read: BTreeSet<String> = leaves.filter_map(|leaf| binding.leaf_layer(leaf)).collect();
    for (layer, rule) in &table.missing_layers {
        let channel = rule.channel.as_ref().map(|c| format!("{}.{}", c.image, c.channel));
        if channel.is_some_and(|c| variant.constant_channels.contains_key(&c)) {
            read.insert(layer.clone());
        }
    }
    let assumed = |layer: &String| table.missing_layers.get(layer).is_some_and(|rule| rule.why.starts_with("assumed"));
    copied.keys().filter(|layer| read.contains(*layer) && assumed(layer)).map(|layer| format!("layer {layer}")).collect()
}

/// The identity of the shader cache files of the game archive: a new game
/// build that changes them changes each index key.
fn archive_identity(p4k: &MappedP4k) -> Result<String, String> {
    let mut identity = String::new();
    for name in [VULKAN_PAK, EXT_PAK] {
        let e = pak_entry(p4k, name).map_err(|e| format!("shader cache: {e}"))?;
        identity += &format!(
            "{} {} {} {} {:08x} {};",
            e.name, e.offset, e.compressed_size, e.uncompressed_size, e.crc32, e.last_modified
        );
    }
    Ok(identity)
}

/// The versions of this exporter that change the graph files of a material:
/// contract, variant, translator, select and exporter bindings. Part of each index context, and
/// of a character package's build record (WOR-2117): a package of other
/// versions names graph files that this exporter may refuse, so it is exported again.
pub fn graph_versions() -> String {
    // WOR-3057 invalidates refusals for BC5 images skipped by the normal loader.
    // WOR-2753 invalidates cached refusals and absent-channel bindings;
    // WOR-2759 the graphs of a layer whose file is not in the archive;
    // WOR-3465 the graphs of relief decals with `DecalDiffuseOpacity` below 1.
    const EXPORT_BINDINGS_VERSION: u32 = 4;
    format!("{CONTRACT_VERSION} {VARIANT_VERSION} {TRANSLATOR_VERSION} {} {EXPORT_BINDINGS_VERSION}", select::SELECT_VERSION)
}

impl ShaderGraphs {
    /// Open the shader cache of the game data `p4k`. `root` is the export
    /// root on disk, if the export writes to one: its index and its graph
    /// files are used again.
    pub fn open(p4k: &MappedP4k, root: Option<&Path>) -> Result<Self, String> {
        let mut graphs = Self::for_export(p4k, root, 0)?;
        let start = std::time::Instant::now();
        graphs.shared.source(p4k)?;
        graphs.open_elapsed += start.elapsed();
        Ok(graphs)
    }

    /// Read the live graph index when the export has a private streaming root.
    pub(crate) fn for_decomposed_export(
        p4k: &MappedP4k,
        opts: &crate::ExportOptions,
    ) -> Result<Self, String> {
        let root = opts.decomposed_output_root.as_deref().or(opts.stream_output_root.as_deref());
        Self::for_export(p4k, root, opts.threads)
    }

    /// The state for an export with `threads` worker
    /// threads (0: all cores). The shader cache is not opened here: an export
    /// whose materials are all in the index does not need it.
    pub(crate) fn for_export(
        p4k: &MappedP4k,
        root: Option<&Path>,
        threads: usize,
    ) -> Result<Self, String> {
        let start = std::time::Instant::now();
        let index = root
            .and_then(|root| {
                starbreaker_common::export_path::file(root, &format!("{GRAPH_DIR}/{INDEX_FILE}"), false).ok()
            })
            .and_then(|index| std::fs::read(index).ok())
            .map(|bytes| Index::parse(&bytes))
            .unwrap_or_default();
        let tables = starbreaker_shadergraph::binding::tables()?;
        let archive = archive_identity(p4k)?;
        let versions = graph_versions();
        let contexts = tables.iter().map(|table| format!("{versions} {archive} {table:?}")).collect();
        Ok(ShaderGraphs {
            shared: Shared {
                source: OnceLock::new(),
                tables,
                root: root.map(Path::to_path_buf),
                formats: Mutex::default(),
                engine: Mutex::default(),
                defaults: Mutex::default(),
                on_disk: Mutex::default(),
            },
            contexts,
            mesh: HashMap::new(),
            translated: HashMap::new(),
            index,
            report: Report::default(),
            threads,
            pool: OnceLock::new(),
            elapsed: start.elapsed(),
            open_elapsed: std::time::Duration::ZERO,
            vertex_elapsed: std::time::Duration::ZERO,
            graphs_elapsed: std::time::Duration::ZERO,
        })
    }

    /// The binding of the selected technique, keyed by both compiled hashes
    /// for a two-pass technique (for the survey example).
    pub fn material_mesh_binding(&mut self, sub: &SubMaterial) -> Result<(String, Arc<MeshBinding>), String> {
        let table = self.shared.table(sub)?;
        let p = self.prepare(table, sub)?;
        let mut mesh = p.pixel.mesh.as_ref().clone();
        if let Some(alpha) = &p.alpha {
            mesh.extend(alpha.mesh.iter().map(|(k, v)| (passes::alpha_leaf(&self.shared.tables[table].stage_input_prefix, k), v.clone())));
        }
        Ok((p.selected.hash.clone(), Arc::new(mesh)))
    }

    /// The variant of `sub`, or the reason why it has none.
    /// `has_palette`: the object has a tint palette.
    /// `constant_textures`: textures that are a constant for this material.
    /// `texture_sizes`: the size of level 0 of the file of each texture
    /// ([`ShaderGraphs::material_texture_sizes`]).
    /// `texture_averages`: the header average of the file of each layer slot
    /// ([`ShaderGraphs::layer_texture_averages`]).
    pub fn variant(
        &mut self,
        sub: &SubMaterial,
        has_palette: bool,
        constant_textures: BTreeMap<String, [f32; 4]>,
        texture_sizes: BTreeMap<String, (u32, u32)>,
        texture_averages: BTreeMap<String, Option<f32>>,
    ) -> Result<MaterialVariant, String> {
        let table = self.shared.table(sub)?;
        let p = self.prepare(table, sub)?;
        let source = self.shared.opened()?;
        let (variant, _) =
            self.shared.specialized(source, table, sub, &p, has_palette, constant_textures, texture_sizes, texture_averages)?;
        Ok(MaterialVariant { variant, spirv_hash: p.selected.hash.clone(), family: sub.shader.clone() })
    }

    /// The size of level 0 of the file of each texture of the material
    /// itself (not of its layers), by shader texture name. For a survey that
    /// has the material file and no export record.
    pub fn material_texture_sizes(&mut self, p4k: &MappedP4k, sub: &SubMaterial) -> BTreeMap<String, (u32, u32)> {
        let Ok(table) = self.shared.table(sub) else { return BTreeMap::new() };
        let record = slots_record(sub);
        // Open the shader cache if no call has yet: an empty slot's size is
        // that of its engine default, which the cache's declarations name.
        let source = self.shared.source(p4k).ok();
        let mut empty = self.shared.empty_slots(p4k, source, table, sub);
        material_textures(&self.shared.tables[table], &record, &mut |source| self.shared.format(p4k, source), &mut empty)
            .sizes
    }

    /// The header average brightness of the file of each texture slot of
    /// each layer of `sub` ([`layer_slot_averages`]), from the slots of each
    /// layer's file. For a survey that has no export record.
    pub fn layer_texture_averages(&mut self, p4k: &MappedP4k, sub: &SubMaterial) -> BTreeMap<String, Option<f32>> {
        let table = self.shared.table(sub).ok().map(|index| &self.shared.tables[index]);
        layer_slot_averages(table, &survey_record_of(p4k, sub), &mut |source| self.shared.format(p4k, source))
    }

    /// The export's submaterial record of `sub` with no image written (the
    /// texture slots of the material file stand for the images). For the
    /// inventory (`shader_variants --inventory`).
    pub fn survey_submaterial_record(sub: &SubMaterial, path: &str, index: usize) -> serde_json::Value {
        crate::decomposed::survey_submaterial_json(sub, path, index)
    }

    /// The export's generic image of one texture source file (the PNG a
    /// generic material slot gets): its path from the export root and its
    /// bytes, or `None` if it does not decode. A survey record names source
    /// files; a lab tool that needs the images on disk writes them with this.
    pub fn survey_texture_png(p4k: &MappedP4k, source_path: &str, texture_mip: u32) -> Option<(String, Vec<u8>)> {
        crate::decomposed::texture_png(p4k, &mut Default::default(), source_path, texture_mip)
    }

    /// The `shader_graph` record of `sub` as the export makes it, with a
    /// record of the texture slots of the material and of its layers, or the
    /// reason why it has none. Nothing is written to disk. For the survey
    /// example.
    pub fn material_graph(&mut self, p4k: &MappedP4k, sub: &SubMaterial) -> Result<serde_json::Value, String> {
        self.material_graph_files(p4k, sub).map(|(graph, _)| graph)
    }

    /// [`Self::material_graph`] and the JSON files that the export writes for
    /// it (path in the export root, bytes): the graph files and the engine
    /// textures. The inventory (`shader_variants --inventory`) writes them too.
    pub fn material_graph_files(
        &mut self,
        p4k: &MappedP4k,
        sub: &SubMaterial,
    ) -> Result<(serde_json::Value, Vec<(String, Vec<u8>)>), String> {
        self.material_graph_inventory(p4k, sub).map(|(graph, files, _)| (graph, files))
    }

    /// Survey files plus the internal assumption, missing-runtime and flat-graph
    /// evidence. This metadata records exporter behaviour, not policy approval.
    pub fn material_graph_inventory(
        &mut self,
        p4k: &MappedP4k,
        sub: &SubMaterial,
    ) -> Result<(serde_json::Value, Vec<(String, Vec<u8>)>, serde_json::Value), String> {
        let table = self.shared.table_in_cache(p4k, sub)?;
        let prepared = self.prepare(table, sub)?;
        let record = survey_record_of(p4k, sub);
        let mut out = OutputFiles::new();
        let files = Mutex::new(&mut out);
        let entry = self.shared.material(&files, p4k, self.shared.opened()?, sub, &record, &prepared)?.0;
        drop(files);
        match entry {
            IndexEntry::Graph { graph, assumed, no_flat, missing_runtime, reduced_generation_key } => {
                let provenance = serde_json::json!({
                    "assumed": assumed, "no_flat": no_flat, "missing_runtime": missing_runtime,
                    "reduced_generation_key": reduced_generation_key,
                });
                let written = out.keys().cloned().collect::<Vec<_>>();
                Ok((graph, written.into_iter().filter_map(|k| Some((k.clone(), out.get(&k)?))).collect(), provenance))
            }
            IndexEntry::Refused { reason } => Err(reason),
        }
    }

    /// The worker threads, made at the first call. `None`: the export wants
    /// one thread, or they could not be made; the work runs on this thread.
    fn pool(&self) -> Option<&rayon::ThreadPool> {
        self.pool
            .get_or_init(|| {
                let threads = if self.threads == 0 { rayon::current_num_threads() } else { self.threads };
                if threads < 2 {
                    return None;
                }
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .stack_size(WORKER_STACK)
                    .thread_name(|i| format!("shader-graph-{i}"))
                    .build()
                    .inspect_err(|e| log::warn!("shader graphs: no worker threads, one thread does the work: {e}"))
                    .ok()
            })
            .as_ref()
    }

    /// The parameter defaults that the game's shader `family` declares for a
    /// material with the generation flags `flags` (names without `%`). `None`
    /// when the shader cache or the family source does not decode. A material
    /// that leaves a parameter out gets this value in the game.
    pub(crate) fn declared_defaults(
        &self,
        p4k: &MappedP4k,
        family: &str,
        flags: &std::collections::BTreeSet<String>,
    ) -> Option<std::collections::BTreeMap<String, Vec<f32>>> {
        use values::ParamDefaults as _;
        let defaults = self.shared.source(p4k).ok()?.defaults(family, flags);
        (!defaults.is_empty()).then_some(defaults)
    }

    /// True when the engine culls the back faces of `sub`
    /// ([`crate::material_semantics::cull_back`]): the techniques of its
    /// family with its flags as the engine has them (those of the shader
    /// graph when the family has a binding table, else the material file's).
    /// False when the shader cache or the family source does not decode.
    pub(crate) fn cull_back(&self, p4k: &MappedP4k, sub: &SubMaterial) -> bool {
        let Ok(source) = self.shared.source(p4k) else { return false };
        let (family, flags) = match self.shared.table(sub) {
            Ok(table) => (self.shared.tables[table].family.as_str(), self.shared.flags(source, table, sub)),
            Err(_) => (
                sub.shader.as_str(),
                source.engine_flags(&sub.shader, sub.decoded_string_gen_mask().tokens, |_| None, |_| false),
            ),
        };
        source
            .techniques(family, &flags)
            .is_some_and(|t| crate::material_semantics::cull_back(&t, sub.authored_two_sided()))
    }

    /// Add [`SIDECAR_FIELD`] to each submaterial record of the sidecar
    /// `value` that has a graph. `materials` are the materials of the
    /// records, in the same order. `sidecar` names the file in the report.
    ///
    /// A material in the index needs no shader cache. The others are made
    /// in three steps: the shader cache work for each (one thread, it is
    /// cached), the graphs of all of them (worker threads), then the report,
    /// the records and the index in the order of the materials.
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
        let files: Files = Mutex::new(files);
        // For each material: the result and whether it is from the index, or
        // the work that gives the result. No result: the material is left out.
        enum Step {
            Done { entry: IndexEntry, cached: bool, indexed: bool },
            Work(Prepared),
        }
        let mut steps: Vec<Option<(String, Step)>> = Vec::with_capacity(records.len());
        for (record, sub) in records.iter().zip(&materials.materials) {
            if sub.shader_family() == ShaderFamily::NoDraw {
                steps.push(None);
                continue;
            }
            let table = match self.shared.table_in_cache(p4k, sub) {
                Ok(table) => table,
                Err(reason) => {
                    let entry = IndexEntry::Refused { reason };
                    steps.push(Some((String::new(), Step::Done { entry, cached: false, indexed: false })));
                    continue;
                }
            };
            let request = request_hash(record, &format!("{sub:?}"), &self.contexts[table]);
            let known = self.index.entries.get(&request).filter(|entry| match entry {
                IndexEntry::Refused { .. } => true,
                // The graph file and the texture files must still be there.
                IndexEntry::Graph { graph, .. } => {
                    let (keys, textures) = graph_files(graph);
                    keys.iter().all(|key| self.shared.exists(&files, &graph_path(key)))
                        && textures.iter().all(|path| self.shared.exists(&files, path))
                }
            });
            let step = match known {
                Some(entry) => Step::Done { entry: entry.clone(), cached: true, indexed: true },
                None => {
                    let (was_open, open) = (self.shared.source.get().is_some(), std::time::Instant::now());
                    let opened = self.shared.source(p4k).map(|_| ());
                    if !was_open {
                        self.open_elapsed = open.elapsed();
                    }
                    match opened {
                        // Not a result of the material: it is not kept in the index.
                        Err(reason) => Step::Done { entry: IndexEntry::Refused { reason }, cached: false, indexed: false },
                        Ok(()) => match self.prepare(table, sub) {
                            Ok(prepared) => Step::Work(prepared),
                            Err(reason) => {
                                let reason = match self.shared.opened() {
                                    Ok(source) => self.shared.with_source_reason(reason, source, table, sub),
                                    Err(_) => reason,
                                };
                                Step::Done { entry: IndexEntry::Refused { reason }, cached: false, indexed: true }
                            }
                        },
                    }
                }
            };
            steps.push(Some((request, step)));
        }

        // The graphs of the materials that are not in the index.
        let shared = &self.shared;
        let records_read: &Vec<serde_json::Value> = records;
        let work: Vec<(usize, &Prepared)> = steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| match step {
                Some((_, Step::Work(prepared))) => Some((i, prepared)),
                _ => None,
            })
            .collect();
        let made = |&(i, prepared): &(usize, &Prepared)| {
            let source = shared.opened()?;
            let sub = &materials.materials[i];
            shared
                .material(&files, p4k, source, sub, &records_read[i], prepared)
                .map_err(|reason| shared.with_source_reason(reason, source, prepared.table, sub))
        };
        let graphs_start = std::time::Instant::now();
        let pool = self.pool().filter(|_| !work.is_empty());
        let results: Vec<Result<(IndexEntry, Vec<NewGraph>), String>> = match pool {
            Some(pool) => pool.install(|| work.par_iter().map(made).collect()),
            None => work.iter().map(made).collect(),
        };
        self.graphs_elapsed += graphs_start.elapsed();
        let mut results = work.iter().map(|(i, _)| *i).zip(results).collect::<HashMap<_, _>>();

        for (i, (record, sub)) in records.iter_mut().zip(&materials.materials).enumerate() {
            let Some((request, step)) = steps[i].take() else { continue };
            let family = sub.shader.clone();
            let name = format!("{sidecar}: {}", sub.name);
            let (entry, cached, indexed) = match step {
                Step::Done { entry, cached, indexed } => (entry, cached, indexed),
                Step::Work(_) => match results.remove(&i).expect("each work has a result") {
                    Ok((entry, new)) => {
                        for (key, stats) in new {
                            self.report.graph(&family, &key, stats);
                        }
                        (entry, false, true)
                    }
                    Err(reason) => (IndexEntry::Refused { reason }, false, true),
                },
            };
            match &entry {
                IndexEntry::Graph { graph, assumed, no_flat, missing_runtime, reduced_generation_key } => {
                    let key = graph.get("variant_key").and_then(|v| v.as_str()).unwrap_or_default();
                    self.report.translated(&family, key, cached, assumed);
                    self.report.runtime_flags_missing(&family, &name, missing_runtime);
                    for layer in sub.layers.iter().filter(|l| l.file_missing) {
                        self.report.missing_layer_file(&family, &name, &layer.path);
                    }
                    if let Some(key) = reduced_generation_key {
                        self.report.reduced_generation_key(&family, &name, key);
                    }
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
                IndexEntry::Refused { reason } if stencil::record(reason).is_some() => {
                    self.report.stencil_only(&family, &name, cached);
                    if let (Some(object), Some(field)) = (record.as_object_mut(), stencil::record(reason)) {
                        object.insert(stencil::SIDECAR_FIELD.to_owned(), field);
                    }
                }
                IndexEntry::Refused { reason } => match MissingCause::of(reason) {
                    Some(cause) => {
                        self.report.missing_data(&family, &name, cause, cached);
                        if let Some(object) = record.as_object_mut() {
                            object.insert(missing_data::SIDECAR_FIELD.to_owned(), cause.record(reason));
                        }
                    }
                    None => self.report.refused(&family, &name, reason, cached),
                },
            }
            if indexed {
                self.index.entries.insert(request, entry);
            }
        }
        self.elapsed += start.elapsed();
    }

    /// Write the index (for the next export to the same root) and the report
    /// of this export, and put the report in the log.
    pub(crate) fn finish(&self, files: &mut OutputFiles, report_path: String) {
        crate::decomposed::insert_json_file(files, format!("{GRAPH_DIR}/{INDEX_FILE}"), self.index.to_json());
        crate::decomposed::insert_json_file(files, report_path, self.report.to_json());
        log::info!(
            "[timing][decomposed] shader graphs: {:.2}s ({:.2}s for the graphs of {} materials on {} threads, {:.2}s for {} pixel input bindings, {:.2}s shader cache open{})",
            self.elapsed.as_secs_f32(),
            self.graphs_elapsed.as_secs_f32(),
            self.index.entries.len(),
            self.pool.get().and_then(Option::as_ref).map_or(1, rayon::ThreadPool::current_num_threads),
            self.vertex_elapsed.as_secs_f32(),
            self.mesh.len(),
            self.open_elapsed.as_secs_f32(),
            if self.shared.source.get().is_some() { "" } else { ": not opened, all materials are in the index" },
        );
        for line in self.report.summary() {
            log::info!("{line}");
        }
    }
}

/// A record of the material's own texture slots, for a survey that has no
/// export record.
fn slots_record(sub: &SubMaterial) -> serde_json::Value {
    survey_record(&sub.texture_slots, &[])
}

/// A record of the texture slots of the material (`own`) and of each of its
/// layers (name, slots of the layer's submaterial), for a survey that has no
/// export record. The export path is the source path: the survey writes no
/// image.
fn survey_record(own: &[TextureSlotBinding], layers: &[(&str, &[TextureSlotBinding])]) -> serde_json::Value {
    let slots = |slots: &[TextureSlotBinding]| -> Vec<serde_json::Value> {
        slots
            .iter()
            .map(|s| serde_json::json!({"slot": s.slot, "is_virtual": s.is_virtual, "source_path": s.path, "export_path": s.path}))
            .collect()
    };
    let layers: Vec<serde_json::Value> =
        layers.iter().map(|(name, layer)| serde_json::json!({"name": name, "texture_slots": slots(layer)})).collect();
    serde_json::json!({ "texture_slots": slots(own), "layer_manifest": layers })
}

/// [`survey_record`] of `sub`, with the slots of each layer from its layer
/// file. A layer whose file does not load has no slots.
fn survey_record_of(p4k: &MappedP4k, sub: &SubMaterial) -> serde_json::Value {
    let layers: Vec<(&str, Vec<TextureSlotBinding>)> = sub
        .layers
        .iter()
        .map(|layer| {
            let slots = crate::pipeline::load_mtl_with_reason(p4k, &datacore_path_to_p4k(&layer.path))
                .and_then(|mtl| {
                    crate::mtl::resolve_layer_submaterial(&mtl, &layer.sub_material)
                        .map(|s| s.texture_slots.clone())
                        .ok_or_else(|| format!("{} has no submaterial {:?}", layer.path, layer.sub_material))
                })
                .unwrap_or_else(|reason| {
                    log::warn!("shader graph survey: layer {}: {reason}", layer.name);
                    Vec::new()
                });
            (layer.name.as_str(), slots)
        })
        .collect();
    let layers: Vec<(&str, &[TextureSlotBinding])> = layers.iter().map(|(name, slots)| (*name, &slots[..])).collect();
    let mut record = survey_record(&sub.texture_slots, &layers);
    if let Some(cover) = &sub.cover {
        record[textures::COVER_SLOTS] = crate::decomposed::survey_cover_slots(cover).into();
    }
    record
}
