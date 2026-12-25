//! Finished materials in `scene.blend`: [`SceneMaterials`].
//!
//! The add-on builds the material of each slot from its record in the material sidecar.
//! Here the exporter builds the ones that it can (`starbreaker-nodes`), with the custom
//! properties that the add-on gives a finished material, and marks them
//! (`starbreaker_material_writer`): the add-on keeps the slot
//! (`runtime/material_handoff.py`). Each other slot keeps its placeholder with no mark, and
//! the add-on builds it as before. [`SceneMaterials::plan`] logs the reason.
//!
//! Not yet: decals, glow, palette colours, screens, NoDraw, POM, characters.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{
    allocate_idprop_blocks, build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc,
};
use starbreaker_nodes::{refusal, to_python_json, uses_instance_wear, Library, MaterialInputs};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::{scene_library_blend_path, LinkedMeshInstance};
use crate::decomposed::ExistingAssetPaths;
use crate::error::Error;
use crate::pipeline::ExportedFile;
use crate::shader_graph::graph_path;

/// The version of this writer. The add-on builds a material of an older version again
/// (`MATERIAL_WRITER_VERSION` in `runtime/material_handoff.py`).
const WRITER_MARK: &str = "exporter:1";
/// The add-on's schema of `starbreaker_material_identity` (`MATERIAL_IDENTITY_SCHEMA`).
const IDENTITY_SCHEMA: &str = "runtime_material_v15";
/// No pass of the add-on is done yet, but some slots are: `runtime/material_handoff.py`.
const READY: &str = r#"{"passes": {}, "schema": 1}"#;
/// The scene's wear slider when the add-on opens the file.
const DEFAULT_WEAR: f64 = 0.0;
/// `MA_BL_CULL_BACKFACE_SHADOW` and `MA_BL_TRANSPARENT_SHADOW` in `Material.blend_flag`.
const CULL_BACKFACE_SHADOW: i8 = 1 << 5;
const TRANSPARENT_SHADOW: i8 = 1 << 6;
/// Shader families that `template_plan_for_submaterial` gives the template
/// `physical_surface` and an opaque blend mode, when the material has no feature of its own.
const PLAIN_SURFACE_FAMILIES: [&str; 2] = ["HardSurface", "Illum"];

type Loader<'a> = &'a (dyn Fn(&str) -> Option<Vec<u8>> + Sync);

/// The files of the export that the materials are made from.
pub(super) struct PackageFiles<'a> {
    files: HashMap<&'a str, &'a ExportedFile>,
    /// The paths that are in the export root from an earlier export.
    existing: HashSet<&'a str>,
    loader: Option<Loader<'a>>,
}

impl<'a> PackageFiles<'a> {
    /// `files`: what this export writes. `existing`: the paths that it uses from the export
    /// root as they are, and `loader` reads one of them.
    pub(super) fn new(
        files: impl IntoIterator<Item = &'a ExportedFile>, existing: Option<&'a ExistingAssetPaths>, loader: Option<Loader<'a>>,
    ) -> Self {
        Self {
            files: files.into_iter().map(|file| (&*file.relative_path, file)).collect(),
            existing: existing.into_iter().flat_map(|paths| paths.values()).map(|path| &**path).collect(),
            loader,
        }
    }
}

/// One finished material.
struct SceneMaterial {
    tree_ptr: u64,
    tree: NodeTree,
    cull_back: bool,
    properties: Option<IdPropBlocks>,
}

/// The finished materials of one `scene.blend`, with their groups and images.
#[derive(Default)]
pub(super) struct SceneMaterials {
    /// Slot name -> the name of its finished material.
    names: HashMap<String, String>,
    /// By name: `blender_material_name` of the record, as the add-on names it.
    materials: HashMap<String, SceneMaterial>,
    library: Library,
    /// Palette ID (`None`: no palette) -> scope.
    scopes: BTreeMap<Option<String>, String>,
}

/// What decides the material of a slot. The slots of one record share one datablock, so they
/// must be equal here.
#[derive(PartialEq)]
struct SlotSource<'a> {
    sidecar: &'a str,
    source_id: u32,
    palette_request: Option<&'a str>,
    has_ui: bool,
}

