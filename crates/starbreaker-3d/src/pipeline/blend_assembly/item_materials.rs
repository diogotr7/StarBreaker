//! The finished materials of a character's outfit, one file for each worn or carried part:
//! [`write`].
//!
//! An outfit change writes no `scene.blend`. So each part of the outfit (`outfit.pieces[]`,
//! `rigid[]` and their `loadout[]`) gets a small file with its materials, their node groups and
//! images, and the outfit block says which material is in each slot. The materials come from the
//! plan of the whole character, the same that `scene.blend` has. `docs/decomposed-export-contract.md`
//! ("Finished materials of an outfit") has the fields.
//!
//! A relief decal can lie over another object, also one of another item. The pass that finds it
//! (`foreign_hosts.rs`) runs for the whole character, so the file of the decal's item also has the mesh
//! that the pass cut, for this outfit. With another outfit the item has another file.
//!
//! A raised sheet (`raised_sheets.rs`) names the copy of its material that casts no shadow, and the file has that copy.
//!
//! The body has no file: it never leaves the scene.

use std::collections::HashSet;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::datablock_file::build_datablock_file;

use super::foreign_meshes::{ForeignMesh, ForeignMeshes};
use super::handoff::{POM_FOREIGN_HOSTS, RAISED_SHEETS};
use super::raised_sheets::RaisedSheets;
use super::scene_materials::{SceneMaterials, Unbound};
use super::LinkedMeshInstance;
use crate::character::outfit_change::for_each_item;
use crate::decomposed::sanitize_identifier;
use crate::error::Error;
use crate::pipeline::{ExportedFile, ExportedFileKind};

/// The version of the fields. An add-on that does not know it builds the materials itself.
const SCHEMA: u32 = 1;
/// The field of the outfit, and of each part.
pub(crate) const FINISHED: &str = "finished";
/// The field of a part that names its file.
pub(crate) const MATERIALS_FILE: &str = "materials_file";

