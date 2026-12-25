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
//! object (`scene_ui.rs`). The files of the export come from `package_files.rs`.
//!
//! Not yet: decals, the shadowless wrapper. The emission sampling of a glow is the add-on's: it
//! follows the lighting mode of the scene and the faces in it (`sync_emission_sampling`).

use std::collections::{BTreeMap, HashMap, HashSet};

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{
    allocate_idprop_blocks, build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc,
};
use starbreaker_nodes::{
    card_refusal, compatibility_class, to_python_json, uses_instance_wear, Canvas, Library, MaterialControls, MaterialInputs, Palette,
    TextureSlot,
};
use starbreaker_shadergraph::ShaderGraph;

use super::material_template::{has_feature, is_active, template, Template};
use super::package_files::{text, Package, ReadFiles, Sidecar};
use super::scene_ui::{missing_with_ui, MaterialUi, ObjectUis};
use super::LinkedMeshInstance;
use crate::error::Error;
use crate::shader_graph::missing_data;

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

/// How the package root counts a finished material. It does not count NoDraw.
enum Counted {
    No,
    Translated,
    /// The cause and an example.
    MissingData(String, Option<String>),
}

/// The materials that the package root counts.
#[derive(Default)]
pub(super) struct Counts {
    pub(super) translated: usize,
    /// Cause -> materials.
    pub(super) missing_data: BTreeMap<String, usize>,
    /// Cause -> the example of the material with the first name.
    pub(super) examples: BTreeMap<String, String>,
}

/// One finished material.
pub(super) struct SceneMaterial {
    tree_ptr: u64,
    tree: NodeTree,
    cull_back: bool,
    blended: bool,
    properties: Option<IdPropBlocks>,
    counted: Counted,
}

impl SceneMaterial {
    /// A material with no custom property.
    pub(super) fn plain(ptrs: &mut PtrAlloc, tree: NodeTree) -> Self {
        Self { tree_ptr: ptrs.alloc(), tree, cull_back: false, blended: false, properties: None, counted: Counted::No }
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
    slots: PaintedSlots,
    /// What became of each key, in all paints: a surface that a paint does not change is made once.
    planned: HashMap<MaterialKey, Planned>,
    /// By datablock name.
    materials: HashMap<String, SceneMaterial>,
    library: Library,
    /// Palette ID (`None`: no palette) -> scope.
    scopes: BTreeMap<Option<String>, String>,
}

/// The slots of the ship in one paint, each as (instance, slot).
#[derive(Default)]
struct PaintedSlots {
    /// The name of the finished material.
    names: HashMap<(usize, usize), String>,
    /// The slots that the add-on builds from a graph whose light does not scatter in the skin.
    plain: HashSet<(usize, usize)>,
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
    /// The add-on builds it from a graph whose light does not scatter in the skin.
    is_plain: bool,
    slots: usize,
}

impl Planned {
    fn log_line(&self) -> String {
        let Self { about, made, slots, .. } = self;
        match made {
            Ok(_) => format!("the exporter finishes material {about}, {slots} slots)"),
            Err(reason) => format!("the add-on builds material {about}, {slots} slots): {reason}"),
        }
    }
}

impl SceneMaterials {
    /// Build the material of each slot that the exporter can finish, in the paint that the ship
    /// has in the export.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let mut made = Self::default();
        made.slots = made.paint(ptrs, package, &mut ReadFiles::default(), package.palettes.equipped(), instances);
        let mut lines: Vec<_> = made.planned.values().map(Planned::log_line).collect();
        lines.sort();
        lines.iter().for_each(|line| log::debug!("[blend] {line}"));
        log::info!("[blend] scene.blend has {} finished materials", made.materials.len());
        made
    }

