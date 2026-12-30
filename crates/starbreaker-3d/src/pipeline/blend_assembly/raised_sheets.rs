//! The raised opaque sheets of `scene.blend` that cast no shadow, in every paint: [`FoundSheets::find`], the port of
//! the add-on's `importer/raised_sheets.py` at the tag `last-material-builder`, which has the rule and its reason
//! (WOR-3324).
//!
//! Paint stripes can be opaque sheets a few millimetres above the panel. `starbreaker_blend::raised_sheets`
//! finds the slots with such a sheet, in each mesh object and in each decal mesh of the projected decals.
//! Such a slot of the object draws a copy of its material that casts no shadow ([`raised_copy`]). The mesh
//! and the original material stay, so other slots with that material keep their shadow.
//!
//! The pass comes after the relief decals over other objects and the projected decals, and draws on their
//! result. A sheet whose material is not finished keeps its placeholder, and all others have their copies:
//! [`FoundSheets::lost`] has the reason, and the pass stays open. An error is one for which the file has nothing of it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;
use serde_json::{Map, Value};
use starbreaker_blend::raised_sheets::{largest_scale, raised_sheet_slots};
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::Library;

use super::decal_rules::Role;
use super::foreign_hosts::read_meshes;
use super::material_source::{IDENTITY, WRITER};
use super::package_files::text;
use super::projected_decals::{FoundDecals, MeshOf, Scene};
use super::scene_materials::{Counted, PaintedSlots, SceneMaterial, SceneMaterials};
use super::LinkedMeshInstance;

/// The families of solid panels and paint (`_PANEL_FAMILIES`).
const PANEL_FAMILIES: [&str; 5] = ["HardSurface", "Illum", "Layer", "LayerBlend", "LayerBlend_V2"];
/// The copies of a decal have one of these in their name (`DECAL_HOST_VARIANT_MARKERS`).
const DECAL_COPY_NAMES: [&str; 4] = ["__decal_", "__host_mat_", "__host_rgb_", "__host_"];
const COPY_NAME: &str = "__raised_sheet";
/// On a copy: the name of its material (`PROP_RAISED_SHEET_SOURCE`).
const SOURCE_NAME: &str = "starbreaker_raised_sheet_source";

/// `is_opaque_panel`: the record draws a solid surface with no holes and no blending.
pub(super) fn is_opaque_panel(record: &Map<String, Value>) -> bool {
    let alpha = |name: &str| record.get("alpha_config").and_then(|alpha| alpha.get(name));
    let tokens = record.get("decoded_feature_flags").and_then(|flags| flags.get("tokens")).and_then(Value::as_array);
    let has_holes = alpha("alpha_test").is_some_and(|test| test.as_bool() == Some(true) || test.as_f64().is_some_and(|test| test != 0.0));
    text(record, "shader_family").is_some_and(|family| PANEL_FAMILIES.contains(&family))
        && !tokens.is_some_and(|tokens| tokens.iter().any(|token| token == "DECAL"))
        && alpha("opacity").and_then(Value::as_f64).unwrap_or(1.0) >= 1.0
        && !has_holes
}

/// The raised sheets of the scene in one paint: for each object the numbers of its slots.
#[derive(Default)]
pub(super) struct FoundSheets {
    /// By instance: the slot and the material that it draws now.
    pub(super) objects: BTreeMap<usize, Vec<(usize, String)>>,
    /// For each decal mesh.
    pub(super) pieces: Vec<BTreeSet<u32>>,
    /// The sheets with no copy, because their material is not finished.
    pub(super) lost: BTreeSet<String>,
}

/// The surfaces that can be a sheet or lie under one: the numbers ([`PaintedSlots::keys`]) and the finished
/// materials.
#[derive(Default)]
pub(super) struct Panels {
    pub(super) keys: HashSet<usize>,
    pub(super) names: HashSet<String>,
}

impl Panels {
    fn has(&self, name: &str) -> bool {
        self.names.contains(name) && !is_decal_copy(name)
    }
}

fn is_decal_copy(name: &str) -> bool {
    DECAL_COPY_NAMES.iter().any(|part| name.contains(part))
}

/// A mesh with the slots that count. Objects that share it, with one scale, have the same sheets.
struct Task<'a> {
    mesh: &'a Mesh,
    scale: f64,
    opaque: BTreeSet<u32>,
    users: Vec<User>,
}

