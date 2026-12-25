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
//! [`MaterialKey`] says which slots share a material. Its palette comes from the object and
//! the paint of the ship (`scene_palettes.rs`), and the picture of a screen from the UI of the
//! object (`scene_ui.rs`).
//!
//! Not yet: decals, the shadowless wrapper, mip images, characters. The emission sampling of a
//! glow is the add-on's: it follows the lighting mode of the scene and the faces in it
//! (`sync_emission_sampling`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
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
use starbreaker_nodes::{compatibility_class, refusal, to_python_json, uses_instance_wear, Library, MaterialInputs, Palette};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::material_template::{has_feature, is_active, template, Template};
use super::scene_palettes::Palettes;
use super::scene_ui::{missing_with_ui, MaterialUi, ObjectUis};
use super::{scene_library_blend_path, LinkedMeshInstance};
use crate::decomposed::ExistingAssetPaths;
use crate::error::Error;
use crate::pipeline::ExportedFile;
use crate::shader_graph::textures::{PALETTE_DECAL_TEXTURE, RENDER_TO_TEXTURE};
use crate::shader_graph::{graph_path, missing_data};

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
    /// The folder and the paths of the files whose bytes this export has on disk already.
    /// Their [`ExportedFile`] is empty.
    streamed: Option<(&'a Path, &'a HashSet<String>)>,
}

impl<'a> PackageFiles<'a> {
    /// `files`: what this export writes. `existing`: the paths that it uses from the export
    /// root as they are, and `loader` reads one of them.
    pub(super) fn new(
        files: impl IntoIterator<Item = &'a ExportedFile>, existing: Option<&'a ExistingAssetPaths>, loader: Option<Loader<'a>>,
        root: Option<&'a Path>, streamed: Option<(&'a Path, &'a HashSet<String>)>,
    ) -> Self {
        Self {
            files: files.into_iter().map(|file| (&*file.relative_path, file)).collect(),
            existing: existing.into_iter().flat_map(|paths| paths.values()).map(|path| &**path).collect(),
            loader,
            root,
            streamed,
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
    /// The cause and an example.
    MissingData(String, Option<String>),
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
    /// (Instance, slot) -> the name of its finished material.
    names: HashMap<(usize, usize), String>,
    /// What became of each key, in all paints: a surface that a paint does not change is made once.
    planned: HashMap<MaterialKey, Planned>,
    /// By datablock name.
    materials: HashMap<String, SceneMaterial>,
    library: Library,
    /// Palette ID (`None`: no palette) -> scope.
    scopes: BTreeMap<Option<String>, String>,
}

/// Everything that decides how a slot looks. Slots with one key share one finished material, and
/// no other slot has it. The add-on's side is `material_for_submaterial` in `importer/materials.py`.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MaterialKey {
    /// [`Sidecar::path`].
    sidecar: String,
    source_id: u32,
    palette: Option<String>,
    ui: MaterialUi,
}

/// What became of the slots of one [`MaterialKey`].
struct Planned {
    /// The name in the record, the family and the variant, for the log.
    about: String,
    /// The name of the material, or why the add-on builds it.
    made: Result<String, String>,
    slots: usize,
}

impl Planned {
    fn log_line(&self) -> String {
        let Self { about, made, slots } = self;
        match made {
            Ok(_) => format!("the exporter finishes material {about}, {slots} slots)"),
            Err(reason) => format!("the add-on builds material {about}, {slots} slots): {reason}"),
        }
    }
}

impl SceneMaterials {
    /// Build the material of each slot that the exporter can finish, in the paint that the ship
    /// has in the export.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package_name: &str, instances: &[LinkedMeshInstance], files: &PackageFiles) -> Self {
        let mut made = Self::default();
        let Some(package) = Package::read(package_name, files) else { return made };
        made.names = made.paint(ptrs, &package, &mut ReadFiles::default(), package.palettes.equipped(), instances);
        let mut lines: Vec<_> = made.planned.values().map(Planned::log_line).collect();
        lines.sort();
        lines.iter().for_each(|line| log::debug!("[blend] {line}"));
        log::info!("[blend] scene.blend has {} finished materials", made.materials.len());
        made
    }

