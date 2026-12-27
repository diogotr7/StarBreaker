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
//! selects (the entry of the head's slot, resolved through DataCore). Each
//! part (and the head) is bound to the CHF port whose item has its geometry
//! ([`super::items::port_geometries`]), and so to the CHF material slot of
//! that port: the slot's overrides are merged into the part's material
//! ([`super::rig_materials::customize_rig`])
//! ([`super::material_overrides`]: head skin, body skin, hair, brows, beard,
//! universal scalp, eyes) under the character's own path
//! `Characters/<name>/<file>.mtl`, which the slot's entry names in
//! `applies_to` (and in `mtl_path` when the CHF selects the `.mtl`).
//!
//! Reshaped parts are the character's own geometry, so their mesh assets
//! live in `Characters/<name>/` ([`character_geometry_path`]). The body and
//! the garments keep the shape of their file, so a Blender package writes
//! them once for every character, at a short shared path
//! ([`super::outfit::piece_geometry_path`]), with all their zones (each face
//! names its zone); the head and its parts are written also when a garment
//! covers them. The `outfit` block says what is covered
//! ([`super::outfit::Outfit::scene_block`]), with the bones the parts add and
//! the asset paths of each outfit object ([`super::outfit_assets`]); the
//! add-on hides what is covered. The GLB
//! leaves what is covered out. With a
//! [`CharacterAnimation`] the package carries its clip as Blender actions
//! (armature in scene.blend; a face clip's blendshapes as the head's shape
//! keys, animated with the head asset).
//!
//! [`export_character_package_with`] adds a set of face choices
//! ([`super::choices::ChoiceSet`]): the other hair, beard, stubble and brow
//! styles of the set as extra items fitted to the head
//! ([`super::choices_package::plan_items`]), and the makeup and tattoo
//! images of the set, written under `character.choices`. The GLB always
//! takes the file's own choices only.
//!
//! A Blender package also writes `character.body`: the player actor's body
//! mapping for the add-on's body sliders ([`super::body_mapping`]).
//!
//! [`export_character_outfit`] is the fast form of an outfit change
//! (WOR-1984): the same steps with the rig's skeleton only
//! (`HeadAssets::skeleton_rig`), no face shape, the export root's existing
//! assets named and not made again, and only the `outfit` block in
//! `character`.
//!
//! Both forms are marked `assembly_kind: "character"`. The root scene
//! instance gains a `character` object: the resolved CHF
//! material customization (skin tone, blemishes, makeup, eye and hair
//! colours — see [`super::customization`]) and the HumanSkin_V2 wrinkle
//! slot layout, for the importer's skin material. The CHF's override
//! textures are exported as package PNGs; each customized submaterial maps
//! them in `texture_exports` (`TexSlotN` → package-relative PNG path).

use serde_json::json;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::customization::{
    MaterialLookup, customizable_materials, exported_parameters, exported_texture_slots, resolve_chf_materials,
    with_linked_parameters,
};
use super::choices::{ChoiceSet, customizer_choices};
use super::choices_package::{PartsView, choices_block, fill_empty_pattern_tiles, item_block, linked_materials, option_ports, plan_items, stamp_order};
use super::face_controls::{self, ControlSet, customizer_controls};
use super::face_shape::{FaceShapeInput, DATA_FILE as FACE_SHAPE_FILE};
use super::rig_materials::{Customizer, customize_rig};
use super::identity_context::HeadAssets;
use super::items::{head_item_variants, load_head_items, resolve_head_items};
use super::part_source::geometry_path;
use super::wrinkles::SLOT_LAYOUT;
use super::clips::CharacterAnimation;
use super::loadout::LoadoutEntry;
use super::outfit::{Outfit, piece_geometry_path};
use super::shared::Covered;
use super::{CharacterError, gender_tag};
use crate::decomposed::{DecomposedInput, texture_png};
use crate::pipeline::{DecomposedExport, ExportOptions, ExportedFile, ExportedFileKind, PngCache, write_decomposed_export_blend};

/// Package geometry path of a reshaped part of `character`: the shape is
/// this character's own, so it lives in `Characters/<character>/` instead of
/// at the shared source path (another character would overwrite it). Only
/// the file name is kept: the source directories are deep, and Windows
/// cannot open library paths past 260 characters.
pub(super) fn character_geometry_path(character: &str, p4k_path: &str) -> String {
    let path = geometry_path(p4k_path);
    let file = path.rsplit('/').next().unwrap_or(&path);
    format!("{}/{file}", character_dir(character))
}

/// The folder of `character`'s own assets, relative to the shared asset
/// root `Data/`. Names that sanitize alike share it.
pub fn character_dir(character: &str) -> String {
    format!("Characters/{}", crate::decomposed::sanitize_identifier(character))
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
    export_character_package_with(p4k, db, chf_bytes, name, opts, animation, loadout, &ChoiceSet::default())
}

