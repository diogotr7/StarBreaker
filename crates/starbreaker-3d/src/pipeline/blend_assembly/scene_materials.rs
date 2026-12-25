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
//! Not yet: decals, palette colours, the shadowless wrapper, the picture of a screen. The
//! emission sampling of a glow is the add-on's: it follows the lighting mode of the scene and
//! the faces in it (`sync_emission_sampling`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{
    allocate_idprop_blocks, build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc,
};
use starbreaker_nodes::{
    card_refusal, compatibility_class, refusal, to_python_json, type_scatters, uses_instance_wear, Canvas, Library, MaterialControls,
    MaterialInputs, TextureSlot,
};
use starbreaker_shadergraph::ShaderGraph;

use super::material_template::{has_feature, template, Template};
use super::package_files::{text, Package, PackageFiles, Sidecar};
use super::LinkedMeshInstance;
use crate::error::Error;

/// The version of this writer. The add-on builds a material of an older version again
/// (`MATERIAL_WRITER_VERSION` in `runtime/material_handoff.py`).
const WRITER_MARK: &str = "exporter:1";
/// The add-on's schema of `starbreaker_material_identity` (`MATERIAL_IDENTITY_SCHEMA`).
const IDENTITY_SCHEMA: &str = "runtime_material_v15";
/// The scene's wear slider when the add-on opens the file.
const DEFAULT_WEAR: f64 = 0.0;
/// `MA_BL_CULL_BACKFACE_SHADOW` and `MA_BL_TRANSPARENT_SHADOW` in `Material.blend_flag`.
const CULL_BACKFACE_SHADOW: i8 = 1 << 5;
const TRANSPARENT_SHADOW: i8 = 1 << 6;
/// `surface_render_method` (`MA_SURFACE_METHOD_*`) and `blend_method` (`MA_BM_*`), as Blender
/// sets them for `DITHERED` and `BLENDED`.
const DITHERED: (i8, i8) = (0, 4);
const BLENDED: (i8, i8) = (1, 5);

/// What a finished material is made from.
enum Surface<'a> {
    /// The game does not draw it (`_build_nodraw_material`).
    NoDraw,
    /// The game does not have its data, with the cause (`_build_missing_data_material`).
    MissingData { template: Template, cause: &'a str },
    Translated { template: Template, translation: Translation<'a>, graph: &'a ShaderGraph },
}

/// The materials that the package root counts. It does not count NoDraw.
#[derive(Default)]
pub(super) struct Counts {
    pub(super) translated: usize,
    /// Cause -> materials.
    pub(super) missing_data: BTreeMap<String, usize>,
}

/// One finished material.
pub(super) struct SceneMaterial {
    tree_ptr: u64,
    tree: NodeTree,
    cull_back: bool,
    blended: bool,
    properties: Option<IdPropBlocks>,
}

impl SceneMaterial {
    /// A material with no custom property.
    pub(super) fn plain(ptrs: &mut PtrAlloc, tree: NodeTree) -> Self {
        Self { tree_ptr: ptrs.alloc(), tree, cull_back: false, blended: false, properties: None }
    }

    fn translated(ptrs: &mut PtrAlloc, tree: NodeTree, translation: &Translation, graph: &ShaderGraph, template: Template, about: About) -> Self {
        let mut properties = about.properties("translated", template.key);
        properties.extend(translation.properties(graph));
        let properties = allocate_idprop_blocks(ptrs, properties);
        Self { properties, cull_back: translation.cull_back, blended: template.blended, ..Self::plain(ptrs, tree) }
    }

    pub(super) fn write(&self, out: &mut Vec<u8>, name: &str, ptr: u64) -> Result<(), Error> {
        let properties_ptr = self.properties.as_ref().map_or(0, |p| p.root_ptr);
        let block = build_material_with_node_tree_and_properties(name, self.tree_ptr, properties_ptr);
        let shadow = if self.cull_back { CULL_BACKFACE_SHADOW } else { 0 };
        let (render_method, blend_method) = if self.blended { BLENDED } else { DITHERED };
        Record::from_bytes("Material", block)
            .i8("blend_flag", TRANSPARENT_SHADOW | shadow)
            .i8("surface_render_method", render_method)
            .i8("blend_method", blend_method)
            .write(out, b"MA\0\0", ptr);
        if let Some(properties) = &self.properties {
            write_idprop_blocks(out, properties);
        }
        let written = self.tree.write_embedded(out, ptr, self.tree_ptr);
        written.map_err(|error| Error::Other(format!("material {name}: {error}")))
    }
}

