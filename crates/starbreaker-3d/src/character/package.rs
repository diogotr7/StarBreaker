//! CHF character → decomposed GLB or Blender package.
//!
//! [`export_character_package`] writes the same `Packages/<name>/scene.json`
//! + `Data/...` package as entity exports (`.blend` mesh assets, material
//! sidecars, PNG textures), so the Blender addon imports a character with its
//! real materials. The meshes are the character rig's
//! (`HeadAssets::character_rig`: DNA head, DNA eyes/teeth, wrapped
//! eye-details, CHF items, and the body and a loadout's garments on the
//! actor skeleton, zones they cover left out — [`super::outfit`]) — each
//! part's pipeline-loaded
//! [`super::part_source::PartSource`] (submesh material ids, every vertex
//! stream, the part's `.mtl`) reshaped to the neutral-identity shape, the
//! same meshes the character GLB writes; the root carries the rig's
//! skeleton (the scene.blend armature every skinned part binds to) and the
//! head its blendshapes as shape keys. The head uses the `.mtl` the CHF
//! selects (`Head Material`, resolved through DataCore), with the CHF
//! overrides merged in ([`super::material_overrides`]) under the
//! character's own path `Characters/<name>/<file>.mtl` (the `mtl_path` of
//! the head's customization entry). The body's material gets the overrides
//! of its port's slot (`BodyMaterial`) the same way.
//!
//! Reshaped parts are the character's own geometry, so their mesh assets
//! live in `Characters/<name>/` ([`character_geometry_path`]). With a
//! [`CharacterAnimation`] the package carries its clip as Blender actions
//! (armature in scene.blend; a face clip's blendshapes as the head's shape
//! keys, animated with the head asset).
//!
//! The root scene instance gains a `character` object: the resolved CHF
//! material customization (skin tone, blemishes, makeup, eye and hair
//! colours — see [`super::customization`]) and the HumanSkin_V2 wrinkle
//! slot layout, for the importer's skin material. The CHF's override
//! textures are exported as package PNGs; each customized submaterial maps
//! them in `texture_exports` (`TexSlotN` → package-relative PNG path).

use serde_json::json;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use std::sync::Arc;

use super::customization::{
    MaterialLookup, bind_item_materials, customizable_materials, exported_parameters, port_material_slot, resolve_chf_materials,
};
use super::material_overrides::customize_material;
use super::identity_context::HeadAssets;
use super::items::{load_head_items, resolve_head_items};
use super::part_source::{PartSource, geometry_path};
use super::wrinkles::SLOT_LAYOUT;
use super::clips::CharacterAnimation;
use super::loadout::LoadoutEntry;
use super::outfit::Outfit;
use super::{CharacterError, gender_tag};
use crate::decomposed::{DecomposedInput, texture_png};
use crate::pipeline::{DecomposedExport, ExportOptions, ExportedFile, ExportedFileKind, PngCache, write_decomposed_export_blend};

/// Package geometry path of a reshaped part of `character`: the shape is
/// this character's own, so it lives in `Characters/<character>/` instead of
/// at the shared source path (another character would overwrite it). Only
/// the file name is kept: the source directories are deep, and Windows
/// cannot open library paths past 260 characters.
fn character_geometry_path(character: &str, p4k_path: &str) -> String {
    let path = geometry_path(p4k_path);
    let file = path.rsplit('/').next().unwrap_or(&path);
    format!("Characters/{}/{file}", crate::decomposed::sanitize_identifier(character))
}

/// Merge the CHF overrides `entry` into `mtl` (the customizer's
/// `customizable_materials` say what it edits), give the result the
/// character's own path, and name that path in the entry. The two must stay
/// equal: the add-on finds the CHF overrides of a material by its path.
/// Returns the CHF colours whose shader parameter the presets do not export.
fn own_material(
    character: &str,
    mtl: &mut crate::mtl::MtlFile,
    entry: &mut super::customization::CustomizedMaterial,
    editable: Option<&super::customization::CustomizableMaterial>,
    exported: Option<&std::collections::BTreeSet<String>>,
) -> Vec<String> {
    let unknown = customize_material(mtl, entry, editable, exported.unwrap_or(&Default::default()));
    if let Some(source) = mtl.source_path.as_deref() {
        let own = character_geometry_path(character, source);
        mtl.source_path = Some(own.clone());
        entry.mtl_path = Some(own);
    }
    unknown
}