/// The paint, and what has the mesh in it.
#[derive(Clone, Copy)]
enum User {
    Instance(usize, usize),
    Piece(usize, usize),
}

/// The meshes and the slots of the scene in one paint.
struct InPaint<'a> {
    changed: HashMap<usize, MeshOf<'a>>,
    slots: &'a PaintedSlots,
    decals: &'a FoundDecals,
}

impl InPaint<'_> {
    /// The material of each slot of an object, and whether the slot counts.
    fn slots_of<'s>(&'s self, panels: &'s Panels, instance: usize, source: &LinkedMeshInstance) -> Vec<(Option<&'s str>, bool)> {
        let own = (0..source.material_slots.len()).map(|slot| {
            let name = self.slots.names.get(&(instance, slot)).map(String::as_str);
            let is_panel = match name {
                Some(name) => panels.has(name),
                None => self.slots.keys.get(&(instance, slot)).is_some_and(|key| panels.keys.contains(key)),
            };
            (name, is_panel)
        });
        let added = self.changed.get(&instance).into_iter().flat_map(|(.., added)| *added).map(|name| (name.as_deref(), name.as_deref().is_some_and(|name| panels.has(name))));
        own.chain(added).collect()
    }
}

/// The numbers of the slots that count.
fn opaque_slots(is_panel: impl Iterator<Item = bool>) -> BTreeSet<u32> {
    (0..).zip(is_panel).filter(|(_, is_panel)| *is_panel).map(|(slot, _)| slot).collect()
}

impl FoundSheets {
    /// The sheets in each of the `paints`, first the one of the export. `scene`: the scene in the paint with that
    /// number. `decals`: the projected decals in each paint. Only the paint of the export when the pass cannot be
    /// done in another one.
    pub(super) fn find<'a>(
        materials: &SceneMaterials, paints: &[&'a PaintedSlots], scene: impl Fn(usize) -> Scene<'a>, decals: &'a [FoundDecals],
    ) -> Result<Vec<Self>, String> {
        let find = |count: usize| {
            let in_paint = |paint: usize| InPaint { changed: scene(paint).changed_meshes(), slots: paints[paint], decals: &decals[paint] };
            Self::in_paints(&materials.panels(), &scene(0), &(0..count).map(in_paint).collect::<Vec<_>>())
        };
        let count = paints.len().min(decals.len());
        find(count).or_else(|reason| {
            if count == 1 {
                return Err(reason);
            }
            log::warn!("[blend] the raised sheets are not finished in every paint: {reason}");
            find(1)
        })
    }