/// The finished materials of one `scene.blend`, with their groups and images.
#[derive(Default)]
pub(super) struct SceneMaterials {
    /// Slot name -> the name of its finished material.
    names: HashMap<String, String>,
    /// By name: `blender_material_name` of the record, as the add-on names it.
    materials: HashMap<String, SceneMaterial>,
    /// The slots that the add-on builds from a graph whose light does not scatter in the skin.
    plain: HashSet<String>,
    library: Library,
    /// Palette ID (`None`: no palette) -> scope.
    scopes: BTreeMap<Option<String>, String>,
    counts: Counts,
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
    pub(super) fn plan(ptrs: &mut PtrAlloc, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let mut made = Self::default();
        let files = package.files;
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
        let mut unknown: BTreeSet<&str> = BTreeSet::new();
        for (slot, _) in records.iter().filter(|(_, names)| names.contains(&None)) {
            log::debug!("[blend] the add-on builds slot {slot}: no record");
            unknown.insert(*slot);
        }
        for (name, mut wanted) in wanted {
            wanted.shares_slot_name = wanted.slots.iter().any(|(slot, _)| records[slot].len() > 1);
            let slots = &wanted.slots;
            let about = format!("{name} ({}, {} slots)", read.shader(files, &slots[0].1), slots.len());
            match made.material(ptrs, package, &mut read, &wanted) {
                Ok(material) => {
                    log::debug!("[blend] the exporter finishes material {about}");
                    made.names.extend(slots.iter().map(|(slot, _)| (slot.to_string(), name.clone())));
                    made.materials.insert(name, material);
                }
                Err(reason) => {
                    log::debug!("[blend] the add-on builds material {about}: {reason}");
                    for (slot, source) in slots {
                        if read.scatters(package, source) != Some(false) {
                            unknown.insert(*slot);
                        }
                        made.plain.insert(slot.to_string());
                    }
                }
            }
        }
        made.plain.retain(|slot| !unknown.contains(&**slot));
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
        material.write(out, name, ptr)
    }

    /// The node groups and images of the materials.
    pub(super) fn write_library(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        self.library.write(out).map_err(|error| Error::Other(format!("node groups of scene.blend: {error}")))
    }

