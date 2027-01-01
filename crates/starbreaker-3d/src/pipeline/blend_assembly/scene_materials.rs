//! Finished materials in `scene.blend`: [`SceneMaterials`].
//!
//! The exporter makes the material of each slot from its record in the material sidecar
//! (`starbreaker-nodes`), with its custom properties and a mark (`starbreaker_material_writer`, read
//! by the add-on's `runtime/material_handoff.py`). A slot that it cannot finish keeps its placeholder
//! with no mark, and the step `materials` stays open: the add-on makes no material.
//! [`SceneMaterials::plan`] logs each material with its variant, its slots and the reason. A relief
//! decal then gets a copy of its host (`relief_hosts.rs`).
//!
//! A slot that the sidecar of a paint has no record for draws nothing in that paint (`unlisted_record`): its `.mtl` hides
//! it. One past the end of the `.mtl` has a record (`material_slots::cover_slots`).
//! A surface that the game does not draw (NoDraw) and one whose data the game does not have
//! (missing data) get their fixed group. A sky, a water, a beam and the like have no shader graph by
//! design and are made by hand (`hand_made.rs`). The other materials are their shader graph ([`Surface`]).
//!
//! [`MaterialKey`] says which slots share a material. Its palette comes from the object and
//! the paint of the ship (`scene_palettes.rs`), and the picture of a screen from the UI of the
//! object (`scene_ui.rs`). The files of the export come from `package_files.rs`, and what a
//! record gives from `material_source.rs`. The other paints of the ship go through the same code
//! (`paint_table.rs`), and so do the hair, beard and brow options of a character (`choice_table.rs`).
//!
//! Each glow gets its emission sampling when all faces are known (`glow_sampling.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::{lit_by_normal_alone, to_python_json, AirInside, Canvas, GroundFog, Library, Palette};
use starbreaker_shadergraph::ShaderGraph;

use super::decal_rules::Role;
use super::foreign_meshes::{ForeignMesh, MeshBlocks};
use super::hand_made::{is_excluded_family, HandMade, NO_GRAPH_REASON, REFUSED};
use super::material_source::{shader, unlisted_name, unlisted_record, About, CardSource, Translation};
use super::material_template::{culls_back, is_active, template, Template};
use super::package_files::{lacks_palette_decal, text, Package, ReadFiles};
use super::paint_table::PaintLook;
use super::raised_sheets::{is_opaque_panel, Panels};
use super::relief_facts::ReliefFacts;
use super::relief_hosts::Bindings;
use super::scene_ui::{missing_with_ui, MaterialUi, ObjectUis};
use super::{scene_library_blend_path, LinkedMeshInstance};
use crate::error::Error;
use crate::planet::{kind_of_model, ObjectKind};
use crate::shader_graph::{missing_data, takes_cover_with};

/// The schema of `starbreaker_material_identity`.
const IDENTITY_SCHEMA: &str = "runtime_material_v15";
/// How a relief decal draws (`PROP_MESH_DECAL_MATERIAL_MODE`), and its value without a host
/// (`RELIEF_POM_MULTIPLY_MODE`).
pub(super) const MATERIAL_MODE: &str = "starbreaker_mesh_decal_material_mode";
const MULTIPLY_MODE: &str = "relief_pom_multiply_v1";
/// `MA_BL_CULL_BACKFACE_SHADOW` and `MA_BL_TRANSPARENT_SHADOW` in `Material.blend_flag`.
const CULL_BACKFACE_SHADOW: i8 = 1 << 5;
const TRANSPARENT_SHADOW: i8 = 1 << 6;
/// `surface_render_method` (`MA_SURFACE_METHOD_*`) and `blend_method` (`MA_BM_*`), as Blender
/// sets them for `DITHERED` and `BLENDED`.
const DITHERED: (i8, i8) = (0, 4);
const BLENDED: (i8, i8) = (1, 5);

/// `NONE` of Cycles' `emission_sampling`. A new material has `AUTO`.
const NO_EMISSION_SAMPLING: i32 = 0;