/// Write the item files, and their fields into the outfit block of `scene.json`. Nothing when the
/// package is no character, or when none of its materials is finished. `foreign`: the meshes that the relief
/// decals over other objects changed, `None` when the add-on finds their hosts. `raised`: the raised sheets on these
/// meshes, `None` when the add-on finds them.
pub(super) fn write(
    package: &str, instances: &[LinkedMeshInstance], materials: &SceneMaterials, foreign: Option<&ForeignMeshes>, raised: Option<&RaisedSheets>,
    manifests: &mut [ExportedFile],
) -> Result<Vec<ExportedFile>, Error> {
    let scene_path = format!("Packages/{package}/scene.json");
    let Some(manifest) = manifests.iter_mut().find(|file| file.relative_path == scene_path).filter(|_| !materials.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut scene: Value = serde_json::from_slice(&manifest.bytes).map_err(|error| Error::Other(format!("{scene_path}: {error}")))?;
    let Some(outfit) = scene.pointer_mut("/root_entity/character/outfit").filter(|outfit| outfit.is_object()) else {
        return Ok(Vec::new());
    };
    let mut parts: HashSet<String> = HashSet::new();
    for_each_item::<Error>(outfit, &mut |part| {
        parts.extend(part["object"].as_str().map(str::to_string));
        Ok(())
    })?;
    // An object of no part has no file for its new mesh, so the add-on must then do the pass.
    let foreign = foreign.filter(|foreign| foreign.objects.iter().all(|object| parts.contains(&instances[object.instance].entity_name)));
    // The sheets are on the meshes of that pass.
    let raised = raised.filter(|_| foreign.is_some());
    let mut files: Vec<ExportedFile> = Vec::new();
    for_each_item::<Error>(outfit, &mut |part| {
        let object = part["object"].as_str().unwrap_or_default();
        let own: Vec<_> = instances.iter().enumerate().filter(|(_, instance)| instance.entity_name == object).collect();
        // A part with no geometry has no object in the scene.
        let Some((_, first)) = own.first() else { return Ok(()) };
        let mut slots = PartSlots::new(&own, materials, foreign, raised);
        let file = item_file(package, &first.mesh_asset, &mut slots, materials)?;
        part[FINISHED] = slots.fields(file.as_ref().map(|file| &*file.relative_path));
        if let Some(file) = file.filter(|file| files.iter().all(|other| other.relative_path != file.relative_path)) {
            files.push(file);
        }
        Ok(())
    })?;
    outfit[FINISHED] = outfit_fields(materials, foreign.map(|_| POM_FOREIGN_HOSTS).into_iter().chain(raised.map(|_| RAISED_SHEETS)));
    manifest.bytes = serde_json::to_vec_pretty(&scene).map_err(|error| Error::Other(format!("{scene_path}: {error}")))?;
    Ok(files)
}

/// The fields for the whole outfit: the scope that the materials of one palette share, and the passes that are done.
fn outfit_fields(materials: &SceneMaterials, passes: impl Iterator<Item = (&'static str, u32)>) -> Value {
    let scopes = materials.scopes();
    let of_palettes: Map<String, Value> = scopes.iter().filter_map(|(palette, scope)| Some((palette.clone()?, json!(scope)))).collect();
    let passes: Map<String, Value> = passes.map(|(name, version)| (name.to_string(), json!(version))).collect();
    json!({"schema": SCHEMA, "palette_scope": scopes.get(&None), "palette_scopes": of_palettes, "passes": passes})
}

/// The slots of the mesh objects of one part.
#[derive(Default)]
struct PartSlots<'a> {
    /// The material of each slot, by the name that the object has in the mesh file. `None`: the
    /// add-on builds it.
    objects: Map<String, Value>,
    /// The names of the finished materials, in slot order, then those of the added slots.
    names: Vec<&'a str>,
    /// The new mesh of each object that a relief decal over another object changed, and the materials of its added slots.
    meshes: Vec<(&'a str, (&'a ForeignMesh, Vec<Option<&'a str>>))>,
    /// The same, by the name of the object, with the name that the mesh has in the item file.
    relief_meshes: Map<String, Value>,
    left: Vec<Value>,
    /// A material of the part scatters light by random walk. `None`: a slot that is left decides it.
    is_skin: Option<bool>,
}

impl<'a> PartSlots<'a> {
    fn new(
        own: &[(usize, &'a LinkedMeshInstance)], materials: &'a SceneMaterials, foreign: Option<&'a ForeignMeshes>, raised: Option<&'a RaisedSheets>,
    ) -> Self {
        let copy_of = |instance: usize, slot: usize| raised?.exported(instance, slot);
        let mut slots = Self::default();
        for &(index, instance) in own {
            let object = &instance.source_object_name;
            let mut names = Vec::new();
            for slot in 0..instance.material_slots.len() {
                let name = copy_of(index, slot).or_else(|| materials.datablock_name(index, slot));
                let reason = match (name, materials.unbound(index, slot)) {
                    (None, _) => Some("not_written"),
                    (_, Some(Unbound::HostNotWritten)) => Some("host_not_written"),
                    (_, Some(Unbound::OtherObject)) if foreign.is_none() => Some("other_object"),
                    // The pass gave it its hosts, or found none: then it draws as it is.
                    (_, Some(Unbound::OtherObject) | None) => None,
                };
                slots.left.extend(reason.map(|reason| json!({"object": object, "slot": slot, "reason": reason})));
                if let Some(name) = name.filter(|name| !slots.names.contains(name)) {
                    slots.names.push(name);
                }
                names.push(json!(name));
            }
            slots.objects.insert(object.clone(), Value::Array(names));
        }
        for &(index, instance) in own {
            let changed = foreign.and_then(|foreign| foreign.objects.iter().find(|object| object.instance == index)?.exported());
            let Some((mesh, added)) = changed else { continue };
            let first = instance.material_slots.len();
            let added: Vec<_> = added.iter().enumerate().map(|(place, name)| copy_of(index, first + place).or(name.as_deref())).collect();
            for name in added.iter().flatten() {
                if !slots.names.contains(name) {
                    slots.names.push(name);
                }
            }
            slots.meshes.push((&instance.source_object_name, (mesh, added)));
        }
        let is_skin = own.iter().any(|&(index, instance)| materials.is_skin(index, instance.material_slots.len()) == Some(true));
        slots.is_skin = (is_skin || slots.left.is_empty()).then_some(is_skin);
        slots
    }

    fn fields(self, file: Option<&str>) -> Value {
        json!({MATERIALS_FILE: file, "material_slots": self.objects, "relief_meshes": self.relief_meshes, "left": self.left, "skin": self.is_skin})
    }
}

/// The file with the finished materials and the new meshes of one part. `None`: it has none.
fn item_file(package: &str, mesh_asset: &str, slots: &mut PartSlots, materials: &SceneMaterials) -> Result<Option<ExportedFile>, Error> {
    if slots.names.is_empty() {
        return Ok(None);
    }
    let failed = |error: String| Error::Other(format!("materials of {mesh_asset}: {error}"));
    let (objects, meshes): (Vec<_>, Vec<_>) = std::mem::take(&mut slots.meshes).into_iter().unzip();
    let (blocks, mesh_names) = materials.blocks_of(&slots.names, &meshes)?;
    for ((object, (_, added)), mesh) in objects.into_iter().zip(meshes).zip(mesh_names) {
        slots.relief_meshes.insert(object.to_string(), json!({"mesh": mesh, "added_slots": added}));
    }
    let bytes = build_datablock_file(blocks).map_err(|error| failed(error.to_string()))?;
    let bytes = starbreaker_blend::compress_blend_bytes(&bytes);
    let digest: String = Sha256::digest(&bytes).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    let mesh = mesh_asset.rsplit('/').next().unwrap_or(mesh_asset);
    let mesh = sanitize_identifier(mesh.strip_suffix(".blend").unwrap_or(mesh));
    // Next to `scene.blend`: the paths of the images are the same as there.
    Ok(Some(ExportedFile { relative_path: format!("Packages/{package}/item_{mesh}_{digest}.blend"), bytes, kind: ExportedFileKind::ItemMaterials }))
}