    /// The finished materials of the slots in one paint of the ship: (instance, slot) -> name.
    /// `paint` is its palette. `instances` are the objects in that paint: a paint change of the add-on
    /// gives an exterior object another sidecar and palette, so the caller changes them first.
    fn paint(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, paint: Option<&str>, instances: &[LinkedMeshInstance],
    ) -> HashMap<(usize, usize), String> {
        let placeholders: HashSet<&str> = instances.iter().flat_map(|i| &i.material_slots).map(|slot| &*slot.name).collect();
        let mut names = HashMap::new();
        let uis = ObjectUis::new(instances);
        for (instance_index, instance) in instances.iter().enumerate() {
            let palette = package.palettes.resolve(instance.palette_id.as_deref(), paint);
            for (slot_index, slot) in instance.material_slots.iter().enumerate() {
                let Some((path, source_id)) = instance.material_sidecar.as_deref().zip(slot.source_id) else {
                    log::debug!("[blend] the add-on builds slot {}: no record", slot.name);
                    continue;
                };
                let sidecar = ReadFiles::sidecar(&mut read.sidecars, package.files, path);
                let record = sidecar.and_then(|sidecar| sidecar.record(source_id));
                let key = MaterialKey {
                    sidecar: sidecar.map(|sidecar| sidecar.path.clone()).unwrap_or_default(),
                    source_id,
                    palette: palette.map(str::to_string),
                    ui: record.map(|record| MaterialUi::new(record, uis.of(instance))).unwrap_or_default(),
                };
                if !self.planned.contains_key(&key) {
                    let about = format!("{} ({}", record.and_then(|r| text(r, "blender_material_name")).unwrap_or(&slot.name), shader(record));
                    let made = self.material(ptrs, package, read, path, &key).map(|(preferred, identity, material)| {
                        let name = self.free_name(&preferred, &identity, &placeholders);
                        self.materials.insert(name.clone(), material);
                        name
                    });
                    self.planned.insert(key.clone(), Planned { about, made, slots: 0 });
                }
                let planned = self.planned.get_mut(&key).expect("the key is in the map");
                planned.slots += 1;
                if let Ok(name) = &planned.made {
                    names.insert((instance_index, slot_index), name.clone());
                }
            }
        }
        names
    }

    /// The slots of one more paint, for the tests.
    #[cfg(test)]
    pub(super) fn paint_again(
        &mut self, ptrs: &mut PtrAlloc, package_name: &str, instances: &[LinkedMeshInstance], files: &PackageFiles, paint: &str,
    ) -> HashMap<(usize, usize), String> {
        let package = Package::read(package_name, files).unwrap();
        self.paint(ptrs, &package, &mut ReadFiles::default(), Some(paint), instances)
    }

    /// As the add-on's `_material_name`: the first material of a record has the name in the
    /// record, and each other one has a hash after it.
    fn free_name(&self, preferred: &str, identity: &str, placeholders: &HashSet<&str>) -> String {
        let taken = |name: &str| self.materials.contains_key(name) || placeholders.contains(name);
        if !taken(preferred) {
            return preferred.to_string();
        }
        let digest = Sha256::digest(identity);
        let suffix: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
        let name = format!("{preferred}#{suffix}");
        let numbered = (1..).map(|number| format!("{name}.{number:03}"));
        std::iter::once(name.clone()).chain(numbered).find(|name| !taken(name)).expect("the numbers have no end")
    }