/// Export a CHF character as a decomposed package (in memory; the caller
/// writes [`DecomposedExport::files`] under its export root). `name` is the
/// root scene instance (and so the package directory) name. `opts.kind`
/// must be `Decomposed` with `format: Blend` or `Glb`. `animation` is what the
/// package plays (`CharacterAnimation::default()`: the rest pose);
/// `loadout` what the character wears over its body (empty: nothing).
pub fn export_character_package(
    p4k: &MappedP4k,
    db: &Database,
    chf_bytes: &[u8],
    name: &str,
    opts: &ExportOptions,
    animation: &CharacterAnimation<'_>,
    loadout: &[LoadoutEntry],
) -> Result<DecomposedExport, CharacterError> {
    let chf = starbreaker_chf::ChfFile::from_chf(chf_bytes)?
        .parse()
        .map_err(|e| CharacterError::Chf(e.into()))?;
    let gender = gender_tag(chf.dna.gender_hash);
    let mut customization = resolve_chf_materials(&MaterialLookup::load(db)?, &chf.materials);
    let item_defs = resolve_head_items(db, &chf.itemport, gender);
    let items = load_head_items(p4k, &item_defs);
    let mut assets = HeadAssets::load(p4k, chf.dna.gender_hash, chf.dna.variant_hash)?;
    assets.bind_part_materials(p4k, &super::items::default_loadout_parts(p4k, db, &chf.itemport, gender))?;
    let outfit = Outfit::load(p4k, db, &chf, loadout);
    // Neutral identity, every part, the head's blendshapes (a face clip's
    // expression blendshapes), the outfit and the clip.
    let mut rig = assets.character_rig(&chf.dna, &items, &outfit, animation)?;

    // The rig's parts are LOD0 pipeline meshes; the writer takes the same LOD.
    let lod0 = ExportOptions { lod_level: 0, ..opts.clone() };
    let opts = &lod0;
    let mut png_cache = PngCache::new();
    let head_mtl = customization
        .iter()
        .find(|m| m.name == "Head Material")
        .and_then(|m| m.mtl_path.clone())
        .unwrap_or_default();
    if !head_mtl.is_empty() {
        rig.head_source = Arc::new(PartSource::load(p4k, assets.head_skin_path(), &head_mtl)?);
    }
    let mut root_mesh = rig.head_mesh()?;
    let (mut root_mtl, mut root_nmc) = (rig.head_materials(), rig.head_source.nmc.clone().filter(|_| !rig.head_hidden));
    // The CHF overrides merged into the head material, as the game draws it.
    // The result is this character's own material: its own source path, so
    // its sidecar does not replace the sidecar of the shared `.mtl`.
    let editable = customizable_materials(db);
    let exported = exported_parameters(db);
    let head_slot = port_material_slot("head_itemport");
    if let (Some(mtl), Some(head)) = (root_mtl.as_mut(), customization.iter_mut().find(|m| m.slot == head_slot)) {
        let unknown = own_material(name, mtl, head, editable.get(&head_slot), exported.get(&head_slot));
        if !unknown.is_empty() {
            log::warn!("CHF head colours that no serialization preset exports, not applied: {unknown:?}");
        }
    }
    // The same for the body: the CHF slot of its port (`BodyMaterial`).
    let mut body_mtl = None;
    if let Some(body) = &outfit.body {
        let slot = port_material_slot(&body.item.port);
        let part = rig.parts.iter_mut().find(|p| Arc::ptr_eq(&p.source, &body.source));
        if let (Some(part), Some(entry)) = (part, customization.iter_mut().find(|m| m.slot == slot)) {
            let mut source = (*part.source).clone();
            if let Some(mtl) = source.materials.as_mut() {
                let unknown = own_material(name, mtl, entry, editable.get(&slot), exported.get(&slot));
                if !unknown.is_empty() {
                    log::warn!("CHF body colours that no serialization preset exports, not applied: {unknown:?}");
                }
                body_mtl = mtl.source_path.clone();
            }
            part.source = Arc::new(source);
        }
    }
    let mut children = rig.part_payloads(name, |source| character_geometry_path(name, &source.skin_path))?;

    // GLB parts carry their own complete bind rig and follow the package leader.
    // Promote a visible skinned part when clothing hides the head: a skeleton-only
    // root is otherwise omitted by the decomposed writer.
    let glb = opts.format == crate::pipeline::ExportFormat::Glb;
    let mut root_geometry = character_geometry_path(name, assets.head_skin_path());
    if glb {
        for child in &mut children { child.bones = rig.bones(); child.nmc = None; }
        root_nmc = None;
        if root_mesh.positions.is_empty() {
            let first = children.iter().position(|p| p.mesh.skin.is_some())
                .ok_or_else(|| CharacterError::Loadout("character has no visible skinned part".into()))?;
            let part = children.remove(first);
            root_mesh = part.mesh; root_mtl = part.materials; root_geometry = part.geometry_path;
        }
    }

    // (port, effective .mtl) per item and the body, for binding the CHF
    // material slots.
    let item_materials: Vec<(String, String)> = items
        .iter()
        .map(|i| (&i.item.port, &i.source))
        .filter_map(|(port, source)| Some((port.clone(), source.materials.as_ref()?.source_path.clone()?)))
        .chain(outfit.body.as_ref().and_then(|b| {
            let mtl = body_mtl.clone().or_else(|| b.source.materials.as_ref()?.source_path.clone())?;
            Some((b.item.port.clone(), mtl))
        }))
        .collect();
    let pairs: Vec<(&str, &str)> = item_materials.iter().map(|(p, m)| (p.as_str(), m.as_str())).collect();
    bind_item_materials(&mut customization, &pairs);

    let input = DecomposedInput {
        entity_name: name.to_owned(),
        geometry_path: root_geometry,
        assembly_kind: glb.then(|| "character".into()),
        weapon_assembly: None,
        weapon_assembly_diagnostics: None,
        material_path: root_mtl.as_ref().and_then(|m| m.source_path.clone()).unwrap_or_default(),
        root_mesh,
        root_materials: root_mtl,
        root_nmc,
        root_palette: None,
        available_palettes: Vec::new(),
        root_bones: rig.bones(),
        animation_sources: if glb { Vec::new() } else { crate::animation::rig_sources::rig_sources(None, children.iter().filter_map(|child| {
            child.skeleton_source_path.as_ref().map(|path| (child.entity_name.clone(), path.clone()))
        })) },
        root_animation_controller: None,
        children,
        interiors: Default::default(),
        paint_variants: Vec::new(),
        animations: rig.animations.clone(),
        physics_grid: None,
    };
    let mut export = if glb {
        crate::decomposed::write_decomposed_export(db, p4k, input, opts, None, None, None,
            PngCache::new(), Default::default(), Default::default(), &mut |_| None)
    } else {
        write_decomposed_export_blend(db, p4k, input, opts, None, None, None, None)
    }.map_err(|e| CharacterError::Customization(format!("package export: {e}")))?;

    // CHF override textures → package PNGs, mapped per submaterial.
    let mut customization_json = serde_json::to_value(&customization).expect("serialize customization");
    for sub in customization_json
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(|m| m["submaterials"].as_array_mut())
        .flatten()
    {
        let mut exports = serde_json::Map::new();
        let textures = sub["textures"].as_object().cloned().unwrap_or_default();
        for (slot, source) in &textures {
            let Some((path, bytes)) = source.as_str().and_then(|s| texture_png(p4k, &mut png_cache, s, opts.texture_mip))
            else {
                eprintln!("CHF texture {source} ({slot}) could not be exported");
                continue;
            };
            if !export.files.iter().any(|f| f.relative_path.eq_ignore_ascii_case(&path)) {
                export.files.push(ExportedFile { relative_path: path.clone(), bytes, kind: ExportedFileKind::TextureAsset });
            }
            exports.insert(slot.clone(), json!(path));
        }
        sub["texture_exports"] = serde_json::Value::Object(exports);
    }

    // Character metadata on the root scene instance.
    let character = json!({
        "source": "chf",
        "gender": gender,
        "customization": customization_json,
        "wrinkles": {
            "shader": "HumanSkin_V2 %WRINKLE_BLENDING_2",
            "slots": SLOT_LAYOUT.iter().map(|s| json!({"panel": s.panel, "channel": s.channel, "band": s.band, "tile": s.tile})).collect::<Vec<_>>(),
        },
    });
    let scene = export
        .files
        .iter_mut()
        .find(|f| f.relative_path.ends_with("/scene.json"))
        .ok_or_else(|| CharacterError::Customization("package has no scene.json".into()))?;
    let mut value: serde_json::Value = serde_json::from_slice(&scene.bytes)
        .map_err(|e| CharacterError::Customization(format!("scene.json: {e}")))?;
    value["root_entity"]["character"] = character;
    scene.bytes = serde_json::to_vec_pretty(&value).expect("serialize scene.json");
    Ok(export)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_geometry_paths_are_per_character() {
        assert_eq!(
            character_geometry_path("Mascu Line", r"Data\Objects\A\b.skin"),
            "Characters/mascu_line/b.skin"
        );
        assert_ne!(character_geometry_path("a", "Objects/b.skin"), character_geometry_path("c", "Objects/b.skin"));
    }

    #[test]
    fn the_head_material_and_its_customization_entry_name_one_path() {
        let mut mtl = crate::mtl::MtlFile {
            materials: Vec::new(),
            source_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            paint_override: None,
            material_set: Default::default(),
        };
        let mut head = super::super::customization::CustomizedMaterial {
            name: "Head Material".into(),
            slot: 0,
            mtl_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            applies_to: None,
            submaterials: Vec::new(),
        };
        own_material("Mascu Line", &mut mtl, &mut head, None, None);
        assert_eq!(mtl.source_path.as_deref(), Some("Characters/mascu_line/head.mtl"));
        assert_eq!(head.mtl_path, mtl.source_path);
    }
}
