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
use std::sync::Arc;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::customization::{
    CustomizableMaterial, CustomizedMaterial, MaterialLookup, MaterialTarget, customizable_materials, exported_parameters,
    exported_texture_slots,
    port_material_slot, resolve_chf_materials, with_linked_parameters,
};
use super::choices::{ChoiceSet, customizer_choices};
use super::choices_package::{PartsView, choices_block, fill_empty_pattern_tiles, item_block, option_ports, plan_items, stamp_order};
use super::face_controls::{self, ControlSet, customizer_controls};
use super::face_shape::{FaceShapeInput, DATA_FILE as FACE_SHAPE_FILE};
use super::material_overrides::customize_material;
use super::identity_context::HeadAssets;
use super::items::{head_item_variants, load_head_items, resolve_head_items};
use super::part_source::{PartSource, geometry_path};
use super::wrinkles::SLOT_LAYOUT;
use super::clips::CharacterAnimation;
use super::loadout::LoadoutEntry;
use super::outfit::{Outfit, piece_geometry_path};
use super::shared::Covered;
use super::{CharacterError, gender_tag};
use crate::decomposed::{DecomposedInput, texture_png};
use crate::mtl::MtlFile;
use crate::pipeline::{DecomposedExport, ExportOptions, ExportedFile, ExportedFileKind, PngCache, write_decomposed_export_blend};

/// Package geometry path of a reshaped part of `character`: the shape is
/// this character's own, so it lives in `Characters/<character>/` instead of
/// at the shared source path (another character would overwrite it). Only
/// the file name is kept: the source directories are deep, and Windows
/// cannot open library paths past 260 characters.
fn character_geometry_path(character: &str, p4k_path: &str) -> String {
    let path = geometry_path(p4k_path);
    let file = path.rsplit('/').next().unwrap_or(&path);
    format!("{}/{file}", character_dir(character))
}

/// The folder of `character`'s own assets, relative to the shared asset
/// root `Data/`. Names that sanitize alike share it.
pub fn character_dir(character: &str) -> String {
    format!("Characters/{}", crate::decomposed::sanitize_identifier(character))
}

/// What the game's customizer data says about the CHF material slots.
#[derive(Default)]
struct Customizer {
    /// What the customizer edits for each slot.
    editable: HashMap<u32, CustomizableMaterial>,
    /// The parameters that the serialization presets export for each slot.
    exported: HashMap<u32, BTreeSet<String>>,
    /// The texture slots that the presets export, with their names.
    textures: HashMap<u32, BTreeMap<String, String>>,
    /// The control of each parameter of each slot ([`face_controls::assign`]).
    controls: HashMap<u32, BTreeMap<String, String>>,
}