    /// The name of the finished material of a slot. `None`: the slot keeps its placeholder.
    pub(super) fn datablock_name(&self, instance: usize, slot: usize) -> Option<&str> {
        self.names.get(&(instance, slot)).map(String::as_str)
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
        // Cause -> the material with the first name, and its example.
        let mut examples: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
        for (name, material) in &self.materials {
            match &material.counted {
                Counted::No => {}
                Counted::Translated => translated += 1,
                Counted::MissingData(cause, example) => {
                    *missing_data.entry(cause).or_default() += 1;
                    if let Some(example) = example {
                        let first = examples.entry(cause).or_insert((name, example));
                        *first = (*first).min((name, example));
                    }
                }
            }
        }
        let examples: Map<String, Value> = examples.into_iter().map(|(cause, (_, example))| (cause.to_string(), json!(example))).collect();
        let report = json!({"translated": translated, "fallbacks": [], "missing_data": missing_data, "missing_data_examples": examples});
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

    /// The name in the record, the identity and the material of `key`, or why the add-on builds it.
    /// `path`: the sidecar as the instance names it.
    fn material(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, path: &str, key: &MaterialKey,
    ) -> Result<(String, String, SceneMaterial), String> {
        let ReadFiles { sidecars, graphs } = read;
        let sidecar = ReadFiles::sidecar(sidecars, package.files, path).ok_or("the sidecar is not in the export")?;
        let record = sidecar.record(key.source_id).ok_or("the sidecar has no record for the slot")?;
        let name = text(record, "blender_material_name").filter(|name| !name.is_empty()).ok_or("the record has no material name")?.to_string();
        let template = template(record)?;
        let record_key = text(record, "record_key").filter(|key| !key.is_empty()).ok_or("the record has no key")?;
        let palette = key.palette.as_deref();

        if key.ui.is_of_same_mesh {
            return Err("screen: only another object with this mesh has a UI".into());
        }
        let translation = record.get("shader_graph").and_then(Value::as_object);
        let scope = palette_scope(package.folder_name(), palette);
        let palette_record = palette.and_then(|id| package.palettes.get(id));
        let decal = palette_record.and_then(|record| package.palette_decal(record));
        let (textures, no_values);
        let surface = match (template, record.get(missing_data::SIDECAR_FIELD), translation) {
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
                textures = package.textures(translation, palette_record, is_active(record), key.ui.picture.as_deref())?;
                no_values = Map::new();
                let values = translation.get("values").and_then(Value::as_object).unwrap_or(&no_values);
                let cull_back = record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true));
                let inputs = MaterialInputs {
                    values,
                    textures: &textures,
                    instance_wear: DEFAULT_WEAR,
                    cull_back,
                    palette: palette_record.map(|record| Palette {
                        package: package.folder_name(),
                        scope: &scope,
                        record,
                        decal: decal.as_ref().map(|(path, color_space)| (&**path, *color_space)),
                    }),
                };
                if let Some(reason) = inputs.missing(graph) {
                    return Err(reason);
                }
                Surface::Translated { template, variant, graph, inputs }
            }
        };
        // As `submaterial_for_ui_object`: the record of an object with a UI has the missing data too.
        let mut stored = record.clone();
        let mut missing_on_screen = None;
        if let Some(missing) = missing_with_ui(record).filter(|_| key.ui.has_missing_data) {
            let cause = missing.get("cause").and_then(Value::as_str).ok_or("missing data: the record has no cause")?;
            let example = missing.get("reason").and_then(Value::as_str).filter(|reason| !reason.is_empty());
            let example = example.map(|reason| format!("{}: {reason}", text(record, "submaterial_name").unwrap_or_default()));
            missing_on_screen = Some(Counted::MissingData(cause.to_string(), example));
            stored.insert(missing_data::SIDECAR_FIELD.to_string(), missing.clone());
        }
        self.scopes.insert(palette.map(str::to_string), scope.clone());

        let (built_as, template_key) = match &surface {
            Surface::NoDraw => ("hand_port", "nodraw"),
            Surface::MissingData { template, .. } => ("missing_data", *template),
            Surface::Translated { template, .. } => ("translated", template.key),
        };
        let mut identity = format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}", sidecar.path, key.source_id);
        // The add-on keeps the copy of a record with missing data apart (`_material_identity`).
        if stored.contains_key(missing_data::SIDECAR_FIELD) {
            identity += "|missing_data";
        }
        if let Some(picture) = &key.ui.picture {
            identity += &format!("|ui:{picture}");
        }
        let text_property = |value: &str| IdPropValue::String(value.to_string());
        let mut properties = vec![
            ("starbreaker_material_writer", text_property(WRITER_MARK)),
            ("starbreaker_material_source", text_property(built_as)),
            ("starbreaker_shader_family", text_property(text(record, "shader_family").unwrap_or_default())),
            ("starbreaker_template_key", text_property(template_key)),
            ("starbreaker_palette_id", text_property(palette.unwrap_or("none"))),
            ("starbreaker_palette_scope", text_property(&scope)),
            ("starbreaker_material_sidecar", text_property(&sidecar.path)),
            ("starbreaker_material_identity", text_property(&identity)),
            ("starbreaker_submaterial_json", IdPropValue::String(to_python_json(&Value::Object(stored)))),
            ("starbreaker_surface_shader_mode", text_property("principled_first")),
            ("starbreaker_has_pom", IdPropValue::Bool(has_feature(record, "has_parallax_occlusion_mapping"))),
        ];
        let (counted, tree, cull_back, blended) = match surface {
            Surface::NoDraw => (Counted::No, self.library.nodraw_tree(ptrs), false, false),
            Surface::MissingData { cause, .. } => {
                (Counted::MissingData(cause.to_string(), None), self.library.missing_data_tree(ptrs, cause), false, false)
            }
            Surface::Translated { template, variant, graph, inputs } => {
                properties.push(("starbreaker_translated_variant", text_property(variant)));
                if let Some(class) = compatibility_class(graph) {
                    properties.push(("starbreaker_translated_class", text_property(class)));
                }
                if uses_instance_wear(graph) {
                    properties.push(("starbreaker_translated_wear", IdPropValue::Double(DEFAULT_WEAR)));
                }
                (missing_on_screen.unwrap_or(Counted::Translated), self.library.material_tree(ptrs, graph, inputs), inputs.cull_back, template.blended)
            }
        };
        let properties = properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect();
        let (tree_ptr, properties) = (ptrs.alloc(), allocate_idprop_blocks(ptrs, properties));
        Ok((name, identity, SceneMaterial { counted, tree_ptr, tree, cull_back, blended, properties }))
    }
}

