//! The raised opaque sheets of `scene.blend` that cast no shadow: [`FoundSheets::find`], the port of the
//! add-on's `importer/raised_sheets.py`, which has the rule and its reason (WOR-3324).
//!
//! Paint stripes can be opaque sheets a few millimetres above the panel. `starbreaker_blend::raised_sheets`
//! finds the slots with such a sheet, in each mesh object and in each decal mesh of the projected decals.
//! Such a slot of the object draws a copy of its material that casts no shadow ([`raised_copy`]). The mesh
//! and the original material stay, so other slots with that material keep their shadow.
//!
//! The pass comes after the relief decals over other objects and the projected decals, and draws on their
//! result. An error is the reason why the add-on must do the pass, and then the file has nothing of it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;
use serde_json::{Map, Value};
use starbreaker_blend::raised_sheets::{largest_scale, raised_sheet_slots};
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::{Glows, Library};

use super::decal_rules::Role;
use super::foreign_hosts::read_meshes;
use super::foreign_meshes::ForeignMesh;
use super::material_source::{IDENTITY, WRITER};
use super::package_files::text;
use super::projected_decals::{FoundDecals, Scene};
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

#[derive(Clone, Copy)]
enum User {
    Instance(usize),
    Piece(usize),
}

impl FoundSheets {
    /// `slots`: the materials of the paint. `decals`: the projected decals in it.
    pub(super) fn find(materials: &SceneMaterials, slots: &PaintedSlots, scene: &Scene, decals: &FoundDecals) -> Result<Self, String> {
        let panels = materials.panels();
        let changed: HashMap<usize, (&ForeignMesh, &[Option<String>])> = scene.foreign.objects.iter().filter_map(|object| Some((object.instance, object.exported()?))).collect();
        let mut objects: Vec<(u64, usize)> = scene.blocks.meshes.iter().map(|(&object, &(instance, _))| (object, instance)).collect();
        objects.sort_unstable();

        // The slots that count, and the material of each slot.
        let slots_of = |instance: usize| {
            let own = (0..scene.instances[instance].material_slots.len()).map(|slot| {
                let name = slots.names.get(&(instance, slot)).map(String::as_str);
                let is_panel = match name {
                    Some(name) => panels.has(name),
                    None => slots.keys.get(&(instance, slot)).is_some_and(|key| panels.keys.contains(key)),
                };
                (name, is_panel)
            });
            let added = changed.get(&instance).into_iter().flat_map(|(_, added)| *added).map(|name| (name.as_deref(), name.as_deref().is_some_and(|name| panels.has(name))));
            own.chain(added).collect::<Vec<_>>()
        };
        let candidates: Vec<_> = objects
            .into_iter()
            .map(|(object, instance)| (object, instance, (0..).zip(slots_of(instance)).filter(|(_, (_, is_panel))| *is_panel).map(|(slot, _)| slot).collect::<BTreeSet<u32>>()))
            .filter(|(.., opaque)| opaque.len() > 1)
            .collect();
        // The passes before this one read only the objects that the render shows.
        let is_known = |instance: usize| changed.contains_key(&instance) || scene.hosts.meshes.contains_key(&mesh_key(&scene.instances[instance]));
        let hidden = candidates.iter().filter(|(_, instance, _)| !is_known(*instance)).map(|(_, instance, _)| &scene.instances[*instance]);
        let hidden = read_meshes(scene.package.files, hidden)?;

        let pieces = &decals.pieces;
        let mut uses: Vec<(&Mesh, u64, BTreeSet<u32>, User)> = Vec::new();
        for (object, instance, opaque) in candidates {
            let source = &scene.instances[instance];
            let mesh = match changed.get(&instance) {
                Some((new, _)) => &new.mesh,
                None => match scene.hosts.meshes.get(&mesh_key(source)) {
                    Some((mesh, _)) => mesh,
                    None => &hidden[&(&*source.mesh_asset, &*source.mesh_name)].0,
                },
            };
            uses.push((mesh, object, opaque, User::Instance(instance)));
        }
        for (index, piece) in pieces.iter().enumerate() {
            let is_panel = |name: &String| panels.has(name) && !is_decal_copy(&decals.projectors[piece.projector].name);
            let opaque: BTreeSet<u32> = (0..).zip(&piece.materials).filter(|(_, name)| is_panel(name)).map(|(slot, _)| slot).collect();
            if opaque.len() > 1 {
                uses.push((&piece.cut.mesh, piece.object, opaque, User::Piece(index)));
            }
        }

        // As the add-on's `sheets_of`: one entry for each mesh, its slots and its scale in millionths.
        let mut tasks: BTreeMap<(usize, BTreeSet<u32>, String), Task> = BTreeMap::new();
        for (mesh, object, opaque, user) in uses {
            let scale = largest_scale(&scene.hosts.worlds[&object]);
            let key = (std::ptr::from_ref(mesh) as usize, opaque.clone(), format!("{scale:.6}"));
            tasks.entry(key).or_insert_with(|| Task { mesh, scale, opaque, users: Vec::new() }).users.push(user);
        }
        let tasks: Vec<_> = tasks.into_values().collect();
        let sheets = tasks.par_iter().map(|task| raised_sheet_slots(task.mesh, task.scale, &task.opaque)).collect::<Result<Vec<_>, String>>()?;
        let mut found = Self { objects: BTreeMap::new(), pieces: vec![BTreeSet::new(); pieces.len()] };
        for (task, sheets) in tasks.iter().zip(sheets).filter(|(_, sheets)| !sheets.is_empty()) {
            for user in &task.users {
                match *user {
                    User::Piece(piece) => found.pieces[piece].clone_from(&sheets),
                    User::Instance(instance) => {
                        let names = slots_of(instance);
                        let sheet = |&slot: &u32| match names[slot as usize].0 {
                            Some(name) => Ok((slot as usize, name.to_string())),
                            None => Err(format!("the add-on makes the material of slot {slot} of {}, which is a raised sheet", scene.instances[instance].name)),
                        };
                        found.objects.insert(instance, sheets.iter().map(sheet).collect::<Result<_, _>>()?);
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

/// The copies of the materials in the raised sheets of the mesh objects.
#[derive(Default)]
pub(super) struct RaisedSheets {
    /// Instance -> each slot, the material that it had and its copy.
    pub(super) slots: BTreeMap<usize, Vec<(usize, String, String)>>,
    /// A copy of a glow draws in a slot, and `sample_glows` did not see it.
    pub(super) has_new_glow: bool,
}

impl SceneMaterials {
    /// Give each sheet of the objects its copy. A material that draws nothing gets none.
    pub(super) fn make_raised_sheets(&mut self, ptrs: &mut PtrAlloc, found: &FoundSheets) -> RaisedSheets {
        let mut made = RaisedSheets::default();
        let mut copies: HashMap<&str, Option<String>> = HashMap::new();
        for (&instance, sheets) in &found.objects {
            for (slot, name) in sheets {
                let copy = copies.entry(name).or_insert_with(|| {
                    let copy = raised_copy(ptrs, &mut self.library, &self.materials[name], name)?;
                    let copy_name = raised_name(name);
                    self.materials.insert(copy_name.clone(), copy);
                    Some(copy_name)
                });
                if let Some(copy) = copy {
                    made.slots.entry(instance).or_default().push((*slot, name.clone(), copy.clone()));
                }
            }
        }
        let mut glows = Glows::new(&self.library);
        made.has_new_glow = copies.keys().any(|name| glows.of(&self.materials[*name].tree).is_some_and(|textures| !textures.is_empty()));
        let slots: usize = made.slots.values().map(Vec::len).sum();
        let pieces = found.pieces.iter().filter(|sheets| !sheets.is_empty()).count();
        log::info!("[blend] {slots} slots of {} objects and {pieces} decal meshes are raised sheets, with {} materials that cast no shadow", made.slots.len(), copies.len());
        made
    }
}

/// `_shadowless_copy`: a copy of the material `name` that shadow rays pass through, and its name is
/// [`raised_name`]. `None`: it draws nothing. It has no mark of the exporter, as each copy of the add-on.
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