/// How a material with no graph and no missing data is built (`MATERIAL_BUILT_HAND_PORT`).
const HAND_MADE: &str = "hand_port";
/// Where the addresses of the materials start in [`SceneMaterials::blocks_of`]: far above those of
/// a scene, which count up from 0x1000.
const OWN_FILE_ADDRESSES: u64 = 1 << 48;

/// What a finished material is made from.
enum Surface<'a> {
    /// The game does not draw it (`_build_nodraw_material`): the key of its template.
    NoDraw(&'static str),
    /// The game does not have its data, with the cause (`_build_missing_data_material`).
    MissingData { template: Template, cause: &'a str, example: Option<String> },
    /// Its family has no graph by design.
    HandMade { template: Template, made: HandMade<'a> },
    Translated { template: Template, translation: Translation<'a>, graph: &'a ShaderGraph },
}

/// How the package root counts a finished material. It does not count NoDraw.
pub(super) enum Counted {
    No,
    Translated,
    /// It is made by hand: the submaterial and the family.
    HandMade(String, String),
    /// The cause and an example.
    MissingData(String, Option<String>),
}

/// The materials that the package root counts.
#[derive(Default)]
pub(super) struct Counts {
    pub(super) translated: usize,
    /// The materials that are made by hand, for the report on the package root.
    pub(super) fallbacks: Vec<Value>,
    /// Cause -> materials.
    pub(super) missing_data: BTreeMap<String, usize>,
    /// Cause -> the example of the material with the first name.
    pub(super) examples: BTreeMap<String, String>,
}

/// One finished material.
pub(super) struct SceneMaterial {
    pub(super) tree_ptr: u64,
    pub(super) tree: NodeTree,
    pub(super) cull_back: bool,
    pub(super) blended: bool,
    pub(super) properties: Properties,
    /// The settings of Cycles that are not as in a new material.
    pub(super) cycles: Properties,
    pub(super) role: Role,
    pub(super) counted: Counted,
}

impl SceneMaterial {
    /// A material with no custom property.
    pub(super) fn plain(ptrs: &mut PtrAlloc, tree: NodeTree) -> Self {
        Self {
            tree_ptr: ptrs.alloc(), tree, cull_back: false, blended: false,
            properties: Properties::default(), cycles: Properties::default(), role: Role::Other, counted: Counted::No,
        }
    }

    fn translated(ptrs: &mut PtrAlloc, tree: NodeTree, translation: &Translation, graph: &ShaderGraph, template: Template, about: About) -> Self {
        let role = Role::of(about.record);
        let mut properties = about.properties("translated", template.key);
        properties.extend(translation.properties(graph));
        if role == Role::Relief {
            properties.push((MATERIAL_MODE.to_string(), IdPropValue::String(MULTIPLY_MODE.to_string())));
        }
        let properties = Properties::new(ptrs, properties);
        let mut material = Self { properties, role, cull_back: translation.cull_back, blended: template.blended, ..Self::plain(ptrs, tree) };
        if lit_by_normal_alone(graph) {
            material.set_in_cycles(ptrs, "use_bump_map_correction", IdPropValue::Bool(false));
        }
        material
    }

    /// Cycles does not send light samples to the glow.
    pub(super) fn hide_from_light_samples(&mut self, ptrs: &mut PtrAlloc) {
        self.set_in_cycles(ptrs, "emission_sampling", IdPropValue::Int(NO_EMISSION_SAMPLING));
    }

    /// Change one setting of Cycles, and keep the others.
    fn set_in_cycles(&mut self, ptrs: &mut PtrAlloc, name: &str, value: IdPropValue) {
        let mut settings = match self.cycles.values() {
            [(_, IdPropValue::Group(settings))] => settings.clone(),
            _ => Vec::new(),
        };
        settings.retain(|(own, _)| own != name);
        settings.push((name.to_string(), value));
        self.cycles = Properties::new(ptrs, vec![("cycles".to_string(), IdPropValue::Group(settings))]);
    }

    pub(super) fn write(&self, out: &mut dyn starbreaker_blend::BlendSink, name: &str, ptr: u64) -> Result<(), Error> {
        let properties_ptr = self.properties.root_ptr();
        let block = build_material_with_node_tree_and_properties(name, self.tree_ptr, properties_ptr);
        let shadow = if self.cull_back { CULL_BACKFACE_SHADOW } else { 0 };
        let (render_method, blend_method) = if self.blended { BLENDED } else { DITHERED };
        Record::from_bytes("Material", block)
            .i8("blend_flag", TRANSPARENT_SHADOW | shadow)
            .i8("surface_render_method", render_method)
            .i8("blend_method", blend_method)
            .ptr("id.system_properties", self.cycles.root_ptr())
            .write(out, b"MA\0\0", ptr);
        for properties in [&self.properties, &self.cycles].into_iter().filter_map(Properties::blocks) {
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
    pub(super) materials: HashMap<String, SceneMaterial>,
    pub(super) library: Library,
    pub(super) bindings: Bindings,
    /// The card of a hologram can lie over a relief as a light or a painted decal does.
    pub(super) has_card_cover: bool,
    /// Palette ID (`None`: no palette) -> scope.
    scopes: BTreeMap<Option<String>, String>,
}

/// The slots of the ship in one paint, each as (instance, slot).
#[derive(Default)]
pub(super) struct PaintedSlots {
    /// The name of the finished material.
    pub(super) names: HashMap<(usize, usize), String>,
    /// The number of the [`MaterialKey`]: slots with another number look different, also when they
    /// are not finished.
    pub(super) keys: HashMap<(usize, usize), usize>,
    /// The slots with no finished material whose graph has a light that does not scatter in the
    /// skin.
    plain: HashSet<(usize, usize)>,
    /// The decal slots whose material is not the last one: their host is not bound yet.
    pub(super) unbound: HashMap<(usize, usize), Unbound>,
    /// Instance -> its material sidecar and its palette.
    pub(super) looks: HashMap<usize, (Option<String>, Option<String>)>,
}

/// Why the host of a decal slot is not bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unbound {
    /// Its host is in the object, and the material of it is not finished.
    HostNotWritten,
    /// Its object has no host: another one can have it.
    OtherObject,
}

/// Everything that decides how a slot looks. Slots with one key share one finished material, and
/// no other slot has it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MaterialKey {
    /// [`Sidecar::path`].
    sidecar: String,
    source_id: u32,
    palette: Option<String>,
    ui: MaterialUi,
    /// It draws the cards of a far tree of a planet.
    is_cards: bool,
}

/// What became of the slots of one [`MaterialKey`].
pub(super) struct Planned {
    /// The place of its key in the order of planning.
    number: usize,
    /// The name in the record, the family and the variant, for the log.
    pub(super) about: String,
    /// The name of the material, or why it is not finished.
    pub(super) made: Result<String, String>,
    /// What it is for the relief decals over it, whoever builds it.
    pub(super) facts: ReliefFacts,
    /// The sidecar has a record for it.
    has_record: bool,
    /// It is a solid surface, which can be a raised sheet, whoever builds it.
    is_panel: bool,
    /// It is not finished, and its graph has a light that does not scatter in the skin.
    is_plain: bool,
    slots: usize,
}

impl Planned {
    /// A material that is not finished is a fault of the export, and a user can send the reason (WOR-4285).
    fn log_line(&self) -> (log::Level, String) {
        let Self { about, made, slots, .. } = self;
        match made {
            Ok(_) => (log::Level::Debug, format!("the exporter finishes material {about}, {slots} slots)")),
            Err(reason) => (log::Level::Warn, format!("not finished: material {about}, {slots} slots): {reason}")),
        }
    }
}

impl SceneMaterials {
    /// Build the material of each slot that the exporter can finish, in the paint that the ship
    /// has in the export.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let library = package.files.object_air.map_or_else(Library::default, |scene| Library::with_meters_per_unit(scene.meters_per_unit));
        let mut made = Self { library, ..Self::default() };
        made.slots = made.paint(ptrs, package, &mut ReadFiles::default(), None, instances);
        made.log_planned(0);
        log::info!("[blend] scene.blend has {} finished materials", made.materials.len());
        made
    }

    /// One line for each key from number `first` on, and for the decals since the last call.
    fn log_planned(&mut self, first: usize) {
        let mut lines: Vec<_> = self.planned.values().filter(|planned| planned.number >= first).map(Planned::log_line).collect();
        lines.extend(std::mem::take(&mut self.bindings).log_lines().map(|line| (log::Level::Debug, line)));
        lines.sort();
        lines.iter().for_each(|(level, line)| log::log!(*level, "[blend] {line}"));
    }

    /// The slots of the ship in the paint of the export.
    pub(super) fn slots(&self) -> &PaintedSlots {
        &self.slots
    }

    /// The slots of the ship in each of the `looks`, which are other paints of it.
    pub(super) fn paint_all(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, looks: &[PaintLook], instances: &[LinkedMeshInstance],
    ) -> Vec<PaintedSlots> {
        let (first, mut read) = (self.planned.len(), ReadFiles::default());
        let painted = looks.iter().map(|look| self.paint(ptrs, package, &mut read, Some(look), instances)).collect();
        self.log_planned(first);
        painted
    }

    /// The slots of the scene with each of these lists of its objects, which differ in their material files.
    pub(super) fn wear_all(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, worn: impl Iterator<Item = Vec<LinkedMeshInstance>>,
    ) -> Vec<PaintedSlots> {
        let (first, mut read) = (self.planned.len(), ReadFiles::default());
        let painted = worn.map(|instances| self.paint(ptrs, package, &mut read, None, &instances)).collect();
        self.log_planned(first);
        painted
    }

    /// The finished materials of the slots in one paint of the ship. `look`: `None` is the paint
    /// that the ship has in the export.
    fn paint(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, look: Option<&PaintLook>, instances: &[LinkedMeshInstance],
    ) -> PaintedSlots {
        let placeholders: HashSet<&str> = instances.iter().flat_map(|i| &i.material_slots).map(|slot| &*slot.name).collect();
        let mut slots = PaintedSlots::default();
        let uis = ObjectUis::new(instances);
        for (instance_index, instance) in instances.iter().enumerate() {
            // An object that the paint does not name keeps the look of the export.
            let (worn_sidecar, palette) = match look.and_then(|look| Some((look, look.of(instance)?))) {
                None => (
                    instance.material_sidecar.as_deref(),
                    package.palettes.resolve(instance.palette_id.as_deref(), package.palettes.equipped()),
                ),
                Some((look, (sidecar, palette))) => (sidecar, match look.palette.as_deref() {
                    None => package.palettes.resolve_with_no_paint(palette),
                    paint => package.palettes.resolve(palette, paint),
                }),
            };
            slots.looks.insert(instance_index, (worn_sidecar.map(str::to_string), palette.map(str::to_string)));
            for (slot_index, slot) in instance.material_slots.iter().enumerate() {
                let Some(path) = worn_sidecar else {
                    // Neither the mesh nor the object names a `.mtl`, so there is nothing to make for such an object.
                    log::debug!("[blend] slot {} keeps its placeholder: its object has no material file", slot.name);
                    continue;
                };
                let Some(source_id) = slot.source_id else {
                    // The slot leaves the step `materials` open. One line, not one for each paint.
                    let level = if look.is_none() { log::Level::Warn } else { log::Level::Debug };
                    log::log!(level, "[blend] not finished: slot {}: the mesh gives it no ID", slot.name);
                    continue;
                };
                let sidecar = ReadFiles::sidecar(&mut read.sidecars, package.files, path);
                let record = sidecar.and_then(|sidecar| sidecar.record(source_id));
                let key = MaterialKey {
                    sidecar: sidecar.map(|sidecar| sidecar.path.clone()).unwrap_or_default(),
                    source_id,
                    palette: palette.map(str::to_string),
                    ui: record.map(|record| MaterialUi::new(record, uis.of(instance))).unwrap_or_default(),
                    is_cards: slot.is_cards && package.files.object_air.is_some() && kind_of_model(&instance.mesh_asset) == ObjectKind::Tree,
                };
                if !self.planned.contains_key(&key) {
                    let about = format!("{} ({}", record.and_then(|r| text(r, "blender_material_name")).unwrap_or(&slot.name), shader(record));
                    let (has_record, facts) = (record.is_some(), record.map(ReliefFacts::of).unwrap_or_default());
                    let is_panel = record.is_some_and(is_opaque_panel);
                    let made = self.material(ptrs, package, read, path, instance.material_sidecar.as_deref(), &key).map(|(preferred, identity, material)| {
                        let name = self.free_name(&preferred, &identity, &placeholders);
                        self.materials.insert(name.clone(), material);
                        name
                    });
                    let is_plain = made.is_err() && read.scatters(package, path, source_id) == Some(false);
                    self.planned.insert(key.clone(), Planned { number: self.planned.len(), about, made, facts, has_record, is_panel, is_plain, slots: 0 });
                }
                let planned = self.planned.get_mut(&key).expect("the key is in the map");
                planned.slots += 1;
                slots.keys.insert((instance_index, slot_index), planned.number);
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
        self.bind_relief_hosts(ptrs, instances, &mut slots);
        slots
    }

    /// The first material of a record has the name in the record, and each other one has a hash
    /// after it.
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

    /// What became of the key with this number ([`PaintedSlots::keys`]).
    pub(super) fn planned(&self, number: usize) -> Option<&Planned> {
        self.planned.values().find(|planned| planned.number == number)
    }

    /// The numbers of the keys with a material record. A slot with no other one keeps its placeholder.
    pub(super) fn with_record(&self) -> HashSet<usize> {
        self.planned.values().filter(|planned| planned.has_record).map(|planned| planned.number).collect()
    }

    /// The solid surfaces, for the raised sheets.
    pub(super) fn panels(&self) -> Panels {
        let panels = || self.planned.values().filter(|planned| planned.is_panel);
        Panels { keys: panels().map(|planned| planned.number).collect(), names: panels().filter_map(|planned| planned.made.clone().ok()).collect() }
    }

    /// The name of the finished material of that key.
    pub(super) fn finished(&self, number: usize) -> Option<&str> {
        self.planned(number)?.made.as_ref().ok().map(String::as_str)
    }

    /// The name of the finished material of a slot. `None`: the slot keeps its placeholder.
    pub(super) fn datablock_name(&self, instance: usize, slot: usize) -> Option<&str> {
        self.slots.names.get(&(instance, slot)).map(String::as_str)
    }

    /// What the decal of a slot still needs.
    pub(super) fn unbound(&self, instance: usize, slot: usize) -> Option<Unbound> {
        self.slots.unbound.get(&(instance, slot)).copied()
    }

    /// The datablock of this name: the finished material, or a placeholder.
    pub(super) fn write(&self, out: &mut dyn starbreaker_blend::BlendSink, name: &str, ptr: u64) -> Result<(), Error> {
        let Some(material) = self.materials.get(name) else {
            Record::from_bytes("Material", build_material_with_node_tree_and_properties(name, 0, 0)).write(out, b"MA\0\0", ptr);
            return Ok(());
        };
        material.write(out, name, ptr)
    }

    /// The datablocks of these finished materials with all that they use, for a file of their own. `meshes`: new
    /// meshes for the same file, each with the materials of its added slots, which are in `names`. Also gives their names.
    pub(super) fn blocks_of(&self, names: &[&str], meshes: &[(&ForeignMesh, &[Option<String>])]) -> Result<(Vec<u8>, Vec<String>), Error> {
        // The groups and images take their addresses from the plan of the scene, so these are free.
        let mut ptrs = PtrAlloc::new(OWN_FILE_ADDRESSES);
        let materials = || names.iter().map(|name| (*name, &self.materials[*name]));
        let mut out = Vec::new();
        let mut addresses: HashMap<&str, u64> = HashMap::new();
        for (name, material) in materials() {
            let ptr = ptrs.alloc();
            material.write(&mut out, name, ptr)?;
            addresses.insert(name, ptr);
        }
        let mut mesh_blocks = MeshBlocks::default();
        let mesh_names = meshes.iter().map(|(mesh, added)| {
            let slots: Vec<u64> = added.iter().map(|name| name.as_ref().map_or(0, |name| addresses[&**name])).collect();
            mesh_blocks.add_for_item(&mut ptrs, mesh, &slots)
        });
        let mesh_names = mesh_names.collect();
        mesh_blocks.write(&mut out, &mut ptrs)?;
        let library = self.library.write_used_by(&mut out, materials().map(|(_, material)| &material.tree));
        library.map_err(|error| Error::Other(format!("node groups of {names:?}: {error}")))?;
        Ok((out, mesh_names))
    }

    /// The node groups and images of the materials.
    pub(super) fn write_library(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        self.library.write(out).map_err(|error| Error::Other(format!("node groups of scene.blend: {error}")))
    }

    /// An instance with this number of slots is part of a skin medium: one of its materials scatters
    /// light by random walk. `None`: that is not known, or the medium needs a material that is not
    /// finished.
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

    /// The materials of the paint of the export: the add-on counts no hidden paint.
    pub(super) fn counts(&self) -> Counts {
        self.counts_of(&self.slots)
    }

    /// The materials that the slots of one paint are made from. A decal counts, and its copy does not.
    pub(super) fn counts_of(&self, slots: &PaintedSlots) -> Counts {
        let mut counts = Counts::default();
        let used: HashSet<usize> = slots.keys.values().copied().collect();
        let names = self.planned.values().filter(|planned| used.contains(&planned.number)).filter_map(|planned| planned.made.as_ref().ok());
        let mut materials: Vec<_> = names.map(|name| (name, &self.materials[name])).collect();
        materials.sort_by_key(|(name, _)| *name);
        for (name, material) in materials {
            match &material.counted {
                Counted::No => {}
                Counted::Translated => counts.translated += 1,
                Counted::HandMade(submaterial, family) => counts.fallbacks.push(json!({
                    "material": name, "submaterial": submaterial, "family": family, "source": HAND_MADE, "reason": NO_GRAPH_REASON,
                })),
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

    /// The scope of each palette. `None`: no palette.
    pub(super) fn scopes(&self) -> &BTreeMap<Option<String>, String> {
        &self.scopes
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

    /// Put the materials of the objects of a planet behind its air. It is the last change of the materials: the haze is a glow, and
    /// the passes before it look for the glow of the surface.
    pub(super) fn put_behind_air(&mut self, ptrs: &mut PtrAlloc, package: &Package) {
        let Some(object_air) = package.files.object_air else { return };
        let light = scene_library_blend_path(package.name, &object_air.image);
        let fog_map = object_air.fog_map.as_deref().map(|path| scene_library_blend_path(package.name, path));
        let fog = object_air.air.fog.zip(fog_map.as_deref()).map(|(fog, map)| GroundFog { map, ..fog });
        let air = AirInside { light: &light, fog, ..object_air.air };
        // The addresses follow the order, so an export gives the same file each time.
        let mut materials: Vec<_> = self.materials.iter_mut().collect();
        materials.sort_by_key(|(name, _)| *name);
        for (_, material) in materials {
            if self.library.put_behind_air(ptrs, &mut material.tree, &air) {
                // Only the camera sees the haze. Cycles would take each leaf for a lamp.
                material.hide_from_light_samples(ptrs);
            }
        }
    }

    /// The name in the record, the identity and the material of `key`, or why it cannot be made.
    /// `path`: the sidecar as the instance names it. `own`: the one that it has in the export.
    fn material(
        &mut self, ptrs: &mut PtrAlloc, package: &Package, read: &mut ReadFiles, path: &str, own: Option<&str>, key: &MaterialKey,
    ) -> Result<(String, String, SceneMaterial), String> {
        let ReadFiles { sidecars, graphs } = read;
        let own_record = own.and_then(|own| ReadFiles::sidecar(sidecars, package.files, own)?.record(key.source_id));
        let unlisted = unlisted_record(key.source_id, own_record.and_then(|record| text(record, "submaterial_name")).unwrap_or_default());
        let sidecar = ReadFiles::sidecar(sidecars, package.files, path).ok_or("the sidecar is not in the export")?;
        let (record, name) = match sidecar.record(key.source_id) {
            Some(record) => (record, text(record, "blender_material_name").unwrap_or_default().to_string()),
            None => (&unlisted, unlisted_name(&sidecar.path, &unlisted)),
        };
        if name.is_empty() {
            return Err("the record has no material name".into());
        }
        let template = template(record);
        let record_key = text(record, "record_key").filter(|key| !key.is_empty()).ok_or("the record has no key")?;
        let palette = key.palette.as_deref();
        if key.ui.is_of_same_mesh {
            return Err("screen: only a child of the scene with this mesh has a UI".into());
        }
        let palette_record = palette.and_then(|id| package.palettes.get(id));
        let surface = match (template, record.get(missing_data::SIDECAR_FIELD)) {
            (None, _) => Surface::NoDraw("nodraw"),
            // Only a decal gets here inactive (`hidden_when_untranslated`): with no source it draws nothing.
            (Some(template), _) if !is_active(record) && !has_source(record, palette_record) => Surface::NoDraw(template.key),
            (Some(_), Some(_)) if record.get("shader_graph").is_some_and(Value::is_object) => {
                return Err("missing data: the record has a graph too".into());
            }
            (Some(template), Some(missing)) => {
                let cause = missing.get("cause").and_then(Value::as_str).ok_or("missing data: the record has no cause")?;
                Surface::MissingData { template, cause, example: None }
            }
            (Some(template), None) if !record.get("shader_graph").is_some_and(Value::is_object) => {
                if is_excluded_family(record) {
                    Surface::HandMade { template, made: HandMade::read(package, record, template, palette_record.is_some())? }
                } else {
                    let example = format!("{}: {NO_GRAPH_REASON}", text(record, "submaterial_name").unwrap_or_default());
                    Surface::MissingData { template, cause: REFUSED, example: Some(example) }
                }
            }
            (Some(template), None) => {
                let mut translation = Translation::read(package, record, palette_record, key.ui.picture.as_deref())?;
                translation.face = sidecar.material.as_deref().and_then(|material| package.face.as_ref()?.of_material(material, key.source_id));
                translation.shrinks_textures = package.files.object_air.is_some() && takes_cover(record);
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
            if translation.shrinks_textures {
                for reason in self.library.add_smaller_textures(ptrs, graph, &translation.inputs(None), file) {
                    log::warn!("[blend] {name} has its full size at any distance: {reason}");
                }
            }
        }
        let scope = self.scope(package, palette);
        let mut identity = format!("{IDENTITY_SCHEMA}|{}|{}|{record_key}|{scope}", sidecar.path, key.source_id);
        // The copy of a record with missing data has an identity of its own.
        if stored.contains_key(missing_data::SIDECAR_FIELD) {
            identity += "|missing_data";
        }
        if let Some(picture) = &key.ui.picture {
            identity += &format!("|ui:{picture}");
        }
        if key.is_cards {
            identity += "|cards";
        }
        let about = About { record: &stored, sidecar: &sidecar.path, palette, scope: &scope, identity: identity.clone() };
        let material = match surface {
            Surface::NoDraw(template_key) => {
                let tree = self.library.nodraw_tree(ptrs);
                SceneMaterial { properties: Properties::new(ptrs, about.properties(HAND_MADE, template_key)), ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::HandMade { template, made } => {
                let field = |name| text(record, name).unwrap_or_default().to_string();
                let counted = Counted::HandMade(field("submaterial_name"), field("shader_family"));
                let decal = palette_record.and_then(|palette| package.palette_decal(palette));
                let decal = decal.as_ref().map(|(path, color_space)| (&**path, *color_space));
                let palette = palette_record.map(|record| Palette { package: package.folder_name(), scope: &scope, record, decal });
                let tree = made.tree(&mut self.library, ptrs, palette);
                let properties = Properties::new(ptrs, about.properties(HAND_MADE, template.key));
                SceneMaterial { counted, properties, cull_back: culls_back(record), blended: template.blended, ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::MissingData { template, cause, example } => {
                let tree = self.library.missing_data_tree(ptrs, cause);
                let properties = Properties::new(ptrs, about.properties("missing_data", template.key));
                SceneMaterial { counted: Counted::MissingData(cause.to_string(), example), properties, ..SceneMaterial::plain(ptrs, tree) }
            }
            Surface::Translated { template, translation, graph } => {
                let mut tree = self.library.material_tree(ptrs, graph, translation.inputs(translation.palette(&scope)));
                // Grass keeps its exact shadows, and has its light on both sides already.
                let cards = package.files.object_air.filter(|_| key.is_cards && graph.outputs.grass.is_none());
                if let Some(scene) = cards {
                    if !lit_by_normal_alone(graph) {
                        self.library.light_cards_by_normal(ptrs, &mut tree);
                    }
                    self.library.add_shadow_gap(ptrs, &mut tree, scene.shadow_texel);
                }
                let mut material = SceneMaterial::translated(ptrs, tree, &translation, graph, template, about);
                if cards.is_some() {
                    material.set_in_cycles(ptrs, "use_bump_map_correction", IdPropValue::Bool(false));
                }
                SceneMaterial { counted: missing_on_screen.unwrap_or(Counted::Translated), ..material }
            }
        };
        Ok((name, identity, material))
    }

    fn scope(&mut self, package: &Package, palette: Option<&str>) -> String {
        self.scopes.entry(palette.map(str::to_string)).or_insert_with(|| palette_scope(package.folder_name(), palette)).clone()
    }

    /// The material of a hologram card that shows `canvas` (`holo_volumes.rs`).
    pub(super) fn card(&mut self, ptrs: &mut PtrAlloc, package: &Package, card: &CardSource, canvas: Canvas) -> Result<SceneMaterial, String> {
        let record = card.record()?;
        let translation = Translation::read(package, record, None, None)?;
        self.has_card_cover |= ReliefFacts::of(record).material.cover.is_some();
        let tree = self.library.card_tree(ptrs, &card.graph, translation.inputs(None), canvas);
        // A card has no palette, not the one of the package.
        let scope = self.scope(package, None);
        let identity = format!("{}|holo:{}", card.sidecar.path, canvas.card_id);
        let about = About { record, sidecar: &card.sidecar.path, palette: None, scope: &scope, identity };
        Ok(SceneMaterial::translated(ptrs, tree, &translation, &card.graph, card.template, about))
    }
}

/// The material can have a cover, such as snow, that lies on it by the slope of its bumps ([`takes_cover_with`]).
fn takes_cover(record: &Map<String, Value>) -> bool {
    let tokens = record.get("decoded_feature_flags").and_then(|flags| flags.get("tokens")).and_then(Value::as_array);
    let flags: String = tokens.into_iter().flatten().filter_map(Value::as_str).map(|token| format!("%{token}")).collect();
    text(record, "shader_family").is_some_and(|family| takes_cover_with(family, &flags))
}

/// The record has a graph, and each texture that the palette gives it.
fn has_source(record: &Map<String, Value>, palette: Option<&Map<String, Value>>) -> bool {
    let graph = record.get("shader_graph").and_then(Value::as_object);
    graph.is_some_and(|graph| !lacks_palette_decal(graph, palette))
}

/// The scope that all materials of one palette share, the same in each export.
fn palette_scope(package_name: &str, palette: Option<&str>) -> String {
    let digest = Sha256::digest(format!("{package_name}\n{}", palette.unwrap_or_default()));
    digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}