/// The scope that all materials of one palette share, the same in each export.
fn palette_scope(package_name: &str, palette: Option<&str>) -> String {
    let digest = Sha256::digest(format!("{package_name}\n{}", palette.unwrap_or_default()));
    digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// The family and the variant of a record, for the log.
fn shader(record: Option<&Map<String, Value>>) -> String {
    let family = record.and_then(|record| text(record, "shader_family")).unwrap_or("no family");
    let graph = record.and_then(|record| record.get("shader_graph")).and_then(Value::as_object);
    format!("{family}, {}", graph.and_then(|graph| text(graph, "variant_key")).unwrap_or("no variant"))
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
        serde_json::from_slice(&self.bytes(path)?).ok()
    }

    fn bytes(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some((folder, _)) = self.streamed.filter(|(_, paths)| paths.contains(path)) {
            return std::fs::read(export_path::file(folder, path, false).ok()?).ok().map(Cow::Owned);
        }
        if let Some(file) = self.files.get(path) {
            return Some(Cow::Borrowed(&file.bytes));
        }
        let loaded = self.loader.and_then(|loader| loader(path));
        loaded.or_else(|| std::fs::read(export_path::file(self.root?, path, false).ok()?).ok()).map(Cow::Owned)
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
    /// Its folder below `Packages/`, which can be in a folder of its own (`<tag>/<ship>`).
    name: &'a str,
    files: &'a PackageFiles<'a>,
    palettes: Palettes,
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
        let palettes = Palettes::read(&manifest("palettes.json")?, root.get("palette_id").and_then(Value::as_str))?;
        Some(Self { name, files, palettes })
    }

    /// The name of the package in the add-on (`PackageBundle.package_name`).
    fn folder_name(&self) -> &'a str {
        self.name.rsplit('/').next().unwrap_or(self.name)
    }

    /// The decal texture of a palette, as the images of `scene.blend` name it, with its colour
    /// space. `None`: the export has no file of it.
    fn palette_decal(&self, palette: &Map<String, Value>) -> Option<(String, &'static str)> {
        let path = decal_texture(palette)?;
        if !self.files.has(path) {
            return None;
        }
        let linear = self.files.bytes(path).is_some_and(|png| has_linear_colors(&png));
        Some((scene_library_blend_path(self.name, path), if linear { "Linear Rec.709" } else { "sRGB" }))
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

    /// The path of each texture, as the images of `scene.blend` name it. `None`: an image with
    /// all channels 0. `picture`: the UI on the object.
    fn textures<'t>(
        &self, translation: &'t Map<String, Value>, palette: Option<&Map<String, Value>>, is_active: bool, picture: Option<&str>,
    ) -> Result<FxHashMap<&'t str, Option<String>>, String> {
        let textures = translation.get("textures").and_then(Value::as_object).into_iter().flatten();
        textures
            .map(|(input, path)| {
                let path = path.as_str().unwrap_or_default();
                let file = match path {
                    // An object that no UI draws into has an empty render target.
                    RENDER_TO_TEXTURE => picture.filter(|path| self.files.has(path)),
                    PALETTE_DECAL_TEXTURE => match palette.and_then(decal_texture) {
                        None if is_active && palette.is_some_and(has_no_decal) => None,
                        None => return Err(format!("palette: texture `{input}` is its decal, and it has none")),
                        file => file,
                    },
                    _ => Some(path),
                };
                if let Some(path) = file.filter(|path| !self.files.has(path)) {
                    return Err(format!("texture `{input}`: no file {path}"));
                }
                Ok((&**input, file.map(|path| scene_library_blend_path(self.name, path))))
            })
            .collect()
    }
}