impl SceneMaterials {
    /// Build the material of each slot that the exporter can finish.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package_name: &str, instances: &[LinkedMeshInstance], files: &PackageFiles) -> Self {
        let mut made = Self::default();
        let Some(package) = Package::read(package_name, files) else { return made };
        let mut read = ReadFiles::default();
        // Slot name -> the records that its slots want (`None`: a slot with no record).
        let mut records: BTreeMap<&str, BTreeSet<Option<String>>> = BTreeMap::new();
        let mut wanted: BTreeMap<String, Vec<(&str, SlotSource)>> = BTreeMap::new();
        for instance in instances {
            for slot in &instance.material_slots {
                let source = instance.material_sidecar.as_deref().zip(slot.source_id).map(|(sidecar, source_id)| SlotSource {
                    sidecar,
                    source_id,
                    palette_request: instance.palette_id.as_deref(),
                    has_ui: !instance.ui_bindings.is_empty(),
                });
                let name = source.as_ref().and_then(|source| read.material_name(files, source));
                if let (Some(source), Some(name)) = (source, &name) {
                    wanted.entry(name.clone()).or_default().push((&slot.name, source));
                }
                records.entry(&slot.name).or_default().insert(name);
            }
        }
        for (slot, _) in records.iter().filter(|(_, names)| names.contains(&None)) {
            log::debug!("[blend] the add-on builds slot {slot}: no record");
        }
        for (name, slots) in wanted {
            // The slots of one name share a placeholder, so they get the same material or none.
            let material = if slots.iter().any(|(slot, _)| records[slot].len() > 1) {
                Err("slots with one name have different records".into())
            } else {
                made.material(ptrs, &package, &mut read, &slots)
            };
            match material {
                Ok(material) => {
                    made.names.extend(slots.iter().map(|(slot, _)| (slot.to_string(), name.clone())));
                    made.materials.insert(name, material);
                }
                Err(reason) => log::debug!("[blend] the add-on builds material {name}: {reason}"),
            }
        }
        log::info!("[blend] scene.blend has {} finished materials", made.materials.len());
        made
    }

    /// The name of the datablock that a slot of this name uses.
    pub(super) fn datablock_name<'n>(&'n self, slot_name: &'n str) -> &'n str {
        self.names.get(slot_name).map_or(slot_name, String::as_str)
    }

    /// The datablock of this name: the finished material, or a placeholder.
    pub(super) fn write(&self, out: &mut Vec<u8>, name: &str, ptr: u64) -> Result<(), Error> {
        let Some(material) = self.materials.get(name) else {
            Record::from_bytes("Material", build_material_with_node_tree_and_properties(name, 0, 0)).write(out, b"MA\0\0", ptr);
            return Ok(());
        };
        let properties_ptr = material.properties.as_ref().map_or(0, |p| p.root_ptr);
        let block = build_material_with_node_tree_and_properties(name, material.tree_ptr, properties_ptr);
        let shadow = if material.cull_back { CULL_BACKFACE_SHADOW } else { 0 };
        Record::from_bytes("Material", block).i8("blend_flag", TRANSPARENT_SHADOW | shadow).write(out, b"MA\0\0", ptr);
        if let Some(properties) = &material.properties {
            write_idprop_blocks(out, properties);
        }
        let written = material.tree.write_embedded(out, ptr, material.tree_ptr);
        written.map_err(|error| Error::Other(format!("material {name}: {error}")))
    }

    /// The node groups and images of the materials.
    pub(super) fn write_library(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        self.library.write(out).map_err(|error| Error::Other(format!("node groups of scene.blend: {error}")))
    }

    /// What the package root says of the materials. A file with no finished material has nothing.
    pub(super) fn root_properties(&self) -> Vec<(String, IdPropValue)> {
        if self.materials.is_empty() {
            return Vec::new();
        }
        // The add-on adds the materials that it builds to these counts (`with_exporter_report`).
        let report = json!({"translated": self.materials.len(), "fallbacks": [], "missing_data": {}, "missing_data_examples": {}});
        let mut properties = vec![
            ("starbreaker_ready".to_string(), IdPropValue::String(READY.to_string())),
            ("starbreaker_translation_report".to_string(), IdPropValue::String(to_python_json(&report))),
        ];
        if let Some(scope) = self.scopes.get(&None) {
            properties.push(("starbreaker_palette_scope".to_string(), IdPropValue::String(scope.clone())));
        }
        let scopes: Map<String, Value> =
            self.scopes.iter().filter_map(|(palette, scope)| Some((palette.clone()?, json!(scope)))).collect();
        if !scopes.is_empty() {
            let scopes = to_python_json(&Value::Object(scopes));
            properties.push(("starbreaker_palette_scope_map".to_string(), IdPropValue::String(scopes)));
        }
        properties
    }

    fn material(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, slots: &[(&str, SlotSource)],
    ) -> Result<SceneMaterial, String> {
        let (_, source) = slots.first().ok_or("no slot")?;
        if slots.iter().any(|(_, other)| other != source) {
            return Err("its slots have different records, palettes or UI".into());
        }
        if source.has_ui {
            return Err("the object has a UI".into());
        }
        let ReadFiles { sidecars, graphs } = read;
        let sidecar = ReadFiles::sidecar(sidecars, package.files, source.sidecar).ok_or("the sidecar is not in the export")?;
        let record = sidecar.record(source.source_id).ok_or("the sidecar has no record for the slot")?;
        let record_key = plain_surface_key(record)?;
        let palette = package.palette(source.palette_request)?;

        let translation = record.get("shader_graph").and_then(Value::as_object).ok_or("the record has no graph")?;
        if let Some(field) = ["without_parallax", "slot_defaults"].into_iter().find(|field| translation.contains_key(*field)) {
            return Err(format!("the graph has `{field}`"));
        }
        let variant = text(translation, "variant_key").ok_or("the graph has no variant key")?;
        let graph = graphs.entry(variant.to_string()).or_insert_with(|| package.graph(variant)).as_ref().map_err(String::clone)?;
        let textures = package.textures(translation)?;
        let no_values = Map::new();
        let values = translation.get("values").and_then(Value::as_object).unwrap_or(&no_values);
        let cull_back = record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true));
        let inputs = MaterialInputs { values, textures: &textures, instance_wear: DEFAULT_WEAR, cull_back };
        if let Some(reason) = inputs.missing(graph) {
            return Err(reason);
        }
        let scope = self.scopes.entry(palette.map(str::to_string)).or_insert_with(|| palette_scope(package.name, palette)).clone();

        let tree = self.library.material_tree(ptrs, graph, inputs);
        let text_property = |value: &str| IdPropValue::String(value.to_string());
        let mut properties = vec![
            ("starbreaker_material_writer", text_property(WRITER_MARK)),
            ("starbreaker_material_source", text_property("translated")),
            ("starbreaker_translated_variant", text_property(variant)),
            ("starbreaker_shader_family", text_property(text(record, "shader_family").unwrap_or_default())),
            ("starbreaker_template_key", text_property("physical_surface")),
            ("starbreaker_palette_id", text_property(palette.unwrap_or("none"))),
            ("starbreaker_palette_scope", text_property(&scope)),
            ("starbreaker_material_sidecar", text_property(&sidecar.path)),
            (
                "starbreaker_material_identity",
                IdPropValue::String(format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}", sidecar.path, source.source_id)),
            ),
            ("starbreaker_submaterial_json", IdPropValue::String(to_python_json(&Value::Object(record.clone())))),
            ("starbreaker_surface_shader_mode", text_property("principled_first")),
            ("starbreaker_has_pom", IdPropValue::Bool(false)),
        ];
        if uses_instance_wear(graph) {
            properties.push(("starbreaker_translated_wear", IdPropValue::Double(DEFAULT_WEAR)));
        }
        let properties = properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect();
        Ok(SceneMaterial { tree_ptr: ptrs.alloc(), tree, cull_back, properties: allocate_idprop_blocks(ptrs, properties) })
    }
}