/// [`export_character_package`] with the face choices of `choices`
/// ([`super::choices_package`]): a Blender package also holds those options,
/// and its `character.choices` block lists them. A GLB holds the file's only.
#[allow(clippy::too_many_arguments)]
pub fn export_character_package_with(
    p4k: &MappedP4k,
    db: &Database,
    chf_bytes: &[u8],
    name: &str,
    opts: &ExportOptions,
    animation: &CharacterAnimation<'_>,
    loadout: &[LoadoutEntry],
    choices: &ChoiceSet,
) -> Result<DecomposedExport, CharacterError> {
    export_package(p4k, db, chf_bytes, name, opts, animation, loadout, choices, None)
}

/// The `outfit` block of [`export_character_package_with`] (Blender
/// package, rest pose) for an export root whose files are `existing`
/// (`Data/` paths in lower case → path on disk) under `root`, with no shape
/// work: the finished materials of its items are its only new files, made from
/// the meshes, sidecars and graphs on disk. The rig is [`HeadAssets::skeleton_rig`], the writer names the
/// meshes, sidecars and textures of `existing` without making them again
/// (`ExportOptions::reuse_existing_sidecars`), the outfit names each file of
/// `existing` by its path on disk
/// ([`super::outfit_change::name_on_disk`]), and the `character` block of
/// `scene.json` holds the `outfit` only. Each reusable asset in the result
/// is one that `existing` lacks: the caller then needs the full export
/// (WOR-1984).
#[allow(clippy::too_many_arguments)]
pub fn export_character_outfit(
    p4k: &MappedP4k,
    db: &Database,
    chf_bytes: &[u8],
    name: &str,
    opts: &ExportOptions,
    loadout: &[LoadoutEntry],
    choices: &ChoiceSet,
    root: &Path,
    existing: &HashMap<String, String>,
) -> Result<DecomposedExport, CharacterError> {
    if opts.format != crate::pipeline::ExportFormat::Blend {
        return Err(CharacterError::Customization("an outfit export is a Blender package".into()));
    }
    let opts = ExportOptions { reuse_existing_sidecars: true, ..opts.clone() };
    export_package(p4k, db, chf_bytes, name, &opts, &CharacterAnimation::default(), loadout, choices, Some(OnDisk { root, existing }))
}

/// The export root of an outfit export, and its files ([`export_character_outfit`]).
#[derive(Clone, Copy)]
struct OnDisk<'a> {
    root: &'a Path,
    existing: &'a HashMap<String, String>,
}