    fn in_paints(panels: &Panels, scene: &Scene, paints: &[InPaint]) -> Result<Vec<Self>, String> {
        let mut objects: Vec<(u64, usize)> = scene.blocks.meshes.iter().map(|(&object, &(instance, _))| (object, instance)).collect();
        objects.sort_unstable();
        let slots_of = |paint: usize, instance: usize| paints[paint].slots_of(panels, instance, &scene.instances[instance]);
        let candidates: Vec<_> = (0..paints.len())
            .flat_map(|paint| objects.iter().map(move |&(object, instance)| (paint, object, instance)))
            .map(|(paint, object, instance)| (paint, object, instance, opaque_slots(slots_of(paint, instance).into_iter().map(|(_, is_panel)| is_panel))))
            .filter(|(.., opaque)| opaque.len() > 1)
            .collect();
        // The passes before this one read only the objects that the render shows.
        let is_known = |paint: usize, instance: usize| paints[paint].changed.contains_key(&instance) || scene.hosts.meshes.contains_key(&mesh_key(&scene.instances[instance]));
        let hidden = candidates.iter().filter(|(paint, _, instance, _)| !is_known(*paint, *instance)).map(|(_, _, instance, _)| &scene.instances[*instance]);
        let hidden = read_meshes(scene.package.files, hidden)?;

        let mut uses: Vec<(&Mesh, u64, BTreeSet<u32>, User)> = Vec::new();
        for (paint, object, instance, opaque) in candidates {
            let source = &scene.instances[instance];
            let mesh = match paints[paint].changed.get(&instance) {
                Some((mesh, ..)) => *mesh,
                None => match scene.hosts.meshes.get(&mesh_key(source)) {
                    Some((mesh, _)) => mesh,
                    None => &hidden[&(&*source.mesh_asset, &*source.mesh_name)].0,
                },
            };
            uses.push((mesh, object, opaque, User::Instance(paint, instance)));
        }
        for (paint, InPaint { decals, .. }) in paints.iter().enumerate() {
            for (index, piece) in decals.pieces.iter().enumerate() {
                let is_copy = is_decal_copy(&decals.projectors[piece.projector].name);
                let opaque = opaque_slots(piece.materials.iter().map(|name| panels.has(name) && !is_copy));
                if opaque.len() > 1 {
                    uses.push((&piece.cut.mesh, piece.object, opaque, User::Piece(paint, index)));
                }
            }
        }

        // One entry for each mesh, its slots and its scale in millionths. So paints in which an object has the same
        // solid slots share it too.
        let mut tasks: BTreeMap<(usize, BTreeSet<u32>, String), Task> = BTreeMap::new();
        for (mesh, object, opaque, user) in uses {
            let scale = largest_scale(&scene.hosts.worlds[&object]);
            let key = (std::ptr::from_ref(mesh) as usize, opaque.clone(), format!("{scale:.6}"));
            tasks.entry(key).or_insert_with(|| Task { mesh, scale, opaque, users: Vec::new() }).users.push(user);
        }
        let tasks: Vec<_> = tasks.into_values().collect();
        let sheets = tasks.par_iter().map(|task| raised_sheet_slots(task.mesh, task.scale, &task.opaque)).collect::<Result<Vec<_>, String>>()?;
        let mut found: Vec<_> = paints.iter().map(|paint| Self { pieces: vec![BTreeSet::new(); paint.decals.pieces.len()], ..Self::default() }).collect();
        for (task, sheets) in tasks.iter().zip(sheets).filter(|(_, sheets)| !sheets.is_empty()) {
            for user in &task.users {
                match *user {
                    User::Piece(paint, piece) => found[paint].pieces[piece].clone_from(&sheets),
                    User::Instance(paint, instance) => {
                        let names = slots_of(paint, instance);
                        let mut finished = Vec::new();
                        for &slot in &sheets {
                            match names[slot as usize].0 {
                                Some(name) => finished.push((slot as usize, name.to_string())),
                                None => {
                                    let reason = format!("{}: the material of slot {slot}, which is a raised sheet, is not finished", scene.instances[instance].name);
                                    found[paint].lost.insert(reason);
                                }
                            }
                        }
                        if !finished.is_empty() {
                            found[paint].objects.insert(instance, finished);
                        }
                    }
                }
            }
        }
        Ok(found)
    }
}

/// The key of its mesh in [`ForeignHosts::meshes`](super::foreign_hosts::ForeignHosts::meshes).
fn mesh_key(instance: &LinkedMeshInstance) -> (String, String) {
    (instance.mesh_asset.clone(), instance.mesh_name.clone())
}

/// Instance -> each slot that is a raised sheet, the material that it had and its copy.
pub(super) type SheetSlots = BTreeMap<usize, Vec<(usize, String, String)>>;

/// The copies of the materials in the raised sheets of the mesh objects.
#[derive(Default)]
pub(super) struct RaisedSheets {
    /// The slots in each paint, first the one of the export.
    pub(super) paints: Vec<SheetSlots>,
    /// Each sheet has its copy. Else the pass stays open.
    pub(super) is_complete: bool,
}

impl RaisedSheets {
    /// The copy that the slot of the object draws in the paint of the export. `None`: it is no raised sheet.
    pub(super) fn exported(&self, instance: usize, slot: usize) -> Option<&str> {
        self.paints[0].get(&instance)?.iter().find(|(sheet, ..)| *sheet == slot).map(|(_, _, copy)| &**copy)
    }
}