/// The record key of a material that needs no decal, screen, glass or POM rule and draws something.
fn plain_surface_key(record: &Map<String, Value>) -> Result<&str, String> {
    let state = record.get("activation_state").and_then(|state| state.get("state")).and_then(Value::as_str);
    if state != Some("active") {
        return Err("the material is not active".into());
    }
    if let Some(field) = ["stencil_only", "missing_data"].into_iter().find(|field| record.contains_key(*field)) {
        return Err(format!("the record has `{field}`"));
    }
    let family = text(record, "shader_family").unwrap_or_default();
    if !PLAIN_SURFACE_FAMILIES.contains(&family) {
        return Err(format!("shader family {family}"));
    }
    let flags = record.get("decoded_feature_flags").ok_or("the record has no feature flags")?;
    for flag in ["has_decal", "has_stencil_map", "has_parallax_occlusion_mapping"] {
        if flags.get(flag) != Some(&Value::Bool(false)) {
            return Err(format!("feature `{flag}`"));
        }
    }
    text(record, "record_key").filter(|key| !key.is_empty()).ok_or_else(|| "the record has no key".into())
}

/// The scope that all materials of one palette share, the same in each export.
fn palette_scope(package_name: &str, palette: Option<&str>) -> String {
    let digest = Sha256::digest(format!("{package_name}\n{}", palette.unwrap_or_default()));
    digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

fn text<'r>(record: &'r Map<String, Value>, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// The files that the materials share, each read one time.
#[derive(Default)]
struct ReadFiles {
    sidecars: HashMap<String, Option<Sidecar>>,
    /// Variant -> its graph, or why no material of it can be written.
    graphs: HashMap<String, Result<ShaderGraph, String>>,
}

impl ReadFiles {
    fn sidecar<'s>(sidecars: &'s mut HashMap<String, Option<Sidecar>>, files: &PackageFiles, path: &str) -> Option<&'s Sidecar> {
        if !sidecars.contains_key(path) {
            sidecars.insert(path.to_string(), files.sidecar(path));
        }
        sidecars[path].as_ref()
    }

    /// The name that the add-on gives the material of the slot.
    fn material_name(&mut self, files: &PackageFiles, slot: &SlotSource) -> Option<String> {
        let record = Self::sidecar(&mut self.sidecars, files, slot.sidecar)?.record(slot.source_id)?;
        text(record, "blender_material_name").filter(|name| !name.is_empty()).map(str::to_string)
    }
}