/// [`export_character_package_with`]; with `on_disk`, its outfit form
/// ([`export_character_outfit`]).
#[allow(clippy::too_many_arguments)]
fn export_package(
    p4k: &MappedP4k,
    db: &Database,
    chf_bytes: &[u8],
    name: &str,
    opts: &ExportOptions,
    animation: &CharacterAnimation<'_>,
    loadout: &[LoadoutEntry],
    choices: &ChoiceSet,
    on_disk: Option<OnDisk<'_>>,
) -> Result<DecomposedExport, CharacterError> {
    let outfit_only = on_disk.is_some();
    let chf = starbreaker_chf::ChfFile::from_chf(chf_bytes)?
        .parse()
        .map_err(|e| CharacterError::Chf(e.into()))?;
    let gender = gender_tag(chf.dna.gender_hash);
    let mut customization = resolve_chf_materials(&MaterialLookup::load(db)?, &chf.materials);
    // Each mesh a head item can draw: a head wear swap (a hat on the hair)
    // only changes which is shown ([`Outfit::wears`]).
    let glb = opts.format == crate::pipeline::ExportFormat::Glb;
    let choices = if glb { &ChoiceSet::default() } else { choices };
    let localization = super::catalogue::localization(p4k);
    let editable = customizable_materials(db);
    let exported = with_linked_parameters(exported_parameters(db), &editable);
    let texture_slots = exported_texture_slots(db);
    let choice_defs = customizer_choices(db, &texture_slots, &exported, &localization);
    let item_slots = plan_items(db, &choice_defs.items, &chf.itemport, gender, choices, &localization);
    fill_empty_pattern_tiles(&choice_defs.patterns, &mut customization);
    let mut item_defs = resolve_head_items(db, &chf.itemport, gender);
    item_defs.extend(item_slots.iter().flat_map(|s| s.extra_items().cloned()));
    item_defs.extend(head_item_variants(&item_defs));
    let items = load_head_items(p4k, &item_defs);
    let mut assets = HeadAssets::load(p4k, chf.dna.gender_hash, chf.dna.variant_hash)?;
    assets.bind_part_materials(p4k, &super::items::default_loadout_parts(p4k, db, &chf.itemport, gender))?;
    let outfit = Outfit::load(p4k, db, &chf, loadout);
    let covered = if glb { Covered::Removed } else { Covered::Kept };
    // Neutral identity, every part, the head's blendshapes (a face clip's
    // expression blendshapes), the outfit and the clip.
    // The outfit form reads the rig's skeleton and parts, not their shapes
    // (`Covered::Kept`, rest pose: as `character_rig` with all items kept).
    let mut rig = if outfit_only {
        let mut rig = assets.skeleton_rig(&chf.dna, &items)?;
        rig.dress(&outfit);
        rig
    } else {
        assets.character_rig(&chf.dna, &items, &outfit, animation, covered)?
    };
    // The live face shape's data (Blender only): the head, eyes, teeth, the
    // joints and every fitted part, including the face choices.
    let face_shape = if glb || outfit_only {
        None
    } else {
        let regions = super::face_regions::customizer_regions(db, &localization);
        let selectable = super::face_regions::selectable_heads(db, gender);
        Some(assets.face_shape(&chf.dna, &items, &FaceShapeInput { head_entity: name, regions: &regions, selectable: &selectable })?)
    };
    // What a covered CHF port hides, for the `outfit` block (Kept only).
    let head_covered = outfit.hides_geometry(assets.head_skin_path());
    let covered_items: BTreeSet<String> =
        items.iter().filter(|i| !outfit.wears(i)).map(|i| i.source.skin_path.to_lowercase()).collect();
    let mut covered_objects: BTreeSet<String> = rig
        .parts
        .iter()
        .filter(|p| covered_items.contains(&p.source.skin_path.to_lowercase()) || (head_covered && assets.is_head_submesh(p)))
        .map(|p| p.name.clone())
        .collect();
    if head_covered {
        covered_objects.insert(name.to_owned());
    }

    // The rig's parts are LOD0 pipeline meshes; the writer takes the same LOD.
    let lod0 = ExportOptions { lod_level: 0, ..opts.clone() };
    let opts = &lod0;
    let mut png_cache = PngCache::new();
    // The CHF overrides merged into each material, as the game draws it
    // ([`customize_rig`]). The result is this character's own material: its
    // own source path, so its sidecar does not replace the sidecar of the
    // shared `.mtl`.
    let mut ports = super::items::port_geometries(db, &chf.itemport);
    ports.extend(option_ports(&item_slots));
    let control_defs = customizer_controls(db);
    let data = Customizer {
        controls: face_controls::assign(&control_defs, &editable, &customization),
        textures: texture_slots,
        editable,
        exported,
    };
    let mut controls = ControlSet::default();
    // Each part's `.mtl` before the merge: a linked port's choice names it.
    let source_mtl: Vec<Option<String>> =
        rig.parts.iter().map(|p| p.source.materials.as_ref().and_then(|m| m.source_path.clone())).collect();
    customize_rig(p4k, name, &mut rig, assets.head_skin_path(), &items, &ports, &linked_materials(&item_slots), &mut customization, &data, &mut controls)?;
    // Before the export: the finished materials of `scene.blend` have the control nodes.
    let mut controls_json = controls.scene_block(&control_defs, &localization);
    let mut root_mesh = rig.head_mesh()?;
    let (mut root_mtl, mut root_nmc) = (rig.head_materials(), rig.head_source.nmc.clone().filter(|_| !rig.head_hidden));
    let port_geometry: Vec<(String, String)> =
        items.iter().map(|i| (i.item.port.clone(), geometry_path(&i.item.geometry).to_lowercase())).collect();
    let choice_slots =
        item_block(&item_slots, &PartsView { parts: &rig.parts, source_mtl: &source_mtl, port_geometry: &port_geometry });
    let mut children = rig.part_payloads(name, covered, |source| {
        if covered == Covered::Kept && outfit.is_piece(&source.skin_path) {
            piece_geometry_path(&source.skin_path)
        } else {
            character_geometry_path(name, &source.skin_path)
        }
    })?;

    // GLB parts carry their own complete bind rig and follow the package leader.
    // Promote a visible skinned part when clothing hides the head: a skeleton-only
    // root is otherwise omitted by the decomposed writer.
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
    // Rigid items keep their own mesh and skeleton, on their port bone.
    children.extend(outfit.rigid_payloads(p4k, db, name, opts));

    // Before the export: the finished materials of the items follow it.
    let outfit_block = (covered == Covered::Kept).then(|| {
        let mut block = outfit.scene_block(head_covered, &covered_objects);
        block["bones"] = super::outfit_assets::added_bones(&rig.bones(), &rig.base_bones());
        block
    });
    let mut character = json!({"controls": controls_json});
    if let Some(block) = outfit_block {
        character["outfit"] = block;
    }
    if !outfit_only {
        // The finished materials of a linked object follow the options. The full block comes later.
        character["choices"] = json!({"slots": choice_slots});
    }
    let input = DecomposedInput {
        entity_name: name.to_owned(),
        geometry_path: root_geometry,
        assembly_kind: Some("character".into()),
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
        landing: None,
        vehicle_length: None,
        character: Some(character),
    };
    let mut export = if glb {
        crate::decomposed::write_decomposed_export(db, p4k, input, opts, None, None, None, None,
            PngCache::new(), Default::default(), Default::default(), &mut |_| None)
    } else {
        let load = on_disk.map(|OnDisk { root, existing }| {
            move |path: &str| std::fs::read(root.join(existing.get(&path.to_ascii_lowercase())?)).ok()
        });
        let load = load.as_ref().map(|load| load as &(dyn Fn(&str) -> Option<Vec<u8>> + Sync));
        write_decomposed_export_blend(db, p4k, input, opts, None, on_disk.map(|disk| disk.existing), None, load)
    }.map_err(|e| CharacterError::Customization(format!("package export: {e}")))?;
    if let Some(disk) = on_disk {
        return with_character(export, json!({}), Some(disk.existing));
    }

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

    // A pattern option's image: a package PNG.
    let mut image = |source: &str| {
        let (path, bytes) = texture_png(p4k, &mut png_cache, source, opts.texture_mip)?;
        if !export.files.iter().any(|f| f.relative_path.eq_ignore_ascii_case(&path)) {
            export.files.push(ExportedFile { relative_path: path.clone(), bytes, kind: ExportedFileKind::TextureAsset });
        }
        Some(path)
    };
    let mut choices_json = choices_block(&choice_defs, choices, choice_slots, &controls, &controls_json, &customization, &mut image);
    stamp_order(&mut controls_json, &choice_defs);
    stamp_order(&mut choices_json["slots"], &choice_defs);

    // Character metadata on the root scene instance.
    let mut character = json!({
        "source": "chf",
        "gender": gender,
        "customization": customization_json,
        "wrinkles": {
            "shader": "HumanSkin_V2 %WRINKLE_BLENDING_2",
            "slots": SLOT_LAYOUT.iter().map(|s| json!({"panel": s.panel, "channel": s.channel, "band": s.band, "tile": s.tile})).collect::<Vec<_>>(),
        },
        "controls": controls_json,
        "choices": choices_json,
    });
    let scene_dir = export.files.iter().find(|f| f.relative_path.ends_with("/scene.json")).map(|f| f.relative_path.trim_end_matches("scene.json").to_owned());
    if !glb {
        // The body sliders' bone groups (Blender only).
        let bones = rig.bones();
        character["body"] = super::body_mapping::load(db)?.scene_block(bones.iter().map(|b| b.name.as_str()))?;
    }
    if let (Some(shape), Some(dir)) = (face_shape, scene_dir) {
        character["face_shape"] = shape.block;
        export.files.push(ExportedFile { relative_path: format!("{dir}{FACE_SHAPE_FILE}"), bytes: shape.data, kind: ExportedFileKind::PackageManifest });
    }
    with_character(export, character, None)
}