/// Merge the CHF overrides of the material slots `slots` into `mtl` (the
/// customizer's `editable` data says which submaterials each slot edits),
/// give the result the character's own path, and name that path in each
/// slot's entry: `applies_to` (with the edited submaterials), and `mtl_path`
/// when the CHF selects the `.mtl` (the head, the body). The add-on finds
/// the CHF overrides of a material by its path, so the two must stay equal.
///
/// Each submaterial that gets overrides is editable after import
/// ([`crate::mtl::EditableInputs`]): the parameters and texture slots that
/// the slot's serialization presets export stay inputs of its graph, so the
/// add-on's character controls reach them. `controls` gets each control of
/// those parameters, and a pattern control for each exported texture slot
/// that the CHF fills.
fn own_material(
    character: &str,
    mtl: &mut MtlFile,
    customization: &mut [CustomizedMaterial],
    slots: &[u32],
    data: &Customizer,
    controls: &mut ControlSet,
) {
    let own = mtl.source_path.as_deref().map(|source| character_geometry_path(character, source));
    let no_names = BTreeSet::new();
    let no_textures = BTreeMap::new();
    for &slot in slots {
        let Some(entry) = customization.iter_mut().find(|m| m.slot == slot) else { continue };
        let exported = data.exported.get(&slot).unwrap_or(&no_names);
        let textures = data.textures.get(&slot).unwrap_or(&no_textures);
        let merged = customize_material(mtl, entry, data.editable.get(&slot), exported);
        if !merged.unknown.is_empty() {
            log::warn!("CHF {}: values that no serialization preset exports, not applied: {:?}", entry.name, merged.unknown);
        }
        let material = own.clone().or_else(|| mtl.source_path.clone()).unwrap_or_default();
        for (k, &index) in merged.submaterials.iter().enumerate() {
            let sub = &mut mtl.materials[index as usize];
            sub.editable.params.extend(exported.iter().cloned());
            sub.editable.texture_slots.extend(textures.keys().cloned());
            for (parameter, id) in data.controls.get(&slot).into_iter().flatten() {
                if exported.contains(parameter) {
                    let value = sub.public_params.iter().find(|p| p.name == *parameter).map(|p| p.value.as_str());
                    controls.add(id, &material, index, value);
                }
            }
            let filled = entry.submaterials.get(k).map(|o| &o.textures);
            for (texture_slot, name) in textures {
                controls.add_texture(slot, texture_slot, &material, index);
                if filled.is_some_and(|t| t.contains_key(texture_slot)) {
                    controls.add_pattern(&entry.name, texture_slot, name, &material, index);
                }
            }
        }
        if let Some(own) = &own {
            if entry.mtl_path.is_some() {
                entry.mtl_path = Some(own.clone());
            }
            entry.applies_to = Some(MaterialTarget { mtl_path: own.clone(), submaterials: merged.submaterials });
        }
    }
    if own.is_some() {
        mtl.source_path = own;
    }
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
    let mut rig = assets.character_rig(&chf.dna, &items, &outfit, animation, covered)?;
    // The live face shape's data (Blender only): the head, eyes, teeth, the
    // joints and every fitted part, including the face choices.
    let face_shape = if glb {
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
    // The CHF material slot of each part: the slot of the port whose item
    // has the part's geometry.
    let mut ports = super::items::port_geometries(db, &chf.itemport);
    ports.extend(option_ports(&item_slots));
    let slot_of = |skin_path: &str| {
        let geometry = geometry_path(skin_path).to_lowercase();
        ports.iter().find(|(_, g)| g.contains(&geometry)).map(|(port, _)| port_material_slot(port))
    };
    let head_slot = slot_of(assets.head_skin_path());
    let head_mtl = customization
        .iter()
        .find(|m| Some(m.slot) == head_slot)
        .and_then(|m| m.mtl_path.clone())
        .unwrap_or_default();
    if !head_mtl.is_empty() {
        rig.head_source = Arc::new(PartSource::load(p4k, assets.head_skin_path(), &head_mtl)?);
    }
    let mut root_mesh = rig.head_mesh()?;
    let (mut root_mtl, mut root_nmc) = (rig.head_materials(), rig.head_source.nmc.clone().filter(|_| !rig.head_hidden));
    // The CHF overrides merged into each material, as the game draws it.
    // The result is this character's own material: its own source path, so
    // its sidecar does not replace the sidecar of the shared `.mtl`. Parts
    // that share a `.mtl` (a hair and the universal scalp) share the merged
    // copy, with the overrides of each part's slot.
    let control_defs = customizer_controls(db);
    let data = Customizer {
        controls: face_controls::assign(&control_defs, &editable, &customization),
        textures: texture_slots,
        editable,
        exported,
    };
    let mut controls = ControlSet::default();
    let chf_slots: BTreeSet<u32> = customization.iter().map(|m| m.slot).collect();
    let customized = |slot: &Option<u32>| slot.filter(|s| chf_slots.contains(s));
    if let (Some(mtl), Some(slot)) = (root_mtl.as_mut(), customized(&head_slot)) {
        own_material(name, mtl, &mut customization, &[slot], &data, &mut controls);
    }
    // A head wear variant with a `.mtl` of its own (the hair's cap) is not
    // the slot's material: the slot names its base item's.
    let mtl_of = |i: &super::items::HeadItemMesh| i.source.materials.as_ref().and_then(|m| m.source_path.clone()).map(|p| p.to_lowercase());
    let own_mtl: BTreeSet<String> = items
        .iter()
        .filter(|v| !v.item.geometry.eq_ignore_ascii_case(&v.item.base))
        .filter(|v| {
            items.iter().find(|b| b.item.port == v.item.port && b.item.geometry.eq_ignore_ascii_case(&v.item.base)).map(mtl_of) != Some(mtl_of(v))
        })
        .map(|v| v.source.skin_path.to_lowercase())
        .collect();
    // Each part's `.mtl` before the merge: a linked port's choice names it.
    let source_mtl: Vec<Option<String>> =
        rig.parts.iter().map(|p| p.source.materials.as_ref().and_then(|m| m.source_path.clone())).collect();
    let mut groups: Vec<(String, Vec<usize>, Vec<u32>)> = Vec::new();
    for (i, part) in rig.parts.iter().enumerate() {
        if own_mtl.contains(&part.source.skin_path.to_lowercase()) {
            continue;
        }
        let Some(slot) = customized(&slot_of(&part.source.skin_path)) else { continue };
        let Some(path) = part.source.materials.as_ref().and_then(|m| m.source_path.clone()) else { continue };
        match groups.iter_mut().find(|(p, ..)| p.eq_ignore_ascii_case(&path)) {
            Some((_, parts, slots)) => {
                parts.push(i);
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            None => groups.push((path, vec![i], vec![slot])),
        }
    }
    for (_, parts, slots) in groups {
        let Some(mut mtl) = rig.parts[parts[0]].source.materials.clone() else { continue };
        own_material(name, &mut mtl, &mut customization, &slots, &data, &mut controls);
        for i in parts {
            let mut source = (*rig.parts[i].source).clone();
            source.materials = Some(mtl.clone());
            rig.parts[i].source = Arc::new(source);
        }
    }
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

    // A pattern option's image: a package PNG.
    let mut image = |source: &str| {
        let (path, bytes) = texture_png(p4k, &mut png_cache, source, opts.texture_mip)?;
        if !export.files.iter().any(|f| f.relative_path.eq_ignore_ascii_case(&path)) {
            export.files.push(ExportedFile { relative_path: path.clone(), bytes, kind: ExportedFileKind::TextureAsset });
        }
        Some(path)
    };
    let mut controls_json = controls.scene_block(&control_defs, &localization);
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
    if covered == Covered::Kept {
        let mut block = outfit.scene_block(head_covered, &covered_objects);
        block["bones"] = super::outfit_assets::added_bones(&rig.bones(), &rig.base_bones());
        character["outfit"] = block;
    }
    let scene = export
        .files
        .iter_mut()
        .find(|f| f.relative_path.ends_with("/scene.json"))
        .ok_or_else(|| CharacterError::Customization("package has no scene.json".into()))?;
    let mut value: serde_json::Value = serde_json::from_slice(&scene.bytes)
        .map_err(|e| CharacterError::Customization(format!("scene.json: {e}")))?;
    value["root_entity"]["character"] = character;
    if covered == Covered::Kept {
        super::outfit_assets::link_assets(&mut value);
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

    #[test]
    fn the_head_material_and_its_customization_entry_name_one_path() {
        let mut mtl = crate::mtl::MtlFile {
            materials: Vec::new(),
            source_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            paint_override: None,
            material_set: Default::default(),
        };
        let head = super::super::customization::CustomizedMaterial {
            name: "Head Material".into(),
            slot: 0,
            mtl_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            applies_to: None,
            submaterials: Vec::new(),
        };
        let mut customization = [head];
        own_material("Mascu Line", &mut mtl, &mut customization, &[0], &Customizer::default(), &mut ControlSet::default());
        assert_eq!(mtl.source_path.as_deref(), Some("Characters/mascu_line/head.mtl"));
        assert_eq!(customization[0].mtl_path, mtl.source_path);
        assert_eq!(customization[0].applies_to.as_ref().map(|t| t.mtl_path.as_str()), mtl.source_path.as_deref());
    }

    #[test]
    fn exported_inputs_stay_editable_and_name_their_controls() {
        // Synthetic material and names, not game values.
        let xml = r#"<Material><SubMaterials>
            <Material Name="test_skin" Shader="HumanSkin_V2"><PublicParams TestAmount="0.5"/></Material>
            <Material Name="test_other" Shader="HumanSkin_V2"/>
        </SubMaterials></Material>"#;
        let mut mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
        mtl.source_path = Some(r"Data\Objects\test.mtl".into());
        let entry = super::super::customization::CustomizedMaterial {
            name: "Test Material".into(),
            slot: 7,
            mtl_path: None,
            applies_to: None,
            submaterials: vec![super::super::customization::CustomizedSubmaterial {
                name: "test_skin".into(),
                textures: [("TexSlot9".to_owned(), "objects/test_pattern.tif".to_owned())].into(),
                params: [("TestAmount".to_owned(), 0.25)].into(),
                colors: Default::default(),
            }],
        };
        let data = Customizer {
            editable: HashMap::new(),
            exported: [(7, ["TestAmount".to_owned(), "TestUnset".to_owned()].into())].into(),
            textures: [(7, [("TexSlot9".to_owned(), "TestPattern".to_owned()), ("TexSlot8".to_owned(), String::new())].into())].into(),
            controls: [(7, [("TestAmount".to_owned(), "TestGroup/amount".to_owned())].into())].into(),
        };
        let mut controls = ControlSet::default();
        let mut customization = [entry];
        own_material("Test", &mut mtl, &mut customization, &[7], &data, &mut controls);
        let sub = &mtl.materials[0];
        assert!(sub.editable.params.contains("TestAmount") && sub.editable.params.contains("TestUnset"));
        assert_eq!(sub.editable.texture_slots, ["TexSlot8".to_owned(), "TexSlot9".to_owned()].into());
        assert_eq!(mtl.materials[1].editable, Default::default());
        let defs = [face_controls::ControlDef {
            id: "TestGroup/amount".into(),
            group: "TestGroup".into(),
            group_name_key: None,
            group_debug_name: "TestGroup".into(),
            item: None,
            slot: 7,
            parameter: "TestAmount".into(),
            colour: false,
            range: None,
        }];
        let block = controls.scene_block(&defs, &HashMap::new());
        let target = json!([{"material": "Characters/test/test.mtl", "submaterials": [0]}]);
        // The control's value is the merged (CHF) value.
        assert_eq!(block[0]["value"], json!(0.25));
        assert_eq!(block[0]["targets"], target);
        // Only the filled texture slot is a pattern control.
        assert_eq!(block.as_array().unwrap().len(), 2);
        assert_eq!(block[1]["input"], "TexSlot9");
        assert_eq!(block[1]["label"], "TestPattern");
        assert_eq!(block[1]["targets"], target);
    }
}