    /// A mesh with these slots is part of a skin medium: one of its materials scatters light by
    /// random walk. `None`: only the add-on knows, or the medium needs a material that it builds.
    pub(super) fn is_skin<'n>(&self, slots: impl IntoIterator<Item = &'n str>) -> Option<bool> {
        let (mut scatters, mut is_finished) = (false, true);
        for slot in slots {
            if let Some(material) = self.names.get(slot).and_then(|name| self.materials.get(name)) {
                scatters |= self.library.scatters(&material.tree);
            } else if self.plain.contains(slot) {
                is_finished = false;
            } else {
                return None;
            }
        }
        (is_finished || !scatters).then_some(scatters)
    }

    /// No slot material is finished.
    pub(super) fn is_empty(&self) -> bool {
        self.materials.is_empty()
    }

    pub(super) fn counts(&self) -> &Counts {
        &self.counts
    }

    /// The scopes of the finished materials, for the package root.
    pub(super) fn scope_properties(&self) -> Vec<(String, IdPropValue)> {
        let mut properties = Vec::new();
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
        if wanted.has_ui && record.get("shader_graph").is_some_and(|graph| graph.get("ui_image_missing_data").is_some()) {
            return Err("missing data: the record of an object with a UI".into());
        }
        let surface = match (template, record.get("missing_data")) {
            (None, _) => Surface::NoDraw,
            (Some(_), Some(_)) if record.get("shader_graph").is_some_and(Value::is_object) => {
                return Err("missing data: the record has a graph too".into());
            }
            (Some(template), Some(missing)) => {
                let cause = missing.get("cause").and_then(Value::as_str).ok_or("missing data: the record has no cause")?;
                Surface::MissingData { template, cause }
            }
            (Some(template), None) => {
                let mut translation = Translation::read(package, record)?;
                translation.face = sidecar.material.as_deref().and_then(|material| package.face.as_ref()?.of_material(material, source.source_id));
                let variant = translation.variant;
                let (graph, refused) = ReadFiles::graph(graphs, package, variant).as_ref().map_err(String::clone)?;
                if let Some(reason) = refused {
                    return Err(reason.clone());
                }
                if let Some(reason) = translation.inputs().missing(graph) {
                    return Err(reason);
                }
                Surface::Translated { template, translation, graph }
            }
        };
        // The slots of one name share a datablock, and the add-on has one for each palette.
        if wanted.shares_slot_name || wanted.slots.iter().any(|(_, other)| (other.sidecar, other.source_id) != (source.sidecar, source.source_id)) {
            return Err("scene key: slots of one name have different records".into());
        }
        if wanted.slots.iter().any(|(_, other)| package.palette(other.palette_request) != Ok(palette)) {
            return Err("scene key: its objects have different palettes".into());
        }
        if let Surface::Translated { translation, graph, .. } = &surface {
            let files = record.get("shader_graph").and_then(|graph| graph.get("textures")).and_then(Value::as_object);
            let file = |input: &str| Some(package.files.bytes(text(files?, input)?)?.into_owned());
            self.library.add_mips(ptrs, graph, &translation.textures, file)?;
        }
        let scope = self.scope(package, palette);
        // The add-on keeps the copy of a record with missing data apart (`_material_identity`).
        let kind = if record.contains_key("missing_data") { "|missing_data" } else { "" };
        let identity = format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}{kind}", sidecar.path, source.source_id);
        let about = About { record, sidecar: &sidecar.path, palette, scope: &scope, identity };
        Ok(match surface {
            Surface::NoDraw => {
                let tree = self.library.nodraw_tree(ptrs);
                SceneMaterial { properties: allocate_idprop_blocks(ptrs, about.properties("hand_port", "nodraw")), ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::MissingData { template, cause } => {
                *self.counts.missing_data.entry(cause.to_string()).or_default() += 1;
                let tree = self.library.missing_data_tree(ptrs, cause);
                let properties = allocate_idprop_blocks(ptrs, about.properties("missing_data", template.key));
                SceneMaterial { properties, ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::Translated { template, translation, graph } => {
                self.counts.translated += 1;
                let tree = self.library.material_tree(ptrs, graph, translation.inputs());
                SceneMaterial::translated(ptrs, tree, &translation, graph, template, about)
            }
        })
    }

    fn scope(&mut self, package: &Package, palette: Option<&str>) -> String {
        self.scopes.entry(palette.map(str::to_string)).or_insert_with(|| palette_scope(package.name, palette)).clone()
    }

    /// The material of a hologram card that shows `canvas` (`_translated_card_material` in the
    /// add-on's `importer/holo_volumes.py`).
    pub(super) fn card(&mut self, ptrs: &mut PtrAlloc, package: &Package, card: &CardSource, canvas: Canvas) -> Result<SceneMaterial, String> {
        let record = card.record()?;
        let translation = Translation::read(package, record)?;
        let tree = self.library.card_tree(ptrs, &card.graph, translation.inputs(), canvas);
        // The add-on gives a card no palette, not the one of the package.
        let scope = self.scope(package, None);
        let identity = format!("{}|holo:{}", card.sidecar.path, canvas.card_id);
        let about = About { record, sidecar: &card.sidecar.path, palette: None, scope: &scope, identity };
        Ok(SceneMaterial::translated(ptrs, tree, &translation, &card.graph, card.template, about))
    }
}

/// The sidecar and the graph of a card material that the exporter can write.
pub(super) struct CardSource {
    sidecar: Sidecar,
    template: Template,
    graph: ShaderGraph,
}

impl CardSource {
    pub(super) fn read(package: &Package, path: &str) -> Result<Self, String> {
        let sidecar = package.files.sidecar(path).ok_or("the sidecar of the card is not in the export")?;
        let record = one_record(&sidecar)?;
        let template = template(record)?.ok_or("NoDraw: the material of the card")?;
        if record.contains_key("missing_data") {
            return Err("missing data: the record of the card".into());
        }
        let translation = Translation::read(package, record)?;
        let graph = package.graph(translation.variant)?;
        match card_refusal(&graph).or_else(|| translation.inputs().missing(&graph)) {
            Some(reason) => Err(reason),
            None => Ok(Self { sidecar, template, graph }),
        }
    }

    fn record(&self) -> Result<&Map<String, Value>, String> {
        one_record(&self.sidecar)
    }
}

/// The card is one surface: a material set gives no rule to pick one.
fn one_record(sidecar: &Sidecar) -> Result<&Map<String, Value>, String> {
    match &*sidecar.records {
        [record] => Ok(record),
        records => Err(format!("the sidecar of the card has {} materials", records.len())),
    }
}

/// What each finished material says of its source.
struct About<'a> {
    record: &'a Map<String, Value>,
    sidecar: &'a str,
    palette: Option<&'a str>,
    scope: &'a str,
    identity: String,
}

impl About<'_> {
    /// The custom properties that the add-on gives each material, and the writer's mark.
    fn properties(self, built_as: &str, template_key: &str) -> Vec<(String, IdPropValue)> {
        let text_property = |value: &str| IdPropValue::String(value.to_string());
        let properties = [
            ("starbreaker_material_writer", text_property(WRITER_MARK)),
            ("starbreaker_material_source", text_property(built_as)),
            ("starbreaker_shader_family", text_property(text(self.record, "shader_family").unwrap_or_default())),
            ("starbreaker_template_key", text_property(template_key)),
            ("starbreaker_palette_id", text_property(self.palette.unwrap_or("none"))),
            ("starbreaker_palette_scope", text_property(self.scope)),
            ("starbreaker_material_sidecar", text_property(self.sidecar)),
            ("starbreaker_material_identity", IdPropValue::String(self.identity)),
            ("starbreaker_submaterial_json", IdPropValue::String(to_python_json(&Value::Object(self.record.clone())))),
            ("starbreaker_surface_shader_mode", text_property("principled_first")),
            ("starbreaker_has_pom", IdPropValue::Bool(has_feature(self.record, "has_parallax_occlusion_mapping"))),
        ];
        properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
    }
}

