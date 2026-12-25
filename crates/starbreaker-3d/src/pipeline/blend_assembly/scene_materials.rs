//! Finished materials in `scene.blend`: [`SceneMaterials`].
//!
//! The add-on builds the material of each slot from its record in the material sidecar.
//! Here the exporter builds the ones that it can (`starbreaker-nodes`), with the custom
//! properties that the add-on gives a finished material, and marks them
//! (`starbreaker_material_writer`): the add-on keeps the slot
//! (`runtime/material_handoff.py`). Each other slot keeps its placeholder with no mark, and
//! the add-on builds it as before. [`SceneMaterials::plan`] logs each material with its
//! variant, its slots and the reason.
//!
//! A surface that the game does not draw (NoDraw) and one whose data the game does not have
//! (missing data) get their fixed group. The other materials are their shader graph ([`Surface`]).
//!
//! Not yet: decals, palette colours, the shadowless wrapper, mip images, the picture of a
//! screen, characters. The emission sampling of a glow is the add-on's: it follows the
//! lighting mode of the scene and the faces in it (`sync_emission_sampling`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{
    allocate_idprop_blocks, build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc,
};
use starbreaker_common::export_path;
use starbreaker_nodes::{compatibility_class, refusal, to_python_json, uses_instance_wear, Library, MaterialInputs};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::material_template::{has_feature, template, Template};
use super::{scene_library_blend_path, LinkedMeshInstance};
use crate::decomposed::ExistingAssetPaths;
use crate::error::Error;
use crate::pipeline::ExportedFile;
use crate::shader_graph::graph_path;
use crate::shader_graph::textures::{PALETTE_DECAL_TEXTURE, RENDER_TO_TEXTURE};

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
/// `surface_render_method` (`MA_SURFACE_METHOD_*`) and `blend_method` (`MA_BM_*`), as Blender
/// sets them for `DITHERED` and `BLENDED`.
const DITHERED: (i8, i8) = (0, 4);
const BLENDED: (i8, i8) = (1, 5);

type Loader<'a> = &'a (dyn Fn(&str) -> Option<Vec<u8>> + Sync);

/// The files of the export that the materials are made from.
pub(super) struct PackageFiles<'a> {
    files: HashMap<&'a str, &'a ExportedFile>,
    /// The paths that are in the export root from an earlier export.
    existing: HashSet<&'a str>,
    loader: Option<Loader<'a>>,
    /// The export root. A graph or a texture that is there is not written again, also when the
    /// export overwrites its other files (`shader_graph`).
    root: Option<&'a Path>,
}

impl<'a> PackageFiles<'a> {
    /// `files`: what this export writes. `existing`: the paths that it uses from the export
    /// root as they are, and `loader` reads one of them.
    pub(super) fn new(
        files: impl IntoIterator<Item = &'a ExportedFile>, existing: Option<&'a ExistingAssetPaths>, loader: Option<Loader<'a>>,
        root: Option<&'a Path>,
    ) -> Self {
        Self {
            files: files.into_iter().map(|file| (&*file.relative_path, file)).collect(),
            existing: existing.into_iter().flat_map(|paths| paths.values()).map(|path| &**path).collect(),
            loader,
            root,
        }
    }
}

/// What a finished material is made from.
enum Surface<'a> {
    /// The game does not draw it (`_build_nodraw_material`).
    NoDraw,
    /// The game does not have its data, with the cause (`_build_missing_data_material`).
    MissingData { template: &'static str, cause: &'a str },
    Translated { template: Template, variant: &'a str, graph: &'a ShaderGraph, inputs: MaterialInputs<'a> },
}

/// How the package root counts a finished material. It does not count NoDraw.
enum Counted {
    No,
    Translated,
    MissingData(String),
}

/// One finished material.
struct SceneMaterial {
    counted: Counted,
    tree_ptr: u64,
    tree: NodeTree,
    cull_back: bool,
    blended: bool,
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
/// must have the same record and palette here.
struct SlotSource<'a> {
    sidecar: &'a str,
    source_id: u32,
    palette_request: Option<&'a str>,
}

/// The slots that want the material of one name.
#[derive(Default)]
struct Wanted<'a> {
    /// Slot name and source.
    slots: Vec<(&'a str, SlotSource<'a>)>,
    /// One of the objects has a UI.
    has_ui: bool,
    /// A slot name of these is also the one of another record. One placeholder cannot become
    /// two materials.
    shares_slot_name: bool,
}