/// The decal texture of a palette (`decal_texture` of the add-on's `PaletteRecord`).
fn decal_texture(palette: &Map<String, Value>) -> Option<&str> {
    let decal = palette.get("decal")?;
    ["export_path", "source_path"].into_iter().filter_map(|field| decal.get(field)?.as_str()).find(|path| !path.is_empty())
}

/// The game's palette names no decal texture (`palette_authors_no_decal`). A record that does not
/// say so has missing data.
fn has_no_decal(palette: &Map<String, Value>) -> bool {
    palette.get("decal").is_some_and(|decal| decal.get("source_path").is_some()) && decal_texture(palette).is_none()
}

/// The mark that the exporter puts in a PNG of linear colours, a `gAMA` chunk of 1.0
/// (`png_color_encoding` in the add-on's `image_encoding.py`).
fn has_linear_colors(png: &[u8]) -> bool {
    let Some(mut chunks) = png.strip_prefix(b"\x89PNG\r\n\x1a\n") else { return false };
    while let Some((length, rest)) = chunks.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let (Some(kind), Some(data)) = (rest.get(..4), rest.get(4..).and_then(|rest| rest.get(..length))) else { return false };
        match kind {
            b"gAMA" => return data == 100_000_u32.to_be_bytes(),
            b"sRGB" | b"IDAT" | b"IEND" => return false,
            _ => chunks = rest.get(4 + length + 4..).unwrap_or_default(),
        }
    }
    false
}