/// What a record gives to the graph of its variant.
struct Translation<'r> {
    variant: &'r str,
    values: Map<String, Value>,
    textures: FxHashMap<&'r str, String>,
    slots: FxHashMap<&'r str, TextureSlot<'r>>,
    /// The face controls of a character that move its values.
    face: Option<MaterialControls<'r>>,
    cull_back: bool,
}

impl<'r> Translation<'r> {
    fn read(package: &Package, record: &'r Map<String, Value>) -> Result<Self, String> {
        let translation = record.get("shader_graph").and_then(Value::as_object).ok_or("the record has no graph")?;
        Ok(Self {
            variant: text(translation, "variant_key").ok_or("the graph has no variant key")?,
            values: translation.get("values").and_then(Value::as_object).cloned().unwrap_or_default(),
            textures: package.textures(translation)?,
            slots: package.texture_slots(translation),
            face: None,
            cull_back: record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true)),
        })
    }

    fn inputs(&self) -> MaterialInputs<'_> {
        MaterialInputs {
            values: &self.values, textures: &self.textures, instance_wear: DEFAULT_WEAR, cull_back: self.cull_back, slots: &self.slots,
            face: self.face.as_ref(),
        }
    }

    /// The custom properties that only a translated material has.
    fn properties(&self, graph: &ShaderGraph) -> Vec<(String, IdPropValue)> {
        let mut properties = vec![("starbreaker_translated_variant".to_string(), IdPropValue::String(self.variant.to_string()))];
        if let Some(class) = compatibility_class(graph) {
            properties.push(("starbreaker_translated_class".to_string(), IdPropValue::String(class.to_string())));
        }
        if uses_instance_wear(graph) {
            properties.push(("starbreaker_translated_wear".to_string(), IdPropValue::Double(DEFAULT_WEAR)));
        }
        properties
    }
}

/// The scope that all materials of one palette share, the same in each export.
fn palette_scope(package_name: &str, palette: Option<&str>) -> String {
    let digest = Sha256::digest(format!("{package_name}\n{}", palette.unwrap_or_default()));
    digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// Variant -> its graph, with the reason if no material of it can be written; or why it has none.
type Graphs = HashMap<String, Result<(ShaderGraph, Option<String>), String>>;

/// The files that the materials share, each read one time.
#[derive(Default)]
struct ReadFiles {
    sidecars: HashMap<String, Option<Sidecar>>,
    graphs: Graphs,
}

impl ReadFiles {
    fn sidecar<'s>(sidecars: &'s mut HashMap<String, Option<Sidecar>>, files: &PackageFiles, path: &str) -> Option<&'s Sidecar> {
        if !sidecars.contains_key(path) {
            sidecars.insert(path.to_string(), files.sidecar(path));
        }
        sidecars[path].as_ref()
    }

    fn graph<'s>(graphs: &'s mut Graphs, package: &Package, variant: &str) -> &'s Result<(ShaderGraph, Option<String>), String> {
        graphs.entry(variant.to_string()).or_insert_with(|| {
            let graph = package.graph(variant)?;
            let reason = refusal(&graph);
            Ok((graph, reason))
        })
    }

    /// The material that the add-on builds for the slot scatters light by random walk. `None`:
    /// it does not build it from a graph.
    fn scatters(&mut self, package: &Package, slot: &SlotSource) -> Option<bool> {
        let record = Self::sidecar(&mut self.sidecars, package.files, slot.sidecar)?.record(slot.source_id)?;
        let translation = record.get("shader_graph").filter(|_| !record.contains_key("missing_data"))?.as_object()?;
        let (graph, _) = Self::graph(&mut self.graphs, package, text(translation, "variant_key")?).as_ref().ok()?;
        Some(type_scatters(graph.outputs.lighting_type))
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