impl SceneMaterials {
    /// Build the material of each slot that the exporter can finish.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package_name: &str, instances: &[LinkedMeshInstance], files: &PackageFiles) -> Self {
        let mut made = Self::default();
        let Some(package) = Package::read(package_name, files) else { return made };
        let mut read = ReadFiles::default();
        // Slot name -> the records that its slots want (`None`: a slot with no record).
        let mut records: BTreeMap<&str, BTreeSet<Option<String>>> = BTreeMap::new();
        let mut wanted: BTreeMap<String, Wanted> = BTreeMap::new();
        for instance in instances {
            for slot in &instance.material_slots {
                let source = instance.material_sidecar.as_deref().zip(slot.source_id).map(|(sidecar, source_id)| SlotSource {
                    sidecar,
                    source_id,
                    palette_request: instance.palette_id.as_deref(),
                });
                let name = source.as_ref().and_then(|source| read.material_name(files, source));
                if let (Some(source), Some(name)) = (source, &name) {
                    let wanted = wanted.entry(name.clone()).or_default();
                    wanted.slots.push((&slot.name, source));
                    wanted.has_ui |= !instance.ui_bindings.is_empty();
                }
                records.entry(&slot.name).or_default().insert(name);
            }
        }
        for (slot, _) in records.iter().filter(|(_, names)| names.contains(&None)) {
            log::debug!("[blend] the add-on builds slot {slot}: no record");
        }
        for (name, mut wanted) in wanted {
            wanted.shares_slot_name = wanted.slots.iter().any(|(slot, _)| records[slot].len() > 1);
            let slots = &wanted.slots;
            let about = format!("{name} ({}, {} slots)", read.shader(files, &slots[0].1), slots.len());
            match made.material(ptrs, &package, &mut read, &wanted) {
                Ok(material) => {
                    log::debug!("[blend] the exporter finishes material {about}");
                    made.names.extend(slots.iter().map(|(slot, _)| (slot.to_string(), name.clone())));
                    made.materials.insert(name, material);
                }
                Err(reason) => log::debug!("[blend] the add-on builds material {about}: {reason}"),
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
        let (render_method, blend_method) = if material.blended { BLENDED } else { DITHERED };
        Record::from_bytes("Material", block)
            .i8("blend_flag", TRANSPARENT_SHADOW | shadow)
            .i8("surface_render_method", render_method)
            .i8("blend_method", blend_method)
            .write(out, b"MA\0\0", ptr);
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
        let (mut translated, mut missing_data) = (0, BTreeMap::<&str, u32>::new());
        for material in self.materials.values() {
            match &material.counted {
                Counted::No => {}
                Counted::Translated => translated += 1,
                Counted::MissingData(cause) => *missing_data.entry(cause).or_default() += 1,
            }
        }
        let report = json!({"translated": translated, "fallbacks": [], "missing_data": missing_data, "missing_data_examples": {}});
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
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, wanted: &Wanted,
    ) -> Result<SceneMaterial, String> {
        let (_, source) = wanted.slots.first().ok_or("no slot")?;
        let ReadFiles { sidecars, graphs } = read;
        let sidecar = ReadFiles::sidecar(sidecars, package.files, source.sidecar).ok_or("the sidecar is not in the export")?;
        let record = sidecar.record(source.source_id).ok_or("the sidecar has no record for the slot")?;
        let template = template(record)?;
        let record_key = text(record, "record_key").filter(|key| !key.is_empty()).ok_or("the record has no key")?;
        let palette = package.palette(source.palette_request)?;

        if wanted.has_ui && template.is_some_and(|template| template.is_screen) {
            return Err("screen: its picture is the UI of the object".into());
        }
        let translation = record.get("shader_graph").and_then(Value::as_object);
        if wanted.has_ui && translation.is_some_and(|translation| translation.contains_key("ui_image_missing_data")) {
            return Err("missing data: the record of an object with a UI".into());
        }
        let (textures, no_values);
        let surface = match (template, record.get("missing_data"), translation) {
            (None, ..) => Surface::NoDraw,
            (Some(template), Some(missing), None) => {
                let cause = missing.get("cause").and_then(Value::as_str).ok_or("missing data: the record has no cause")?;
                Surface::MissingData { template: template.key, cause }
            }
            (Some(_), Some(_), Some(_)) => return Err("missing data: the record has a graph too".into()),
            (Some(_), None, None) => return Err("the record has no graph".into()),
            (Some(template), None, Some(translation)) => {
                if translation.contains_key("slot_defaults") {
                    return Err("face controls: the graph has `slot_defaults`".into());
                }
                let variant = text(translation, "variant_key").ok_or("the graph has no variant key")?;
                let graph = graphs.entry(variant.to_string()).or_insert_with(|| package.graph(variant)).as_ref().map_err(String::clone)?;
                textures = package.textures(translation)?;
                no_values = Map::new();
                let values = translation.get("values").and_then(Value::as_object).unwrap_or(&no_values);
                let cull_back = record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true));
                let inputs = MaterialInputs { values, textures: &textures, instance_wear: DEFAULT_WEAR, cull_back };
                if let Some(reason) = inputs.missing(graph) {
                    return Err(reason);
                }
                Surface::Translated { template, variant, graph, inputs }
            }
        };
        // The slots of one name share a datablock, and the add-on has one for each palette.
        if wanted.shares_slot_name || wanted.slots.iter().any(|(_, other)| (other.sidecar, other.source_id) != (source.sidecar, source.source_id)) {
            return Err("scene key: slots of one name have different records".into());
        }
        if wanted.slots.iter().any(|(_, other)| package.palette(other.palette_request) != Ok(palette)) {
            return Err("scene key: its objects have different palettes".into());
        }
        let scope = self.scopes.entry(palette.map(str::to_string)).or_insert_with(|| palette_scope(package.name, palette)).clone();

