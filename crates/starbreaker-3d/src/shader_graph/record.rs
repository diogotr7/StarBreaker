//! What the shader graph export writes next to the graph files: the values
//! of a material record, the index of earlier results, and the report.
//!
//! - [`input_values`]: the `values` of a material's `shader_graph` record.
//! - [`request_hash`] and [`Index`]: the result of each material by what it
//!   depends on, kept in `Data/ShaderGraphs/index.json`. A later export to
//!   the same root takes the result from there and translates nothing.
//! - [`WITHOUT_PARALLAX`] and [`graph_files`]: the second graph of a material
//!   with parallax, and the files that a record needs.
//! - [`Report`]: for each family, how many materials have a graph, and the
//!   reason for each one that has none. Each new graph file has its
//!   [`GraphClass`]: a compiled translation, or a compatibility graph.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use starbreaker_shadergraph::LightingType;
use starbreaker_shadergraph::variant::{LiveClass, LiveValue};

/// The value of each `parameter` and `packed_field` input: a number, or
/// three numbers for a vector input. A component that the graph does not
/// read is 0. A palette entry has no value here.
pub(crate) fn input_values(live: &BTreeMap<String, LiveValue>) -> serde_json::Value {
    let mut floats: BTreeMap<&str, f32> = BTreeMap::new();
    let mut vectors: BTreeMap<&str, [f32; 3]> = BTreeMap::new();
    for l in live.values() {
        let (LiveClass::Parameter | LiveClass::PackedField, Some(value)) = (l.live.class, l.value) else { continue };
        match l.live.component {
            Some(c) => vectors.entry(l.live.name.as_str()).or_default()[c as usize % 3] = value,
            None => drop(floats.insert(l.live.name.as_str(), value)),
        }
    }
    let mut out = serde_json::Map::new();
    out.extend(floats.into_iter().map(|(name, v)| (name.to_owned(), serde_json::json!(v))));
    out.extend(vectors.into_iter().map(|(name, v)| (name.to_owned(), serde_json::json!(v))));
    serde_json::Value::Object(out)
}

/// The field of a material's `shader_graph` record that is the record of
/// its graph without parallax. Only a material with parallax has it.
pub const WITHOUT_PARALLAX: &str = "without_parallax";

/// The variant keys and the texture paths of a `shader_graph` record and of
/// its record without parallax. A virtual path is not a file, so it is not
/// in the list.
pub(crate) fn graph_files(graph: &serde_json::Value) -> (Vec<&str>, Vec<&str>) {
    let (mut keys, mut textures) = (Vec::new(), Vec::new());
    for record in [Some(graph), graph.get(WITHOUT_PARALLAX)].into_iter().flatten() {
        keys.push(record.get("variant_key").and_then(|v| v.as_str()).unwrap_or_default());
        let files = record.get("textures").and_then(|v| v.as_object());
        let paths = files.into_iter().flatten().map(|(_, path)| path.as_str().unwrap_or_default());
        // A virtual file (`$TintPaletteDecal`, `$RenderToTexture`) is not in
        // the export root.
        textures.extend(paths.filter(|path| !path.starts_with('$')));
    }
    (keys, textures)
}

/// The key of one material in the index: its sidecar record (the texture
/// paths of the material), `material` (the material as the material file
/// gives it, with its family, flags and values), and `context` (versions,
/// binding table, and the identity of the shader cache files in the game
/// archive). The key needs no read of the shader cache: a later export finds
/// each known material in the index and opens the shader cache only for a
/// material that is not there.
pub(crate) fn request_hash(record: &serde_json::Value, material: &str, context: &str) -> String {
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(record).unwrap_or_default());
    h.update([0]);
    h.update(material);
    h.update([0]);
    h.update(context);
    h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// The result of one request.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum IndexEntry {
    Refused { reason: String },
    Graph {
        /// The `shader_graph` record of the material.
        graph: serde_json::Value,
        /// The textures with no file for which the graph has the assumed
        /// value of the binding table, and `layer <name>` for each layer that
        /// the material does not have and the graph copies.
        assumed: Vec<String>,
        /// For a material with parallax that has no graph without it: the reason.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_flat: Option<String>,
        /// The runtime flags that the material wants and that its compiled
        /// shader does not have (for the report).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        missing_runtime: Vec<String>,
        /// Source-proven generation reduction and the compiled cache key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reduced_generation_key: Option<String>,
    },
}