/// `export` with `character` as its `scene.json`'s `root_entity.character`,
/// and the `outfit` that the export has there. Each outfit object gets its package assets
/// ([`super::outfit_assets::link_assets`]), named as on disk when they are
/// in `existing` ([`super::outfit_change::name_on_disk`]).
fn with_character(
    mut export: DecomposedExport,
    mut character: serde_json::Value,
    existing: Option<&HashMap<String, String>>,
) -> Result<DecomposedExport, CharacterError> {
    let scene = export
        .files
        .iter_mut()
        .find(|f| f.relative_path.ends_with("/scene.json"))
        .ok_or_else(|| CharacterError::Customization("package has no scene.json".into()))?;
    let mut value: serde_json::Value = serde_json::from_slice(&scene.bytes)
        .map_err(|e| CharacterError::Customization(format!("scene.json: {e}")))?;
    let outfit = value["root_entity"]["character"]["outfit"].take();
    let is_dressed = outfit.is_object();
    if is_dressed {
        character["outfit"] = outfit;
    }
    value["root_entity"]["character"] = character;
    if is_dressed {
        super::outfit_assets::link_assets(&mut value);
    }
    if let Some(existing) = existing {
        super::outfit_change::name_on_disk(existing, &mut value["root_entity"]["character"]["outfit"]);
    }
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
}