/// One material sidecar.
struct Sidecar {
    /// `normalized_export_relative_path`, which the add-on uses as the sidecar's name.
    path: String,
    records: Vec<Map<String, Value>>,
}

impl Sidecar {
    fn record(&self, index: u32) -> Option<&Map<String, Value>> {
        self.records.iter().find(|record| record.get("index").and_then(Value::as_u64) == Some(u64::from(index)))
    }
}

impl PackageFiles<'_> {
    pub(super) fn json(&self, path: &str) -> Option<Value> {
        match self.files.get(path) {
            Some(file) => serde_json::from_slice(&file.bytes).ok(),
            None => serde_json::from_slice(&(self.loader?)(path)?).ok(),
        }
    }

    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.existing.contains(path)
    }

    fn sidecar(&self, path: &str) -> Option<Sidecar> {
        let Value::Object(mut root) = self.json(path)? else { return None };
        let canonical = text(&root, "normalized_export_relative_path").filter(|path| !path.is_empty()).unwrap_or(path).to_string();
        let Some(Value::Array(records)) = root.remove("submaterials") else { return None };
        let records = records.into_iter().filter_map(|record| if let Value::Object(record) = record { Some(record) } else { None });
        Some(Sidecar { path: canonical, records: records.collect() })
    }
}

/// The parts of the package's manifests that a material needs.
struct Package<'a> {
    name: &'a str,
    files: &'a PackageFiles<'a>,
    root_palette: Option<String>,
    /// Palette ID -> role, in the order of `palettes.json`.
    palettes: Vec<(String, Option<String>)>,
}

impl<'a> Package<'a> {
    /// `None`: the package has no manifest, or is a character. The face controls of a
    /// character change its materials, so the add-on builds them.
    fn read(name: &'a str, files: &'a PackageFiles<'a>) -> Option<Self> {
        let manifest = |file: &str| files.json(&format!("Packages/{name}/{file}"));
        let scene = manifest("scene.json")?;
        let root = scene.get("root_entity")?;
        if root.get("character").is_some_and(|character| !character.is_null()) {
            return None;
        }
        let palettes = manifest("palettes.json")?;
        let palettes = palettes.get("palettes")?.as_array()?.iter();
        let palettes = palettes.filter_map(|palette| {
            let field = |name: &str| palette.get(name).and_then(Value::as_str).map(str::to_string);
            Some((field("id")?, field("role")))
        });
        let root_palette = root.get("palette_id").and_then(Value::as_str).map(str::to_string);
        Some(Self { name, files, root_palette, palettes: palettes.collect() })
    }

    /// The palette of a surface that asks for `request` (`resolved_palette_id` in the
    /// add-on's `palette.py`). The search for a palette with a similar name is not here.
    fn palette(&self, request: Option<&str>) -> Result<Option<&str>, String> {
        let find = |id: &str| self.palettes.iter().find(|(palette, _)| palette == id);
        let requests = [request, self.root_palette.as_deref()];
        if let Some(request) = requests.into_iter().flatten().find(|id| !id.is_empty()) {
            return find(request).map(|(id, _)| Some(&**id)).ok_or_else(|| format!("palette {request} is found by a similar name"));
        }
        let default = self.palettes.iter().find(|(_, role)| role.as_deref() == Some("no_palette_default"));
        Ok(default.map(|(id, _)| &**id))
    }

    /// The graph of the variant, if a material of it can be written.
    fn graph(&self, variant: &str) -> Result<ShaderGraph, String> {
        let path = graph_path(variant);
        let graph = self.files.json(&path).ok_or_else(|| format!("{path} is not in the export"))?;
        let graph = parse_graph_value(graph).map_err(|error| format!("{path}: {error}"))?;
        if graph.variant_key != variant {
            return Err(format!("{path} is for another variant"));
        }
        match refusal(&graph) {
            Some(reason) => Err(reason),
            None => Ok(graph),
        }
    }

    /// The path of each texture, as the images of `scene.blend` name it.
    fn textures<'t>(&self, translation: &'t Map<String, Value>) -> Result<FxHashMap<&'t str, String>, String> {
        let textures = translation.get("textures").and_then(Value::as_object).into_iter().flatten();
        textures
            .map(|(input, path)| {
                let path = path.as_str().unwrap_or_default();
                if !self.files.has(path) {
                    // Also `$RenderToTexture` and the decal of the palette, which are no files.
                    return Err(format!("texture `{input}`: no file {path}"));
                }
                Ok((&**input, scene_library_blend_path(self.name, path)))
            })
            .collect()
    }
}