/// `Data/ShaderGraphs/index.json`: request to result.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Index {
    pub entries: BTreeMap<String, IndexEntry>,
}

const INDEX_VERSION: u64 = 4;

impl Index {
    /// The index in `bytes`. A file that is not an index of this version is
    /// an empty index: all materials are then translated again. An index
    /// that another exporter build wrote keeps its graphs, but not its
    /// refusals: a refusal has no file to check, and a later fix can give the
    /// material a graph with no version change (WOR-2429).
    pub(crate) fn parse(bytes: &[u8]) -> Self {
        #[derive(serde::Deserialize)]
        struct File {
            version: u64,
            #[serde(default)]
            exporter: Option<String>,
            entries: BTreeMap<String, IndexEntry>,
        }
        match serde_json::from_slice::<File>(bytes) {
            Ok(file) if file.version == INDEX_VERSION => {
                let mut entries = file.entries;
                if file.exporter.as_deref() != Some(crate::export_stamp::SOURCE_SHA256) {
                    entries.retain(|_, entry| {
                        matches!(entry, IndexEntry::Graph { no_flat: None, .. })
                    });
                }
                Index { entries }
            }
            _ => Index::default(),
        }
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": INDEX_VERSION,
            "exporter": crate::export_stamp::SOURCE_SHA256,
            "entries": self.entries,
        })
    }
}

/// What a graph file is. A compiled translation gives the picture of the
/// game's shader as the contract's lighting type has it. A compatibility
/// graph (lighting type `hair_lobes`, the old `Hair` table; the report value
/// keeps its version-7 name `compatibility_prototype`) is not: Blender
/// lights its cut values with its own lobes, so its proof covers the cut
/// values only, not the light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GraphClass {
    CompiledTranslation,
    CompatibilityPrototype,
}

impl GraphClass {
    pub(crate) fn of(lighting_type: LightingType) -> Self {
        match lighting_type {
            LightingType::HairLobes => GraphClass::CompatibilityPrototype,
            _ => GraphClass::CompiledTranslation,
        }
    }
}

/// One graph file that this export wrote: its size, and the proof that it
/// gives the numbers of the scalar graph.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct GraphStats {
    /// Version 7 of the report.
    pub class: GraphClass,
    /// Live nodes of the scalar graph, without constants and texture channels.
    pub scalar_nodes: usize,
    /// Nodes that the renderer sees for the graph file.
    pub tidy_nodes: usize,
    pub regions: usize,
    /// Texture reads at the top level of the file.
    pub texture_reads: usize,
    /// 3-D textures that the graph reads from an atlas (two reads and a mix each).
    pub volume_textures: usize,
    pub inputs: usize,
    /// Albedo, normal, reflectance: true if the value is the one before the
    /// G-buffer encode, false if it is decoded from the target. No value for
    /// a forward pass: it has no encode.
    pub before_encode: Option<[bool; 3]>,
    /// Pseudo-random inputs on which the file and the scalar graph are equal.
    pub compared: usize,
    /// Inputs set aside: the scalar graph has a value that is not finite.
    pub set_aside: usize,
    /// The largest relative error of a compared input.
    pub worst_error: f32,
}

#[derive(Debug, Default)]
struct FamilyReport {
    materials: usize,
    translated: usize,
    from_cache: usize,
    variants: BTreeSet<String>,
    /// Materials whose graph has an assumed value, and for each texture
    /// with no file how many materials use its assumed value.
    assumed_materials: usize,
    assumed_textures: BTreeMap<String, usize>,
    not_translated: BTreeMap<String, Vec<String>>,
    /// Materials that get the shared missing-data group, by cause id
    /// (`missing_data::MissingCause`). Not refusals.
    missing_data: BTreeMap<String, Vec<String>>,
    /// Materials whose pass only marks the stencil buffer (`super::stencil`):
    /// invisible, not refusals.
    stencil_only: Vec<String>,
    /// Materials with parallax that also have a graph without it, the
    /// variants of those graphs, and the reason for each material with
    /// parallax that has no such graph.
    flat_materials: usize,
    flat_variants: BTreeSet<String>,
    flat_not_translated: BTreeMap<String, Vec<String>>,
    /// For each runtime flag: the materials with a graph whose compiled
    /// shader does not have the flag, although the material wants it.
    runtime_missing: BTreeMap<String, Vec<String>>,
    reduced_generation_keys: BTreeMap<String, Vec<String>>,
    /// For each authored layer file that the archive does not have: the
    /// materials with a graph that name it.
    missing_layer_files: BTreeMap<String, Vec<String>>,
    /// The graph files that this export wrote, by variant key.
    graphs: BTreeMap<String, GraphStats>,
}