impl SceneMaterials {
    /// Give each sheet of the objects its copy, which is there once in all paints. A material that draws nothing
    /// gets none.
    pub(super) fn make_raised_sheets(&mut self, ptrs: &mut PtrAlloc, found: &[FoundSheets]) -> RaisedSheets {
        let mut copies: HashMap<&str, Option<String>> = HashMap::new();
        let mut paints = Vec::new();
        for FoundSheets { objects, .. } in found {
            let mut slots = SheetSlots::new();
            for (&instance, sheets) in objects {
                for (slot, name) in sheets {
                    let copy = copies.entry(name).or_insert_with(|| {
                        let copy = raised_copy(ptrs, &mut self.library, &self.materials[name], name)?;
                        let copy_name = raised_name(name);
                        self.materials.insert(copy_name.clone(), copy);
                        Some(copy_name)
                    });
                    if let Some(copy) = copy {
                        slots.entry(instance).or_default().push((*slot, name.clone(), copy.clone()));
                    }
                }
            }
            paints.push(slots);
        }
        let slots: usize = paints[0].values().map(Vec::len).sum();
        let pieces = found[0].pieces.iter().filter(|sheets| !sheets.is_empty()).count();
        let instances: BTreeSet<&usize> = paints.iter().flat_map(BTreeMap::keys).collect();
        let numbers = |paint: &SheetSlots, instance: &usize| paint.get(instance).into_iter().flatten().map(|(slot, ..)| *slot).collect::<Vec<_>>();
        let changed = instances.iter().filter(|instance| paints.iter().any(|paint| numbers(paint, instance) != numbers(&paints[0], instance))).count();
        log::info!(
            "[blend] {slots} slots of {} objects and {pieces} decal meshes are raised sheets, with {} materials that cast no shadow in {} paints; {changed} objects have sheets in other slots in some paint",
            paints[0].len(), copies.len(), paints.len(),
        );
        let lost: BTreeSet<&String> = found.iter().flat_map(|sheets| &sheets.lost).collect();
        lost.iter().for_each(|reason| log::warn!("[blend] raised sheets: {reason}"));
        RaisedSheets { paints, is_complete: lost.is_empty() }
    }
}

/// `_shadowless_copy`: a copy of the material `name` that shadow rays pass through, and its name is
/// [`raised_name`]. `None`: it draws nothing. It has no mark of the exporter, as each copy.
pub(super) fn raised_copy(ptrs: &mut PtrAlloc, library: &mut Library, source: &SceneMaterial, name: &str) -> Option<SceneMaterial> {
    let tree = library.raised_sheet_tree(ptrs, &source.tree)?;
    // Not the material that a rebuild looks up by its identity.
    let mut properties: Vec<_> = source.properties.values().iter().filter(|(name, _)| name != WRITER && name != IDENTITY).cloned().collect();
    properties.push((SOURCE_NAME.to_string(), IdPropValue::String(name.to_string())));
    Some(SceneMaterial {
        tree_ptr: ptrs.alloc(),
        tree,
        cull_back: source.cull_back,
        blended: source.blended,
        properties: Properties::new(ptrs, properties),
        cycles: Properties::default(),
        role: Role::Other,
        counted: Counted::No,
    })
}

/// The name of [`raised_copy`].
pub(super) fn raised_name(name: &str) -> String {
    format!("{name}{COPY_NAME}")
}

/// Show the copies in the slots of an object. `slots`: the pointers and the link flags of its slots.
/// `copies`: a slot and the address of its copy.
pub(super) fn show_copies(slots: (&mut [u8], &mut [u8]), copies: &[(usize, u64)]) {
    for &(slot, copy) in copies {
        slots.0[8 * slot..8 * slot + 8].copy_from_slice(&copy.to_le_bytes());
        slots.1[slot] = 1; // the mesh is linked, or it has the original
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_panel_is_solid() {
        let is_panel = |record: Value| is_opaque_panel(record.as_object().unwrap());
        assert!(is_panel(json!({"shader_family": "HardSurface"})));
        assert!(is_panel(json!({"shader_family": "Illum", "alpha_config": {"opacity": 1.0, "alpha_test": 0.0}, "decoded_feature_flags": {"tokens": ["GLOW"]}})));
        for change in [
            json!({"shader_family": "GlassPBR"}), json!({"shader_family": "HardSurface", "alpha_config": {"opacity": 0.5}}),
            json!({"shader_family": "HardSurface", "alpha_config": {"alpha_test": 0.5}}),
            json!({"shader_family": "Illum", "decoded_feature_flags": {"tokens": ["DECAL"]}}), json!({"alpha_config": {}}),
        ] {
            assert!(!is_panel(change.clone()), "{change}");
        }
    }
}