        let (built_as, template_key) = match &surface {
            Surface::NoDraw => ("hand_port", "nodraw"),
            Surface::MissingData { template, .. } => ("missing_data", *template),
            Surface::Translated { template, .. } => ("translated", template.key),
        };
        // The add-on keeps the copy of a record with missing data apart (`_material_identity`).
        let kind = if record.contains_key("missing_data") { "|missing_data" } else { "" };
        let text_property = |value: &str| IdPropValue::String(value.to_string());
        let mut properties = vec![
            ("starbreaker_material_writer", text_property(WRITER_MARK)),
            ("starbreaker_material_source", text_property(built_as)),
            ("starbreaker_shader_family", text_property(text(record, "shader_family").unwrap_or_default())),
            ("starbreaker_template_key", text_property(template_key)),
            ("starbreaker_palette_id", text_property(palette.unwrap_or("none"))),
            ("starbreaker_palette_scope", text_property(&scope)),
            ("starbreaker_material_sidecar", text_property(&sidecar.path)),
            (
                "starbreaker_material_identity",
                IdPropValue::String(format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}{kind}", sidecar.path, source.source_id)),
            ),
            ("starbreaker_submaterial_json", IdPropValue::String(to_python_json(&Value::Object(record.clone())))),
            ("starbreaker_surface_shader_mode", text_property("principled_first")),
            ("starbreaker_has_pom", IdPropValue::Bool(has_feature(record, "has_parallax_occlusion_mapping"))),
        ];
        let (counted, tree, cull_back, blended) = match surface {
            Surface::NoDraw => (Counted::No, self.library.nodraw_tree(ptrs), false, false),
            Surface::MissingData { cause, .. } => {
                (Counted::MissingData(cause.to_string()), self.library.missing_data_tree(ptrs, cause), false, false)
            }
            Surface::Translated { template, variant, graph, inputs } => {
                properties.push(("starbreaker_translated_variant", text_property(variant)));
                if let Some(class) = compatibility_class(graph) {
                    properties.push(("starbreaker_translated_class", text_property(class)));
                }
                if uses_instance_wear(graph) {
                    properties.push(("starbreaker_translated_wear", IdPropValue::Double(DEFAULT_WEAR)));
                }
                (Counted::Translated, self.library.material_tree(ptrs, graph, inputs), inputs.cull_back, template.blended)
            }
        };
        let properties = properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect();
        let (tree_ptr, properties) = (ptrs.alloc(), allocate_idprop_blocks(ptrs, properties));
        Ok(SceneMaterial { counted, tree_ptr, tree, cull_back, blended, properties })
    }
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

    /// The family and the variant of a slot, for the log.
    fn shader(&mut self, files: &PackageFiles, slot: &SlotSource) -> String {
        let record = Self::sidecar(&mut self.sidecars, files, slot.sidecar).and_then(|sidecar| sidecar.record(slot.source_id));
        let family = record.and_then(|record| text(record, "shader_family")).unwrap_or("no family");
        let graph = record.and_then(|record| record.get("shader_graph")).and_then(Value::as_object);
        format!("{family}, {}", graph.and_then(|graph| text(graph, "variant_key")).unwrap_or("no variant"))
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
        if let Some(file) = self.files.get(path) {
            return serde_json::from_slice(&file.bytes).ok();
        }
        let loaded = self.loader.and_then(|loader| loader(path));
        let bytes = loaded.or_else(|| std::fs::read(export_path::file(self.root?, path, false).ok()?).ok())?;
        serde_json::from_slice(&bytes).ok()
    }

    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.existing.contains(path) || self.is_in_root(path)
    }

    fn is_in_root(&self, path: &str) -> bool {
        let file = self.root.and_then(|root| export_path::file(root, path, false).ok());
        file.is_some_and(|file| export_path::file_exists(&file).unwrap_or(false))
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
                match path {
                    PALETTE_DECAL_TEXTURE => return Err(format!("palette: texture `{input}` is its decal")),
                    RENDER_TO_TEXTURE => return Err(format!("screen: texture `{input}` is the UI of the object")),
                    _ if !self.files.has(path) => return Err(format!("texture `{input}`: no file {path}")),
                    _ => {}
                }
                Ok((&**input, scene_library_blend_path(self.name, path)))
            })
            .collect()
    }
}