/// The report of one export.
#[derive(Debug, Default)]
pub(crate) struct Report {
    families: BTreeMap<String, FamilyReport>,
    /// Graph files that this export translated and wrote.
    pub graphs_translated: usize,
}

impl Report {
    /// A material that has a graph. `cached`: the result is from the index.
    /// `assumed`: the textures with no file for which the graph has the
    /// assumed value of the binding table.
    pub(crate) fn translated(&mut self, family: &str, variant_key: &str, cached: bool, assumed: &[String]) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.materials += 1;
        f.translated += 1;
        f.from_cache += cached as usize;
        f.variants.insert(variant_key.to_owned());
        f.assumed_materials += !assumed.is_empty() as usize;
        for texture in assumed {
            *f.assumed_textures.entry(texture.clone()).or_default() += 1;
        }
    }

    /// A material with parallax that has a graph (`translated`): its graph
    /// without parallax. `Ok`: `name` is the variant key. `Err`: `name` is the
    /// material and the error is the reason why it has no such graph.
    pub(crate) fn without_parallax(&mut self, family: &str, name: &str, result: Result<(), &str>) {
        let f = self.families.entry(family.to_owned()).or_default();
        match result {
            Ok(()) => {
                f.flat_materials += 1;
                f.flat_variants.insert(name.to_owned());
            }
            Err(reason) => f.flat_not_translated.entry(reason.to_owned()).or_default().push(name.to_owned()),
        }
    }

    /// A material that has a graph (`translated`): the runtime flags that
    /// it wants and that its compiled shader does not have.
    pub(crate) fn runtime_flags_missing(&mut self, family: &str, material: &str, flags: &[String]) {
        let f = self.families.entry(family.to_owned()).or_default();
        for flag in flags {
            f.runtime_missing.entry(flag.clone()).or_default().push(material.to_owned());
        }
    }

    /// A material whose graph uses a source-proven reduced generation key.
    pub(crate) fn reduced_generation_key(&mut self, family: &str, material: &str, key: &str) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.reduced_generation_keys.entry(key.to_owned()).or_default().push(material.to_owned());
    }

    /// A material that has a graph and names a layer file that the archive
    /// does not have: the authored path.
    pub(crate) fn missing_layer_file(&mut self, family: &str, material: &str, path: &str) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.missing_layer_files.entry(path.to_owned()).or_default().push(material.to_owned());
    }

    /// A graph file that this export translated and wrote.
    pub(crate) fn graph(&mut self, family: &str, variant_key: &str, stats: GraphStats) {
        self.graphs_translated += 1;
        self.families.entry(family.to_owned()).or_default().graphs.insert(variant_key.to_owned(), stats);
    }

    /// A material that has no graph, with the reason.
    pub(crate) fn refused(&mut self, family: &str, material: &str, reason: &str, cached: bool) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.materials += 1;
        f.from_cache += cached as usize;
        f.not_translated.entry(reason.to_owned()).or_default().push(material.to_owned());
    }

    /// A material that gets the shared missing-data group, with its cause.
    pub(crate) fn missing_data(&mut self, family: &str, material: &str, cause: super::MissingCause, cached: bool) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.materials += 1;
        f.from_cache += cached as usize;
        f.missing_data.entry(cause.id().to_owned()).or_default().push(material.to_owned());
    }

    /// A material whose pass only marks the stencil buffer (`super::stencil`).
    pub(crate) fn stencil_only(&mut self, family: &str, material: &str, cached: bool) {
        let f = self.families.entry(family.to_owned()).or_default();
        f.materials += 1;
        f.from_cache += cached as usize;
        f.stencil_only.push(material.to_owned());
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        let families: serde_json::Map<String, serde_json::Value> = self
            .families
            .iter()
            .map(|(name, f)| {
                let family = serde_json::json!({
                    "materials": f.materials,
                    "translated": f.translated,
                    "variants": f.variants.len(),
                    "from_cache": f.from_cache,
                    "assumed_values": {"materials": f.assumed_materials, "textures": f.assumed_textures},
                    "not_translated": f.not_translated,
                    "missing_data": f.missing_data,
                    "stencil_only": f.stencil_only,
                    "without_parallax": {
                        "materials": f.flat_materials,
                        "variants": f.flat_variants.len(),
                        "not_translated": f.flat_not_translated,
                    },
                    "runtime_flags_missing": f.runtime_missing,
                    "reduced_generation_keys": f.reduced_generation_keys,
                    "missing_layer_files": f.missing_layer_files,
                    "graphs": f.graphs,
                });
                (name.clone(), family)
            })
            .collect();
        serde_json::json!({"version": 10, "graphs_translated": self.graphs_translated, "families": families})
    }

    /// The report as lines for the log.
    pub(crate) fn summary(&self) -> Vec<String> {
        let mut lines = vec![format!("shader graphs: {} graph files translated in this export", self.graphs_translated)];
        for (name, f) in &self.families {
            lines.push(format!(
                "shader graphs: {name}: {} of {} materials have a graph, {} variants, {} from the index",
                f.translated,
                f.materials,
                f.variants.len(),
                f.from_cache
            ));
            for (cause, materials) in &f.missing_data {
                lines.push(format!(
                    "shader graphs: {name}: {} materials use the shared missing-data group ({cause})",
                    materials.len()
                ));
            }
            if !f.stencil_only.is_empty() {
                lines.push(format!(
                    "shader graphs: {name}: {} materials only mark the stencil buffer (stencil_only: invisible)",
                    f.stencil_only.len()
                ));
            }
            if f.assumed_materials > 0 {
                let textures: Vec<String> = f.assumed_textures.iter().map(|(t, n)| format!("{t} {n}")).collect();
                lines.push(format!(
                    "shader graphs: {name}: {} materials use an assumed value for a texture with no file or a missing layer ({})",
                    f.assumed_materials,
                    textures.join(", ")
                ));
            }
            if f.flat_materials > 0 {
                lines.push(format!(
                    "shader graphs: {name}: {} materials with parallax also have a graph without parallax, {} variants",
                    f.flat_materials,
                    f.flat_variants.len()
                ));
            }
            for (flag, materials) in &f.runtime_missing {
                lines.push(format!(
                    "shader graphs: {name}: the compiled shader of {} materials does not have the runtime flag {flag}",
                    materials.len()
                ));
            }
            for (path, materials) in &f.missing_layer_files {
                lines.push(format!(
                    "shader graphs: {name}: {} materials name the layer file {path}, which is not in the game data",
                    materials.len()
                ));
            }
            for (reason, materials) in &f.flat_not_translated {
                lines.push(format!(
                    "shader graphs: {name}: no graph without parallax for {} materials: {reason}",
                    materials.len()
                ));
            }
            let prototypes = f.graphs.values().filter(|g| g.class == GraphClass::CompatibilityPrototype).count();
            if prototypes > 0 {
                lines.push(format!(
                    "shader graphs: {name}: {prototypes} new graphs are compatibility prototypes, not compiled translations"
                ));
            }
            if !f.graphs.is_empty() {
                let median = |value: fn(&GraphStats) -> usize| {
                    let mut all: Vec<usize> = f.graphs.values().map(value).collect();
                    all.sort_unstable();
                    all[all.len() / 2]
                };
                let before = |i: usize| f.graphs.values().filter(|g| g.before_encode.is_some_and(|b| b[i])).count();
                lines.push(format!(
                    "shader graphs: {name}: {} new graphs are equal to their scalar graph; median nodes: scalar {}, tidy {}; \
                     before the encode: albedo {}, normal {}, reflectance {}; {} read a 3-D texture; largest error {:.1e}",
                    f.graphs.len(),
                    median(|g| g.scalar_nodes),
                    median(|g| g.tidy_nodes),
                    before(0),
                    before(1),
                    before(2),
                    f.graphs.values().filter(|g| g.volume_textures > 0).count(),
                    f.graphs.values().map(|g| g.worst_error).fold(0.0f32, f32::max),
                ));
            }
            for (reason, materials) in &f.not_translated {
                lines.push(format!("shader graphs: {name}: no graph for {} materials: {reason}", materials.len()));
            }
        }
        lines
    }
}
