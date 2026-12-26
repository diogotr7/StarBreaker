//! The finished materials of a character's outfit, one file for each worn or carried part:
//! [`write`].
//!
//! An outfit change writes no `scene.blend`. So each part of the outfit (`outfit.pieces[]`,
//! `rigid[]` and their `loadout[]`) gets a small file with its materials, their node groups and
//! images, and the outfit block says which material is in each slot. The materials come from the
//! plan of the whole character, the same that `scene.blend` has. `docs/decomposed-export-contract.md`
//! ("Finished materials of an outfit") has the fields.
//!
//! The body has no file: it never leaves the scene.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::datablock_file::build_datablock_file;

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
/// package is no character, or when none of its materials is finished.
pub(super) fn write(
    package: &str, instances: &[LinkedMeshInstance], materials: &SceneMaterials, manifests: &mut [ExportedFile],
) -> Result<Vec<ExportedFile>, Error> {
    let scene_path = format!("Packages/{package}/scene.json");
    let Some(manifest) = manifests.iter_mut().find(|file| file.relative_path == scene_path).filter(|_| !materials.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut scene: Value = serde_json::from_slice(&manifest.bytes).map_err(|error| Error::Other(format!("{scene_path}: {error}")))?;
    let Some(outfit) = scene.pointer_mut("/root_entity/character/outfit").filter(|outfit| outfit.is_object()) else {
        return Ok(Vec::new());
    };
    let mut files: Vec<ExportedFile> = Vec::new();
    for_each_item::<Error>(outfit, &mut |part| {
        let object = part["object"].as_str().unwrap_or_default();
        let own: Vec<_> = instances.iter().enumerate().filter(|(_, instance)| instance.entity_name == object).collect();
        // A part with no geometry has no object in the scene.
        let Some((_, first)) = own.first() else { return Ok(()) };
        let slots = PartSlots::new(&own, materials);
        let file = item_file(package, &first.mesh_asset, &slots, materials)?;
        part[FINISHED] = slots.fields(file.as_ref().map(|file| &*file.relative_path));
        if let Some(file) = file.filter(|file| files.iter().all(|other| other.relative_path != file.relative_path)) {
            files.push(file);
        }
        Ok(())
    })?;
    outfit[FINISHED] = outfit_fields(materials);
    manifest.bytes = serde_json::to_vec_pretty(&scene).map_err(|error| Error::Other(format!("{scene_path}: {error}")))?;
    Ok(files)
}

/// The fields for the whole outfit: the scope that the materials of one palette share.
fn outfit_fields(materials: &SceneMaterials) -> Value {
    let scopes = materials.scopes();
    let of_palettes: Map<String, Value> = scopes.iter().filter_map(|(palette, scope)| Some((palette.clone()?, json!(scope)))).collect();
    json!({"schema": SCHEMA, "palette_scope": scopes.get(&None), "palette_scopes": of_palettes})
}

/// The slots of the mesh objects of one part.
#[derive(Default)]
struct PartSlots<'a> {
    /// The material of each slot, by the name that the object has in the mesh file. `None`: the
    /// add-on builds it.
    objects: Map<String, Value>,
    /// The names of the finished materials, in slot order.
    names: Vec<&'a str>,
    left: Vec<Value>,
    /// A material of the part scatters light by random walk. `None`: a slot that is left decides it.
    is_skin: Option<bool>,
}

impl<'a> PartSlots<'a> {
    fn new(own: &[(usize, &LinkedMeshInstance)], materials: &'a SceneMaterials) -> Self {
        let mut slots = Self::default();
        for &(index, instance) in own {
            let object = &instance.source_object_name;
            let mut names = Vec::new();
            for slot in 0..instance.material_slots.len() {
                let name = materials.datablock_name(index, slot);
                let reason = match (name, materials.unbound(index, slot)) {
                    (None, _) => Some("not_written"),
                    (_, Some(Unbound::HostColour)) => Some("host_colour"),
                    (_, Some(Unbound::HostNotWritten)) => Some("host_not_written"),
                    (_, Some(Unbound::OtherObject)) => Some("other_object"),
                    (_, None) => None,
                };
                slots.left.extend(reason.map(|reason| json!({"object": object, "slot": slot, "reason": reason})));
                if let Some(name) = name.filter(|name| !slots.names.contains(name)) {
                    slots.names.push(name);
                }
                names.push(json!(name));
            }
            slots.objects.insert(object.clone(), Value::Array(names));
        }
        let is_skin = own.iter().any(|&(index, instance)| materials.is_skin(index, instance.material_slots.len()) == Some(true));
        slots.is_skin = (is_skin || slots.left.is_empty()).then_some(is_skin);
        slots
    }

    fn fields(self, file: Option<&str>) -> Value {
        json!({MATERIALS_FILE: file, "material_slots": self.objects, "left": self.left, "skin": self.is_skin})
    }
}

/// The file with the finished materials of one part. `None`: it has none.
fn item_file(package: &str, mesh_asset: &str, slots: &PartSlots, materials: &SceneMaterials) -> Result<Option<ExportedFile>, Error> {
    if slots.names.is_empty() {
        return Ok(None);
    }
    let failed = |error: String| Error::Other(format!("materials of {mesh_asset}: {error}"));
    let bytes = build_datablock_file(materials.blocks_of(&slots.names)?).map_err(|error| failed(error.to_string()))?;
    let bytes = starbreaker_blend::compress_blend_bytes(&bytes);
    let digest: String = Sha256::digest(&bytes).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    let mesh = mesh_asset.rsplit('/').next().unwrap_or(mesh_asset);
    let mesh = sanitize_identifier(mesh.strip_suffix(".blend").unwrap_or(mesh));
    // Next to `scene.blend`: the paths of the images are the same as there.
    Ok(Some(ExportedFile { relative_path: format!("Packages/{package}/item_{mesh}_{digest}.blend"), bytes, kind: ExportedFileKind::ItemMaterials }))
}