    /// The finished materials of the slots in one paint of the ship.
    /// `paint` is its palette. `instances` are the objects in that paint: a paint change of the add-on
    /// gives an exterior object another sidecar and palette, so the caller changes them first.
    fn paint(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, paint: Option<&str>, instances: &[LinkedMeshInstance],
    ) -> PaintedSlots {
        let placeholders: HashSet<&str> = instances.iter().flat_map(|i| &i.material_slots).map(|slot| &*slot.name).collect();
        let mut slots = PaintedSlots::default();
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
                    let is_plain = made.is_err() && read.scatters(package, path, source_id) == Some(false);
                    self.planned.insert(key.clone(), Planned { about, made, is_plain, slots: 0 });
                }
                let planned = self.planned.get_mut(&key).expect("the key is in the map");
                planned.slots += 1;
                match &planned.made {
                    Ok(name) => {
                        slots.names.insert((instance_index, slot_index), name.clone());
                    }
                    Err(_) if planned.is_plain => {
                        slots.plain.insert((instance_index, slot_index));
                    }
                    Err(_) => {}
                }
            }
        }
        slots
    }

    /// The slots of one more paint, for the tests.
    #[cfg(test)]
    pub(super) fn paint_again(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, instances: &[LinkedMeshInstance], paint: &str,
    ) -> HashMap<(usize, usize), String> {
        self.paint(ptrs, package, &mut ReadFiles::default(), Some(paint), instances).names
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
        self.slots.names.get(&(instance, slot)).map(String::as_str)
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

    /// An instance with this number of slots is part of a skin medium: one of its materials scatters
    /// light by random walk. `None`: only the add-on knows, or the medium needs a material that it builds.
    pub(super) fn is_skin(&self, instance: usize, slots: usize) -> Option<bool> {
        let (mut scatters, mut is_finished) = (false, true);
        for slot in (0..slots).map(|slot| (instance, slot)) {
            if let Some(material) = self.slots.names.get(&slot).and_then(|name| self.materials.get(name)) {
                scatters |= self.library.scatters(&material.tree);
            } else if self.slots.plain.contains(&slot) {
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

    pub(super) fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        let mut materials: Vec<_> = self.materials.iter().collect();
        materials.sort_by_key(|(name, _)| *name);
        for (_, material) in materials {
            match &material.counted {
                Counted::No => {}
                Counted::Translated => counts.translated += 1,
                Counted::MissingData(cause, example) => {
                    *counts.missing_data.entry(cause.clone()).or_default() += 1;
                    if let Some(example) = example {
                        counts.examples.entry(cause.clone()).or_insert_with(|| example.clone());
                    }
                }
            }
        }
        counts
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
        let palette_record = palette.and_then(|id| package.palettes.get(id));
        let surface = match (template, record.get(missing_data::SIDECAR_FIELD)) {
            (None, _) => Surface::NoDraw,
            (Some(_), Some(_)) if record.get("shader_graph").is_some_and(Value::is_object) => {
                return Err("missing data: the record has a graph too".into());
            }
            (Some(template), Some(missing)) => {
                let cause = missing.get("cause").and_then(Value::as_str).ok_or("missing data: the record has no cause")?;
                Surface::MissingData { template, cause }
            }
            (Some(template), None) => {
                let mut translation = Translation::read(package, record, palette_record, key.ui.picture.as_deref())?;
                translation.face = sidecar.material.as_deref().and_then(|material| package.face.as_ref()?.of_material(material, key.source_id));
                let variant = translation.variant;
                let (graph, refused) = ReadFiles::graph(graphs, package, variant).as_ref().map_err(String::clone)?;
                if let Some(reason) = refused {
                    return Err(reason.clone());
                }
                // The scope does not matter here: it is only in the name of the group.
                if let Some(reason) = translation.inputs(translation.palette("")).missing(graph) {
                    return Err(reason);
                }
                Surface::Translated { template, translation, graph }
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
        if let Surface::Translated { translation, graph, .. } = &surface {
            let files = record.get("shader_graph").and_then(|graph| graph.get("textures")).and_then(Value::as_object);
            let file = |input: &str| Some(package.files.bytes(text(files?, input)?)?.into_owned());
            self.library.add_mips(ptrs, graph, &translation.textures, file)?;
        }
        let scope = self.scope(package, palette);
        let mut identity = format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}", sidecar.path, key.source_id);
        // The add-on keeps the copy of a record with missing data apart (`_material_identity`).
        if stored.contains_key(missing_data::SIDECAR_FIELD) {
            identity += "|missing_data";
        }
        if let Some(picture) = &key.ui.picture {
            identity += &format!("|ui:{picture}");
        }
        let about = About { record: &stored, sidecar: &sidecar.path, palette, scope: &scope, identity: identity.clone() };
        let material = match surface {
            Surface::NoDraw => {
                let tree = self.library.nodraw_tree(ptrs);
                SceneMaterial { properties: allocate_idprop_blocks(ptrs, about.properties("hand_port", "nodraw")), ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::MissingData { template, cause } => {
                let tree = self.library.missing_data_tree(ptrs, cause);
                let properties = allocate_idprop_blocks(ptrs, about.properties("missing_data", template.key));
                SceneMaterial { counted: Counted::MissingData(cause.to_string(), None), properties, ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::Translated { template, translation, graph } => {
                let tree = self.library.material_tree(ptrs, graph, translation.inputs(translation.palette(&scope)));
                let material = SceneMaterial::translated(ptrs, tree, &translation, graph, template, about);
                SceneMaterial { counted: missing_on_screen.unwrap_or(Counted::Translated), ..material }
            }
        };
        Ok((name, identity, material))
    }

    fn scope(&mut self, package: &Package, palette: Option<&str>) -> String {
        self.scopes.entry(palette.map(str::to_string)).or_insert_with(|| palette_scope(package.folder_name(), palette)).clone()
    }

    /// The material of a hologram card that shows `canvas` (`_translated_card_material` in the
    /// add-on's `importer/holo_volumes.py`).
    pub(super) fn card(&mut self, ptrs: &mut PtrAlloc, package: &Package, card: &CardSource, canvas: Canvas) -> Result<SceneMaterial, String> {
        let record = card.record()?;
        let translation = Translation::read(package, record, None, None)?;
        let tree = self.library.card_tree(ptrs, &card.graph, translation.inputs(None), canvas);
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
        let translation = Translation::read(package, record, None, None)?;
        let graph = package.graph(translation.variant)?;
        if translation.textures.values().any(Option::is_none) {
            return Err("screen: a texture of the card is the UI of the object".into());
        }
        match card_refusal(&graph).or_else(|| translation.inputs(None).missing(&graph)) {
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
    textures: FxHashMap<&'r str, Option<String>>,
    slots: FxHashMap<&'r str, TextureSlot<'r>>,
    /// The face controls of a character that move its values.
    face: Option<MaterialControls<'r>>,
    cull_back: bool,
    /// The name of the package in the add-on.
    package: &'r str,
    palette: Option<&'r Map<String, Value>>,
    /// The decal of the palette: its path and its colour space.
    decal: Option<(String, &'static str)>,
}

impl<'r> Translation<'r> {
    /// `picture`: the UI on the object.
    fn read(
        package: &'r Package, record: &'r Map<String, Value>, palette: Option<&'r Map<String, Value>>, picture: Option<&str>,
    ) -> Result<Self, String> {
        let translation = record.get("shader_graph").and_then(Value::as_object).ok_or("the record has no graph")?;
        Ok(Self {
            variant: text(translation, "variant_key").ok_or("the graph has no variant key")?,
            values: translation.get("values").and_then(Value::as_object).cloned().unwrap_or_default(),
            textures: package.textures(translation, palette, is_active(record), picture)?,
            slots: package.texture_slots(translation),
            face: None,
            cull_back: record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true)),
            package: package.folder_name(),
            palette,
            decal: palette.and_then(|palette| package.palette_decal(palette)),
        })
    }

    fn palette<'t>(&'t self, scope: &'t str) -> Option<Palette<'t>> {
        let decal = self.decal.as_ref().map(|(path, color_space)| (&**path, *color_space));
        self.palette.map(|record| Palette { package: self.package, scope, record, decal })
    }

    fn inputs<'t>(&'t self, palette: Option<Palette<'t>>) -> MaterialInputs<'t> {
        MaterialInputs {
            values: &self.values, textures: &self.textures, instance_wear: DEFAULT_WEAR, cull_back: self.cull_back, palette,
            slots: &self.slots, face: self.face.as_ref(),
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

/// The family and the variant of a record, for the log.
fn shader(record: Option<&Map<String, Value>>) -> String {
    let family = record.and_then(|record| text(record, "shader_family")).unwrap_or("no family");
    let graph = record.and_then(|record| record.get("shader_graph")).and_then(Value::as_object);
    format!("{family}, {}", graph.and_then(|graph| text(graph, "variant_key")).unwrap_or("no variant"))
}
