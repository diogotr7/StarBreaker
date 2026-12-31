//! Shared decomposed scene, material, texture and animation package generation.
//! GLB mesh assets retain the shared sidecar's material slot indices.
//! Scene metadata also preserves authored projectors with explicit composition refusals.
mod cover;
mod native_layout;
pub(crate) use native_layout::MeshAssetNaming;
#[cfg(test)]
pub(crate) use native_layout::suffix as native_layout_suffix;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::Instant;
use std::sync::Arc;

use gltf_json as json;
use rayon::prelude::*;
use starbreaker_common::progress::{Progress, report_checked as report_progress};
use starbreaker_dds;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use crate::error::Error;
use crate::gltf::{GlbBuilder, PackedMeshInfo, offset_to_gltf_matrix};
use crate::mtl::{
    MtlFile, SemanticTextureBinding, ShaderFamily, SubMaterial, TextureSemanticRole, TintPalette,
};
use crate::nmc::NodeMeshCombo;
use crate::pipeline::{
    DecomposedExport, ExportFormat, ExportOptions, ExportedFile, ExportedFileKind,
    InteriorCgfEntry, LoadedInteriors, MaterialMode, PngCache, RoughnessCache, TextureContainer,
};
use crate::skeleton::Bone;
use crate::types::{EntityPayload, Mesh, UiBinding};
use crate::ui_pipeline::UiRenderOutcome;

pub(crate) struct DecomposedInput {
    pub entity_name: String,
    pub geometry_path: String,
    pub material_path: String,
    pub assembly_kind: Option<String>,
    pub weapon_assembly: Option<serde_json::Value>,
    pub weapon_assembly_diagnostics: Option<serde_json::Value>,
    pub root_mesh: Mesh,
    pub root_materials: Option<MtlFile>,
    pub root_nmc: Option<NodeMeshCombo>,
    pub root_palette: Option<TintPalette>,
    pub available_palettes: Vec<TintPalette>,
    pub root_bones: Vec<Bone>,
    pub animation_sources: Vec<crate::animation::rig_sources::RigSource>,
    pub root_animation_controller: Option<crate::animation::AnimationControllerSource>,
    pub children: Vec<EntityPayload>,
    pub interiors: LoadedInteriors,
    /// All available paint variants for this entity, populated from SubGeometry entries.
    pub paint_variants: Vec<crate::mtl::PaintVariant>,
    /// Animation clips over the root skeleton and morph targets.
    pub animations: Vec<crate::clip::Clip>,
    /// `root_entity.physics_grid` (see [`crate::physics_grid`]); only with `include_physics`.
    pub physics_grid: Option<serde_json::Value>,
    /// `root_entity.landing` (see [`crate::landing`]); vehicles only.
    pub landing: Option<serde_json::Value>,
    /// Longest side of the vehicle in metres (see `pipeline::vehicle::query_vehicle_length`); vehicles only.
    pub vehicle_length: Option<f32>,
    /// What the writer of `scene.blend` reads of `root_entity.character` (`controls`, `outfit`);
    /// characters only. `character::package` adds the rest to the finished export.
    pub character: Option<serde_json::Value>,
}

/// The files already in the export folder that this export may reuse:
/// export-root-relative path in lower case → the path as it is on disk.
/// A manifest must name the second one: the game's own paths differ in case,
/// and a case-sensitive file system does not find a file by another case.
pub type ExistingAssetPaths = HashMap<String, String>;
/// Reads a file of an [`ExistingAssetPaths`] table by its path.
pub(crate) type ExistingAssetLoader<'a> = &'a (dyn Fn(&str) -> Option<Vec<u8>> + Sync);

pub(crate) type ExistingInteriorAssetMap = HashMap<String, (String, Option<String>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TextureFlavor {
    Generic,
    Normal,
    Roughness,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextureExportRef {
    role: String,
    source_path: String,
    export_path: String,
    export_kind: String,
    texture_identity: Option<String>,
    alpha_semantic: Option<String>,
    alpha_channel: Option<String>,
    derived_from_texture_identity: Option<String>,
    derived_from_semantic: Option<String>,
    derived_from_channel: Option<String>,
    value_channel: Option<String>,
    value_transform: Option<String>,
    packed_texture_format: Option<String>,
    packed_channel_semantics: Option<BTreeMap<String, String>>,
    constant_channel_values: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextureDerivationStatus {
    role: String,
    source_path: String,
    export_kind: String,
    texture_identity: Option<String>,
    derived_from_texture_identity: Option<String>,
    derived_from_semantic: Option<String>,
    derived_from_channel: Option<String>,
    value_channel: Option<String>,
    value_transform: Option<String>,
    packed_texture_format: Option<String>,
    packed_channel_semantics: Option<BTreeMap<String, String>>,
    constant_channel_values: Option<BTreeMap<String, String>>,
    status: String,
    reason: Option<String>,
    export_path: Option<String>,
    requested_mip: Option<u32>,
    selected_mip: Option<u32>,
    mip_selection: Option<String>,
    alpha_mip_format: Option<String>,
    alpha_mip_layout: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    alpha_mip_count: Option<u32>,
    smoothness_min: Option<u8>,
    smoothness_max: Option<u8>,
    smoothness_mean: Option<u8>,
    roughness_min: Option<u8>,
    roughness_max: Option<u8>,
    roughness_mean: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LayerTextureExport {
    source_material_path: String,
    diffuse_export_path: Option<String>,
    normal_export_path: Option<String>,
    roughness_export_path: Option<String>,
    roughness_texture: Option<TextureExportRef>,
    ddna_derivations: Vec<TextureDerivationStatus>,
    slot_exports: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ExtractedMaterialEntry {
    slot_exports: Vec<serde_json::Value>,
    direct_texture_exports: Vec<TextureExportRef>,
    layer_exports: Vec<LayerTextureExport>,
    derived_texture_exports: Vec<TextureExportRef>,
    ddna_derivations: Vec<TextureDerivationStatus>,
    /// The slots of [`SubMaterial::cover`].
    cover_slot_exports: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone)]
pub(crate) struct DecomposedMaterialView {
    pub(crate) mesh: Mesh,
    pub(crate) sidecar_materials: Option<MtlFile>,
    /// Original (pre-filter) index in the source `.mtl` for each entry in `sidecar_materials`.
    /// Empty when `sidecar_materials` is `None`; identity mapping (0, 1, 2, …) when no
    /// materials were hidden. Production readers use the mesh-free
    /// [`sidecar_material_view`] instead; this stays as the reference value for
    /// the `sidecar_material_view_matches_full_view` equivalence guard.
    #[allow(dead_code)]
    sidecar_original_indices: Vec<u32>,
    pub(crate) glb_materials: Option<MtlFile>,
    pub(crate) glb_nmc: Option<NodeMeshCombo>,
}

#[derive(Debug, Clone)]
struct SceneInstanceRecord {
    landing_gear_index: Option<usize>,
    /// DataCore SAttachableComponentParams.AttachDef.Type; absent for non-item attachments.
    item_type: Option<String>,
    /// DataCore SCItemThrusterParams.thrusterAnimDriver; absent for items that are not thrusters.
    thruster_anim_driver: Option<String>,
    entity_name: String,
    geometry_path: String,
    material_path: String,
    mesh_asset: String,
    material_sidecar: Option<String>,
    palette_id: Option<String>,
    parent_node_name: Option<String>,
    parent_entity_name: Option<String>,
    source_transform_basis: Option<String>,
    local_transform_sc: Option<[[f32; 4]; 4]>,
    resolved_no_rotation: bool,
    no_rotation: bool,
    offset_position: [f32; 3],
    offset_rotation: [f32; 3],
    detach_direction: [f32; 3],
    port_flags: String,
    ui_bindings: Vec<UiBinding>,
}

#[derive(Debug, Clone, Copy)]
struct ResolvedChildTransform {
    local_transform_sc: [[f32; 4]; 4],
    resolved_no_rotation: bool,
}

fn identity_flat_4x4() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn empty_scene_graph_mesh() -> Mesh {
    Mesh::empty()
}

fn flat_4x4_to_rows(flat: [f32; 16]) -> [[f32; 4]; 4] {
    [
        [flat[0], flat[1], flat[2], flat[3]],
        [flat[4], flat[5], flat[6], flat[7]],
        [flat[8], flat[9], flat[10], flat[11]],
        [flat[12], flat[13], flat[14], flat[15]],
    ]
}

/// `owner_rotation` is the world rotation of the item that owns the port
/// ([`GlbBuilder::owner_rotation`]): the child keeps it and drops the rest.
fn resolve_no_rotation_local_matrix(
    parent_world_matrix: [f32; 16],
    owner_rotation: glam::Quat,
    offset_position: [f32; 3],
    offset_rotation: [f32; 3],
) -> [f32; 16] {
    let parent_world = glam::Mat4::from_cols_array(&parent_world_matrix);
    let parent_rotation = glam::Quat::from_mat4(&parent_world);
    let desired_matrix = glam::Mat4::from_cols_array(
        &offset_to_gltf_matrix(offset_position, offset_rotation).unwrap_or(identity_flat_4x4()),
    );
    let desired_rotation = glam::Quat::from_mat4(&desired_matrix);
    let desired_translation = glam::Vec3::from(offset_position);
    let rotated_offset = parent_world.transform_vector3(desired_translation);
    let parent_translation = parent_world.w_axis.truncate();
    let duplicate_offset = offset_rotation.iter().all(|value| value.abs() <= 1e-6)
        && (rotated_offset - parent_translation).abs().max_element() <= 5e-4;
    let local_translation = if duplicate_offset {
        glam::Vec3::ZERO
    } else {
        desired_translation
    };
    glam::Mat4::from_rotation_translation(
        parent_rotation.inverse() * owner_rotation * desired_rotation,
        local_translation,
    )
    .to_cols_array()
}

fn node_parent_indices(nodes: &[json::Node]) -> Vec<Option<usize>> {
    let mut parent_of = vec![None; nodes.len()];
    for (parent_index, node) in nodes.iter().enumerate() {
        if let Some(children) = &node.children {
            for child in children {
                let child_index = child.value();
                if child_index < parent_of.len() {
                    parent_of[child_index] = Some(parent_index);
                }
            }
        }
    }
    parent_of
}

fn docking_host_world_matrix(builder: &GlbBuilder, target_idx: usize) -> Option<[f32; 16]> {
    let parent_of = node_parent_indices(&builder.nodes_json);
    let parent_idx = parent_of.get(target_idx).and_then(|idx| *idx)?;
    let siblings = builder.nodes_json.get(parent_idx)?.children.as_ref()?;
    siblings
        .iter()
        .filter_map(|sibling| {
            let index = sibling.value();
            let name = builder
                .nodes_json
                .get(index)?
                .name
                .as_deref()?
                .to_ascii_lowercase();
            Some((index, name))
        })
        .find(|(_, name)| name.contains("docking_host"))
        .or_else(|| {
            siblings
                .iter()
                .filter_map(|sibling| {
                    let index = sibling.value();
                    let name = builder
                        .nodes_json
                        .get(index)?
                        .name
                        .as_deref()?
                        .to_ascii_lowercase();
                    Some((index, name))
                })
                .find(|(_, name)| name.contains("docking_door"))
        })
        .map(|(index, _)| builder.compute_node_world_matrix(index))
}

fn child_docking_vehicle_translation(nmc: Option<&NodeMeshCombo>) -> Option<glam::Vec3> {
    nmc?.nodes.iter().find_map(|node| {
        node.name
            .to_ascii_lowercase()
            .contains("docking_vehicle")
            .then(|| {
                glam::Vec3::new(
                    node.bone_to_world[0][3],
                    node.bone_to_world[1][3],
                    node.bone_to_world[2][3],
                )
            })
    })
}

/// The child's docking collar in the child's own frame.
fn child_docking_collar_translation(child: &crate::types::EntityPayload) -> Option<glam::Vec3> {
    let port = child.docking_collar_port.as_deref()?;
    let nmc = child.nmc.as_ref()?;
    let index = nmc.nodes.iter().position(|node| node.name.eq_ignore_ascii_case(port))?;
    Some(crate::pipeline::compute_nmc_world_transforms(nmc)[index].w_axis.truncate())
}

fn docking_entity_attachment_offset(
    builder: &GlbBuilder,
    target_idx: usize,
    child: &crate::types::EntityPayload,
) -> Option<glam::Vec3> {
    if !crate::pipeline::port_accepts_docking(&child.port_flags) {
        return None;
    }
    let target_world = glam::Mat4::from_cols_array(&builder.compute_node_world_matrix(target_idx));
    // Vehicle docking entity attachments align the child vehicle attach helper
    // to a sibling docking host/door helper, not to the item-port node origin.
    // Ships without these helpers dock collar to collar: the item port sits on
    // the host's own collar, and the child's collar meets it.
    let (host_world, child_attach) = match (
        docking_host_world_matrix(builder, target_idx),
        child_docking_vehicle_translation(child.nmc.as_ref()),
    ) {
        (Some(host), Some(attach)) => (glam::Mat4::from_cols_array(&host), attach),
        _ => (target_world, child_docking_collar_translation(child)?),
    };
    let desired_world = (host_world.w_axis
        - glam::Vec4::new(child_attach.x, child_attach.y, child_attach.z, 0.0))
    .truncate();
    Some(target_world.inverse().transform_point3(desired_world))
}

/// Local matrix of a `noRotation` child under the node it hangs from.
///
/// The child hangs from its port's helper node (or the parent entity node, or
/// the scene root). A port whose offset is authored in the parent entity's frame
/// (`offset_in_owner_frame`) is placed at `owner_world * offset` and expressed
/// relative to that node, so the helper's own transform is not applied twice.
pub(crate) fn no_rotation_child_local_matrix(
    builder: &GlbBuilder,
    scene_nodes: &[json::Index<json::Node>],
    child: &crate::types::EntityPayload,
) -> [f32; 16] {
    let lookup = |name: &str| builder.node_name_to_idx.get(&name.to_lowercase()).copied();
    let scene_root = scene_nodes.first().map(|node| node.value() as u32);
    let target_idx = lookup(&child.parent_node_name)
        .or(lookup(&child.parent_entity_name))
        .or(scene_root)
        .unwrap_or(0) as usize;
    let owner_idx = builder
        .owner_node(target_idx, &child.parent_entity_name)
        .or(lookup(&child.parent_entity_name).or(scene_root).map(|idx| idx as usize))
        .unwrap_or(0);
    let owner_rotation = builder.owner_rotation(target_idx, &child.parent_entity_name);
    let target_world = builder.compute_node_world_matrix(target_idx);
    if let Some(docking_offset) = docking_entity_attachment_offset(builder, target_idx, child) {
        // The docking offset is already local to the target node.
        return resolve_no_rotation_local_matrix(
            target_world,
            owner_rotation,
            [docking_offset.x, docking_offset.y, docking_offset.z],
            child.offset_rotation,
        );
    }
    if child.offset_in_owner_frame {
        let offset = offset_to_gltf_matrix(child.offset_position, child.offset_rotation)
            .unwrap_or(identity_flat_4x4());
        let local = glam::Mat4::from_cols_array(&target_world).inverse()
            * glam::Mat4::from_cols_array(&builder.compute_node_world_matrix(owner_idx))
            * glam::Mat4::from_cols_array(&offset);
        return local.to_cols_array();
    }
    resolve_no_rotation_local_matrix(target_world, owner_rotation, child.offset_position, child.offset_rotation)
}

fn resolve_child_instance_transforms(input: &DecomposedInput) -> Vec<ResolvedChildTransform> {
    let mut builder = GlbBuilder::new();
    let dummy_packed = PackedMeshInfo {
        mesh_idx: None,
        newly_added_flat_mesh: false,
        vertex: crate::gltf::VertexAccessors::default(),
        submesh_mat_indices: Vec::new(),
        submesh_idx_accessors: Vec::new(),
        submesh_color_is_paint: Vec::new(),
    };

    let scene_nodes =
        if let Some(root_nmc) = input.root_nmc.as_ref().filter(|nmc| !nmc.nodes.is_empty()) {
            builder
                .build_nmc_hierarchy(&dummy_packed, root_nmc, &input.root_mesh.submeshes, false)
                .into_iter()
                .map(json::Index::new)
                .collect::<Vec<_>>()
        } else {
            builder.nodes_json.push(json::Node {
                name: Some(input.entity_name.clone()),
                ..Default::default()
            });
            vec![json::Index::new(0)]
        };

    builder.attach_skeleton_bones(&input.root_bones, &scene_nodes);

    let mut load_textures =
        |_materials: Option<&crate::mtl::MtlFile>, _palette: Option<&crate::mtl::TintPalette>| None;
    let mut resolved = Vec::with_capacity(input.children.len());

    for child in &input.children {
        let resolved_local_matrix = child
            .no_rotation
            .then(|| no_rotation_child_local_matrix(&builder, &scene_nodes, child));

        let child_idx = builder.attach_child_entity(
            crate::types::EntityPayload {
                mesh: empty_scene_graph_mesh(),
                materials: None,
                textures: None,
                nmc: child.nmc.clone(),
                palette: None,
                geometry_path: child.geometry_path.clone(),
                material_path: child.material_path.clone(),
                bones: child.bones.clone(),
                skeleton_source_path: child.skeleton_source_path.clone(),
                entity_name: child.entity_name.clone(),
                entity_category: child.entity_category.clone(),
                attach_def_type: child.attach_def_type.clone(),
                thruster_anim_driver: child.thruster_anim_driver.clone(),
                landing_gear_index: child.landing_gear_index,
                docking_collar_port: child.docking_collar_port.clone(),
                parent_node_name: child.parent_node_name.clone(),
                parent_entity_name: child.parent_entity_name.clone(),
                no_rotation: child.no_rotation,
                offset_position: child.offset_position,
                offset_rotation: child.offset_rotation,
                offset_in_owner_frame: child.offset_in_owner_frame,
                detach_direction: child.detach_direction,
                port_flags: child.port_flags.clone(),
                ui_bindings: child.ui_bindings.clone(),
            },
            &scene_nodes,
            MaterialMode::None,
            None,
            &mut load_textures,
            resolved_local_matrix,
        );

        let local_transform_sc = flat_4x4_to_rows(
            builder.nodes_json[child_idx as usize]
                .matrix
                .unwrap_or_else(identity_flat_4x4),
        );
        resolved.push(ResolvedChildTransform {
            local_transform_sc,
            resolved_no_rotation: child.no_rotation,
        });
    }

    resolved
}

#[derive(Debug, Clone)]
struct InteriorPlacementRecord {
    cgf_path: String,
    material_path: Option<String>,
    mesh_asset: String,
    material_sidecar: Option<String>,
    /// Container entity identity and links (`entity_class_guid` included).
    identity: crate::types::PlacementIdentity,
    ui_bindings: Vec<UiBinding>,
    transform: [[f32; 4]; 4],
    /// Per-placement tint palette id that overrides the container's palette.
    /// Populated for loadout-attached children that carry their own palette
    /// (e.g. `kegr_red_black` on a fire-extinguisher tank).
    palette_id: Option<String>,
}

#[derive(Debug, Clone)]
struct InteriorContainerRecord {
    name: String,
    parent_entity_name: Option<String>,
    parent_node_name: Option<String>,
    palette_id: Option<String>,
    container_transform: [[f32; 4]; 4],
    placements: Vec<InteriorPlacementRecord>,
    lights: Vec<serde_json::Value>,
    environment_probes: Vec<serde_json::Value>,
    fog_volumes: Vec<serde_json::Value>,
    room_volumes: Vec<serde_json::Value>,
    projectors: Vec<crate::SceneProjector>,
    projector_refusals: Vec<crate::SceneProjectorRefusal>,
    proximity_sensors: Vec<serde_json::Value>,
}

#[derive(Debug, Clone)]
struct PaletteRecord {
    id: String,
    palette: TintPalette,
    decal_texture_export_path: Option<String>,
    /// Why the record is in the manifest when no paint or part brought it.
    role: Option<&'static str>,
}

/// Role of a record that only a material's authored `DefaultPalette` names.
const MATERIAL_DEFAULT_ROLE: &str = "material_default";
/// Role of [`NO_PALETTE_RECORD`]: what a surface with no palette at all draws.
const NO_PALETTE_ROLE: &str = "no_palette_default";
/// Short name of the DataCore `TintPaletteTree` record for "no palette" (WOR-3117).
pub(crate) const NO_PALETTE_RECORD: &str = "default";

#[derive(Debug, Clone)]
struct LiveryUsage {
    palette_id: String,
    palette_source_name: Option<String>,
    entity_names: BTreeSet<String>,
    material_sidecars: BTreeSet<String>,
}

fn export_entity_basename(name: &str) -> &str {
    let trimmed = name.trim_matches('"');
    trimmed.rsplit('.').next().unwrap_or(trimmed)
}

fn clean_export_label(name: &str) -> String {
    let mut cleaned = String::new();
    let mut last_was_space = false;

    for ch in name.chars() {
        if ch.is_alphanumeric() {
            cleaned.push(ch);
            last_was_space = false;
        } else if ch.is_whitespace() || matches!(ch, '_' | '-') {
            if !cleaned.is_empty() && !last_was_space {
                cleaned.push(' ');
                last_was_space = true;
            }
        }
    }

    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        export_entity_basename(name).replace('_', " ")
    } else {
        cleaned.to_string()
    }
}

fn package_directory_name(entity_name: &str, lod: u32, mip: u32) -> String {
    format!(
        "{}_LOD{}_TEX{}",
        clean_export_label(export_entity_basename(entity_name)),
        lod,
        mip,
    )
}

/// Export-root-relative path of the `scene.json` that a decomposed export of
/// `entity_name` with `opts` writes (the package directory carries the LOD
/// and texture mip).
pub fn package_scene_path(entity_name: &str, opts: &crate::pipeline::ExportOptions) -> String {
    let leaf = package_directory_name(entity_name, opts.lod_level, opts.texture_mip);
    let name = match opts.decomposed_package_subdir.as_deref().and_then(normalize_package_subdir) {
        Some(subdir) => format!("{subdir}/{leaf}"),
        None => leaf,
    };
    package_relative_path(&name, "scene.json")
}

fn package_relative_path(package_name: &str, file_name: &str) -> String {
    format!("Packages/{package_name}/{file_name}")
}

#[derive(Debug, Clone, PartialEq)]
struct EngineGlowTargetRecord {
    property_links: Vec<crate::pipeline::engine_glow::GlowPropertyLink>,
    static_glow: f32,
    entity_name: String,
    geometry_path: String,
    mesh_asset: String,
    material_sidecar: String,
    source_material_index: u32,
    submaterial_name: String,
    blender_material_name: String,
}

fn build_thruster_engine_glow_targets(
    mesh: &Mesh,
    materials: Option<&MtlFile>,
    material_sidecar: Option<&str>,
    sidecar_original_indices: &[u32],
    glow_effect_materials: &crate::pipeline::engine_glow::GlowMaterialBindings,
    entity_name: &str,
    geometry_path: &str,
    mesh_asset: &str,
) -> Vec<EngineGlowTargetRecord> {
    let Some(materials) = materials else {
        return Vec::new();
    };
    let Some(material_sidecar) = material_sidecar else {
        return Vec::new();
    };
    let source_indices: HashSet<u32> = mesh
        .submeshes
        .iter()
        .map(|submesh| submesh.source_material_id.unwrap_or(submesh.material_id))
        .collect();
    if source_indices.is_empty() {
        return Vec::new();
    }
    let source_stem = materials
        .source_path
        .as_deref()
        .unwrap_or(material_sidecar)
        .rsplit('/')
        .next()
        .unwrap_or(material_sidecar)
        .strip_suffix(".mtl")
        .unwrap_or(material_sidecar);
    let blender_material_names =
        preferred_blender_material_names(&materials.materials, source_stem);
    materials
        .materials
        .iter()
        .enumerate()
        .filter_map(|(filtered_index, material)| {
            let source_index = sidecar_original_indices
                .get(filtered_index)
                .copied()
                .unwrap_or(filtered_index as u32);
            if !source_indices.contains(&source_index) {
                return None;
            }
            // Static emission alone is not a runtime engine-control binding.
            // The upstream join has already checked selectors and card/map capability.
            let property_links = glow_effect_materials
                .get(&source_index)
                .filter(|links| !links.is_empty())?;
            Some(EngineGlowTargetRecord {
                property_links: property_links.clone(),
                static_glow: material.glow,
                entity_name: entity_name.to_string(),
                geometry_path: normalize_requested_source_path(geometry_path),
                mesh_asset: mesh_asset.to_string(),
                material_sidecar: material_sidecar.to_string(),
                source_material_index: source_index,
                submaterial_name: material.name.clone(),
                blender_material_name: blender_material_names
                    .get(filtered_index)
                    .cloned()
                    .unwrap_or_else(|| material.name.clone()),
            })
        })
        .collect()
}

/// Union of authored output bounds. An unbounded link keeps that bound unknown.
fn engine_glow_range(targets: &[EngineGlowTargetRecord]) -> (Option<f32>, Option<f32>) {
    let bounds = |lower: bool| -> Option<f32> {
        let values: Option<Vec<f32>> = targets
            .iter()
            .flat_map(|target| {
                target.property_links.iter()
                    .map(|link| if lower { link.minimum } else { link.maximum })
            })
            .collect();
        values.and_then(|values| values.into_iter().reduce(if lower { f32::min } else { f32::max }))
    };
    (bounds(true), bounds(false))
}

fn should_export_engine_glow_targets(child: &crate::types::EntityPayload) -> bool {
    child
        .entity_category
        .as_deref()
        .is_some_and(|category| category.eq_ignore_ascii_case("Thruster"))
        && child
            .attach_def_type
            .as_deref()
            .is_some_and(|attach_def_type| attach_def_type.eq_ignore_ascii_case("MainThruster"))
}

fn normalize_package_subdir(subdir: &str) -> Option<String> {
    let normalized = subdir.replace('\\', "/");
    let parts = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect::<Vec<_>>();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Mesh-free projection of [`build_decomposed_material_view`]: just the
/// `(sidecar_materials, sidecar_original_indices)` pair. Both values are pure
/// functions of the material list — the full view's mesh work only selects
/// between two content-equal representations of the same pair (the identity
/// branch requires zero hidden materials and zero compaction, in which case the
/// hide-filtered list equals the full clone). The decomposed writer consumes
/// only this pair (`write_mesh_asset` emits an empty placeholder), so the
/// per-asset mesh clone + index rebuild there was pure waste.
/// Equivalence is locked by `sidecar_material_view_matches_full_view`.
pub(crate) fn sidecar_material_view(
    materials: Option<&MtlFile>,
    include_nodraw: bool,
    paint_drawn: &BTreeSet<u32>,
) -> (Option<MtlFile>, Vec<u32>) {
    let Some(materials) = materials else {
        return (None, Vec::new());
    };
    let (projected, indices) = project_sidecar_materials(materials, include_nodraw, paint_drawn);
    (Some(projected), indices)
}

fn project_sidecar_materials(
    materials: &MtlFile,
    include_nodraw: bool,
    paint_drawn: &BTreeSet<u32>,
) -> (MtlFile, Vec<u32>) {
    if include_nodraw {
        let identity = (0..materials.materials.len() as u32).collect();
        return (materials.clone(), identity);
    }
    let mut filtered_materials = Vec::with_capacity(materials.materials.len());
    let mut sidecar_original_indices = Vec::with_capacity(materials.materials.len());
    for (orig_idx, material) in materials.materials.iter().enumerate() {
        if !crate::paint_drawn::hidden(materials, orig_idx, paint_drawn) {
            sidecar_original_indices.push(orig_idx as u32);
            filtered_materials.push(material.clone());
        }
    }
    let non_hidden_materials = MtlFile {
        materials: filtered_materials,
        source_path: materials.source_path.clone(),
        merged: materials.merged.clone(),
        paint_override: materials.paint_override.clone(),
        material_set: materials.material_set.clone(),
    };
    (non_hidden_materials, sidecar_original_indices)
}

/// Filtered mesh view for a per-mesh GLB payload. Only the GLB format writes
/// real mesh bytes in `write_mesh_asset`; the Blend format emits a placeholder
/// that blend assembly fills, so the mesh clone + index rebuild is skipped
/// there and the writer sites use [`sidecar_material_view`] alone.
fn glb_mesh_view(
    opts: &ExportOptions,
    mesh: &Mesh,
    materials: Option<&MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    paint_drawn: &BTreeSet<u32>,
) -> Option<DecomposedMaterialView> {
    (opts.format == ExportFormat::Glb).then(|| {
        build_decomposed_material_view(
            mesh,
            materials,
            nmc,
            opts.include_nodraw,
            opts.include_shields,
            paint_drawn,
        )
    })
}

pub(crate) fn build_decomposed_material_view(
    mesh: &Mesh,
    materials: Option<&MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
    paint_drawn: &BTreeSet<u32>,
) -> DecomposedMaterialView {
    build_decomposed_material_view_with_clone(
        mesh, materials, nmc, include_nodraw, include_shields, paint_drawn, Mesh::clone,
    )
}

/// Let the native Blend interior loader time the geometry copy separately from filtering.
pub(crate) fn build_decomposed_material_view_with_clone(
    mesh: &Mesh,
    materials: Option<&MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
    paint_drawn: &BTreeSet<u32>,
    clone_mesh: impl FnOnce(&Mesh) -> Mesh,
) -> DecomposedMaterialView {
    let Some(materials) = materials else {
        let filtered_mesh = filter_cloned_geometry(mesh, clone_mesh(mesh), None, nmc, include_nodraw, include_shields);
        let (filtered_mesh, filtered_nmc) =
            filter_nmc_hierarchy(filtered_mesh, nmc, include_nodraw, include_shields);
        return DecomposedMaterialView {
            mesh: filtered_mesh,
            sidecar_materials: None,
            sidecar_original_indices: Vec::new(),
            glb_materials: None,
            glb_nmc: filtered_nmc,
        };
    };

    if include_nodraw {
        let mut filtered_mesh =
            filter_cloned_geometry(mesh, clone_mesh(mesh), Some(materials), nmc, include_nodraw, include_shields);
        for submesh in &mut filtered_mesh.submeshes {
            if (submesh.material_id as usize) < materials.materials.len() {
                submesh.source_material_id.get_or_insert(submesh.material_id);
            }
        }
        let (filtered_mesh, filtered_nmc) =
            filter_nmc_hierarchy(filtered_mesh, nmc, include_nodraw, include_shields);
        let identity_indices = (0..materials.materials.len() as u32).collect();
        return DecomposedMaterialView {
            mesh: filtered_mesh,
            sidecar_materials: Some(materials.clone()),
            sidecar_original_indices: identity_indices,
            glb_materials: None,
            glb_nmc: filtered_nmc,
        };
    }

    let mut material_id_map = Vec::with_capacity(materials.materials.len());
    let mut filtered_materials = Vec::with_capacity(materials.materials.len());
    for (orig_idx, material) in materials.materials.iter().enumerate() {
        if crate::paint_drawn::hidden(materials, orig_idx, paint_drawn) {
            log::debug!(
                "[material-map] filtering out mat_id={} ({}), reason={}",
                orig_idx,
                material.name,
                if material.is_nodraw {
                    "NoDraw"
                } else {
                    "opacity"
                }
            );
            material_id_map.push(None);
        } else {
            material_id_map.push(Some(filtered_materials.len() as u32));
            filtered_materials.push(material.clone());
        }
    }

    // Compute which original indices survived the hide-filter.  These become the
    // sidecar indices so that every CGF sharing the same source `.mtl` writes
    // identical sidecar content regardless of which submaterials it actually uses.
    let sidecar_original_indices: Vec<u32> = material_id_map
        .iter()
        .enumerate()
        .filter_map(|(orig_idx, mapped)| {
            if mapped.is_some() {
                Some(orig_idx as u32)
            } else {
                None
            }
        })
        .collect();

    // Save the non-hidden (post-hide-filter, pre-used-compaction) material list.
    // This is used as sidecar_materials so the sidecar content is stable across
    // all meshes that share the same source .mtl.
    let non_hidden_materials = MtlFile {
        materials: filtered_materials.clone(),
        source_path: materials.source_path.clone(),
        merged: materials.merged.clone(),
        paint_override: materials.paint_override.clone(),
        material_set: materials.material_set.clone(),
    };

    let mut dropped_out_of_range = false;
    let mut filtered_mesh = clone_mesh(mesh);

    // Collect surviving submeshes first
    let surviving_submeshes: Vec<(usize, crate::types::SubMesh)> = mesh
        .submeshes
        .iter()
        .enumerate()
        .filter_map(|(orig_idx, submesh)| {
            if submesh_is_excluded_helper(submesh, nmc, include_nodraw, include_shields) {
                return None;
            }

            let source_material_id = submesh.source_material_id.unwrap_or(submesh.material_id);
            let Some(mapped) = material_id_map.get(source_material_id as usize) else {
                dropped_out_of_range = true;
                log::debug!(
                    "[submesh-filter] out-of-range: submesh mat_id={}, material_id_map.len={}",
                    source_material_id,
                    material_id_map.len()
                );
                return None;
            };
            let Some(new_material_id) = *mapped else {
                log::debug!(
                    "[submesh-filter] mat_id={} maps to None (material was hidden)",
                    source_material_id
                );
                return None;
            };

            let mut filtered = submesh.clone();
            // Preserve the original source material index before any remapping so the
            // GLB extras `submaterial_index` stays aligned with the sidecar index.
            filtered.source_material_id = Some(source_material_id);
            filtered.material_id = new_material_id;
            if let Some(material) = filtered_materials.get(new_material_id as usize) {
                filtered.material_name = Some(material.name.clone());
            }
            log::debug!(
                "[submesh-kept] source_mat={} -> remapped_mat={} ({}), num_indices={}, first_index={}, num_vertices={}",
                source_material_id,
                new_material_id,
                filtered.material_name.as_deref().unwrap_or("?"),
                submesh.num_indices,
                submesh.first_index,
                submesh.num_vertices
            );
            Some((orig_idx, filtered))
        })
        .collect();

    // Rebuild the mesh to actually remove the geometry from filtered submeshes.
    // Only attempt the rebuild when every surviving submesh's index range lies
    // within the mesh's indices buffer — degenerate or partial meshes (no
    // indices at all, or submeshes whose `first_index + num_indices` exceeds
    // the buffer) skip the rebuild and surface the surviving submeshes as-is.
    let needs_rebuild = surviving_submeshes.len() < mesh.submeshes.len();
    let all_ranges_in_bounds = surviving_submeshes.iter().all(|(orig_idx, _)| {
        let sm = &mesh.submeshes[*orig_idx];
        sm.first_index as usize + sm.num_indices as usize <= mesh.indices.len()
    });
    if needs_rebuild && all_ranges_in_bounds {
        let mut new_indices = Vec::new();
        let mut index_offset = 0u32;
        let mut new_submeshes = Vec::new();
        for (orig_idx, mut submesh) in surviving_submeshes {
            let orig_range_start = mesh.submeshes[orig_idx].first_index as usize;
            let orig_range_end = orig_range_start + mesh.submeshes[orig_idx].num_indices as usize;
            new_indices.extend_from_slice(&mesh.indices[orig_range_start..orig_range_end]);
            submesh.first_index = index_offset;
            index_offset += submesh.num_indices;
            new_submeshes.push(submesh);
        }
        filtered_mesh.indices = new_indices;
        filtered_mesh.submeshes = new_submeshes;
        log::debug!(
            "[mesh-rebuild] indices: {} -> {} (removed {} bytes of orphaned geometry)",
            mesh.indices.len(),
            filtered_mesh.indices.len(),
            mesh.indices.len() - filtered_mesh.indices.len()
        );
    } else {
        filtered_mesh.submeshes = surviving_submeshes.into_iter().map(|(_, sm)| sm).collect();
    }

    log::debug!(
        "[mesh-filtering-result] submeshes: {} before -> {} after filtering",
        mesh.submeshes.len(),
        filtered_mesh.submeshes.len()
    );

    // Keep sidecar + GLB material indices aligned with the surviving primitive
    // set by removing materials no remaining submesh references.
    let used_material_ids: BTreeSet<u32> = filtered_mesh
        .submeshes
        .iter()
        .map(|submesh| submesh.material_id)
        .collect();
    if used_material_ids.len() < filtered_materials.len() {
        let mut compacted = Vec::with_capacity(used_material_ids.len());
        let mut remap: Vec<Option<u32>> = vec![None; filtered_materials.len()];
        for (old_index, material) in filtered_materials.iter().enumerate() {
            if used_material_ids.contains(&(old_index as u32)) {
                let new_index = compacted.len() as u32;
                remap[old_index] = Some(new_index);
                compacted.push(material.clone());
            }
        }

        filtered_mesh.submeshes.retain_mut(|submesh| {
            let Some(Some(new_material_id)) = remap.get(submesh.material_id as usize) else {
                dropped_out_of_range = true;
                return false;
            };
            submesh.material_id = *new_material_id;
            if let Some(material) = compacted.get(*new_material_id as usize) {
                submesh.material_name = Some(material.name.clone());
            }
            true
        });

        filtered_materials = compacted;
    }

    if dropped_out_of_range {
        log::warn!(
            "decomposed mesh references out-of-range material ids; dropping invalid submeshes for {}",
            materials
                .source_path
                .as_deref()
                .unwrap_or("<unknown material source>")
        );
    }

    if filtered_materials.len() == materials.materials.len()
        && filtered_mesh.submeshes.len() == mesh.submeshes.len()
        && !dropped_out_of_range
    {
        let identity_indices = (0..materials.materials.len() as u32).collect();
        let (filtered_mesh, filtered_nmc) =
            filter_nmc_hierarchy(filtered_mesh, nmc, include_nodraw, include_shields);
        return DecomposedMaterialView {
            mesh: filtered_mesh,
            sidecar_materials: Some(materials.clone()),
            sidecar_original_indices: identity_indices,
            glb_materials: None,
            glb_nmc: filtered_nmc,
        };
    }

    let glb_materials = MtlFile {
        materials: filtered_materials,
        source_path: materials.source_path.clone(),
        merged: materials.merged.clone(),
        paint_override: materials.paint_override.clone(),
        material_set: materials.material_set.clone(),
    };

    let (filtered_mesh, filtered_nmc) =
        filter_nmc_hierarchy(filtered_mesh, nmc, include_nodraw, include_shields);

    DecomposedMaterialView {
        mesh: filtered_mesh,
        sidecar_materials: Some(non_hidden_materials),
        sidecar_original_indices,
        glb_materials: Some(glb_materials),
        glb_nmc: filtered_nmc,
    }
}

/// [`filter_cloned_geometry`] on a copy of the mesh, for tests that need the drawn part of one.
#[cfg(test)]
pub(crate) fn filter_mesh_geometry(
    mesh: &Mesh,
    materials: Option<&MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
) -> Mesh {
    filter_cloned_geometry(mesh, mesh.clone(), materials, nmc, include_nodraw, include_shields)
}

fn filter_cloned_geometry(
    mesh: &Mesh,
    mut filtered_mesh: Mesh,
    materials: Option<&MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
) -> Mesh {
    if include_shields && include_nodraw {
        return filtered_mesh;
    }

    filtered_mesh.submeshes = mesh
        .submeshes
        .iter()
        .filter(|submesh| {
            if let Some(materials) = materials {
                let source_material_id = submesh.source_material_id.unwrap_or(submesh.material_id);
                if let Some(material) = materials.materials.get(source_material_id as usize) {
                    if material.should_hide() && !include_nodraw {
                        log::debug!(
                            "[geometry-filter] dropping submesh {}: num_indices={}, source_mat_id={} ({}), reason={}",
                            submesh.material_id,
                            submesh.num_indices,
                            source_material_id,
                            material.name,
                            if material.is_nodraw { "NoDraw" } else { "opacity" }
                        );
                        return false;
                    }
                }
            }
            !submesh_is_excluded_helper(submesh, nmc, include_nodraw, include_shields)
        })
        .cloned()
        .collect();
    filtered_mesh
}

fn filter_nmc_hierarchy(
    mut mesh: Mesh,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
) -> (Mesh, Option<NodeMeshCombo>) {
    let Some(nmc) = nmc else {
        return (mesh, None);
    };
    if nmc.nodes.is_empty() {
        return (mesh, None);
    }

    let excluded_nodes = nmc
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            helper_name_is_excluded(&node.name, include_nodraw, include_shields).then_some(index)
        })
        .collect::<std::collections::HashSet<_>>();

    mesh.submeshes.retain(|submesh| {
        let index = submesh.node_parent_index as usize;
        index < nmc.nodes.len() && !excluded_nodes.contains(&index)
    });

    let kept_nodes = (0..nmc.nodes.len())
        .filter(|index| !excluded_nodes.contains(index))
        .collect::<std::collections::BTreeSet<_>>();

    if kept_nodes.is_empty() {
        return (
            mesh,
            Some(NodeMeshCombo {
                nodes: Vec::new(),
                material_indices: Vec::new(),
            }),
        );
    }

    let remap = kept_nodes
        .iter()
        .enumerate()
        .map(|(new_index, old_index)| (*old_index, new_index as u16))
        .collect::<std::collections::HashMap<_, _>>();

    for submesh in &mut mesh.submeshes {
        if let Some(node_parent_index) = remap.get(&(submesh.node_parent_index as usize)) {
            submesh.node_parent_index = *node_parent_index;
        }
    }

    let filtered_nmc = NodeMeshCombo {
        nodes: kept_nodes
            .iter()
            .map(|old_index| {
                let mut node = nmc.nodes[*old_index].clone();
                node.parent_index = node
                    .parent_index
                    .and_then(|parent_index| remap.get(&(parent_index as usize)).copied());
                node
            })
            .collect(),
        material_indices: kept_nodes
            .iter()
            .map(|old_index| *nmc.material_indices.get(*old_index).unwrap_or(&0))
            .collect(),
    };

    (mesh, Some(filtered_nmc))
}

fn submesh_is_excluded_helper(
    submesh: &crate::types::SubMesh,
    nmc: Option<&NodeMeshCombo>,
    include_nodraw: bool,
    include_shields: bool,
) -> bool {
    submesh
        .material_name
        .as_deref()
        .is_some_and(|value| helper_name_is_excluded(value, include_nodraw, include_shields))
        || nmc
            .and_then(|combo| combo.nodes.get(submesh.node_parent_index as usize))
            .is_some_and(|node| {
                helper_name_is_excluded(&node.name, include_nodraw, include_shields)
            })
}

fn helper_name_is_excluded(value: &str, include_nodraw: bool, _include_shields: bool) -> bool {
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|segment| !segment.is_empty())
        .any(|segment| {
            let lowered = segment.to_ascii_lowercase();
            !include_nodraw
                && (lowered == "nodraw"
                    || lowered == "proxy"
                    || lowered.starts_with("proxy")
                    || lowered == "localgrid")
        })
}

pub(crate) fn write_decomposed_export(
    db: &Database<'_>,
    p4k: &MappedP4k,
    input: DecomposedInput,
    opts: &ExportOptions,
    progress: Option<&Progress>,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    existing_interior_assets: Option<&ExistingInteriorAssetMap>,
    existing_asset_loader: Option<ExistingAssetLoader<'_>>,
    png_cache: PngCache,
    roughness_cache: RoughnessCache,
    mtl_cache: MtlCache,
    load_interior_mesh: &mut dyn FnMut(
        &InteriorCgfEntry,
    )
        -> Option<(Mesh, Option<MtlFile>, Option<NodeMeshCombo>)>,
) -> Result<DecomposedExport, Error> {
    const ROOT_ASSETS_START: f32 = 0.01;
    const CHILD_ASSETS_START: f32 = 0.16;
    const CHILD_ASSETS_END: f32 = 0.38;
    const INTERIOR_ASSETS_END: f32 = 0.99;

    // Streaming is disabled for ui_only exports: the CLI filters non-UI files
    // out of the write set, which is impossible once bytes hit the disk here.
    let mut files = OutputFiles::with_stream_root(if opts.ui_only_files {
        None
    } else {
        opts.stream_output_root.clone()
    });
    files.existing_asset_loader = existing_asset_loader;
    let world = opts.world_socpak.as_deref()
        .map(|path| crate::skybox::export_world(p4k, path, &mut files))
        .transpose()?;
    let mut shader_graphs = (opts.shader_graphs && !opts.ui_only_files).then(|| {
        let opened = crate::shader_graph::ShaderGraphs::for_decomposed_export(p4k, opts);
        // The export does not stop: the materials then have no graph.
        opened.map_err(|why| log::warn!("shader graphs: not written: {why}")).ok()
    }).flatten();
    let root_manufacturer_id: Option<String> =
        crate::ui_pipeline::root_manufacturer_id(db, &input.entity_name);
    // Per-ship UI values derived once from the root vehicle's DataCore
    // records (power pools → pip stacks, temps); every binding render below
    // receives them so screens show this ship's data, not static defaults.
    let ui_ship_data = crate::ui_pipeline::UiShipData::derive(db, &input.entity_name);
    // Localization (`global.ini`) is multi-MB and expensive to parse.  Load it
    // exactly once per export and share a reference with every UI binding render
    // — this is the documented contract of `UiExportData::load`.  Previously it was
    // reloaded inside every child / interior-placement binding group, which on a
    // capital ship (hundreds of UI-bearing entities) dominated export time.
    // Skip the load entirely when no binding needs it, preserving the fast path
    // for UI-free exports.
    let any_ui_bindings = input
        .children
        .iter()
        .any(|child| !child.ui_bindings.is_empty())
        || input.interiors.containers.iter().any(|container| {
            container
                .placements
                .iter()
                .any(|placement| !placement.ui_bindings.is_empty())
        });
    let ui_export_data = any_ui_bindings.then(|| crate::ui_pipeline::UiExportData::load(db, p4k));
    // The default-value registry feeding every UI binding render is a pure
    // function of the localization map and the ship's derived values, both
    // constant across the export — build it once and share it by reference,
    // instead of rebuilding (clone + re-merge the localization map) per render.
    let ui_defaults_registry = ui_export_data
        .as_ref()
        .map(|export_data| crate::ui_pipeline::build_default_registry(export_data, &ui_ship_data));
    // Pre-render each distinct UI screen once (hundreds of placements/children
    // re-use a small set of screens). Built before the child/interior loops so
    // both consume the same cache; the loops then look up renders instead of
    // rendering. See `prerender_ui_bindings`.
    let ui_render_cache: UiRenderCache =
        match (ui_export_data.as_ref(), ui_defaults_registry.as_ref()) {
            (Some(export_data), Some(defaults_registry)) => {
                let render_start = Instant::now();
                let mut all_bindings: Vec<&UiBinding> = Vec::new();
                for child in &input.children {
                    all_bindings.extend(child.ui_bindings.iter());
                }
                for container in &input.interiors.containers {
                    for placement in &container.placements {
                        all_bindings.extend(placement.ui_bindings.iter());
                    }
                }
                let cache = prerender_ui_bindings(
                    &all_bindings,
                    p4k,
                    opts.texture_mip,
                    &input.entity_name,
                    root_manufacturer_id.as_deref(),
                    export_data,
                    defaults_registry,
                    &ui_ship_data,
                );
                log::info!(
                    "[timing][decomposed] prerender_ui: {:.2}s ({} bindings, {} unique)",
                    render_start.elapsed().as_secs_f32(),
                    all_bindings.len(),
                    cache.renders.len(),
                );
                cache
            }
            _ => UiRenderCache::default(),
        };
    let mut texture_cache: HashMap<(String, TextureFlavor, TextureContainer), String> = HashMap::new();
    // Memo for the DDNA→roughness derivation (exported ref + status metadata);
    // shared across root/paint/child/interior sidecars so each DDNA source is
    // decoded and statistics-scanned exactly once per export.
    let mut ddna_status_cache: HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)> =
        HashMap::new();
    // Seeded from the prewarm's source-material resolution (see
    // `prewarm_decomposed_textures`); the single blend caller passes the
    // prewarmed memo, a second caller passes `HashMap::new()`.
    let mut mtl_cache = mtl_cache;
    // Caller may pre-fill this with parallel-decoded textures (see
    // `prewarm_decomposed_textures`); otherwise it starts empty.
    let mut png_cache = png_cache;
    // Prewarmed, consult-only DDNA→roughness decode cache (see
    // `prewarm_decomposed_roughness`); entries are DRAINED on consumption.
    let mut roughness_cache = roughness_cache;
    let mut palette_records = BTreeMap::new();
    let mut livery_usage = BTreeMap::new();
    let package_leaf = package_directory_name(&input.entity_name, opts.lod_level, opts.texture_mip);
    let package_name = if let Some(subdir) = opts
        .decomposed_package_subdir
        .as_deref()
        .and_then(normalize_package_subdir)
    {
        format!("{subdir}/{package_leaf}")
    } else {
        package_leaf
    };
    let scene_manifest_path = package_relative_path(&package_name, "scene.json");
    let palettes_manifest_path = package_relative_path(&package_name, "palettes.json");
    let liveries_manifest_path = package_relative_path(&package_name, "liveries.json");
    let total_start = Instant::now();
    let mut phase_start = Instant::now();
    report_progress(progress, ROOT_ASSETS_START, "Writing root assets")?;
    let root_palette_id = input
        .root_palette
        .as_ref()
        .map(|palette| register_palette(&mut palette_records, palette));
    for palette in &input.available_palettes {
        register_palette(&mut palette_records, palette);
    }

    // Submaterial IDs a paint of this entity draws: kept in the meshes and
    // sidecars of the entity's .mtl family even where that .mtl hides them.
    let paint_drawn = crate::paint_drawn::PaintDrawnIds::of_input(&input);
    let palette_art = crate::paint_art::PaletteArt::of_input(&input, |path| {
        crate::pipeline::resolve_tint_palette_path(db, path)
    });
    let mesh_naming = MeshAssetNaming::new(p4k, opts, &paint_drawn, &palette_art, &input);
    let (root_sidecar_materials, root_sidecar_original_indices) = sidecar_material_view(
        input.root_materials.as_ref(),
        opts.include_nodraw,
        paint_drawn.for_materials(input.root_materials.as_ref()),
    );

    // A root without geometry (no vertices, no NMC nodes) has no mesh asset.
    let root_has_geometry = !input.root_mesh.positions.is_empty()
        || input.root_nmc.as_ref().is_some_and(|nmc| !nmc.nodes.is_empty());
    let root_mesh_asset = root_has_geometry
        .then(|| {
            write_mesh_asset(
                &mut files,
                p4k,
                &input.geometry_path,
                mesh_naming.path(
                    &input.geometry_path,
                    &input.entity_name,
                    &input.material_path,
                    input.root_materials.as_ref(),
                    false,
                ),
                glb_mesh_view(
                    opts,
                    &input.root_mesh,
                    input.root_materials.as_ref(),
                    input.root_nmc.as_ref(),
                    paint_drawn.for_materials(input.root_materials.as_ref()),
                )
                .as_ref(),
                &input.root_bones,
                opts.lod_level,
                opts.format,
                existing_asset_paths,
                opts.include_physics,
            )
        })
        .transpose()?;
    let root_material_sidecar = root_sidecar_materials.as_ref().map(|materials| {
        if opts.ui_only_files {
            projected_material_sidecar_path(
                p4k,
                materials,
                &input.material_path,
                &input.geometry_path,
                &input.entity_name,
                opts.texture_mip,
                &mut mtl_cache,
            )
        } else {
            write_material_sidecar(
                &mut files,
                p4k,
                &mut png_cache,
                &mut texture_cache,
                &mut ddna_status_cache,
                &mut roughness_cache,
                &palettes_manifest_path,
                &input.entity_name,
                &input.geometry_path,
                &input.material_path,
                materials,
                &root_sidecar_original_indices,
                opts.texture_mip,
                existing_asset_paths,
                &mut mtl_cache,
                opts.texture_container,
                shader_graphs.as_mut(),
                opts.reuse_existing_sidecars,
            )
        }
    }).map(|path| normalize_material_source_for_manifest(p4k, &path));
    let mut engine_glow_targets = Vec::new();
    register_livery_usage(
        &mut livery_usage,
        root_palette_id.as_deref(),
        input.root_palette.as_ref(),
        &input.entity_name,
        root_material_sidecar.as_deref(),
    );
    log::info!(
        "[timing][decomposed] root_assets: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );
    phase_start = Instant::now();

    // Export material sidecars for each paint variant and build the paints.json manifest.
    let mut paint_variant_json: Vec<serde_json::Value> = Vec::new();
    // Parts that draw with the default palette of their material in a paint: the index in
    // the children, and the file that the paint brings.
    let mut paint_default_parts: BTreeSet<(usize, Option<String>)> = BTreeSet::new();
    for variant in &input.paint_variants {
        register_paint_variant_palette(&mut palette_records, variant);
        let Some(palette_id) = variant.palette_id.as_ref() else {
            continue;
        };
        // The files that the paint brings: the hull's, then those of its parts.
        let hull = variant.materials.as_ref().map(|materials| {
            let path = variant.material_path.as_deref().unwrap_or(&input.material_path);
            (materials, path, &input.geometry_path, &input.entity_name)
        });
        let parts = variant.parts.iter().map(|part| {
            let child = &input.children[part.child];
            let materials = part.materials.as_ref()?;
            Some((materials, part.material_path.as_str(), &child.geometry_path, &child.entity_name))
        });
        let mut sidecars = std::iter::once(hull).chain(parts).map(|file| {
            let (materials, material_path, geometry_path, entity_name) = file?;
            let path = if opts.ui_only_files {
                projected_material_sidecar_path(
                    p4k,
                    materials,
                    material_path,
                    geometry_path,
                    entity_name,
                    opts.texture_mip,
                    &mut mtl_cache,
                )
            } else {
                // The paint's drawn submaterials, and the ones it hides that
                // another member of its family draws (marked NoDraw).
                let keep = paint_drawn.for_materials(Some(materials));
                let (kept, indices) = sidecar_material_view(Some(materials), false, keep);
                write_material_sidecar(
                    &mut files,
                    p4k,
                    &mut png_cache,
                    &mut texture_cache,
                    &mut ddna_status_cache,
                    &mut roughness_cache,
                    &palettes_manifest_path,
                    entity_name,
                    geometry_path,
                    material_path,
                    kept.as_ref().unwrap_or(materials),
                    &indices,
                    opts.texture_mip,
                    existing_asset_paths,
                    &mut mtl_cache,
                    opts.texture_container,
                    shader_graphs.as_mut(),
                    opts.reuse_existing_sidecars,
                )
            };
            Some(normalize_material_source_for_manifest(p4k, &path))
        });
        let hull_sidecar = sidecars.next().flatten();
        let part_sidecars: Vec<_> = sidecars.collect();
        // Parts that share a file and a palette are one row.
        let mut rows: BTreeMap<(Option<String>, Option<String>), Vec<usize>> = BTreeMap::new();
        for (part, sidecar) in variant.parts.iter().zip(part_sidecars) {
            let part_palette = part.palette.as_ref().map(|palette| {
                let wears_the_hulls = palette.source_name.is_some()
                    && variant.palette.as_ref().is_some_and(|hull| hull.source_name == palette.source_name);
                if wears_the_hulls { palette_id.clone() } else { register_palette(&mut palette_records, palette) }
            });
            if part_palette.is_none() {
                paint_default_parts.insert((part.child, sidecar.clone()));
            }
            rows.entry((sidecar, part_palette)).or_default().push(part.child);
        }
        paint_variant_json.push(serde_json::json!({
            "subgeometry_tag": variant.subgeometry_tag,
            "palette_id": palette_id,
            "display_name": variant.display_name,
            "equipped": variant.is_equipped,
            "exterior_material_sidecar": hull_sidecar,
            "parts": rows
                .into_iter()
                .map(|((sidecar, part_palette), children)| serde_json::json!({
                    "children": children,
                    "material_sidecar": sidecar,
                    "palette_id": part_palette,
                }))
                .collect::<Vec<_>>(),
        }));
    }
    if !paint_variant_json.is_empty() {
        let paints_manifest_path = package_relative_path(&package_name, "paints.json");
        insert_json_file(
            &mut files,
            paints_manifest_path,
            serde_json::json!({
                "version": 1,
                "paint_variants": paint_variant_json,
            }),
        );
    }
    log::info!(
        "[timing][decomposed] paint_variants: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );
    phase_start = Instant::now();

    report_progress(progress, CHILD_ASSETS_START, "Writing child assets")?;

    let resolved_child_transforms = resolve_child_instance_transforms(&input);
    let mut child_instances = Vec::with_capacity(input.children.len());
    let child_count = input.children.len();
    // Render every child's UI bindings up front in one parallel pass.  The bulk
    // of child-export time on a UI-heavy capital ship is MFD/screen rendering,
    // and each render is single-threaded, so the unit of parallel work is one
    // *binding*, not one child.  A handful of children (cockpit, consoles) own
    // most bindings while the rest own none, so parallelising per child leaves
    // most cores idle.  Flatten all bindings into one work list and render them
    // in a single balanced `par_iter`, then regroup the results per child in
    // their original order — the serial loop below consumes them at the same
    // point and in the same order as before, so the merged `files` map stays
    // byte-identical to serial production.
    let ui_render_start = Instant::now();
    let child_ui_jobs: Vec<(usize, &UiBinding)> = input
        .children
        .iter()
        .enumerate()
        .flat_map(|(child_index, child)| {
            child
                .ui_bindings
                .iter()
                .map(move |binding| (child_index, binding))
        })
        .collect();
    let mut precomputed_child_ui: Vec<(Vec<UiBinding>, Vec<(String, Vec<u8>)>)> =
        vec![(Vec::new(), Vec::new()); input.children.len()];
    if !child_ui_jobs.is_empty() {
        // Localization is shared by reference; the caller loaded it because at
        // least one binding (these) exists, so it is always `Some` here.
        let export_data = ui_export_data
            .as_ref()
            .expect("UiExportData must be loaded when UI bindings are present");
        let defaults_registry = ui_defaults_registry
            .as_ref()
            .expect("default registry must be built when UI bindings are present");
        let rendered: Vec<(usize, UiBinding, Option<(String, Vec<u8>)>)> = child_ui_jobs
            .par_iter()
            .map(|(child_index, binding)| {
                let (binding, file_record) = generated_ui_binding_record(
                    binding,
                    p4k,
                    opts.texture_mip,
                    &input.entity_name,
                    &input.geometry_path,
                    &scene_manifest_path,
                    root_manufacturer_id.as_deref(),
                    export_data,
                    defaults_registry,
                    &ui_ship_data,
                    &ui_render_cache,
                );
                (*child_index, binding, file_record)
            })
            .collect();
        // `par_iter().collect()` preserves job order, so pushing here regroups
        // each child's bindings (and Some(file_record)s) in their original order.
        for (child_index, binding, file_record) in rendered {
            let entry = &mut precomputed_child_ui[child_index];
            if let Some(file_record) = file_record {
                entry.1.push(file_record);
            }
            entry.0.push(binding);
        }
    }
    let t_ui = ui_render_start.elapsed();
    for (index, child) in input.children.iter().enumerate() {
        let (child_sidecar_materials, child_sidecar_original_indices) =
            sidecar_material_view(
                child.materials.as_ref(),
                opts.include_nodraw,
                paint_drawn.for_materials(child.materials.as_ref()),
            );
        let mesh_asset = write_mesh_asset(
            &mut files,
            p4k,
            &child.geometry_path,
            mesh_naming.path(
                &child.geometry_path,
                &child.entity_name,
                &child.material_path,
                child.materials.as_ref(),
                false,
            ),
            glb_mesh_view(
                opts,
                &child.mesh,
                child.materials.as_ref(),
                child.nmc.as_ref(),
                paint_drawn.for_materials(child.materials.as_ref()),
            )
            .as_ref(),
            &child.bones,
            opts.lod_level,
            opts.format,
            existing_asset_paths,
            opts.include_physics,
        )?;
        let material_sidecar = child_sidecar_materials.as_ref().map(|materials| {
            if opts.ui_only_files {
                projected_material_sidecar_path(
                    p4k,
                    materials,
                    &child.material_path,
                    &child.geometry_path,
                    &child.entity_name,
                    opts.texture_mip,
                    &mut mtl_cache,
                )
            } else {
                write_material_sidecar(
                    &mut files,
                    p4k,
                    &mut png_cache,
                    &mut texture_cache,
                    &mut ddna_status_cache,
                    &mut roughness_cache,
                    &palettes_manifest_path,
                    &child.entity_name,
                    &child.geometry_path,
                    &child.material_path,
                    materials,
                    &child_sidecar_original_indices,
                    opts.texture_mip,
                    existing_asset_paths,
                    &mut mtl_cache,
                    opts.texture_container,
                    shader_graphs.as_mut(),
                    opts.reuse_existing_sidecars,
                )
            }
        }).map(|path| normalize_material_source_for_manifest(p4k, &path));
        if should_export_engine_glow_targets(child) {
            engine_glow_targets.extend(build_thruster_engine_glow_targets(
                &child.mesh,
                child_sidecar_materials.as_ref(),
                material_sidecar.as_deref(),
                &child_sidecar_original_indices,
                &crate::pipeline::engine_glow::glow_effect_materials(
                    db,
                    &child.entity_name,
                    &child.mesh,
                    child.nmc.as_ref(),
                    child.materials.as_ref(),
                )?,
                &child.entity_name,
                &child.geometry_path,
                &mesh_asset,
            ));
        }
        let palette_id = child
            .palette
            .as_ref()
            .map(|palette| register_palette(&mut palette_records, palette));
        register_livery_usage(
            &mut livery_usage,
            palette_id.as_deref(),
            child.palette.as_ref(),
            &child.entity_name,
            material_sidecar.as_deref(),
        );
        // Consume this child's pre-rendered UI bindings (computed in parallel
        // above) and merge their generated PNG records into `files` at the same
        // point — and in the same child order — the serial path used, keeping
        // output byte-identical.
        let (mut ui_bindings, ui_file_records) = std::mem::take(&mut precomputed_child_ui[index]);
        store_ui_images(&mut files, &mut ui_bindings, ui_file_records);
        write_holo_card_sidecars(
            &mut ui_bindings, &mut files, p4k, &mut png_cache, &mut texture_cache,
            &mut ddna_status_cache, &mut roughness_cache, &palettes_manifest_path, opts,
            existing_asset_paths, &mut mtl_cache, shader_graphs.as_mut(),
        );

        let resolved_transform = resolved_child_transforms[index];
        child_instances.push(SceneInstanceRecord {
            landing_gear_index: child.landing_gear_index,
            item_type: child.attach_def_type.clone(),
            thruster_anim_driver: child.thruster_anim_driver.clone(),
            entity_name: child.entity_name.clone(),
            geometry_path: normalize_source_path(p4k, &child.geometry_path),
            material_path: normalize_source_path(p4k, &child.material_path),
            mesh_asset,
            material_sidecar,
            palette_id,
            parent_node_name: Some(child.parent_node_name.clone()),
            parent_entity_name: Some(child.parent_entity_name.clone()),
            source_transform_basis: Some("gltf_y_up".to_string()),
            local_transform_sc: Some(resolved_transform.local_transform_sc),
            resolved_no_rotation: resolved_transform.resolved_no_rotation,
            no_rotation: child.no_rotation,
            offset_position: child.offset_position,
            offset_rotation: child.offset_rotation,
            detach_direction: child.detach_direction,
            port_flags: child.port_flags.clone(),
            ui_bindings,
        });

        if child_count > 0 {
            let fraction = (index + 1) as f32 / child_count as f32;
            report_progress(
                progress,
                CHILD_ASSETS_START + (CHILD_ASSETS_END - CHILD_ASSETS_START) * fraction,
                "Writing child assets",
            )?;
        }
    }
    let mut dedupe = HashSet::new();
    engine_glow_targets.retain(|target| {
        dedupe.insert((
            target.geometry_path.clone(),
            target.mesh_asset.clone(),
            target.material_sidecar.clone(),
            target.source_material_index,
        ))
    });
    engine_glow_targets.sort_by(|a, b| {
        a.geometry_path
            .cmp(&b.geometry_path)
            .then(a.material_sidecar.cmp(&b.material_sidecar))
            .then(a.source_material_index.cmp(&b.source_material_index))
    });
    if child_count == 0 {
        report_progress(progress, CHILD_ASSETS_END, "Writing interior assets")?;
    }
    log::info!(
        "[timing][decomposed] child_assets: {:.2}s ({} children, parallel ui render {:.2}s)",
        phase_start.elapsed().as_secs_f32(),
        child_count,
        t_ui.as_secs_f32(),
    );
    phase_start = Instant::now();

    // Memoize source resolution within this immutable P4K/options snapshot.
    // Once resolved, the returned mesh path carries the layout identity.
    let mut interior_asset_cache: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut failed_interior_asset_cache: HashSet<String> = HashSet::new();
    let mut light_rigs = HashMap::new();
    if let Some(nmc) = &input.root_nmc { light_rigs.insert(input.entity_name.clone(), nmc); }
    for child in &input.children {
        if let Some(nmc) = &child.nmc { light_rigs.insert(child.entity_name.clone(), nmc); }
    }
    let mut light_owners: Vec<_> = light_rigs.keys().cloned().collect();
    if !light_owners.contains(&input.entity_name) { light_owners.push(input.entity_name.clone()); }
    let mut light_ports = crate::pipeline::load_owner_light_ports(db, p4k, &light_owners)?;
    let resolved_lights = crate::pipeline::collect_entity_lights(
        &input.entity_name, &light_rigs, &light_ports, &input.interiors);
    let mut entity_light_records: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    // Per-export memo for projector/gobo texture exports, keyed by the raw
    // source path: thousands of lights reference a few dozen unique textures,
    // and each BC6H decode + EXR encode is expensive.
    let mut gobo_export_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut probe_cube_cache = env_probes::CubeCache::new();
    let mut interior_records = Vec::with_capacity(input.interiors.containers.len());
    let mut interior_placement_elapsed = std::time::Duration::ZERO;
    let mut interior_asset_resolve_elapsed = std::time::Duration::ZERO;
    let mut interior_ui_binding_elapsed = std::time::Duration::ZERO;
    let mut interior_light_elapsed = std::time::Duration::ZERO;
    let container_count = input.interiors.containers.len();
    let total_interior_placements = input
        .interiors
        .containers
        .iter()
        .map(|container| container.placements.len())
        .sum::<usize>();
    let mut processed_interior_placements = 0usize;

    // Render every interior placement's UI bindings up front in one parallel
    // pass spanning ALL containers, indexed `[container][placement]`.  Binding
    // work clusters in a few containers (cockpit, control rooms) while most hold
    // none, so a per-container `par_iter` (the previous structure) leaves cores
    // idle between containers.  Flattening across containers lets the pool
    // balance individual renders; the serial loop below consumes each
    // container's slice in order, keeping the merged `files` map byte-identical.
    let ui_binding_start = Instant::now();
    let mut precomputed_interior_ui: Vec<Vec<(Vec<UiBinding>, Vec<(String, Vec<u8>)>)>> = input
        .interiors
        .containers
        .iter()
        .map(|container| vec![(Vec::new(), Vec::new()); container.placements.len()])
        .collect();
    let interior_ui_jobs: Vec<(usize, usize)> = input
        .interiors
        .containers
        .iter()
        .enumerate()
        .flat_map(|(container_index, container)| {
            container
                .placements
                .iter()
                .enumerate()
                .filter(|(_, placement)| !placement.ui_bindings.is_empty())
                .map(move |(placement_index, _)| (container_index, placement_index))
        })
        .collect();
    if !interior_ui_jobs.is_empty() {
        let rendered: Vec<((usize, usize), (Vec<UiBinding>, Vec<(String, Vec<u8>)>))> =
            interior_ui_jobs
                .par_iter()
                .map(|&(container_index, placement_index)| {
                    let placement = &input.interiors.containers[container_index].placements
                        [placement_index];
                    let records = generate_ui_binding_records_detached(
                        &placement.ui_bindings,
                        p4k,
                        opts.texture_mip,
                        &input.entity_name,
                        &input.geometry_path,
                        &scene_manifest_path,
                        root_manufacturer_id.as_deref(),
                        ui_export_data.as_ref(),
                        ui_defaults_registry.as_ref(),
                        &ui_ship_data,
                        &ui_render_cache,
                    );
                    ((container_index, placement_index), records)
                })
                .collect();
        for ((container_index, placement_index), records) in rendered {
            precomputed_interior_ui[container_index][placement_index] = records;
        }
    }
    interior_ui_binding_elapsed += ui_binding_start.elapsed();

    // Normalize each unique interior CGF's paths + cache key exactly once.
    // Placements re-reference `unique_cgfs` by `mesh_index`, so on a capital
    // ship this collapses ~24k redundant `normalize_source_path` calls (one per
    // placement, twice) down to one per distinct CGF. Values are identical to
    // the per-placement recomputation, so output is byte-identical.
    struct PrecomputedCgf {
        normalized_cgf_path: String,
        normalized_material_path: Option<String>,
        cache_key: String,
    }
    let precomputed_cgfs: Vec<PrecomputedCgf> = input
        .interiors
        .unique_cgfs
        .iter()
        .map(|entry| {
            let normalized_cgf_path = normalize_source_path(p4k, &entry.cgf_path);
            let normalized_material_path = entry
                .material_path
                .as_deref()
                .map(|path| normalize_source_path(p4k, path));
            let cache_key =
                interior_asset_lookup_key(&normalized_cgf_path, normalized_material_path.as_deref(), entry.cover.as_deref());
            PrecomputedCgf {
                normalized_cgf_path,
                normalized_material_path,
                cache_key,
            }
        })
        .collect();

    for (index, container) in input.interiors.containers.iter().enumerate() {
        let palette_id = container
            .palette
            .as_ref()
            .map(|palette| register_palette(&mut palette_records, palette));
        let mut placements = Vec::with_capacity(container.placements.len());
        let precomputed_placement_ui = std::mem::take(&mut precomputed_interior_ui[index]);
        let placement_start = Instant::now();
        for (placement, (mut ui_bindings, file_records)) in container
            .placements
            .iter()
            .zip(precomputed_placement_ui.into_iter())
        {
            let asset_resolve_start = Instant::now();
            let entry = &input.interiors.unique_cgfs[placement.mesh_index];
            // Per-placement palette override (loadout-attached children like
            // fire-extinguisher tanks with their own `kegr_red_black` palette)
            // takes precedence over the container's palette. Register it in
            // the manifest so the addon can look it up by id.
            let placement_palette_id = placement
                .palette
                .as_ref()
                .map(|palette| register_palette(&mut palette_records, palette));
            let effective_palette_id = placement_palette_id
                .clone()
                .or_else(|| palette_id.clone());
            let effective_palette_ref = placement
                .palette
                .as_ref()
                .or(container.palette.as_ref());
            let precomp = &precomputed_cgfs[placement.mesh_index];
            let cache_key = precomp.cache_key.clone();
            if failed_interior_asset_cache.contains(&cache_key) {
                interior_asset_resolve_elapsed += asset_resolve_start.elapsed();
                processed_interior_placements += 1;
                if total_interior_placements > 0 {
                    let fraction =
                        processed_interior_placements as f32 / total_interior_placements as f32;
                    report_progress(
                        progress,
                        CHILD_ASSETS_END + (INTERIOR_ASSETS_END - CHILD_ASSETS_END) * fraction,
                        "Writing interior assets",
                    )?;
                }
                continue;
            }
            let (mesh_asset, material_sidecar) =
                if let Some(cached) = interior_asset_cache.get(&cache_key) {
                    cached.clone()
                } else {
                // Native libraries can only be matched after the authored layout is loaded.
                let existing_reusable = (!mesh_naming.versioned).then(|| existing_interior_asset_paths(
                    existing_interior_assets,
                    existing_asset_paths,
                    &cache_key,
                )).flatten();
                let computed_reusable = if !mesh_naming.versioned && existing_reusable.is_none() {
                    reusable_interior_asset_paths(
                        p4k,
                        entry,
                        opts.lod_level,
                        opts.texture_mip,
                        opts.format,
                        existing_asset_paths,
                    )
                } else {
                    None
                };
                if let Some(reusable) = existing_reusable.or(computed_reusable) {
                    interior_asset_cache.insert(cache_key.clone(), reusable.clone());
                    reusable
                } else {
                    let Some((mesh, materials, nmc)) = load_interior_mesh(entry) else {
                        interior_asset_resolve_elapsed += asset_resolve_start.elapsed();
                        log::warn!("failed to build decomposed interior asset for {}", entry.cgf_path);
                        failed_interior_asset_cache.insert(cache_key);
                        processed_interior_placements += 1;
                        if total_interior_placements > 0 {
                            let fraction =
                                processed_interior_placements as f32 / total_interior_placements as f32;
                            report_progress(
                                progress,
                                CHILD_ASSETS_END + (INTERIOR_ASSETS_END - CHILD_ASSETS_END) * fraction,
                                "Writing interior assets",
                            )?;
                        }
                        continue;
                    };
                    let requested_mesh_asset = mesh_naming.path(
                        &entry.cgf_path,
                        &entry.name,
                        entry.material_path.as_deref().unwrap_or_default(),
                        materials.as_ref(),
                        true,
                    );
                    let requested_material_sidecar = materials.as_ref().map(|materials| {
                        projected_material_sidecar_path(
                            p4k,
                            materials,
                            entry.material_path.as_deref().unwrap_or(""),
                            &entry.cgf_path,
                            &entry.name,
                            opts.texture_mip,
                            &mut mtl_cache,
                        )
                    }).map(|path| normalize_material_source_for_manifest(p4k, &path));
                    let material_sidecar = if opts.ui_only_files {
                        requested_material_sidecar.clone()
                    } else {
                        materials.as_ref().map(|materials| {
                            write_material_sidecar_with(
                                &mut files,
                                p4k,
                                &mut png_cache,
                                &mut texture_cache,
                                &mut ddna_status_cache,
                                &mut roughness_cache,
                                &palettes_manifest_path,
                                &entry.name,
                                &entry.cgf_path,
                                entry.material_path.as_deref().unwrap_or(""),
                                materials,
                                SidecarSlots::Interior {
                                    include_nodraw: opts.include_nodraw,
                                    paint_drawn: paint_drawn.for_materials(Some(materials)),
                                },
                                opts.texture_mip,
                                existing_asset_paths,
                                &mut mtl_cache,
                                opts.texture_container,
                                shader_graphs.as_mut(),
                                false,
                                opts.reuse_existing_sidecars,
                            )
                        }).map(|path| normalize_material_source_for_manifest(p4k, &path))
                    };
                    let reusable_mesh_asset = if files.contains_key(&requested_mesh_asset) {
                        Some(requested_mesh_asset.clone())
                    } else {
                        existing_asset(existing_asset_paths, &requested_mesh_asset)
                    }
                    .filter(|_| {
                        requested_material_sidecar.as_deref().is_none_or(|requested| {
                            material_sidecar.as_deref().is_some_and(|path| path.eq_ignore_ascii_case(requested))
                        })
                    });
                    let mesh_asset = if let Some(reusable) = reusable_mesh_asset {
                        reusable
                    } else {
                        write_mesh_asset(
                            &mut files,
                            p4k,
                            &entry.cgf_path,
                            requested_mesh_asset,
                            // Animated CGA interiors retain their receiving hierarchy; the loader
                            // leaves their vertices unbaked. Static CGFs retain the flat path.
                            glb_mesh_view(
                                opts,
                                &mesh,
                                materials.as_ref(),
                                if entry.cgf_path.to_ascii_lowercase().ends_with(".cga") {
                                    nmc.as_ref()
                                } else {
                                    None
                                },
                                paint_drawn.for_materials(materials.as_ref()),
                            )
                            .as_ref(),
                            &[],
                            opts.lod_level,
                            opts.format,
                            existing_asset_paths,
                            opts.include_physics,
                        )?
                    };
                    interior_asset_cache.insert(cache_key, (mesh_asset.clone(), material_sidecar.clone()));
                    (mesh_asset, material_sidecar)
                }
            };
            interior_asset_resolve_elapsed += asset_resolve_start.elapsed();

            register_livery_usage(
                &mut livery_usage,
                effective_palette_id.as_deref(),
                effective_palette_ref,
                &entry.name,
                material_sidecar.as_deref(),
            );

            store_ui_images(&mut files, &mut ui_bindings, file_records);
            write_holo_card_sidecars(
                &mut ui_bindings, &mut files, p4k, &mut png_cache, &mut texture_cache,
                &mut ddna_status_cache, &mut roughness_cache, &palettes_manifest_path, opts,
                existing_asset_paths, &mut mtl_cache, shader_graphs.as_mut(),
            );

            placements.push(InteriorPlacementRecord {
                cgf_path: precomp.normalized_cgf_path.clone(),
                material_path: precomp.normalized_material_path.clone(),
                mesh_asset,
                material_sidecar,
                identity: placement.identity.clone(),
                ui_bindings,
                transform: placement.transform,
                palette_id: placement_palette_id,
            });
            processed_interior_placements += 1;
            if total_interior_placements > 0 {
                let fraction =
                    processed_interior_placements as f32 / total_interior_placements as f32;
                report_progress(
                    progress,
                    CHILD_ASSETS_END + (INTERIOR_ASSETS_END - CHILD_ASSETS_END) * fraction,
                    "Writing interior assets",
                )?;
            }
        }
        interior_placement_elapsed += placement_start.elapsed();

        let mut lights = Vec::with_capacity(container.lights.len());
        let light_start = Instant::now();
        for (light_index, light) in container.lights.iter().enumerate() {
            // Extract the projector (gobo) texture.
            // ONLY for Projector lights (spot lights). Point lights (Omni) should never have gobos.
            // Priority: EXR (for HDR formats like BC6H) -> PNG (for SDR formats) -> white PNG fallback
            // EXR preserves float values >1.0, allowing Blender to sample full HDR energy.
            let projector_texture_export = if light.light_type.as_deref() == Some("Projector") {
                light.projector_texture.as_deref().and_then(|src| {
                    if let Some(cached) = gobo_export_cache.get(src) {
                        return cached.clone();
                    }
                    let result = projector_texture::export(
                        &mut files, p4k, &mut png_cache, &mut texture_cache, src, opts.texture_mip,
                        existing_asset_paths,
                    );
                    gobo_export_cache.insert(src.to_string(), result.clone());
                    result
                })
            } else {
                None
            };
            let resolved = resolved_lights.iter().find(|record|
                record.source_container_index == index && record.source_light_index == light_index);
            // Vehicle groups with a resolved rig attachment live on their owning entity.
            // Other SOC lights retain the existing container-local contract, without duplication.
            if let Some(record) = resolved.filter(|r| r.parent_node_name.is_some()) {
                let mut value = serde_json::to_value(record)?;
                value["projector_texture"] = serde_json::json!(projector_texture_export);
                entity_light_records.entry(record.owner_entity.clone()).or_default().push(value);
            } else {
                let mut value = serde_json::to_value(light)?;
                value["projector_texture"] = serde_json::json!(projector_texture_export);
                value["source_container_index"] = serde_json::json!(index);
                value["source_light_index"] = serde_json::json!(light_index);
                lights.push(value);
            }
        }
        let environment_probes = env_probes::probe_records(
            &container.environment_probes,
            &mut files,
            p4k,
            existing_asset_paths,
            &mut probe_cube_cache,
        )?;
        interior_light_elapsed += light_start.elapsed();

        interior_records.push(InteriorContainerRecord {
            name: container.name.clone(),
            parent_entity_name: container.parent_entity_name.clone(),
            parent_node_name: container.parent_node_name.clone(),
            palette_id,
            container_transform: container.container_transform,
            placements,
            lights,
            environment_probes,
            fog_volumes: container.fog_volumes.iter().map(serde_json::to_value).collect::<Result<_, _>>()?,
            room_volumes: container.room_volumes.iter().map(|volume| volume.to_json()).collect(),
            projectors: container.projectors.iter().cloned().map(|projector| {
                let source = projector.material_file();
                let sidecar = (!opts.ui_only_files).then(|| load_mtl_cached(p4k, &mut mtl_cache, &source)).flatten().map(|materials| {
                    let indices: Vec<u32> = (0..materials.materials.len())
                        .filter(|&index| !materials.materials[index].should_hide())
                        .map(|index| index as u32)
                        .collect();
                    let fallback_name = source.rsplit('/').next().unwrap_or(&source).trim_end_matches(".mtl").to_string();
                    let path = write_material_sidecar_with(
                        &mut files, p4k, &mut png_cache, &mut texture_cache, &mut ddna_status_cache,
                        &mut roughness_cache, &palettes_manifest_path, &fallback_name, &source, &source,
                        &materials, SidecarSlots::Projected(&indices), opts.texture_mip, existing_asset_paths, &mut mtl_cache,
                        opts.texture_container, shader_graphs.as_mut(), true, opts.reuse_existing_sidecars,
                    );
                    normalize_material_source_for_manifest(p4k, &path)
                });
                projector.with_material_sidecar(sidecar)
            }).collect(),
            projector_refusals: container.projector_refusals.clone(),
            proximity_sensors: container.proximity_sensors.iter().map(|sensor| sensor.to_json()).collect(),
        });

        if container_count > 0 && total_interior_placements == 0 {
            let fraction = (index + 1) as f32 / container_count as f32;
            report_progress(
                progress,
                CHILD_ASSETS_END + (INTERIOR_ASSETS_END - CHILD_ASSETS_END) * fraction,
                "Writing interior assets",
            )?;
        }
    }
    if container_count == 0 {
        report_progress(progress, INTERIOR_ASSETS_END, "Writing manifests")?;
    }
    log::info!(
        "[timing][decomposed] interior_placements: {:.2}s",
        interior_placement_elapsed.as_secs_f32()
    );
    log::info!(
        "[timing][decomposed] interior_asset_resolve: {:.2}s",
        interior_asset_resolve_elapsed.as_secs_f32()
    );
    log::info!(
        "[timing][decomposed] interior_ui_bindings: {:.2}s",
        interior_ui_binding_elapsed.as_secs_f32()
    );
    log::info!(
        "[timing][decomposed] interior_placement_other: {:.2}s",
        interior_placement_elapsed
            .saturating_sub(interior_asset_resolve_elapsed)
            .saturating_sub(interior_ui_binding_elapsed)
            .as_secs_f32()
    );
    log::info!(
        "[timing][decomposed] interior_lights: {:.2}s",
        interior_light_elapsed.as_secs_f32()
    );
    log::info!(
        "[timing][decomposed] interior_assets: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );
    phase_start = Instant::now();

    let root_animations = if opts.include_animations {
        let mut collection = crate::animation::rig_sources::ClipCollection::default();
        let scene_tracks = crate::animation::extraction::SceneTracks::load(
            p4k,
            input.animation_sources.iter().map(|source| source.skeleton_path.as_str()),
            false,
        );
        for source in &input.animation_sources {
            for clip in crate::animation::rig_sources::read_source_clips(p4k, source, false, &scene_tracks).into_iter().flatten() {
                collection.append(source, clip);
            }
        }
        let mut clips: Vec<serde_json::Value> = collection.clips.into_iter().map(|clip| clip.value).collect();

        // Component animation tracks (doors, ladders, beds, …) live in a shared
        // .dba; the root-skeleton sweep stamps the blocks whose nodes are not in
        // the hull NMC with the exterior CGA and no source_node_name. Resolve
        // those against the entity's own interior + child rigs so each track is
        // stamped with the geometry that actually owns its node.
        let rig_paths: Vec<&str> = input
            .interiors
            .unique_cgfs
            .iter()
            .map(|entry| entry.cgf_path.as_str())
            .chain(
                input
                    .children
                    .iter()
                    .filter_map(|child| child.skeleton_source_path.as_deref()),
            )
            .collect();
        let restamped = restamp_unresolved_animation_channels(&mut clips, p4k, rig_paths);
        if restamped > 0 {
            log::info!(
                "[anim] re-stamped {restamped} unresolved animation channel(s) from interior/child rigs"
            );
        }

        if clips.is_empty() {
            None
        } else {
            if let Some(source) = input.root_animation_controller.as_ref() {
                if let Err(error) =
                    crate::animation::annotate_animation_fragments_json(p4k, &mut clips, source)
                {
                    log::warn!("[anim] failed to annotate Mannequin fragments: {error}");
                }
            }
            // Phase 35: split each clip into a lightweight index record
            // (kept inline in `scene.json`) and a heavy sidecar body
            // written to `Packages/<entity>/animations/<clip>.json`.
            // Deduplicate sidecar filenames in case two clips end up
            // sanitizing to the same name.
            let mut index_records: Vec<serde_json::Value> = Vec::with_capacity(clips.len());
            let mut used_filenames: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for clip in clips.iter() {
                let raw_name = clip
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or("clip")
                    .to_string();
                let mut base = crate::animation::sanitize_clip_filename(&raw_name);
                let mut suffix = 1u32;
                while used_filenames.contains(&base) {
                    suffix += 1;
                    base = format!(
                        "{}_{}",
                        crate::animation::sanitize_clip_filename(&raw_name),
                        suffix
                    );
                }
                used_filenames.insert(base.clone());
                let sidecar_relative = format!("animations/{base}.json");
                let sidecar_path = package_relative_path(&package_name, &sidecar_relative);
                let (index, body) =
                    crate::animation::split_clip_for_sidecar(clip, &sidecar_relative);
                insert_json_file(&mut files, sidecar_path, body);
                index_records.push(index);
            }
            Some(serde_json::Value::Array(index_records))
        }
    } else {
        None
    };
    log::info!(
        "[timing][decomposed] animations: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );
    phase_start = Instant::now();

    let mut scene_manifest = build_scene_manifest_value(
        &input.entity_name,
        &package_name,
        &normalize_source_path(p4k, &input.geometry_path),
        &normalize_source_path(p4k, &input.material_path),
        root_mesh_asset.as_deref(),
        root_material_sidecar.as_deref(),
        root_palette_id.as_deref(),
        root_animations.as_ref(),
        &child_instances,
        &interior_records,
        &engine_glow_targets,
        input.assembly_kind.as_deref(),
        input.weapon_assembly.as_ref(),
        opts,
    );
    if let Some(world) = world {
        scene_manifest["world"] = world;
    }
    scene_manifest["root_entity"]["lights"] = serde_json::json!(
        entity_light_records.remove(&input.entity_name).unwrap_or_default());
    scene_manifest["root_entity"]["vehicle_light_ports"] = serde_json::json!(light_ports.remove(&input.entity_name).unwrap_or_default());
    if let Some(grid) = &input.physics_grid {
        scene_manifest["root_entity"]["physics_grid"] = grid.clone();
    }
    if let Some(landing) = &input.landing {
        scene_manifest["root_entity"]["landing"] = landing.clone();
    }
    if let Some(character) = &input.character {
        scene_manifest["root_entity"]["character"] = character.clone();
    }
    for child in scene_manifest["children"].as_array_mut().expect("children array") {
        let name = child["entity_name"].as_str().expect("child name").to_owned();
        child["lights"] = serde_json::json!(entity_light_records.remove(&name).unwrap_or_default());
        child["vehicle_light_ports"] = serde_json::json!(light_ports.get(&name).cloned().unwrap_or_default());
    }
    if !entity_light_records.is_empty() {
        return Err(Error::Other("resolved light owner is absent from the scene instances".into()));
    }
    report_progress(progress, INTERIOR_ASSETS_END, "Writing manifests")?;
    let package_dir = scene_manifest_path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
    insert_ui_export_stamp(&mut files, &package_dir, &crate::export_stamp::archive_build_id(p4k)?,
        &input.entity_name, opts)?;
    crate::light_style_table::insert(&mut scene_manifest, p4k)?;
    insert_json_file(&mut files, scene_manifest_path, scene_manifest);
    if !opts.ui_only_files {
        let mut default_sidecars = material_default_sidecars(
            root_palette_id.as_deref(), &child_instances, &interior_records,
        );
        default_sidecars.extend(paint_default_sidecars(&paint_default_parts, &child_instances));
        if !default_sidecars.is_empty() {
            register_material_default_palettes(
                &mut palette_records, &files.material_sidecar_sources,
                default_sidecars.into_iter(),
                |source| load_mtl_cached(p4k, &mut mtl_cache, source),
                |path| crate::pipeline::resolve_tint_palette_path(db, path),
            );
        }
        register_no_palette_default(&mut palette_records, |name| {
            crate::pipeline::resolve_tint_palette_path(db, name)
        });
        finalize_palette_records(
            &mut palette_records,
            &mut files,
            p4k,
            &mut png_cache,
            &mut texture_cache,
            opts.texture_mip,
            existing_asset_paths,
            opts.texture_container,
        );
        if let Some(diagnostics) = input.weapon_assembly_diagnostics.as_ref() {
            insert_json_file(
                &mut files,
                package_relative_path(&package_name, "weapon_assembly_diagnostics.json"),
                diagnostics.clone(),
            );
        }
        insert_json_file(
            &mut files,
            palettes_manifest_path.clone(),
            build_palette_manifest_value(&palette_records),
        );
        insert_json_file(
            &mut files,
            liveries_manifest_path,
            build_livery_manifest_value(&livery_usage),
        );
        if let Some(shader_graphs) = &shader_graphs {
            let report = package_relative_path(&package_name, crate::shader_graph::REPORT_FILE);
            shader_graphs.finish(&mut files, report);
        }
    }
    log::info!("[timing][decomposed] manifests: {:.2}s", phase_start.elapsed().as_secs_f32());
    log::info!(
        "[decomposed] material sidecar reuse hits: {}",
        files.material_sidecar_reuse_hits
    );
    log::info!("[timing][decomposed] total: {:.2}s", total_start.elapsed().as_secs_f32());

    Ok(files.into_export())
}

/// A graph file of `Data/ShaderGraphs/` (not its index).
fn is_shader_graph_file(relative_path: &str) -> bool {
    use crate::shader_graph::{GRAPH_DIR, INDEX_FILE};
    relative_path
        .strip_prefix(GRAPH_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.contains('/') && name.ends_with(".json") && name != INDEX_FILE)
}

pub(crate) fn classify_exported_file_kind(relative_path: &str) -> ExportedFileKind {
    if relative_path.ends_with(".materials.json") {
        ExportedFileKind::MaterialSidecar
    } else if relative_path.ends_with(".glb") || relative_path.ends_with(".blend") {
        ExportedFileKind::MeshAsset
    } else if relative_path.ends_with(".png") || relative_path.ends_with(".dds") || relative_path.ends_with(".world.exr") {
        ExportedFileKind::TextureAsset
    } else if is_shader_graph_file(relative_path) {
        ExportedFileKind::ShaderGraph
    } else {
        ExportedFileKind::PackageManifest
    }
}

fn build_scene_manifest_value(
    entity_name: &str,
    package_name: &str,
    geometry_path: &str,
    material_path: &str,
    root_mesh_asset: Option<&str>,
    root_material_sidecar: Option<&str>,
    root_palette_id: Option<&str>,
    root_animations: Option<&serde_json::Value>,
    child_instances: &[SceneInstanceRecord],
    interiors: &[InteriorContainerRecord],
    engine_glow_targets: &[EngineGlowTargetRecord],
    assembly_kind: Option<&str>,
    weapon_assembly: Option<&serde_json::Value>,
    opts: &ExportOptions,
) -> serde_json::Value {
    let mut manifest = serde_json::json!({
        "version": 2,
        "export_kind": "Decomposed",
        "package_rule": {
            "root": "caller_selected_export_root",
            "package_dir": format!("Packages/{package_name}"),
            "paths_are_relative_to_export_root": true,
            "shared_asset_root": "Data",
            "normalized_p4k_relative_paths": true,
        },
        "root_entity": {
            "entity_name": entity_name,
            "geometry_path": geometry_path,
            "material_path": material_path,
            "mesh_asset": root_mesh_asset,
            "material_sidecar": root_material_sidecar,
            "palette_id": root_palette_id,
        },
        "export_options": {
            "kind": format!("{:?}", opts.kind),
            "format": format!("{:?}", opts.format),
            "material_mode": format!("{:?}", opts.material_mode),
            "lod_level": opts.lod_level,
            "texture_mip": opts.texture_mip,
            "include_attachments": opts.include_attachments,
            "include_interior": opts.include_interior,
            "include_lights": opts.include_lights,
        },
        "children": child_instances.iter().map(scene_instance_json).collect::<Vec<_>>(),
        "interiors": interiors.iter().map(interior_container_json).collect::<Vec<_>>(),
    });

    if let Some(animations) = root_animations {
        manifest["root_entity"]["animations"] = animations.clone();
    }
    if let Some(kind) = assembly_kind {
        manifest["assembly_kind"] = serde_json::json!(kind);
    }
    if let Some(weapon_assembly) = weapon_assembly {
        manifest["weapon_assembly"] = weapon_assembly.clone();
    }
    if !engine_glow_targets.is_empty() {
        let (minimum, maximum) = engine_glow_range(engine_glow_targets);
        manifest["controls"] = serde_json::json!({
            "engine_glow": {
                "label": "Engine Glow",
                "units": "material_property_glow",
                "min_strength": minimum,
                "max_strength": maximum,
                "default_strength": minimum,
                // Every link is a tag or trigger effect: the engine writes
                // Glow only while its tag is set (`Thrust`, `AfterBurn`). The
                // exported ship is idle, so no link is active and each target
                // keeps its `static_glow` (WOR-1958).
                "default_state": "idle",
                "targets": engine_glow_targets
                    .iter()
                    .map(|target| serde_json::json!({
                        "multiplier": target.property_links.iter().map(|link| link.multiplier).collect::<Vec<_>>(),
                        "minimum": target.property_links.iter().map(|link| link.minimum).collect::<Vec<_>>(),
                        "maximum": target.property_links.iter().map(|link| link.maximum).collect::<Vec<_>>(),
                        "property_links": target.property_links,
                        "static_glow": target.static_glow,
                        "entity_name": target.entity_name,
                        "geometry_path": target.geometry_path,
                        "mesh_asset": target.mesh_asset,
                        "material_sidecar": target.material_sidecar,
                        "source_material_index": target.source_material_index,
                        "submaterial_name": target.submaterial_name,
                        "blender_material_name": target.blender_material_name,
                    }))
                    .collect::<Vec<_>>(),
            }
        });
    }

    manifest
}

fn build_palette_manifest_value(records: &BTreeMap<String, PaletteRecord>) -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "palettes": records.values().map(|record| {
            let mut value = serde_json::json!({
                "id": record.id,
                "source_name": record.palette.source_name,
                "display_name": record.palette.display_name,
                "primary": record.palette.primary,
                "secondary": record.palette.secondary,
                "tertiary": record.palette.tertiary,
                "glass": record.palette.glass,
                "decal": {
                    "red": record.palette.decal_color_r,
                    "green": record.palette.decal_color_g,
                    "blue": record.palette.decal_color_b,
                    "source_path": record.palette.decal_texture,
                    "export_path": record.decal_texture_export_path,
                },
                "finish": palette_finish_json(&record.palette.finish),
            });
            if let Some(role) = record.role {
                value["role"] = role.into();
            }
            value
        }).collect::<Vec<_>>(),
    })
}

fn palette_finish_json(finish: &crate::mtl::TintPaletteFinish) -> serde_json::Value {
    serde_json::json!({
        "primary": palette_finish_entry_json(&finish.primary),
        "secondary": palette_finish_entry_json(&finish.secondary),
        "tertiary": palette_finish_entry_json(&finish.tertiary),
        "glass": palette_finish_entry_json(&finish.glass),
    })
}

fn palette_finish_entry_json(entry: &crate::mtl::TintPaletteFinishEntry) -> serde_json::Value {
    serde_json::json!({
        "specular": entry.specular,
        "glossiness": entry.glossiness,
    })
}

fn paint_override_json(info: &crate::mtl::PaintOverrideInfo) -> serde_json::Value {
    serde_json::json!({
        "paint_item_name": info.paint_item_name,
        "subgeometry_tag": info.subgeometry_tag,
        "subgeometry_index": info.subgeometry_index,
        "material_path": info.material_path,
    })
}

fn authored_attributes_json(attributes: &[crate::mtl::AuthoredAttribute]) -> serde_json::Value {
    serde_json::Value::Array(
        attributes
            .iter()
            .map(|attribute| {
                serde_json::json!({
                    "name": attribute.name,
                    "value": attribute.value,
                })
            })
            .collect(),
    )
}

fn authored_blocks_json(blocks: &[crate::mtl::AuthoredBlock]) -> serde_json::Value {
    serde_json::Value::Array(blocks.iter().map(authored_block_json).collect())
}

fn authored_block_json(block: &crate::mtl::AuthoredBlock) -> serde_json::Value {
    serde_json::json!({
        "tag": block.tag,
        "attributes": authored_attributes_json(&block.attributes),
        "children": authored_blocks_json(&block.children),
    })
}

fn raw_public_params_json(params: &[crate::mtl::PublicParam]) -> serde_json::Value {
    serde_json::Value::Array(
        params
            .iter()
            .map(|param| {
                serde_json::json!({
                    "name": param.name,
                    "value": param.value,
                })
            })
            .collect(),
    )
}

fn build_livery_manifest_value(records: &BTreeMap<String, LiveryUsage>) -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "liveries": records.values().map(|usage| {
            serde_json::json!({
                "id": usage.palette_id,
                "palette_id": usage.palette_id,
                "palette_source_name": usage.palette_source_name,
                "entity_names": usage.entity_names.iter().cloned().collect::<Vec<_>>(),
                "material_sidecars": usage.material_sidecars.iter().cloned().collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
    })
}

fn scene_instance_json(instance: &SceneInstanceRecord) -> serde_json::Value {
    serde_json::json!({
        "entity_name": instance.entity_name,
        "geometry_path": instance.geometry_path,
        "material_path": instance.material_path,
        "mesh_asset": instance.mesh_asset,
        "material_sidecar": instance.material_sidecar,
        "palette_id": instance.palette_id,
        "parent_node_name": instance.parent_node_name,
        "landing_gear_index": instance.landing_gear_index,
        "parent_entity_name": instance.parent_entity_name,
        "source_transform_basis": instance.source_transform_basis,
        "local_transform_sc": instance.local_transform_sc,
        "resolved_no_rotation": instance.resolved_no_rotation,
        "no_rotation": instance.no_rotation,
        "offset_position": instance.offset_position,
        "offset_rotation": instance.offset_rotation,
        "detach_direction": instance.detach_direction,
        "port_flags": instance.port_flags,
        "item_type": instance.item_type,
        "thruster_anim_driver": instance.thruster_anim_driver,
        "ui_bindings": instance.ui_bindings.iter().map(ui_binding_json).collect::<Vec<_>>(),
    })
}

fn interior_container_json(container: &InteriorContainerRecord) -> serde_json::Value {
    serde_json::json!({
        "name": container.name,
        "parent_entity_name": container.parent_entity_name,
        "parent_node_name": container.parent_node_name,
        "palette_id": container.palette_id,
        "container_transform": container.container_transform,
        "placements": container.placements.iter().map(|placement| {
            serde_json::json!({
                "cgf_path": placement.cgf_path,
                "material_path": placement.material_path,
                "mesh_asset": placement.mesh_asset,
                "material_sidecar": placement.material_sidecar,
                "entity_class_guid": placement.identity.entity_class_guid,
                "entity_id": placement.identity.entity_id,
                "links": placement.identity.links,
                "loadout_owner_entity_id": placement.identity.loadout_owner_entity_id,
                "item_port_name": placement.identity.item_port_name,
                "brush_key": placement.identity.brush_key,
                "ui_bindings": placement.ui_bindings.iter().map(ui_binding_json).collect::<Vec<_>>(),
                "transform": placement.transform,
                "palette_id": placement.palette_id,
            })
        }).collect::<Vec<_>>(),
        "lights": container.lights,
        "environment_probes": container.environment_probes,
        "fog_volumes": container.fog_volumes,
        "room_volumes": container.room_volumes,
        "projectors": container.projectors,
        "projector_refusals": container.projector_refusals,
        "proximity_sensors": container.proximity_sensors,
    })
}

fn ui_binding_json(binding: &UiBinding) -> serde_json::Value {
    serde_json::json!({
        "binding_kind": binding.binding_kind,
        "source_entity_name": binding.source_entity_name,
        "helper_name": binding.helper_name,
        "default_view": binding.default_view,
        "default_state_is_off": binding.default_state_is_off,
        "default_state_name": binding.default_state_name,
        "default_light_color": binding.default_light_color,
        "default_light_intensity_milli": binding.default_light_intensity_milli,
        "canvas_guid": binding.canvas_guid,
        "canvas_record_name": binding.canvas_record_name,
        "canvas_record_path": binding.canvas_record_path,
        "content_canvas_guid": binding.content_canvas_guid,
        "content_canvas_record_name": binding.content_canvas_record_name,
        "screen_name_loc_key": binding.screen_name_loc_key,
        "transit_location_loc_key": binding.transit_location_loc_key,
        "mfd_background_enabled": binding.mfd_background_enabled,
        "mfd_holographic": binding.mfd_holographic,
        "dashboard_view_index": binding.dashboard_view_index,
        "dashboard_screen_slot": binding.dashboard_screen_slot,
        "owner_source_file": binding.owner_source_file,
        "owner_visibility_tags": binding.owner_visibility_tags,
        "owner_brand_style": binding.owner_brand_style,
        "runtime_image_source": binding.runtime_image_source,
        "generated_image_path": binding.generated_image_path,
        "generated_context_manifest_path": binding.generated_context_manifest_path,
        "generated_resolved_source_path": binding.generated_resolved_source_path,
        "generated_backend": binding.generated_backend,
        "generated_provenance": binding.generated_provenance,
        "generated_confidence": binding.generated_confidence,
        "ui_screen_aspect_w_over_h": binding.ui_screen_aspect_w_over_h,
        "ui_screen_corners": binding.ui_screen_corners,
        "ui_map_frame_type": binding.ui_map_frame_type,
        "ui_rtt_stage": binding.ui_rtt_stage.map(|s| serde_json::json!({
            "field_of_view_deg": s.field_of_view_deg,
            "card_stage_radius_m": s.card_stage_radius_m,
        })),
        "holo_volume": binding.holo_volume,
    })
}

fn write_mesh_asset(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    geometry_path: &str,
    requested_path: String,
    glb_view: Option<&DecomposedMaterialView>,
    bones: &[Bone],
    lod_level: u32,
    format: ExportFormat,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    include_physics: bool,
) -> Result<String, Error> {
    if let Some(existing) = existing_asset(existing_asset_paths, &requested_path) {
        return Ok(existing);
    }
    // The GLB decomposed format writes the per-mesh GLB
    // (untextured, material names preserved for sidecar slot mapping);
    // the Blend format keeps the placeholder that blend assembly fills later.
    let nmc = glb_view.and_then(|view| view.glb_nmc.as_ref());
    let bytes = if let Some(view) = glb_view {
        let materials = view.sidecar_materials.as_ref();
        let sidecar_original_indices = &view.sidecar_original_indices;
        // The shared sidecar contains all visible source slots, while the mesh
        // view compacts its used slots. Restore sidecar indices for GLB output.
        let mut mesh = view.mesh.clone();
        if materials.is_some() {
            for submesh in &mut mesh.submeshes {
                let source = submesh.source_material_id.unwrap_or(submesh.material_id);
                let slot = sidecar_original_indices.iter().position(|&i| i == source)
                    .ok_or_else(|| Error::Other(format!("mesh material {source} missing from sidecar for {geometry_path}")))?;
                submesh.material_id = slot as u32;
                submesh.source_material_id = Some(slot as u32);
            }
        }
        crate::gltf::write_glb(
            crate::gltf::GlbInput {
                root_mesh: Some(mesh),
                root_materials: materials.cloned(),
                root_textures: None,
                root_nmc: nmc.cloned(),
                root_palette: None,
                skeleton_bones: bones.to_vec(),
                children: Vec::new(),
                interiors: crate::pipeline::LoadedInteriors::default(),
                animations: Vec::new(),
            },
            &mut crate::gltf::GlbLoaders {
                load_textures: &mut |_, _| None,
                load_interior_mesh: &mut |_| None,
            },
            &crate::gltf::GlbOptions {
                material_mode: crate::pipeline::MaterialMode::Colors,
                preserve_textureless_decal_primitives: true,
                preserve_material_slots: true,
                metadata: crate::gltf::GlbMetadata {
                    entity_name: None,
                    geometry_path: Some(geometry_path.to_string()),
                    material_path: None,
                    export_options: crate::gltf::ExportOptionsMetadata {
                        kind: "Decomposed".to_string(),
                        material_mode: "Colors".to_string(),
                        format: "Glb".to_string(),
                        lod_level,
                        texture_mip: 0,
                        include_attachments: false,
                        include_interior: false,
                    },
                },
                fallback_palette: None,
            },
        )?
    } else {
        Vec::new()
    };
    let bytes = if include_physics && format == ExportFormat::Glb {
        crate::decomposed_physics::attach_source_physics(p4k, geometry_path, nmc, bones, bytes)?
    } else {
        bytes
    };
    // Stays IN MEMORY (plain insert): for the Blend format this is a placeholder
    // that blend assembly regenerates at this same path, and a streamed
    // placeholder would put the path into `streamed_paths`, making the CLI write
    // loop skip the real file and leave a 0-byte .blend on disk.
    Ok(files.insert_canonical(requested_path, bytes))
}

#[allow(clippy::too_many_arguments)]
fn write_material_sidecar(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    ddna_status_cache: &mut HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)>,
    roughness_cache: &mut RoughnessCache,
    palettes_manifest_path: &str,
    fallback_name: &str,
    geometry_path: &str,
    material_path: &str,
    materials: &MtlFile,
    original_indices: &[u32],
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    mtl_cache: &mut MtlCache,
    texture_container: TextureContainer,
    shader_graphs: Option<&mut crate::shader_graph::ShaderGraphs>,
    reuse_existing: bool,
) -> String {
    write_material_sidecar_with(
        files, p4k, png_cache, texture_cache, ddna_status_cache, roughness_cache,
        palettes_manifest_path, fallback_name, geometry_path, material_path, materials,
        SidecarSlots::Projected(original_indices), texture_mip, existing_asset_paths, mtl_cache, texture_container,
        shader_graphs, false, reuse_existing,
    )
}

/// Writes (with `ui_only_files`, only names) the card material sidecar of each
/// `Sphere3D` binding and records it in `holo_volume.card_material_sidecar`
/// (WOR-2220, [`holo_card`]). Same writer and shader graph as a screen mesh.
#[allow(clippy::too_many_arguments)]
fn write_holo_card_sidecars(
    bindings: &mut [UiBinding],
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    ddna_status_cache: &mut HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)>,
    roughness_cache: &mut RoughnessCache,
    palettes_manifest_path: &str,
    opts: &ExportOptions,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    mtl_cache: &mut MtlCache,
    mut shader_graphs: Option<&mut crate::shader_graph::ShaderGraphs>,
) {
    for binding in bindings {
        let Some(card_path) = holo_card::card_material_to_export(binding).map(str::to_string) else {
            continue;
        };
        let Some(mtl) = load_mtl_cached(p4k, mtl_cache, &card_path) else {
            log::warn!("holo card material {card_path} not found in the P4k");
            continue;
        };
        let (Some(materials), indices) =
            sidecar_material_view(Some(&mtl), opts.include_nodraw, &BTreeSet::new())
        else {
            continue;
        };
        let path = if opts.ui_only_files {
            projected_material_sidecar_path(
                p4k, &materials, &card_path, "", &card_path, opts.texture_mip, mtl_cache,
            )
        } else {
            write_material_sidecar(
                files, p4k, png_cache, texture_cache, ddna_status_cache, roughness_cache,
                palettes_manifest_path, &card_path, "", &card_path, &materials, &indices,
                opts.texture_mip, existing_asset_paths, mtl_cache, opts.texture_container,
                shader_graphs.as_deref_mut(), opts.reuse_existing_sidecars,
            )
        };
        if let Some(volume) = binding.holo_volume.as_mut() {
            volume.card_material_sidecar = Some(normalize_material_source_for_manifest(p4k, &path));
        }
    }
}

/// The caller can supply a projected material list or let the writer project
/// an interior's slots after checking reuse.
#[derive(Clone, Copy)]
enum SidecarSlots<'a> {
    Projected(&'a [u32]),
    Interior {
        include_nodraw: bool,
        paint_drawn: &'a BTreeSet<u32>,
    },
}

/// [`write_material_sidecar`], and with `declared_defaults` each submaterial also
/// gets `declared_param_defaults`: the parameter defaults its game shader declares
/// for its flags (only with shader graphs on, which opens the shader cache). A
/// projected Decal reads unauthored parameters from these, as the game does.
/// With `reuse_existing` ([`ExportOptions::reuse_existing_sidecars`]) a
/// sidecar in `existing_asset_paths` is named and not made again.
#[allow(clippy::too_many_arguments)]
fn write_material_sidecar_with(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    ddna_status_cache: &mut HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)>,
    roughness_cache: &mut RoughnessCache,
    palettes_manifest_path: &str,
    fallback_name: &str,
    geometry_path: &str,
    material_path: &str,
    materials: &MtlFile,
    slots: SidecarSlots<'_>,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    mtl_cache: &mut MtlCache,
    texture_container: TextureContainer,
    shader_graphs: Option<&mut crate::shader_graph::ShaderGraphs>,
    declared_defaults: bool,
    reuse_existing: bool,
) -> String {
    let source_material_path = canonical_material_source_path(
        p4k,
        materials,
        material_path,
        geometry_path,
        mtl_cache,
    );
    let relative_path =
        cover::sidecar_path(material_sidecar_relative_path(p4k, &source_material_path, fallback_name, texture_mip), materials);
    let source = load_mtl_cached(p4k, mtl_cache, &source_material_path);
    // Every mesh of a source .mtl shares its sidecar, unless the mesh has
    // slots past it (engine default material): that content differs, and
    // `insert_canonical` gives it its own path.
    let past_source = source.as_ref().is_some_and(|source| {
        let source_count = source_slots(source, materials);
        match slots {
            SidecarSlots::Projected(indices) => indices.iter().take(materials.materials.len())
                .any(|&index| index as usize >= source_count),
            SidecarSlots::Interior { include_nodraw, paint_drawn } => {
                (source_count..materials.materials.len()).any(|index| {
                    include_nodraw || !crate::paint_drawn::hidden(materials, index, paint_drawn)
                })
            }
        }
    });
    let on_disk = if reuse_existing {
        existing_asset(existing_asset_paths, &relative_path)
    } else {
        None
    };
    let reusable = if past_source {
        None
    } else if files.contains_key(&relative_path) {
        Some(relative_path.clone())
    } else {
        on_disk.clone()
    };
    if let Some(path) = reusable {
        files.material_sidecar_sources.insert(path.clone(), source_material_path);
        files.material_sidecar_reuse_hits += 1;
        return path;
    }
    let (mut sidecar_materials, sidecar_original_indices) = match slots {
        SidecarSlots::Projected(indices) => canonical_sidecar_materials_from_source(
            source.as_deref(), materials, indices,
        ),
        SidecarSlots::Interior { include_nodraw, paint_drawn } => {
            let (projected, indices) = project_sidecar_materials(materials, include_nodraw, paint_drawn);
            if source.is_some() {
                canonical_sidecar_materials_from_source(source.as_deref(), &projected, &indices)
            } else {
                (projected, indices)
            }
        }
    };
    if let SidecarSlots::Interior { .. } = slots {
        // The source file has no cover: it depends on the place of the object.
        for (material, index) in sidecar_materials.materials.iter_mut().zip(&sidecar_original_indices) {
            material.cover = materials.materials.get(*index as usize).and_then(|own| own.cover.clone());
        }
    }
    let extracted = sidecar_materials
        .materials
        .iter()
        .map(|material| {
            extract_material_entry(
                files,
                p4k,
                png_cache,
                texture_cache,
                ddna_status_cache,
                roughness_cache,
                material,
                texture_mip,
                existing_asset_paths,
                mtl_cache,
                &source_material_path,
                texture_container,
            )
        })
        .collect::<Vec<_>>();
    let mut value = build_material_sidecar_value(
        &sidecar_materials,
        &source_material_path,
        &relative_path,
        palettes_manifest_path,
        &extracted,
        &sidecar_original_indices,
    );
    if let Some(shader_graphs) = shader_graphs {
        if declared_defaults {
            add_declared_param_defaults(&mut value, p4k, shader_graphs, &sidecar_materials);
        }
        add_cull_back(&mut value, p4k, shader_graphs, &sidecar_materials);
        shader_graphs.annotate_sidecar(files, p4k, &source_material_path, &mut value, &sidecar_materials);
    }
    // One made again takes the name that it has on disk: in another case it would be a second file.
    insert_material_sidecar(files, on_disk.unwrap_or(relative_path), source_material_path, value)
}

fn insert_material_sidecar(
    files: &mut OutputFiles,
    relative_path: String,
    source_material_path: String,
    mut value: serde_json::Value,
) -> String {
    let relative_path = files.canonicalize_case(&relative_path);
    if let Some(own_path) = value.get_mut("normalized_export_relative_path") {
        *own_path = relative_path.as_str().into();
    }
    record_key::add_record_keys(&mut value);
    let path = insert_json_file(files, relative_path, value);
    files.material_sidecar_sources.insert(path.clone(), source_material_path);
    path
}

/// Adds `alpha_config.cull_back` to each submaterial record: the engine culls
/// its back faces ([`crate::shader_graph::ShaderGraphs::cull_back`]).
fn add_cull_back(
    value: &mut serde_json::Value,
    p4k: &MappedP4k,
    shader_graphs: &crate::shader_graph::ShaderGraphs,
    materials: &MtlFile,
) {
    let Some(records) = value.get_mut("submaterials").and_then(|v| v.as_array_mut()) else { return };
    for (record, sub) in records.iter_mut().zip(&materials.materials) {
        if let Some(alpha) = record.get_mut("alpha_config").and_then(|v| v.as_object_mut()) {
            alpha.insert("cull_back".into(), shader_graphs.cull_back(p4k, sub).into());
        }
    }
}

/// Adds `declared_param_defaults` (name -> lanes) to each submaterial record.
fn add_declared_param_defaults(
    value: &mut serde_json::Value,
    p4k: &MappedP4k,
    shader_graphs: &crate::shader_graph::ShaderGraphs,
    materials: &MtlFile,
) {
    let Some(records) = value.get_mut("submaterials").and_then(|v| v.as_array_mut()) else { return };
    for (record, sub) in records.iter_mut().zip(&materials.materials) {
        let flags = sub.decoded_string_gen_mask().tokens.into_iter().collect();
        if let (Some(defaults), Some(record)) =
            (shader_graphs.declared_defaults(p4k, &sub.shader, &flags), record.as_object_mut())
        {
            record.insert("declared_param_defaults".into(), serde_json::json!(defaults));
        }
    }
}

/// How many slots of `materials` are those of its source file `source`. The set of a merged mesh has the
/// slots of its later parts after those of the first one, whatever the length of the file is.
fn source_slots(source: &MtlFile, materials: &MtlFile) -> usize {
    let count = source.materials.len();
    materials.merged.as_ref().map_or(count, |parts| count.min(parts.first_len))
}

/// The sidecar content from the parsed source, so
/// every mesh of one `.mtl` writes the same sidecar. A submaterial the source
/// hides is left out unless `fallback_indices` lists it.
fn canonical_sidecar_materials_from_source(
    source: Option<&MtlFile>,
    fallback_materials: &MtlFile,
    fallback_indices: &[u32],
) -> (MtlFile, Vec<u32>) {
    if let Some(parsed) = source {
        let mut original_indices = Vec::new();
        let mut non_hidden = Vec::new();
        let source_count = source_slots(parsed, fallback_materials) as u32;
        for (idx, material) in canonical_source_slots(parsed, fallback_materials, fallback_indices) {
            original_indices.push(idx);
            non_hidden.push(material.clone());
        }
        // Slots past the source's submaterials draw with the engine default
        // (`crate::material_slots`), appended to the loaded set after them.
        for (material, &idx) in fallback_materials.materials.iter().zip(fallback_indices) {
            if idx >= source_count {
                original_indices.push(idx);
                non_hidden.push(material.clone());
            }
        }
        let canonical = MtlFile {
            materials: non_hidden,
            source_path: parsed.source_path.clone(),
            merged: fallback_materials.merged.clone(),
            paint_override: parsed.paint_override.clone(),
            material_set: parsed.material_set.clone(),
        };
        return (canonical, original_indices);
    }

    // Fallback path: preserve previous behaviour when we can't reload the source file.
    (fallback_materials.clone(), fallback_indices.to_vec())
}

/// The slots of `materials` that come from its source file ([`source_slots`]).
/// A hidden source slot stays when the caller keeps it, for example when a
/// paint of the same family draws its faces. The sidecar marks it NoDraw.
fn canonical_source_slots<'a>(
    source: &'a MtlFile,
    materials: &MtlFile,
    fallback_indices: &'a [u32],
) -> impl Iterator<Item = (u32, &'a SubMaterial)> + use<'a> {
    source.materials[..source_slots(source, materials)]
        .iter()
        .enumerate()
        .map(|(idx, material)| (idx as u32, material))
        .filter(|(idx, material)| !material.should_hide() || fallback_indices.contains(idx))
}

/// Per-export `.mtl` parse memo keyed by lowercased P4K path. Values are
/// `Arc`-shared: hot walks (per-layer, per-asset) previously deep-cloned the
/// whole parsed `MtlFile` on every cache hit.
pub(crate) type MtlCache = HashMap<String, Option<Arc<MtlFile>>>;

fn load_mtl_cached(
    p4k: &MappedP4k,
    cache: &mut MtlCache,
    material_path: &str,
) -> Option<Arc<MtlFile>> {
    let p4k_path = crate::pipeline::datacore_path_to_p4k(material_path);
    let cache_key = p4k_path.to_ascii_lowercase();
    if let Some(cached) = cache.get(&cache_key) {
        return cached.clone();
    }
    let loaded = crate::pipeline::try_load_mtl(p4k, &p4k_path).map(Arc::new);
    cache.insert(cache_key, loaded.clone());
    loaded
}

fn extract_material_entry(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    ddna_status_cache: &mut HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)>,
    roughness_cache: &mut RoughnessCache,
    material: &SubMaterial,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    mtl_cache: &mut MtlCache,
    source_material_path: &str,
    texture_container: TextureContainer,
) -> ExtractedMaterialEntry {
    let mut derive_ddna = |files: &mut OutputFiles, texture_cache: &mut HashMap<_, _>, material: &SubMaterial| {
        let mut derived = Vec::new();
        let mut statuses = Vec::new();
        for path in normal_gloss_ddna_source_paths(material) {
            let (roughness_texture, derivation_status) = export_ddna_roughness_asset_with_status(
                files,
                p4k,
                texture_cache,
                ddna_status_cache,
                roughness_cache,
                &path,
                texture_mip,
                existing_asset_paths,
                texture_container,
            );
            derived.extend(roughness_texture);
            statuses.push(derivation_status);
        }
        (derived, statuses)
    };
    let (derived_texture_exports, ddna_derivations) = derive_ddna(files, texture_cache, material);
    let cover_derivations = material.cover.as_deref().map(|cover| derive_ddna(files, texture_cache, cover).1);
    let ddna_smoothness_sources = exported_ddna_smoothness_sources(&ddna_derivations);

    let semantic_slots = material.semantic_texture_slots();
    let slot_exports = semantic_slots
        .iter()
        .map(|binding| {
            build_slot_export_value(
                files,
                p4k,
                png_cache,
                texture_cache,
                binding,
                material,
                source_material_path,
                texture_mip,
                existing_asset_paths,
                &ddna_smoothness_sources,
                texture_container,
            )
        })
        .collect::<Vec<_>>();

    let mut direct_texture_exports = Vec::new();
    if let Some(path) = material.diffuse_tex.as_deref() {
        if let Some(export_path) = export_texture_asset(
            files,
            p4k,
            png_cache,
            texture_cache,
            path,
            TextureFlavor::Generic,
            texture_mip,
            existing_asset_paths,
            texture_container,
        ) {
            direct_texture_exports.push(TextureExportRef {
                role: "diffuse".to_string(),
                source_path: normalize_source_path(p4k, path),
                export_path,
                export_kind: "source".to_string(),
                texture_identity: ddna_texture_identity(path).map(str::to_string),
                alpha_semantic: None,
                alpha_channel: None,
                derived_from_texture_identity: None,
                derived_from_semantic: None,
                derived_from_channel: None,
                value_channel: None,
                value_transform: None,
                packed_texture_format: None,
                packed_channel_semantics: None,
                constant_channel_values: None,
            });
        }
    }
    if let Some(path) = direct_normal_path(p4k, material) {
        if let Some(export_path) = export_texture_asset(
            files,
            p4k,
            png_cache,
            texture_cache,
            path,
            TextureFlavor::Normal,
            texture_mip,
            existing_asset_paths,
            texture_container,
        ) {
            let stores_alpha = !export_path.ends_with(".dds");
            direct_texture_exports.push(TextureExportRef {
                role: "normal_gloss".to_string(),
                source_path: normalize_source_path(p4k, path),
                export_path,
                export_kind: "source".to_string(),
                texture_identity: ddna_texture_identity(path).map(str::to_string),
                alpha_semantic: ddna_alpha_semantic_for_exported_source(
                    p4k,
                    path,
                    TextureSemanticRole::NormalGloss,
                    &ddna_smoothness_sources,
                )
                .filter(|_| stores_alpha)
                .map(str::to_string),
                alpha_channel: ddna_alpha_channel_for_exported_source(
                    p4k,
                    path,
                    TextureSemanticRole::NormalGloss,
                    &ddna_smoothness_sources,
                )
                .filter(|_| stores_alpha)
                .map(str::to_string),
                derived_from_texture_identity: None,
                derived_from_semantic: None,
                derived_from_channel: None,
                value_channel: None,
                value_transform: None,
                packed_texture_format: None,
                packed_channel_semantics: None,
                constant_channel_values: None,
            });
        }
    }

    let layer_exports = material
        .layers
        .iter()
        .map(|layer| {
            let layer_material_path = normalize_source_path(p4k, &layer.path);
            let layer_mtl = load_mtl_cached(p4k, mtl_cache, &layer.path);
            let layer_sub = layer_mtl
                .as_ref()
                .and_then(|mtl| crate::mtl::resolve_layer_submaterial(mtl, &layer.sub_material));
            let mut layer_ddna_derivations = Vec::new();
            let mut roughness_texture = None;
            if let Some(layer_sub) = layer_sub {
                for path in normal_gloss_ddna_source_paths(layer_sub) {
                    let (candidate, derivation_status) = export_ddna_roughness_asset_with_status(
                        files,
                        p4k,
                        texture_cache,
                        ddna_status_cache,
                        roughness_cache,
                        &path,
                        texture_mip,
                        existing_asset_paths,
                        texture_container,
                    );
                    if roughness_texture.is_none() {
                        roughness_texture = candidate;
                    }
                    layer_ddna_derivations.push(derivation_status);
                }
            }
            let layer_ddna_smoothness_sources =
                exported_ddna_smoothness_sources(&layer_ddna_derivations);
            let slot_exports = layer_sub
                .map(|sub| {
                    sub.semantic_texture_slots()
                        .iter()
                        .map(|binding| {
                            build_slot_export_value(
                                files,
                                p4k,
                                png_cache,
                                texture_cache,
                                binding,
                                sub,
                                &layer_material_path,
                                texture_mip,
                                existing_asset_paths,
                                &layer_ddna_smoothness_sources,
                                texture_container,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let diffuse_export_path = layer_sub
                .and_then(|sub| sub.diffuse_tex.as_deref())
                .and_then(|path| {
                    export_texture_asset(
                        files,
                        p4k,
                        png_cache,
                        texture_cache,
                        path,
                        TextureFlavor::Generic,
                        texture_mip,
                        existing_asset_paths,
                        texture_container,
                    )
                });
            let normal_path = layer_sub.and_then(|sub| direct_normal_path(p4k, sub));
            let normal_export_path = normal_path.and_then(|path| {
                export_texture_asset(
                    files,
                    p4k,
                    png_cache,
                    texture_cache,
                    path,
                    TextureFlavor::Normal,
                    texture_mip,
                    existing_asset_paths,
                    texture_container,
                )
            });
            let roughness_export_path = roughness_texture
                .as_ref()
                .map(|texture| texture.export_path.clone());

            LayerTextureExport {
                source_material_path: layer_material_path,
                diffuse_export_path,
                normal_export_path,
                roughness_export_path,
                roughness_texture,
                ddna_derivations: layer_ddna_derivations,
                slot_exports,
            }
        })
        .collect::<Vec<_>>();

    let cover_slot_exports = material.cover.as_deref().zip(cover_derivations).map(|(cover, derivations)| {
        let smoothness_sources = exported_ddna_smoothness_sources(&derivations);
        cover
            .semantic_texture_slots()
            .iter()
            .map(|binding| {
                build_slot_export_value(
                    files,
                    p4k,
                    png_cache,
                    texture_cache,
                    binding,
                    cover,
                    source_material_path,
                    texture_mip,
                    existing_asset_paths,
                    &smoothness_sources,
                    texture_container,
                )
            })
            .collect()
    });

    ExtractedMaterialEntry {
        slot_exports,
        direct_texture_exports,
        layer_exports,
        derived_texture_exports,
        ddna_derivations,
        cover_slot_exports,
    }
}

fn build_material_sidecar_value(
    materials: &MtlFile,
    source_material_path: &str,
    relative_path: &str,
    palettes_manifest_path: &str,
    extracted: &[ExtractedMaterialEntry],
    original_indices: &[u32],
) -> serde_json::Value {
    let source_stem = source_material_path
        .rsplit('/')
        .next()
        .unwrap_or(source_material_path)
        .strip_suffix(".mtl")
        .unwrap_or(source_material_path);
    let blender_material_names =
        preferred_blender_material_names(&materials.materials, source_stem);

    let mut value = serde_json::json!({
        "version": 2,
        "source_material_path": source_material_path,
        "normalized_export_relative_path": relative_path,
        "palette_contract": {
            "shared_manifest": palettes_manifest_path,
            "scene_instance_field": "palette_id",
        },
    });
    // Pre-built `Value`s are moved in rather than routed through the `json!`
    // leaf (`to_value(&expr)` — a deep rebuild). Map keys are content-sorted,
    // so insertion order does not affect the serialized bytes.
    let obj = value.as_object_mut().expect("sidecar json is an object");
    let mut authored_material_set = serde_json::Map::new();
    authored_material_set.insert(
        "attributes".into(),
        authored_attributes_json(&materials.material_set.attributes),
    );
    authored_material_set.insert(
        "public_params".into(),
        raw_public_params_json(&materials.material_set.public_params),
    );
    authored_material_set.insert(
        "child_blocks".into(),
        authored_blocks_json(&materials.material_set.child_blocks),
    );
    obj.insert(
        "authored_material_set".into(),
        serde_json::Value::Object(authored_material_set),
    );
    obj.insert(
        "paint_override".into(),
        materials
            .paint_override
            .as_ref()
            .map(paint_override_json)
            .unwrap_or(serde_json::Value::Null),
    );
    obj.insert(
        "submaterials".into(),
        serde_json::Value::Array(
            materials
                .materials
                .iter()
                .enumerate()
                .map(|(i, material)| {
                    let source_index = original_indices.get(i).copied().unwrap_or(i as u32);
                    build_submaterial_json(
                        material,
                        source_material_path,
                        source_stem,
                        &blender_material_names[i],
                        source_index as usize,
                        &extracted[i],
                    )
                })
                .collect(),
        ),
    );
    value
}

fn preferred_blender_material_names(materials: &[SubMaterial], source_stem: &str) -> Vec<String> {
    let mut name_counts: HashMap<&str, usize> = HashMap::new();
    for material in materials {
        *name_counts.entry(material.name.as_str()).or_default() += 1;
    }

    materials
        .iter()
        .enumerate()
        .map(|(index, material)| {
            if name_counts
                .get(material.name.as_str())
                .copied()
                .unwrap_or_default()
                > 1
            {
                format!("{source_stem}:{}_{}", material.name, index)
            } else {
                format!("{source_stem}:{}", material.name)
            }
        })
        .collect()
}

/// The submaterial record of an export for a survey that writes no image:
/// the texture slots of the material file stand for the exported images.
pub(crate) fn survey_submaterial_json(material: &SubMaterial, source_material_path: &str, index: usize) -> serde_json::Value {
    let slots = material
        .texture_slots
        .iter()
        .map(|s| serde_json::json!({"slot": s.slot, "is_virtual": s.is_virtual, "source_path": s.path, "export_path": s.path}))
        .collect();
    let extracted = ExtractedMaterialEntry {
        slot_exports: slots,
        direct_texture_exports: Vec::new(),
        layer_exports: Vec::new(),
        derived_texture_exports: Vec::new(),
        ddna_derivations: Vec::new(),
        cover_slot_exports: None,
    };
    build_submaterial_json(material, source_material_path, "", &material.name, index, &extracted)
}

/// The texture slots of a cover material ([`SubMaterial::cover`]) for a survey that writes no image,
/// with the role and the attached image that an export finds.
pub(crate) fn survey_cover_slots(cover: &SubMaterial) -> Vec<serde_json::Value> {
    let slots = cover.semantic_texture_slots();
    slots.iter().map(|s| serde_json::json!({
        "slot": s.slot, "is_virtual": s.is_virtual, "source_path": s.path, "export_path": s.path,
        "role": s.role.as_str(), "alpha_semantic": ddna_alpha_semantic(&s.path, s.role),
    })).collect()
}

fn build_submaterial_json(
    material: &SubMaterial,
    source_material_path: &str,
    source_stem: &str,
    blender_material_name: &str,
    index: usize,
    extracted: &ExtractedMaterialEntry,
) -> serde_json::Value {
    let semantic_slots = material.semantic_texture_slots();
    let decoded_flags = material.decoded_string_gen_mask();
    let (activation_state, activation_reason) =
        material_activation_state(material, &semantic_slots);
    let public_params = material
        .public_params
        .iter()
        .map(|param| (param.name.clone(), string_value_to_json(&param.value)))
        .collect::<serde_json::Map<_, _>>();
    let virtual_inputs = semantic_slots
        .iter()
        .filter(|binding| binding.is_virtual)
        .map(|binding| binding.path.clone())
        .collect::<Vec<_>>();
    let screen_effects = screen_effects_json(material, &semantic_slots);

    let mut value = serde_json::json!({
        "index": index,
        "submaterial_name": material.name,
        "blender_material_name": blender_material_name,
        "shader": material.shader,
        "shader_family": material.shader_family_name(),
        "authored_attributes": authored_attributes_json(&material.authored_attributes),
        "authored_public_params": raw_public_params_json(&material.public_params),
        "authored_child_blocks": authored_blocks_json(&material.authored_child_blocks),
        "activation_state": {
            "state": activation_state,
            "reason": activation_reason,
        },
        "decoded_feature_flags": {
            "tokens": decoded_flags.tokens,
            "has_decal": decoded_flags.has_decal,
            "has_parallax_occlusion_mapping": decoded_flags.has_parallax_occlusion_mapping,
            "has_stencil_map": decoded_flags.has_stencil_map,
            "has_iridescence": decoded_flags.has_iridescence,
            "has_vertex_colors": decoded_flags.has_vertex_colors,
        },
        "virtual_inputs": virtual_inputs,
        "layer_manifest": material.layers.iter().enumerate().map(|(layer_index, layer)| {
            let extracted_layer = extracted.layer_exports.get(layer_index);
            let palette_channel = palette_channel_json(layer.palette_tint, false);
            let layer_snapshot = layer.snapshot.as_ref().map(|snapshot| serde_json::json!({
                "shader": snapshot.shader,
                "diffuse": snapshot.diffuse,
                "specular": snapshot.specular,
                "shininess": snapshot.shininess,
                "wear_specular_color": snapshot.wear_specular_color,
                "wear_glossiness": snapshot.wear_glossiness,
                "surface_type": snapshot.surface_type,
                "metallic": snapshot.metallic,
            }));
            let resolved_material = layer.resolved_material.as_ref().map(|resolved| serde_json::json!({
                "name": resolved.name,
                "shader": resolved.shader,
                "shader_family": resolved.shader_family,
                "authored_attributes": authored_attributes_json(&resolved.authored_attributes),
                "authored_public_params": raw_public_params_json(&resolved.public_params),
                "authored_child_blocks": authored_blocks_json(&resolved.authored_child_blocks),
            }));
            serde_json::json!({
                "index": layer_index,
                "name": layer.name,
                "source_material_path": extracted_layer.map(|layer| layer.source_material_path.clone()).unwrap_or_else(|| layer.path.clone()),
                "submaterial_name": layer.sub_material,
                "resolved_material": resolved_material,
                "authored_attributes": authored_attributes_json(&layer.authored_attributes),
                "authored_child_blocks": authored_blocks_json(&layer.authored_child_blocks),
                "tint_color": layer.tint_color,
                "wear_tint": layer.wear_tint,
                "palette_channel": palette_channel,
                "gloss_mult": layer.gloss_mult,
                "wear_gloss": layer.wear_gloss,
                "uv_tiling": layer.uv_tiling,
                "height_bias": layer.height_bias,
                "height_scale": layer.height_scale,
                "layer_snapshot": layer_snapshot,
                "texture_slots": extracted_layer.map(|layer| layer.slot_exports.clone()).unwrap_or_default(),
                "diffuse_export_path": extracted_layer.and_then(|layer| layer.diffuse_export_path.clone()),
                "normal_export_path": extracted_layer.and_then(|layer| layer.normal_export_path.clone()),
                "roughness_export_path": extracted_layer.and_then(|layer| layer.roughness_export_path.clone()),
                "roughness_texture": extracted_layer
                    .and_then(|layer| layer.roughness_texture.as_ref())
                    .map(texture_ref_json),
                "ddna_derivations": extracted_layer
                    .map(|layer| {
                        layer
                            .ddna_derivations
                            .iter()
                            .map(texture_derivation_status_json)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            })
        }).collect::<Vec<_>>(),
        "palette_routing": {
            "material_channel": palette_channel_json(material.palette_tint, material.is_glass()),
            "layer_channels": material.layers.iter().enumerate().filter_map(|(layer_index, layer)| {
                let channel = palette_channel_json(layer.palette_tint, false)?;
                Some(serde_json::json!({
                    "index": layer_index,
                    "channel": channel,
                }))
            }).collect::<Vec<_>>(),
        },
        "material_set_identity": {
            "source_path": source_material_path,
            "source_stem": source_stem,
            "submaterial_index": index,
            "submaterial_name": material.name,
        },
        "variant_membership": {
            "palette_routed": material.palette_tint > 0 || material.is_glass(),
            "layer_palette_routed": material.layers.iter().any(|layer| layer.palette_tint > 0),
            "layered": !material.layers.is_empty(),
        },
    });
    // Pre-built `Value`s are MOVED into the object here instead of being routed
    // through the `json!` macro, whose expression leaf is `to_value(&expr)` — a
    // full serialize→deserialize deep rebuild of an already-built tree. Key
    // order is content-sorted (`Map` is a BTreeMap), so bytes are unchanged.
    let obj = value.as_object_mut().expect("submaterial json is an object");
    obj.insert(
        "authored_attributes".into(),
        authored_attributes_json(&material.authored_attributes),
    );
    obj.insert(
        "authored_public_params".into(),
        raw_public_params_json(&material.public_params),
    );
    obj.insert(
        "authored_child_blocks".into(),
        authored_blocks_json(&material.authored_child_blocks),
    );
    obj.insert(
        "texture_slots".into(),
        serde_json::Value::Array(extracted.slot_exports.clone()),
    );
    obj.insert("screen_effects".into(), screen_effects);
    obj.insert("public_params".into(), serde_json::Value::Object(public_params));
    obj.insert(
        "direct_textures".into(),
        serde_json::Value::Array(
            extracted.direct_texture_exports.iter().map(texture_ref_json).collect(),
        ),
    );
    obj.insert(
        "derived_textures".into(),
        serde_json::Value::Array(
            extracted.derived_texture_exports.iter().map(texture_ref_json).collect(),
        ),
    );
    obj.insert(
        "ddna_derivations".into(),
        serde_json::Value::Array(
            extracted
                .ddna_derivations
                .iter()
                .map(texture_derivation_status_json)
                .collect(),
        ),
    );
    if let Some(slots) = &extracted.cover_slot_exports {
        value[crate::shader_graph::textures::COVER_SLOTS] = slots.clone().into();
    }
    value["emissive"] = crate::material_semantics::emissive(material);
    value["alpha_config"] = crate::material_semantics::alpha_config(material);
    value["decal"] = crate::material_semantics::decal(material).unwrap_or(serde_json::Value::Null);
    value
}

fn build_slot_export_value(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    binding: &SemanticTextureBinding,
    material: &SubMaterial,
    source_material_path: &str,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    ddna_smoothness_sources: &HashSet<String>,
    texture_container: TextureContainer,
) -> serde_json::Value {
    let source_path = slot_source_path(Some(p4k), binding);
    let export_flavor = slot_texture_flavor(binding.role);
    let generated_ui = generated_ui_texture_for_binding(
        files,
        p4k,
        png_cache,
        texture_cache,
        material,
        binding,
        source_material_path,
        texture_mip,
        existing_asset_paths,
    );
    let export_path = if let Some(generated) = generated_ui.as_ref() {
        Some(generated.export_path.clone())
    } else if binding.is_virtual {
        None
    } else {
        export_texture_asset(
            files,
            p4k,
            png_cache,
            texture_cache,
            &binding.path,
            export_flavor,
            slot_texture_mip(binding.role, texture_mip),
            existing_asset_paths,
            texture_container,
        )
    };

    let mut value = serde_json::Map::from_iter([
        ("slot".to_string(), serde_json::json!(binding.slot)),
        ("role".to_string(), serde_json::json!(binding.role.as_str())),
        (
            "is_virtual".to_string(),
            serde_json::json!(binding.is_virtual),
        ),
        ("source_path".to_string(), serde_json::json!(source_path)),
        ("export_path".to_string(), serde_json::json!(export_path)),
        (
            "export_kind".to_string(),
            serde_json::json!(
                generated_ui
                    .as_ref()
                    .map(|generated| generated.export_kind.as_str())
                    .unwrap_or_else(|| texture_export_kind(export_flavor))
            ),
        ),
        (
            "authored_attributes".to_string(),
            authored_attributes_json(&binding.authored_attributes),
        ),
        (
            "authored_child_blocks".to_string(),
            authored_blocks_json(&binding.authored_child_blocks),
        ),
    ]);
    if let Some(texture_identity) = ddna_texture_identity(&binding.path) {
        value.insert(
            "texture_identity".to_string(),
            serde_json::json!(texture_identity),
        );
    }
    if let Some(alpha_semantic) = ddna_alpha_semantic_for_exported_source(
        p4k,
        &binding.path,
        binding.role,
        ddna_smoothness_sources,
    ).filter(|_| export_path.as_deref().is_none_or(|path| !path.ends_with(".dds"))) {
        value.insert(
            "alpha_semantic".to_string(),
            serde_json::json!(alpha_semantic),
        );
    }
    if let Some(alpha_channel) = ddna_alpha_channel_for_exported_source(
        p4k,
        &binding.path,
        binding.role,
        ddna_smoothness_sources,
    ).filter(|_| export_path.as_deref().is_none_or(|path| !path.ends_with(".dds"))) {
        value.insert(
            "alpha_channel".to_string(),
            serde_json::json!(alpha_channel),
        );
    }
    if let Some(texture_transform) = texture_transform_json(&binding.authored_child_blocks) {
        value.insert("texture_transform".to_string(), texture_transform);
    }
    if let Some(generated) = generated_ui {
        value.insert(
            "generated_ui".to_string(),
            serde_json::json!({
                "identity": generated.identity_components,
                "frame_selection": "default_on",
                "source_path": generated.source_path,
                "provenance": generated.provenance,
            }),
        );
    }
    serde_json::Value::Object(value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GeneratedUiTexture {
    export_path: String,
    export_kind: String,
    source_path: String,
    provenance: String,
    identity_components: Vec<String>,
}

fn generated_ui_texture_for_binding(
    _files: &mut OutputFiles,
    _p4k: &MappedP4k,
    _png_cache: &mut PngCache,
    _texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    material: &SubMaterial,
    binding: &SemanticTextureBinding,
    _source_material_path: &str,
    _texture_mip: u32,
    _existing_asset_paths: Option<&ExistingAssetPaths>,
) -> Option<GeneratedUiTexture> {
    if !binding.is_virtual || binding.role != TextureSemanticRole::RenderToTexture {
        return None;
    }
    if !matches!(
        material.shader_family(),
        ShaderFamily::DisplayScreen | ShaderFamily::UiPlane
    ) {
        return None;
    }
    // Canvas-based rendering is handled by the UiBinding path (generated_ui_binding_record).
    // The material RTT texture slot has no static image for this export phase.
    None
}

fn generated_ui_binding_record(
    binding: &UiBinding,
    p4k: &MappedP4k,
    texture_mip: u32,
    root_entity_name: &str,
    root_geometry_path: &str,
    scene_manifest_path: &str,
    root_manufacturer_id: Option<&str>,
    export_data: &crate::ui_pipeline::UiExportData<'_>,
    defaults_registry: &starbreaker_ui::DefaultValueRegistry,
    ship_data: &crate::ui_pipeline::UiShipData,
    render_cache: &UiRenderCache,
) -> (UiBinding, Option<(String, Vec<u8>)>) {
    let draw = match render_cache.renders.get(&ui_render_key(binding)) {
        Some(draw) => draw.clone(),
        None => crate::ui_pipeline::draw_ui_binding_png(
            binding,
            p4k,
            texture_mip,
            root_manufacturer_id,
            export_data,
            ship_data,
            Some(defaults_registry),
            Some(root_entity_name),
            true,
        ),
    };
    finish_ui_binding_record(
        binding,
        root_entity_name,
        root_geometry_path,
        scene_manifest_path,
        root_manufacturer_id,
        &render_cache.brand_split_names,
        draw,
    )
}

fn finish_ui_binding_record(
    binding: &UiBinding,
    root_entity_name: &str,
    root_geometry_path: &str,
    scene_manifest_path: &str,
    root_manufacturer_id: Option<&str>,
    brand_split_names: &HashSet<String>,
    draw: UiRenderOutcome,
) -> (UiBinding, Option<(String, Vec<u8>)>) {
    draw.log_for_binding(binding);
    let mut binding = binding.clone();
    match draw.result {
        Ok(png_bytes) => {
            let export_path = generated_ui_binding_path(
                root_entity_name,
                root_geometry_path,
                root_manufacturer_id,
                &binding,
                brand_split_names,
            );
            let file_record = Some((export_path.clone(), png_bytes));
            binding.generated_image_path = Some(export_path);
            binding.generated_context_manifest_path = Some(scene_manifest_path.to_string());
            let selected_style_source = root_manufacturer_id
                .map(|id| format!("manufacturer:{id}"))
                .unwrap_or_else(|| "manufacturer:drak".to_string());
            let selected_swf_source = binding
                .runtime_image_source
                .clone()
                .or_else(|| binding.canvas_widget_canvas_path.clone())
                .or_else(|| binding.canvas_record_path.clone())
                .unwrap_or_else(|| "unknown".to_string());
            binding.generated_resolved_source_path = Some(selected_swf_source.clone());
            binding.generated_backend = Some("starbreaker-ui".to_string());
            let mut fallback_counters = serde_json::Map::new();
            fallback_counters.insert(
                "canvas".to_string(),
                serde_json::json!(if binding.content_canvas_guid.is_none() { 1u32 } else { 0u32 }),
            );
            fallback_counters.insert(
                "style".to_string(),
                serde_json::json!(if binding.canvas_widget_canvas_path.is_none() { 1u32 } else { 0u32 }),
            );
            fallback_counters.insert(
                "swf".to_string(),
                serde_json::json!(if binding.runtime_image_source.is_none() { 1u32 } else { 0u32 }),
            );
            let unresolved_references = [
                binding
                    .canvas_guid
                    .is_none()
                    .then_some("canvas_guid".to_string()),
                binding
                    .content_canvas_guid
                    .is_none()
                    .then_some("content_canvas_guid".to_string()),
                binding
                    .runtime_image_source
                    .is_none()
                    .then_some("runtime_image_source".to_string()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            let mut confidence: i16 = 100;
            if binding.content_canvas_guid.is_none() {
                confidence -= 20;
            }
            if binding.runtime_image_source.is_none() {
                confidence -= 20;
            }
            if binding.canvas_record_name.is_none() {
                confidence -= 10;
            }
            if binding.helper_name.is_none() {
                confidence -= 10;
            }
            if unresolved_references.len() > 2 {
                confidence -= 10;
            }
            let confidence = confidence.clamp(0, 100) as u8;
            binding.generated_confidence = Some(confidence);
            binding.generated_provenance = Some(
                serde_json::to_string(&serde_json::json!({
                    "resolved_canvas_ids": [
                        binding.canvas_guid.clone(),
                        binding.content_canvas_guid.clone(),
                    ],
                    "resolved_canvas_names": [
                        binding.canvas_record_name.clone(),
                        binding.content_canvas_record_name.clone(),
                        binding.helper_name.clone(),
                    ],
                    "selected_style_source": selected_style_source,
                    "selected_swf_source": selected_swf_source,
                    "render_backend": "starbreaker-ui",
                    "fallback_counters": fallback_counters,
                    "unresolved_references": unresolved_references,
                    "confidence": confidence,
                }))
                .unwrap_or_else(|_| "{}".to_string()),
            );
            (binding, file_record)
        }
        Err(e) => {
            log::warn!(
                "ui render failed for helper {:?} (kind {}): {}",
                binding.helper_name, binding.binding_kind, e
            );
            (binding, None)
        }
    }
}

fn generate_ui_binding_records_detached(
    bindings: &[UiBinding],
    p4k: &MappedP4k,
    texture_mip: u32,
    root_entity_name: &str,
    root_geometry_path: &str,
    scene_manifest_path: &str,
    root_manufacturer_id: Option<&str>,
    export_data: Option<&crate::ui_pipeline::UiExportData<'_>>,
    defaults_registry: Option<&starbreaker_ui::DefaultValueRegistry>,
    ship_data: &crate::ui_pipeline::UiShipData,
    render_cache: &UiRenderCache,
) -> (Vec<UiBinding>, Vec<(String, Vec<u8>)>) {
    // Most interior placements carry no UI bindings; skip all binding work for
    // them entirely.
    if bindings.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Localization (multi-MB `global.ini`) is parsed once per export and the
    // default registry derived from it once too; both are shared by reference
    // across every binding render here.  The caller builds them whenever any
    // binding exists, so they are always `Some` here.
    let export_data = export_data
        .expect("UiExportData must be loaded by the caller when UI bindings are present");
    let defaults_registry = defaults_registry
        .expect("default registry must be built by the caller when UI bindings are present");
    let mut generated = bindings
        .par_iter()
        .enumerate()
        .map(|(idx, binding)| {
            let (binding, file_record) = generated_ui_binding_record(
                binding,
                p4k,
                texture_mip,
                root_entity_name,
                root_geometry_path,
                scene_manifest_path,
                root_manufacturer_id,
                export_data,
                defaults_registry,
                ship_data,
                render_cache,
            );
            (idx, binding, file_record)
        })
        .collect::<Vec<_>>();

    generated.sort_by_key(|(idx, _, _)| *idx);

    let mut ui_bindings = Vec::with_capacity(generated.len());
    let mut file_records = Vec::new();
    for (_, binding, file_record) in generated {
        if let Some(file_record) = file_record {
            file_records.push(file_record);
        }
        ui_bindings.push(binding);
    }
    (ui_bindings, file_records)
}

fn generated_ui_binding_path(
    root_entity_name: &str,
    root_geometry_path: &str,
    root_manufacturer_id: Option<&str>,
    binding: &UiBinding,
    brand_split_names: &HashSet<String>,
) -> String {
    let ui_type = generated_ui_type_segment(root_geometry_path);
    let manufacturer = root_manufacturer_id
        .map(sanitize_identifier)
        .unwrap_or_else(|| "unknown".to_string());
    let ship_name = generated_ui_ship_name(root_entity_name, root_manufacturer_id);
    let mut asset_name = generated_ui_asset_name(binding);
    // The brand style is part of the render key (WOR-2228), so one canvas can
    // render once per brand. Suffix the brand only where the export has more
    // than one brand for this name, so the other paths stay the same (WOR-2366).
    if brand_split_names.contains(&asset_name) {
        if let Some(brand) = binding.owner_brand_style.as_deref().map(sanitize_identifier) {
            asset_name = format!("{asset_name}_{brand}");
        }
    }
    format!(
        "Data/UI/Generated/{ui_type}/{manufacturer}/{ship_name}/{asset_name}.png"
    )
}

fn generated_ui_type_segment(root_geometry_path: &str) -> &'static str {
    let lowered = root_geometry_path.replace('\\', "/").to_ascii_lowercase();
    if lowered.contains("/vehicles/") {
        "vehicle"
    } else {
        "ship"
    }
}

fn generated_ui_ship_name(root_entity_name: &str, root_manufacturer_id: Option<&str>) -> String {
    let base = clean_export_label(export_entity_basename(root_entity_name));
    let Some(manufacturer_id) = root_manufacturer_id else {
        return base;
    };
    let mut parts = base.split_whitespace();
    let Some(first) = parts.next() else {
        return base;
    };
    if !first.eq_ignore_ascii_case(manufacturer_id) {
        return base;
    }
    let remainder = parts.collect::<Vec<_>>().join(" ");
    if remainder.is_empty() {
        base
    } else {
        remainder
    }
}

fn generated_ui_asset_name(binding: &UiBinding) -> String {
    let candidates = [
        binding.content_canvas_record_name.as_deref(),
        binding.canvas_record_name.as_deref(),
        binding.helper_name.as_deref(),
        binding.default_view.as_deref(),
        binding.canvas_widget_url_postfix.as_deref(),
        Some(binding.source_entity_name.as_str()),
        Some(binding.binding_kind.as_str()),
    ];
    for candidate in candidates.into_iter().flatten() {
        let cleaned = sanitize_identifier(candidate);
        if !cleaned.is_empty() {
            // An MFD whose dashboard disables the body background renders the
            // same content canvas without it (WOR-2158); keep it apart from a
            // screen that shows the background.
            let cleaned = if binding.mfd_background_enabled == Some(false) {
                format!("{cleaned}_no_background")
            } else {
                cleaned
            };
            // A holographic MFD keeps the content view's grounding fill that a
            // physical MFD screen hides (WOR-2169).
            let cleaned = if binding.mfd_holographic == Some(true) {
                format!("{cleaned}_holographic")
            } else {
                cleaned
            };
            // Transit screens render per FLOOR (the loc key is part of the
            // render identity) — suffix the floor so per-floor PNGs don't
            // collide on the shared canvas name.
            if let Some(loc_key) = binding.transit_location_loc_key.as_deref() {
                let floor = sanitize_identifier(loc_key.trim_start_matches('@'));
                if !floor.is_empty() {
                    return format!("{cleaned}_{floor}");
                }
            }
            return cleaned;
        }
    }
    "generated_ui".to_string()
}

#[cfg(test)]
mod interior_animation_naming_tests {
    use super::{humanize_animation_label, interior_clip_key};

    #[test]
    fn interior_clip_key_and_label() {
        assert_eq!(
            interior_clip_key("ht_hangar_door_top_xl_a", "door_open"),
            "ht_hangar_door_top_xl_a__door_open"
        );
        // different entities never collide → their same-named clips don't merge
        assert_ne!(
            interior_clip_key("ht_hangar_door_top_xl_a", "door_open"),
            interior_clip_key("elev_ht_cargo_pad_xl", "door_open")
        );
        // same entity-type + action → identical key → instances still merge
        assert_eq!(
            interior_clip_key("elevator_door_double_a", "door_open"),
            interior_clip_key("elevator_door_double_a", "door_open")
        );
        assert_eq!(
            humanize_animation_label("ht_hangar_door_top_xl_a", "door_open"),
            "Ht Hangar Door Top Xl A — Door Open"
        );
    }
}

#[cfg(test)]
mod manufacturer_id_tests {
    use super::{
        generated_ui_asset_name, generated_ui_binding_path, generated_ui_ship_name,
        generated_ui_type_segment,
    };
    use crate::types::UiBinding;

    /// An MFD with the dashboard's body background disabled renders apart from
    /// one with it (another render key and PNG name); enabled or unknown keep
    /// the plain name (WOR-2158).
    #[test]
    fn mfd_without_background_renders_apart() {
        let shown = UiBinding {
            binding_kind: "mfd".into(),
            content_canvas_record_name: Some("BuildingBlocks_Canvas.MC_S_Power_Master".into()),
            mfd_background_enabled: Some(true),
            ..Default::default()
        };
        let hidden = UiBinding { mfd_background_enabled: Some(false), ..shown.clone() };
        let unknown = UiBinding { mfd_background_enabled: None, ..shown.clone() };
        assert_eq!(generated_ui_asset_name(&shown), "buildingblocks_canvas_mc_s_power_master");
        assert_eq!(generated_ui_asset_name(&unknown), "buildingblocks_canvas_mc_s_power_master");
        assert_eq!(
            generated_ui_asset_name(&hidden),
            "buildingblocks_canvas_mc_s_power_master_no_background"
        );
        assert_ne!(super::ui_render_key(&shown), super::ui_render_key(&hidden));
    }

    /// A holographic MFD keeps the grounding fill a physical one hides, so it
    /// renders apart (another render key and PNG name); physical or unknown
    /// keep the plain name (WOR-2169).
    #[test]
    fn holographic_mfd_renders_apart() {
        let physical = UiBinding {
            binding_kind: "mfd".into(),
            content_canvas_record_name: Some("BuildingBlocks_Canvas.MC_S_Power_Master".into()),
            mfd_background_enabled: Some(false),
            mfd_holographic: Some(false),
            ..Default::default()
        };
        let holo = UiBinding { mfd_holographic: Some(true), ..physical.clone() };
        let unknown = UiBinding { mfd_holographic: None, ..physical.clone() };
        let base = "buildingblocks_canvas_mc_s_power_master_no_background";
        assert_eq!(generated_ui_asset_name(&physical), base);
        assert_eq!(generated_ui_asset_name(&unknown), base);
        assert_eq!(generated_ui_asset_name(&holo), format!("{base}_holographic"));
        assert_ne!(super::ui_render_key(&physical), super::ui_render_key(&holo));
    }

    #[test]
    fn ui_generated_path_is_structured() {
        let binding = UiBinding {
            binding_kind: "physical".into(),
            source_entity_name: "DRAK_Clipper_Screen".into(),
            helper_name: Some("mesh_end_screen_plane".into()),
            default_view: None,
            default_state_is_off: false,
            default_state_name: None,
            default_light_color: None,
            default_light_intensity_milli: None,
            canvas_guid: None,
            canvas_record_name: None,
            canvas_record_path: None,
            canvas_widget_canvas_path: None,
            canvas_widget_url_postfix: None,
            canvas_widget_url_optional: None,
            canvas_variable_binding: None,
            content_canvas_guid: None,
            content_canvas_record_name: None,
            screen_name_loc_key: None,
            transit_location_loc_key: None,
            mfd_background_enabled: None,
            mfd_holographic: None,
            dashboard_view_index: None,
            dashboard_screen_slot: None,
            owner_source_file: None,
            owner_visibility_tags: Vec::new(),
            runtime_image_source: None,
            generated_image_path: None,
            generated_context_manifest_path: None,
            generated_resolved_source_path: None,
            generated_backend: None,
            generated_provenance: None,
            generated_confidence: None,
            ui_screen_aspect_w_over_h: None,
            ui_screen_corners: None,
            ui_map_frame_type: None,
            ui_rtt_stage: None,
            owner_brand_style: None,
            holo_volume: None,
        };

        assert_eq!(generated_ui_type_segment("Objects/Spaceships/Ships/DRAK/Clipper/exterior/test.cga"), "ship");
        assert_eq!(generated_ui_ship_name("DRAK_Clipper", Some("drak")), "Clipper");
        assert_eq!(generated_ui_asset_name(&binding), "mesh_end_screen_plane");
        assert_eq!(
            generated_ui_binding_path(
                "DRAK_Clipper",
                "Objects/Spaceships/Ships/DRAK/Clipper/exterior/test.cga",
                Some("drak"),
                &binding,
                &Default::default(),
            ),
            "Data/UI/Generated/ship/drak/Clipper/mesh_end_screen_plane.png"
        );
    }

    /// Two bindings of one canvas that differ only by brand style render apart
    /// (WOR-2228), so they must not write one PNG; a name with one brand keeps
    /// its plain path (WOR-2366).
    #[test]
    fn brand_styles_of_one_canvas_get_distinct_paths() {
        let path = |b: &UiBinding, split| {
            generated_ui_binding_path("DRAK_Clipper", "Ships/DRAK/x.cga", Some("drak"), b, split)
        };
        let drake = UiBinding {
            binding_kind: "mfd".into(),
            content_canvas_record_name: Some("BuildingBlocks_Canvas.MC_S_Power_Master".into()),
            owner_brand_style: Some("BuildingBlocksStyle.S_DRAK".into()),
            ..Default::default()
        };
        let other = UiBinding { owner_brand_style: Some("BuildingBlocksStyle.S_BEHR".into()), ..drake.clone() };
        let none = UiBinding { owner_brand_style: None, ..drake.clone() };
        assert_ne!(super::ui_render_key(&drake), super::ui_render_key(&other));

        let single = super::ui_brand_split_names(&[&drake, &drake.clone()]);
        assert!(single.is_empty());
        let base = "Data/UI/Generated/ship/drak/Clipper/buildingblocks_canvas_mc_s_power_master";
        assert_eq!(path(&drake, &single), format!("{base}.png"));

        let split = super::ui_brand_split_names(&[&drake, &other, &none]);
        let paths = [path(&drake, &split), path(&other, &split), path(&none, &split)];
        assert_eq!(paths[0], format!("{base}_buildingblocksstyle_s_drak.png"));
        assert_eq!(paths[1], format!("{base}_buildingblocksstyle_s_behr.png"));
        assert_eq!(paths[2], format!("{base}.png"));
    }
}


fn slot_source_path(p4k: Option<&MappedP4k>, binding: &SemanticTextureBinding) -> String {
    if binding.is_virtual {
        binding.path.clone()
    } else {
        p4k.map(|archive| normalize_source_path(archive, &binding.path))
            .unwrap_or_else(|| normalize_requested_source_path(&binding.path))
    }
}

fn export_texture_asset(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    source_path: &str,
    flavor: TextureFlavor,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    texture_container: TextureContainer,
) -> Option<String> {
    let normalized_source = normalize_source_path(p4k, source_path);
    let cache_key = texture_cache_key(&normalized_source, flavor, texture_mip, texture_container);
    if let Some(existing) = texture_cache.get(&cache_key) {
        return Some(existing.clone());
    }

    if texture_container == TextureContainer::Dds {
        if let Some(bytes) = load_texture_dds(p4k, source_path, flavor, texture_mip) {
            let path =
                texture_relative_path(p4k, source_path, flavor, texture_mip, TextureContainer::Dds);
            let stored = existing_asset(existing_asset_paths, &path)
                .unwrap_or_else(|| insert_binary_file(files, path, bytes));
            texture_cache.insert(cache_key, stored.clone());
            return Some(stored);
        }
    }

    let requested_path =
        texture_relative_path(p4k, source_path, flavor, texture_mip, TextureContainer::Png);
    let on_disk = existing_asset(existing_asset_paths, &requested_path);
    if let Some(existing) = &on_disk
        && existing_image_fits(files, p4k, source_path, flavor, existing)
    {
        texture_cache.insert(cache_key, existing.clone());
        return Some(existing.clone());
    }

    let bytes = match flavor {
        TextureFlavor::Generic => crate::pipeline::take_cached_load_keyed(
            p4k,
            source_path,
            texture_mip,
            "",
            png_cache,
            crate::pipeline::load_diffuse_texture,
        ),
        TextureFlavor::Normal => crate::pipeline::take_cached_load_keyed(
            p4k,
            source_path,
            texture_mip,
            "@n",
            png_cache,
            crate::pipeline::load_normal_texture,
        ),
        TextureFlavor::Roughness => crate::pipeline::take_cached_load_keyed(
            p4k,
            source_path,
            texture_mip,
            "@r",
            png_cache,
            crate::pipeline::load_roughness_texture,
        ),
    }?;

    let stored_path = match on_disk {
        // The other image of this source has the name, and another package can
        // bind it: this one gets the name that a full export gives the second.
        Some(other) => {
            let path = hashed_variant_path(&other, &bytes);
            existing_asset(existing_asset_paths, &path).unwrap_or_else(|| insert_binary_file(files, path, bytes))
        }
        None => insert_binary_file(files, requested_path, bytes),
    };
    texture_cache.insert(cache_key, stored_path.clone());
    Some(stored_path)
}

/// Whether the file `existing` of an earlier export is the image that a slot of
/// `flavor` gets from `source_path`. A plain slot and a normal slot share a file
/// name, and their images differ when the source is a normal map: only the
/// plain one has a color tag. A file that cannot be read does not fit. An export
/// with no loader for its existing files matches them by name only.
fn existing_image_fits(
    files: &OutputFiles,
    p4k: &MappedP4k,
    source_path: &str,
    flavor: TextureFlavor,
    existing: &str,
) -> bool {
    let Some(load) = files.existing_asset_loader else { return true };
    if flavor == TextureFlavor::Roughness || !crate::pipeline::is_normal_map(p4k, source_path) {
        return true;
    }
    load(existing).is_some_and(|png| {
        crate::pipeline::has_png_color_encoding(&png) == (flavor == TextureFlavor::Generic)
    })
}

fn load_texture_dds(
    p4k: &MappedP4k,
    source: &str,
    flavor: TextureFlavor,
    mip: u32,
) -> Option<Vec<u8>> {
    crate::pipeline::load_package_texture_dds(
        p4k,
        source,
        mip,
        flavor == TextureFlavor::Normal,
        flavor == TextureFlavor::Roughness,
    )
}

/// The mip is part of the key: one source can be a stencil at full size and
/// another role at the export's mip ([`slot_texture_mip`]).
fn texture_cache_key(
    normalized_source: &str,
    flavor: TextureFlavor,
    mip: u32,
    container: TextureContainer,
) -> (String, TextureFlavor, TextureContainer) {
    let source = crate::pipeline::png_cache_key(&normalized_source.to_ascii_lowercase(), mip, "");
    (source, flavor, container)
}

/// Decode one P4k texture to its package PNG: `(relative path, bytes)`, at
/// the path and with the encoding a generic material slot would get. For
/// exporters that add textures outside a material sidecar.
pub(crate) fn texture_png(
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    source_path: &str,
    texture_mip: u32,
) -> Option<(String, Vec<u8>)> {
    let bytes = crate::pipeline::cached_load(
        p4k,
        source_path,
        texture_mip,
        png_cache,
        crate::pipeline::load_diffuse_texture,
    )?;
    Some((
        texture_relative_path(
            p4k,
            source_path,
            TextureFlavor::Generic,
            texture_mip,
            TextureContainer::Png,
        ),
        bytes,
    ))
}

fn register_palette(
    records: &mut BTreeMap<String, PaletteRecord>,
    palette: &TintPalette,
) -> String {
    let id = palette_id(palette);
    register_palette_with_id(records, id.clone(), palette);
    id
}

fn register_palette_with_id(
    records: &mut BTreeMap<String, PaletteRecord>,
    id: String,
    palette: &TintPalette,
) {
    records.entry(id.clone()).or_insert_with(|| PaletteRecord {
        id,
        palette: palette.clone(),
        decal_texture_export_path: None,
        role: None,
    });
}

fn register_paint_variant_palette(
    records: &mut BTreeMap<String, PaletteRecord>,
    variant: &crate::mtl::PaintVariant,
) -> Option<String> {
    let palette_id = variant.palette_id.as_ref()?;
    let palette = variant.palette.as_ref()?;
    register_palette_with_id(records, palette_id.clone(), palette);
    Some(palette_id.clone())
}

/// Recover the source for interior assets reused directly from a prior
/// package, which bypass the material sidecar writer and may use an older mip.
fn reused_material_sidecar_source(sidecar: &str) -> Option<String> {
    let (directory, filename) = sidecar.rsplit_once('/')?;
    let stem = filename.strip_suffix(".json")?;
    let filename = if let Some(filename) = stem.strip_suffix(".materials") {
        filename
    } else {
        let (filename, hash) = stem.rsplit_once(".materials-")?;
        if hash.is_empty() || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        filename
    };
    let (base, compound_tail) = filename.split_once('.').unwrap_or((filename, ""));
    let (base, mip) = base.rsplit_once("_TEX")?;
    if mip.is_empty() || !mip.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if compound_tail.is_empty() {
        Some(format!("{directory}/{base}.mtl"))
    } else {
        Some(format!("{directory}/{base}.{compound_tail}.mtl"))
    }
}

/// Sidecars whose authored `DefaultPalette` a placement can draw with.
///
/// An attached part without a palette uses its material's default, whatever the
/// root wears; a part that wears the root's paint (`pipeline::root_paint`)
/// already carries the root's ID. An interior placement takes the root palette before its material's default.
fn material_default_sidecars<'a>(
    root_palette_id: Option<&str>,
    children: &'a [SceneInstanceRecord],
    interiors: &'a [InteriorContainerRecord],
) -> Vec<&'a str> {
    let parts = children.iter()
        .filter(|part| part.palette_id.is_none())
        .filter_map(|part| part.material_sidecar.as_deref());
    let placements = interiors.iter()
        .filter(|container| root_palette_id.is_none() && container.palette_id.is_none())
        .flat_map(|container| &container.placements)
        .filter(|placement| placement.palette_id.is_none())
        .filter_map(|placement| placement.material_sidecar.as_deref());
    parts.chain(placements).collect()
}

/// The same for the `parts` without a palette in a paint: each has its index in `children`
/// and the file that the paint brings. Without one the part keeps its file of the scene.
fn paint_default_sidecars<'a>(
    parts: &'a BTreeSet<(usize, Option<String>)>,
    children: &'a [SceneInstanceRecord],
) -> impl Iterator<Item = &'a str> {
    parts.iter().filter_map(|(child, brought)| brought.as_deref().or(children[*child].material_sidecar.as_deref()))
}

/// Resolve defaults only for sidecars referenced by eligible placements.
fn register_material_default_palettes<'a>(
    records: &mut BTreeMap<String, PaletteRecord>,
    sidecar_sources: &HashMap<String, String>,
    sidecars: impl Iterator<Item = &'a str>,
    mut load_material: impl FnMut(&str) -> Option<Arc<MtlFile>>,
    resolve_palette: impl Fn(&str) -> Option<TintPalette>,
) {
    let mut attempted = BTreeSet::new();
    for sidecar in sidecars.collect::<BTreeSet<_>>() {
        let source = sidecar_sources
            .get(sidecar)
            .cloned()
            .or_else(|| reused_material_sidecar_source(sidecar));
        let Some(source) = source else {
            continue;
        };
        let Some(materials) = load_material(&source) else {
            continue;
        };
        let Some(path) = materials.material_set.default_palette_path() else {
            continue;
        };
        // Match the sidecar request ID used by both the blend writer and Blender.
        // Keep child and swizzle suffixes intact.
        let id = format!("palette/{}", crate::mtl::default_palette_name(path));
        if records.contains_key(&id) || !attempted.insert(id.clone()) {
            continue;
        }
        let Some(palette) = resolve_palette(path) else {
            log::warn!("cannot resolve DefaultPalette {path:?} in {source}");
            continue;
        };
        records.insert(id.clone(), PaletteRecord {
            id,
            palette,
            decal_texture_export_path: None,
            role: Some(MATERIAL_DEFAULT_ROLE),
        });
    }
}

/// Add the game's "no palette" record, or give its role to the record when a
/// part or a material already brought it: an ID is in the manifest once.
fn register_no_palette_default(
    records: &mut BTreeMap<String, PaletteRecord>,
    resolve_palette: impl Fn(&str) -> Option<TintPalette>,
) {
    let Some(palette) = resolve_palette(NO_PALETTE_RECORD) else {
        log::warn!("the game data has no TintPaletteTree record {NO_PALETTE_RECORD:?}");
        return;
    };
    let id = register_palette(records, &palette);
    if let Some(record) = records.get_mut(&id) {
        record.role = Some(NO_PALETTE_ROLE);
    }
}

fn finalize_palette_records(
    records: &mut BTreeMap<String, PaletteRecord>,
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    texture_container: TextureContainer,
) {
    for record in records.values_mut() {
        let Some(source_path) = record.palette.decal_texture.as_deref() else {
            continue;
        };
        record.decal_texture_export_path = palette_decal::export(
            files,
            p4k,
            png_cache,
            texture_cache,
            source_path,
            texture_mip,
            existing_asset_paths,
            texture_container,
        );
    }
}

fn register_livery_usage(
    usages: &mut BTreeMap<String, LiveryUsage>,
    palette_id: Option<&str>,
    palette: Option<&TintPalette>,
    entity_name: &str,
    material_sidecar: Option<&str>,
) {
    let Some(palette_id) = palette_id else {
        return;
    };
    let entry = usages
        .entry(palette_id.to_string())
        .or_insert_with(|| LiveryUsage {
            palette_id: palette_id.to_string(),
            palette_source_name: palette.and_then(|palette| palette.source_name.clone()),
            entity_names: BTreeSet::new(),
            material_sidecars: BTreeSet::new(),
        });
    entry.entity_names.insert(entity_name.to_string());
    if let Some(material_sidecar) = material_sidecar {
        entry.material_sidecars.insert(material_sidecar.to_string());
    }
}

pub(crate) fn material_source_path(
    p4k: &MappedP4k,
    materials: &MtlFile,
    material_path: &str,
    geometry_path: &str,
) -> String {
    normalize_source_path(
        p4k,
        &material_source_request(materials, material_path, geometry_path),
    )
}

fn projected_material_sidecar_path(
    p4k: &MappedP4k,
    materials: &MtlFile,
    material_path: &str,
    geometry_path: &str,
    fallback_name: &str,
    texture_mip: u32,
    mtl_cache: &mut MtlCache,
) -> String {
    let source_material_path = canonical_material_source_path(
        p4k,
        materials,
        material_path,
        geometry_path,
        mtl_cache,
    );
    cover::sidecar_path(material_sidecar_relative_path(p4k, &source_material_path, fallback_name, texture_mip), materials)
}

fn canonical_material_source_path(
    p4k: &MappedP4k,
    materials: &MtlFile,
    material_path: &str,
    geometry_path: &str,
    _mtl_cache: &mut MtlCache,
) -> String {
    let source_material_path = material_source_path(p4k, materials, material_path, geometry_path)
        .replace('\\', "/");
    normalize_material_source_for_manifest(p4k, &source_material_path)
}

fn normalize_material_source_for_manifest(p4k: &MappedP4k, path: &str) -> String {
    // Adopt the P4K-entry casing authority (the same one `texture_relative_path`
    // uses) so mesh, material sidecar, and texture paths agree on casing.
    normalize_source_path(p4k, path)
}

fn material_source_request(materials: &MtlFile, material_path: &str, geometry_path: &str) -> String {
    if let Some(source_path) = materials.source_path.as_ref() {
        source_path.clone()
    } else if !material_path.is_empty() {
        if material_path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.contains('.'))
        {
            material_path.to_string()
        } else {
            format!("{material_path}.mtl")
        }
    } else if geometry_path.is_empty() {
        "Data/generated/generated.mtl".to_string()
    } else {
        replace_extension(geometry_path, ".mtl")
    }
}

fn requested_material_source_path(
    p4k: &MappedP4k,
    material_path: Option<&str>,
    geometry_path: &str,
) -> String {
    let request = if let Some(material_path) = material_path.filter(|path| !path.is_empty()) {
        if material_path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.contains('.'))
        {
            material_path.to_string()
        } else {
            format!("{material_path}.mtl")
        }
    } else {
        replace_extension(geometry_path, ".mtl")
    };
    normalize_source_path(p4k, &request)
}

/// The on-disk path of a file this export may reuse, found in any case.
fn existing_asset(
    existing_asset_paths: Option<&ExistingAssetPaths>,
    relative_path: &str,
) -> Option<String> {
    existing_asset_paths?.get(&relative_path.to_ascii_lowercase()).cloned()
}

pub(crate) fn interior_asset_lookup_key(cgf_path: &str, material_path: Option<&str>, cover: Option<&SubMaterial>) -> String {
    format!(
        "{}|{}{}",
        cgf_path.to_ascii_lowercase(),
        material_path.unwrap_or("").to_ascii_lowercase(),
        cover::suffix(cover)
    )
}

fn existing_interior_asset_paths(
    existing_interior_assets: Option<&ExistingInteriorAssetMap>,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    lookup_key: &str,
) -> Option<(String, Option<String>)> {
    let (mesh_asset, material_sidecar) = existing_interior_assets?.get(lookup_key)?;
    let mesh_asset = existing_asset(existing_asset_paths, mesh_asset)?;
    let material_sidecar = match material_sidecar {
        Some(sidecar) => Some(existing_asset(existing_asset_paths, sidecar)?),
        None => None,
    };
    Some((mesh_asset, material_sidecar))
}

fn reusable_interior_asset_paths(
    p4k: &MappedP4k,
    entry: &InteriorCgfEntry,
    lod_level: u32,
    texture_mip: u32,
    format: ExportFormat,
    existing_asset_paths: Option<&ExistingAssetPaths>,
) -> Option<(String, Option<String>)> {
    if entry.cover.is_some() {
        // Only the loaded material says whether it takes the cover, and so the name of its sidecar.
        return None;
    }
    let mesh_asset = mesh_asset_relative_path(p4k, &entry.cgf_path, &entry.name, lod_level, format);
    let mesh_asset = existing_asset(existing_asset_paths, &mesh_asset)?;

    let material_source = normalize_material_source_for_manifest(
        p4k,
        &requested_material_source_path(p4k, entry.material_path.as_deref(), &entry.cgf_path),
    );
    let material_sidecar =
        material_sidecar_relative_path(p4k, &material_source, &entry.name, texture_mip);
    let material_sidecar = existing_asset(existing_asset_paths, &material_sidecar)?;
    Some((mesh_asset, Some(material_sidecar)))
}

fn mesh_asset_extension(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Blend => ".blend",
        ExportFormat::Glb | ExportFormat::Stl => ".glb",
    }
}

pub(crate) fn mesh_asset_relative_path(
    p4k: &MappedP4k,
    geometry_path: &str,
    fallback_name: &str,
    lod: u32,
    format: ExportFormat,
) -> String {
    if geometry_path.is_empty() {
        let base = format!("Data/generated/{}{}", sanitize_identifier(fallback_name), mesh_asset_extension(format));
        return insert_stem_suffix(&base, &format!("_LOD{lod}"));
    }
    mesh_asset_path_for_source(&normalize_source_path(p4k, geometry_path), lod, format)
}

/// The mesh asset path of the normalized source file `source`. A character definition (`.cdf`, named only by
/// physics-enabled GLB exports) merges its attachments and their colliders into its model, so its asset is a
/// different one from a same-stem `.cga` / `.cgf` in the same folder (LIVE: `argo_atls_ikti`). It sits in a folder
/// named as the CDF file (`part.cdf/part_LOD<n>.glb`): the archive holds that name as a file, so no source folder
/// has it and no mesh source claims the path, while the asset's file name stays `<stem>_LOD<n>` like any other.
fn mesh_asset_path_for_source(source: &str, lod: u32, format: ExportFormat) -> String {
    let source = &export_asset_source(source);
    let is_cdf = source.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cdf"));
    let base = replace_extension(source, mesh_asset_extension(format));
    let base = match base.rsplit_once('/') {
        Some((_, file)) if is_cdf => format!("{source}/{file}"),
        _ => base,
    };
    insert_stem_suffix(&base, &format!("_LOD{lod}"))
}

/// The source path as an output file names it. The game doubles the separator where a path enters a `.socpak`
/// (`hangar_xltop_001//Brush/x.cgf`). The mesh reader and the manifest's source paths need that mark; an output path
/// may have no empty part (`export_path::validate`), so only the asset path loses it.
fn export_asset_source(source: &str) -> String {
    source.split('/').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("/")
}

fn material_sidecar_relative_path(
    p4k: &MappedP4k,
    source_material_path: &str,
    fallback_name: &str,
    mip: u32,
) -> String {
    let normalized_source_material_path =
        normalize_material_source_for_manifest(p4k, source_material_path);
    if normalized_source_material_path.is_empty() {
        let base = format!("Data/generated/{}.materials.json", sanitize_identifier(fallback_name));
        return insert_stem_suffix(&base, &format!("_TEX{mip}"));
    }
    material_sidecar_path_for_source(&normalized_source_material_path, mip)
}

/// The sidecar path of the normalized source material `source`. A mesh with no material of its own names it by its
/// geometry path, so it can hold a socpak mark too.
fn material_sidecar_path_for_source(source: &str, mip: u32) -> String {
    insert_stem_suffix(&replace_extension(&export_asset_source(source), ".materials.json"), &format!("_TEX{mip}"))
}

fn texture_relative_path(
    p4k: &MappedP4k,
    source_path: &str,
    flavor: TextureFlavor,
    mip: u32,
    texture_container: TextureContainer,
) -> String {
    let normalized = normalize_source_path(p4k, source_path);
    texture_relative_path_from_normalized(&normalized, flavor, mip, texture_container)
}

fn texture_relative_path_from_normalized(
    normalized: &str,
    flavor: TextureFlavor,
    mip: u32,
    texture_container: TextureContainer,
) -> String {
    let extension = if texture_container == TextureContainer::Dds {
        ".dds"
    } else {
        ".png"
    };
    let base = replace_extension(normalized, extension);
    let base = if flavor == TextureFlavor::Roughness {
        insert_stem_suffix(
            &base,
            if texture_container == TextureContainer::Dds {
                "_smoothness"
            } else {
                "_roughness"
            },
        )
    } else {
        base
    };
    insert_stem_suffix(&base, &format!("_TEX{mip}"))
}

/// Insert `suffix` immediately before the file extension. For compound
/// extensions like `.materials.json` the suffix lands before the first
/// trailing extension segment so the full compound extension survives.
fn insert_stem_suffix(path: &str, suffix: &str) -> String {
    // Split off the filename from any directory prefix so suffixes never
    // inject into intermediate path components.
    let (dir, file) = match path.rsplit_once('/') {
        Some((d, f)) => (format!("{d}/"), f.to_string()),
        None => (String::new(), path.to_string()),
    };
    // Handle compound extensions by finding the first '.' in the filename.
    let (stem, ext) = match file.find('.') {
        Some(idx) => (&file[..idx], &file[idx..]),
        None => (file.as_str(), ""),
    };
    format!("{dir}{stem}{suffix}{ext}")
}

/// The path of a P4k entry in the export: with `/`, and under `Data/`. An
/// engine asset (`Engine\EngineAssets\...`) keeps its game path under
/// `Data/`, as the engine textures of the shader graphs do.
/// [`crate::pipeline::datacore_path_to_p4k`] reads the path back.
pub(crate) fn export_rooted_source_path(p4k_path: &str) -> String {
    let path = p4k_path.replace('\\', "/");
    let under_data = path.get(..5).is_some_and(|head| head.eq_ignore_ascii_case("Data/"));
    if under_data { path } else { format!("Data/{path}") }
}

fn normalize_requested_source_path(path: &str) -> String {
    export_rooted_source_path(&crate::pipeline::datacore_path_to_p4k(path))
}

pub(crate) fn normalize_source_path(p4k: &MappedP4k, path: &str) -> String {
    let p4k_path = crate::pipeline::datacore_path_to_p4k(path);
    p4k.entry_case_insensitive(&p4k_path)
        .map(|entry| export_rooted_source_path(&entry.name))
        .unwrap_or_else(|| normalize_requested_source_path(path))
}

pub(crate) fn replace_extension(path: &str, new_extension: &str) -> String {
    let Some((stem, _)) = path.rsplit_once('.') else {
        return format!("{path}{new_extension}");
    };
    stem.to_string() + new_extension
}

fn create_white_png_fallback() -> Vec<u8> {
    // Create a minimal 2x2 white PNG (1 byte per channel RGBA)
    // This allows Blender to load the image without errors or magenta display.
    // PNG signature + minimal IHDR + IDAT + IEND chunks.
    vec![
        // PNG signature
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // IHDR chunk: 2x2 8-bit RGBA
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE,
        // IDAT chunk: white 2x2 image (zlib compressed, then CRC)
        0x00, 0x00, 0x00, 0x1B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0xF8, 0xFF, 0xFF, 0x3F,
        0x03, 0x03, 0x03, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x09, 0x00, 0x01, 0xBE, 0xCE, 0x66, 0xA9,
        // IEND chunk
        0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn export_gobo_as_exr(p4k: &MappedP4k, source_path: &str, texture_mip: u32) -> Option<Vec<u8>> {
    // Attempt to load and decode the DDS source texture as HDR (BC6H).
    // If successful, export to EXR format so Blender can sample values >1.0.
    // This preserves light energy for gobos that use HDR formats.

    // Look up the entry first. The raw DataCore-style path (forward slashes,
    // optional "Data/" prefix) never matches the backslash-separated P4K entry
    // names (`cmp_lower_against` folds case only, not separators), so convert
    // like every sibling P4K reader does. Without this the BC6H probe below
    // never fired and every HDR gobo silently degraded to the SDR PNG fallback
    // (1757 projector refs, 0 `.exr` in the corpus).
    // Convert the DataCore-style path (forward slashes, optional "Data/"
    // prefix) to a P4K entry name like every sibling reader does —
    // `cmp_lower_against` folds case only, not separators, so the raw path
    // never matched and the BC6H branch below never fired.
    let p4k_path = crate::pipeline::datacore_path_to_p4k(source_path);
    let entry = p4k.entry_case_insensitive(&p4k_path)?;
    let bytes = p4k.read(entry).ok()?;

    // Parse DDS with split-sibling support: gobo sources ship as a header-only
    // `.dds` plus `.dds.N` mip siblings (the second reason no `.exr` was ever
    // produced — `from_bytes` alone cannot decode them).
    let sibling_reader = crate::pipeline::P4kSiblingReader {
        p4k,
        base_path: p4k_path,
    };
    let dds = starbreaker_dds::DdsFile::from_split(&bytes, &sibling_reader).ok()?;

    // Attempt BC6H float decode
    let (width, height, float_rgb) = match dds.decode_bc6h_to_float_rgb(texture_mip as usize) {
        Ok(Some(result)) => result,
        _ => return None, // Not BC6H or decode failed
    };

    if width == 0 || height == 0 {
        return None;
    }
    float_rgb_to_exr(width, height, &float_rgb, false)
}

/// Encode interleaved float RGB as a lossless, byte-stable EXR; `half` stores
/// 16-bit floats (lossless for a BC6H source, which decodes from halves).
pub(crate) fn float_rgb_to_exr(width: u32, height: u32, float_rgb: &[f32], half: bool) -> Option<Vec<u8>> {
    rgb_to_exr(width, height, float_rgb, half, exr::prelude::Encoding::FAST_LOSSLESS)
}

/// [`float_rgb_to_exr`] with a compression of its own.
pub(crate) fn rgb_to_exr(width: u32, height: u32, float_rgb: &[f32], half: bool, encoding: exr::prelude::Encoding) -> Option<Vec<u8>> {
    // Build EXR image from float RGB data using the exr crate API.
    use exr::prelude::*;
    use std::io::Cursor;

    // Split the interleaved float RGB data into per-channel vectors
    let mut r_channel = Vec::with_capacity((width as usize) * (height as usize));
    let mut g_channel = Vec::with_capacity((width as usize) * (height as usize));
    let mut b_channel = Vec::with_capacity((width as usize) * (height as usize));

    for chunk in float_rgb.chunks_exact(3) {
        r_channel.push(chunk[0]);
        g_channel.push(chunk[1]);
        b_channel.push(chunk[2]);
    }

    let samples = |channel: Vec<f32>| if half {
        FlatSamples::F16(channel.into_iter().map(f16::from_f32).collect())
    } else {
        FlatSamples::F32(channel)
    };
    let channels: AnyChannels<FlatSamples> = AnyChannels::sort(
        vec![
            AnyChannel::new("R", samples(r_channel)),
            AnyChannel::new("G", samples(g_channel)),
            AnyChannel::new("B", samples(b_channel)),
        ]
        .into(),
    );

    let layer = Layer::new(
        Vec2(width as usize, height as usize),
        LayerAttributes::default(),
        encoding,
        channels,
    );

    let image = Image::from_layer(layer);

    let buffer = Vec::new();
    let mut cursor = Cursor::new(buffer);
    // non_parallel: the exr crate's default parallel compressor is
    // non-deterministic (chunk completion order varies), which spawned
    // hashed-variant duplicates of every gobo EXR and breaks the two-run
    // determinism oracle. Serial encode is byte-stable.
    match image.write().non_parallel().to_buffered(&mut cursor) {
        Ok(_) => Some(cursor.into_inner()),
        Err(e) => {
            log::warn!("Failed to encode EXR: {}", e);
            None
        }
    }
}

fn palette_id(palette: &TintPalette) -> String {
    if let Some(source_name) = palette.source_name.as_ref() {
        format!("palette/{}", sanitize_identifier(source_name))
    } else {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        hash_vec3(&mut hasher, &palette.primary);
        hash_vec3(&mut hasher, &palette.secondary);
        hash_vec3(&mut hasher, &palette.tertiary);
        hash_vec3(&mut hasher, &palette.glass);
        hash_finish_entry(&mut hasher, &palette.finish.primary);
        hash_finish_entry(&mut hasher, &palette.finish.secondary);
        hash_finish_entry(&mut hasher, &palette.finish.tertiary);
        hash_finish_entry(&mut hasher, &palette.finish.glass);
        format!("palette/generated-{:016x}", hasher.finish())
    }
}

pub(crate) fn sanitize_identifier(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// File name of the content provenance of an export's generated UI PNGs,
/// written in the export's package (`Packages/<package>/`): ships exported to
/// one root share `Data/`, so a stamp there would describe only the last
/// export. The Blender importer ignores it; the UI visual guard verifies its
/// source and payload hashes.
const UI_EXPORT_STAMP_NAME: &str = ".export_stamp.json";

fn insert_ui_export_stamp(
    files: &mut OutputFiles, package_dir: &str, build_id: &str, entity: &str, opts: &ExportOptions,
) -> Result<(), Error> {
    // `get` reads a streamed entry back from disk, so the payload hashes cover
    // the bytes the export wrote whether or not they stayed in memory.
    let generated: Vec<(String, Vec<u8>)> = files
        .keys()
        .filter(|path| path.starts_with("Data/UI/Generated/"))
        .map(|path| {
            files.get(path).map(|bytes| (path.clone(), bytes)).ok_or_else(|| {
                Error::Other(format!("generated UI file {path} is unreadable for the export stamp"))
            })
        })
        .collect::<Result<_, _>>()?;
    if generated.is_empty() { return Ok(()); }
    let stamp = crate::export_stamp::stamp(
        build_id,
        entity,
        opts,
        generated.iter().map(|(path, bytes)| (path.as_str(), bytes.as_slice())),
    )?;
    insert_json_file(files, format!("{package_dir}/{UI_EXPORT_STAMP_NAME}"), stamp);
    Ok(())
}

/// The export's output file map plus an index that makes per-segment case
/// canonicalization O(path depth) instead of O(files) (the old code scanned
/// every key for every inserted segment — quadratic over an export). `case_index`
/// maps a lowercase path prefix to the canonical-cased final segment of the
/// FIRST key that introduced it, exactly matching the previous "first key wins"
/// behaviour.
/// A stored output entry: bytes held in memory, or already written to disk
/// under the export's stream root (only its length stays resident).
pub(crate) enum StoredBytes {
    Mem(Vec<u8>),
    Streamed { len: u64 },
}

pub(crate) struct OutputFiles<'a> {
    files: BTreeMap<String, StoredBytes>,
    case_index: HashMap<String, String>,
    /// Canonical .mtl source for each written or reused material sidecar.
    material_sidecar_sources: HashMap<String, String>,
    material_sidecar_reuse_hits: usize,
    /// When set, binary payloads inserted via [`Self::insert_canonical_streamed`]
    /// are written straight to `<stream_root>/<canonical path>` and dropped from
    /// memory. This is what keeps a capital-ship export from holding its whole
    /// ~3 GB payload resident until the final CLI write loop.
    stream_root: Option<std::path::PathBuf>,
    /// Reads the files of an earlier export that this one can reuse.
    existing_asset_loader: Option<ExistingAssetLoader<'a>>,
}

impl OutputFiles<'_> {
    pub(crate) fn new() -> Self {
        Self::with_stream_root(None)
    }
    pub(crate) fn with_stream_root(stream_root: Option<std::path::PathBuf>) -> Self {
        Self {
            files: BTreeMap::new(),
            case_index: HashMap::new(),
            material_sidecar_sources: HashMap::new(),
            material_sidecar_reuse_hits: 0,
            stream_root,
            existing_asset_loader: None,
        }
    }
    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.files.contains_key(key)
    }
    /// Fetch a stored entry's bytes, reading a streamed entry back from disk.
    /// Used by tests and the rare collision compare — not a hot path.
    #[allow(dead_code)]
    pub(crate) fn get(&self, key: &str) -> Option<Vec<u8>> {
        match self.files.get(key)? {
            StoredBytes::Mem(bytes) => Some(bytes.clone()),
            StoredBytes::Streamed { .. } => {
                let root = self.stream_root.as_ref()?;
                std::fs::read(root.join(key)).ok()
            }
        }
    }
    #[allow(dead_code)] // used by tests and the Phase-2 merge/logging
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }
    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.files.keys()
    }
    /// Consume the wrapper, yielding path → (bytes-or-streamed marker).
    pub(crate) fn into_files(self) -> BTreeMap<String, StoredBytes> {
        self.files
    }
    /// The finished files, each with its kind.
    pub(crate) fn into_export(self) -> DecomposedExport {
        let mut streamed_paths = std::collections::HashSet::new();
        let files = self
            .into_files()
            .into_iter()
            .map(|(relative_path, stored)| {
                let bytes = match stored {
                    StoredBytes::Mem(bytes) => bytes,
                    StoredBytes::Streamed { .. } => {
                        streamed_paths.insert(relative_path.clone());
                        Vec::new()
                    }
                };
                ExportedFile { kind: classify_exported_file_kind(&relative_path), relative_path, bytes }
            })
            .collect();
        DecomposedExport { files, streamed_paths }
    }
    /// Exact byte comparison against a stored entry (reads a streamed entry
    /// back from disk — collisions on the same canonical path are rare).
    fn stored_eq(&self, key: &str, stored: &StoredBytes, bytes: &[u8]) -> bool {
        match stored {
            StoredBytes::Mem(existing) => existing == bytes,
            StoredBytes::Streamed { len } => {
                if *len != bytes.len() as u64 {
                    return false;
                }
                let Some(root) = self.stream_root.as_ref() else {
                    return false;
                };
                match std::fs::read(root.join(key)) {
                    Ok(existing) => existing == bytes,
                    Err(_) => false,
                }
            }
        }
    }
    /// Canonicalize `requested_path`'s segment case against prior inserts, then
    /// insert `bytes` (deduping identical content, hashing genuine collisions).
    /// Returns the stored path.
    pub(crate) fn insert_canonical(&mut self, requested_path: String, bytes: Vec<u8>) -> String {
        self.insert_canonical_impl(requested_path, bytes, false)
    }
    /// Like [`Self::insert_canonical`], but when a stream root is configured the
    /// bytes are written to disk immediately and only a length marker stays in
    /// the map. Byte-identical on disk either way — the CLI write loop skips
    /// entries that were already streamed.
    pub(crate) fn insert_canonical_streamed(
        &mut self,
        requested_path: String,
        bytes: Vec<u8>,
    ) -> String {
        self.insert_canonical_impl(requested_path, bytes, true)
    }
    fn insert_canonical_impl(
        &mut self,
        requested_path: String,
        bytes: Vec<u8>,
        streamable: bool,
    ) -> String {
        let requested_path = self.canonicalize_case(&requested_path);
        if let Some(existing) = self.files.get(&requested_path) {
            if self.stored_eq(&requested_path, existing, &bytes) {
                return requested_path;
            }
        }
        let mut candidate = requested_path.clone();
        while let Some(existing) = self.files.get(&candidate) {
            if self.stored_eq(&candidate, existing, &bytes) {
                return candidate;
            }
            candidate = hashed_variant_path(&requested_path, &bytes);
        }
        self.record_case(&candidate);
        let stored = if streamable {
            match self.stream_write(&candidate, &bytes) {
                Ok(len) => StoredBytes::Streamed { len },
                Err(_) => StoredBytes::Mem(bytes),
            }
        } else {
            StoredBytes::Mem(bytes)
        };
        self.files.insert(candidate.clone(), stored);
        candidate
    }
    /// Write `bytes` to `<stream_root>/<path>`, creating parent dirs. Returns
    /// `Err` when no stream root is configured (caller keeps bytes in memory).
    fn stream_write(&self, relative_path: &str, bytes: &[u8]) -> std::io::Result<u64> {
        let root = self
            .stream_root
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no stream root"))?;
        use std::io::Write;

        std::fs::create_dir_all(root)?;
        let path = starbreaker_common::export_path::file(root, relative_path, true)?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o666));
        }
        let mut output = builder.tempfile_in(path.parent().expect("export file has a parent"))?;
        output.write_all(bytes)?;
        output.persist(path).map_err(|error| error.error)?;
        Ok(bytes.len() as u64)
    }
    /// O(depth) replacement for the old `canonicalize_output_path_case` scan.
    fn canonicalize_case(&self, requested_path: &str) -> String {
        let mut lower_prefix = String::new();
        let mut parts = Vec::new();
        for (depth, part) in requested_path.split('/').enumerate() {
            if depth > 0 {
                lower_prefix.push('/');
            }
            lower_prefix.push_str(&part.to_ascii_lowercase());
            let canonical = self
                .case_index
                .get(&lower_prefix)
                .cloned()
                .unwrap_or_else(|| part.to_string());
            parts.push(canonical);
        }
        parts.join("/")
    }
    /// Record each prefix of a freshly stored path so later paths adopt its case.
    fn record_case(&mut self, stored_path: &str) {
        let mut lower_prefix = String::new();
        for (depth, part) in stored_path.split('/').enumerate() {
            if depth > 0 {
                lower_prefix.push('/');
            }
            lower_prefix.push_str(&part.to_ascii_lowercase());
            self.case_index
                .entry(lower_prefix.clone())
                .or_insert_with(|| part.to_string());
        }
    }
}

pub(crate) fn insert_json_file(
    files: &mut OutputFiles,
    requested_path: String,
    value: serde_json::Value,
) -> String {
    let bytes = serde_json::to_vec_pretty(&value).unwrap_or_else(|_| b"{}".to_vec());
    files.insert_canonical(requested_path, bytes)
}

/// Stores the rendered screen images and points each binding at the path its
/// image was stored under, which can differ from the requested one in case.
fn store_ui_images(files: &mut OutputFiles, bindings: &mut [UiBinding], images: Vec<(String, Vec<u8>)>) {
    for (requested_path, png_bytes) in images {
        let path = files.canonicalize_case(&requested_path);
        // The first image of a path wins.
        let stored = if files.contains_key(&path) { path } else { insert_binary_file(files, path, png_bytes) };
        for binding in bindings.iter_mut() {
            if binding.generated_image_path.as_ref() == Some(&requested_path) {
                binding.generated_image_path = Some(stored.clone());
            }
        }
    }
}

pub(crate) fn insert_binary_file(files: &mut OutputFiles, requested_path: String, bytes: Vec<u8>) -> String {
    files.insert_canonical_streamed(requested_path, bytes)
}

fn hashed_variant_path(path: &str, bytes: &[u8]) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let hash = hasher.finish();
    if let Some((stem, ext)) = path.rsplit_once('.') {
        format!("{stem}-{hash:08x}.{ext}")
    } else {
        format!("{path}-{hash:08x}")
    }
}

fn screen_effects_json(
    material: &SubMaterial,
    semantic_slots: &[SemanticTextureBinding],
) -> serde_json::Value {
    if !matches!(
        material.shader_family(),
        ShaderFamily::DisplayScreen | ShaderFamily::UiPlane | ShaderFamily::Monitor
    ) {
        return serde_json::Value::Null;
    }

    let pixel_layout = semantic_slots
        .iter()
        .find(|binding| binding.role == TextureSemanticRole::ScreenPixelLayout);
    let mut effects = serde_json::Map::new();
    effects.insert("apply_crt".to_string(), serde_json::json!(pixel_layout.is_some()));

    if let Some(binding) = pixel_layout {
        effects.insert("source".to_string(), serde_json::json!(binding.role.as_str()));
        effects.insert("pixel_layout_slot".to_string(), serde_json::json!(binding.slot));
        effects.insert("pixel_layout_source_path".to_string(), serde_json::json!(binding.path));
    }

    if let (Some(x), Some(y)) = (
        material.public_param_f32(&["PixelGridTilingX"]),
        material.public_param_f32(&["PixelGridTilingY"]),
    ) {
        effects.insert(
            "pixel_grid_tiling".to_string(),
            serde_json::json!({ "x": x, "y": y }),
        );
    }

    serde_json::Value::Object(effects)
}

fn material_activation_state(
    material: &SubMaterial,
    semantic_slots: &[SemanticTextureBinding],
) -> (&'static str, &'static str) {
    if material.is_nodraw {
        ("inactive", "nodraw")
    } else if material.should_hide() {
        ("inactive", "semantic_hidden")
    } else if material.is_decal() && !has_base_color_source(material, semantic_slots) {
        ("inactive", "missing_base_color_texture")
    } else {
        ("active", "visible")
    }
}

fn has_base_color_source(
    material: &SubMaterial,
    semantic_slots: &[SemanticTextureBinding],
) -> bool {
    material.diffuse_tex.is_some()
        || !material.layers.is_empty()
        || semantic_slots.iter().any(|binding| {
            !binding.is_virtual
                && matches!(
                    binding.role,
                    TextureSemanticRole::BaseColor
                        | TextureSemanticRole::AlternateBaseColor
                        | TextureSemanticRole::DecalSheet
                        | TextureSemanticRole::Stencil
                        | TextureSemanticRole::PatternMask
                )
        })
}

fn palette_channel_json(channel: u8, is_glass: bool) -> Option<serde_json::Value> {
    match channel {
        1 => Some(serde_json::json!({ "index": 1, "name": "primary" })),
        2 => Some(serde_json::json!({ "index": 2, "name": "secondary" })),
        3 => Some(serde_json::json!({ "index": 3, "name": "tertiary" })),
        _ if is_glass => Some(serde_json::json!({ "index": 0, "name": "glass" })),
        _ => None,
    }
}

fn texture_ref_json(texture_ref: &TextureExportRef) -> serde_json::Value {
    let mut value = serde_json::Map::from_iter([
        ("role".to_string(), serde_json::json!(texture_ref.role)),
        (
            "source_path".to_string(),
            serde_json::json!(texture_ref.source_path),
        ),
        (
            "export_path".to_string(),
            serde_json::json!(texture_ref.export_path),
        ),
        (
            "export_kind".to_string(),
            serde_json::json!(texture_ref.export_kind),
        ),
    ]);
    if let Some(texture_identity) = &texture_ref.texture_identity {
        value.insert(
            "texture_identity".to_string(),
            serde_json::json!(texture_identity),
        );
    }
    if let Some(alpha_semantic) = &texture_ref.alpha_semantic {
        value.insert(
            "alpha_semantic".to_string(),
            serde_json::json!(alpha_semantic),
        );
    }
    if let Some(alpha_channel) = &texture_ref.alpha_channel {
        value.insert(
            "alpha_channel".to_string(),
            serde_json::json!(alpha_channel),
        );
    }
    if let Some(texture_identity) = &texture_ref.derived_from_texture_identity {
        value.insert(
            "derived_from_texture_identity".to_string(),
            serde_json::json!(texture_identity),
        );
    }
    if let Some(derived_from_semantic) = &texture_ref.derived_from_semantic {
        value.insert(
            "derived_from_semantic".to_string(),
            serde_json::json!(derived_from_semantic),
        );
    }
    if let Some(derived_from_channel) = &texture_ref.derived_from_channel {
        value.insert(
            "derived_from_channel".to_string(),
            serde_json::json!(derived_from_channel),
        );
    }
    if let Some(value_channel) = &texture_ref.value_channel {
        value.insert(
            "value_channel".to_string(),
            serde_json::json!(value_channel),
        );
    }
    if let Some(value_transform) = &texture_ref.value_transform {
        value.insert(
            "value_transform".to_string(),
            serde_json::json!(value_transform),
        );
    }
    if let Some(packed_texture_format) = &texture_ref.packed_texture_format {
        value.insert(
            "packed_texture_format".to_string(),
            serde_json::json!(packed_texture_format),
        );
    }
    if let Some(packed_channel_semantics) = &texture_ref.packed_channel_semantics {
        value.insert(
            "packed_channel_semantics".to_string(),
            serde_json::json!(packed_channel_semantics),
        );
    }
    if let Some(constant_channel_values) = &texture_ref.constant_channel_values {
        value.insert(
            "constant_channel_values".to_string(),
            serde_json::json!(constant_channel_values),
        );
    }
    serde_json::Value::Object(value)
}

fn texture_derivation_status_json(status: &TextureDerivationStatus) -> serde_json::Value {
    let mut value = serde_json::Map::from_iter([
        ("role".to_string(), serde_json::json!(status.role)),
        (
            "source_path".to_string(),
            serde_json::json!(status.source_path),
        ),
        (
            "export_kind".to_string(),
            serde_json::json!(status.export_kind),
        ),
        ("status".to_string(), serde_json::json!(status.status)),
    ]);
    if let Some(texture_identity) = &status.texture_identity {
        value.insert(
            "texture_identity".to_string(),
            serde_json::json!(texture_identity),
        );
    }
    if let Some(texture_identity) = &status.derived_from_texture_identity {
        value.insert(
            "derived_from_texture_identity".to_string(),
            serde_json::json!(texture_identity),
        );
    }
    if let Some(derived_from_semantic) = &status.derived_from_semantic {
        value.insert(
            "derived_from_semantic".to_string(),
            serde_json::json!(derived_from_semantic),
        );
    }
    if let Some(derived_from_channel) = &status.derived_from_channel {
        value.insert(
            "derived_from_channel".to_string(),
            serde_json::json!(derived_from_channel),
        );
    }
    if let Some(value_channel) = &status.value_channel {
        value.insert(
            "value_channel".to_string(),
            serde_json::json!(value_channel),
        );
    }
    if let Some(value_transform) = &status.value_transform {
        value.insert(
            "value_transform".to_string(),
            serde_json::json!(value_transform),
        );
    }
    if let Some(packed_texture_format) = &status.packed_texture_format {
        value.insert(
            "packed_texture_format".to_string(),
            serde_json::json!(packed_texture_format),
        );
    }
    if let Some(packed_channel_semantics) = &status.packed_channel_semantics {
        value.insert(
            "packed_channel_semantics".to_string(),
            serde_json::json!(packed_channel_semantics),
        );
    }
    if let Some(constant_channel_values) = &status.constant_channel_values {
        value.insert(
            "constant_channel_values".to_string(),
            serde_json::json!(constant_channel_values),
        );
    }
    if let Some(reason) = &status.reason {
        value.insert("reason".to_string(), serde_json::json!(reason));
    }
    if let Some(export_path) = &status.export_path {
        value.insert("export_path".to_string(), serde_json::json!(export_path));
    }
    if let Some(requested_mip) = status.requested_mip {
        value.insert(
            "requested_mip".to_string(),
            serde_json::json!(requested_mip),
        );
    }
    if let Some(selected_mip) = status.selected_mip {
        value.insert("selected_mip".to_string(), serde_json::json!(selected_mip));
    }
    if let Some(mip_selection) = &status.mip_selection {
        value.insert(
            "mip_selection".to_string(),
            serde_json::json!(mip_selection),
        );
    }
    if let Some(alpha_mip_format) = &status.alpha_mip_format {
        value.insert(
            "alpha_mip_format".to_string(),
            serde_json::json!(alpha_mip_format),
        );
    }
    if let Some(alpha_mip_layout) = &status.alpha_mip_layout {
        value.insert(
            "alpha_mip_layout".to_string(),
            serde_json::json!(alpha_mip_layout),
        );
    }
    if let Some(width) = status.width {
        value.insert("width".to_string(), serde_json::json!(width));
    }
    if let Some(height) = status.height {
        value.insert("height".to_string(), serde_json::json!(height));
    }
    if let Some(alpha_mip_count) = status.alpha_mip_count {
        value.insert(
            "alpha_mip_count".to_string(),
            serde_json::json!(alpha_mip_count),
        );
    }
    if let Some(smoothness_min) = status.smoothness_min {
        value.insert(
            "smoothness_min".to_string(),
            serde_json::json!(smoothness_min),
        );
    }
    if let Some(smoothness_max) = status.smoothness_max {
        value.insert(
            "smoothness_max".to_string(),
            serde_json::json!(smoothness_max),
        );
    }
    if let Some(smoothness_mean) = status.smoothness_mean {
        value.insert(
            "smoothness_mean".to_string(),
            serde_json::json!(smoothness_mean),
        );
    }
    if let Some(roughness_min) = status.roughness_min {
        value.insert(
            "roughness_min".to_string(),
            serde_json::json!(roughness_min),
        );
    }
    if let Some(roughness_max) = status.roughness_max {
        value.insert(
            "roughness_max".to_string(),
            serde_json::json!(roughness_max),
        );
    }
    if let Some(roughness_mean) = status.roughness_mean {
        value.insert(
            "roughness_mean".to_string(),
            serde_json::json!(roughness_mean),
        );
    }
    serde_json::Value::Object(value)
}

fn ddna_texture_identity(path: &str) -> Option<&'static str> {
    if crate::mtl::texture_path_has_file_stem_token(path, &["ddna"]) {
        Some("ddna_normal")
    } else {
        None
    }
}

fn ddna_alpha_semantic(path: &str, role: TextureSemanticRole) -> Option<&'static str> {
    if ddna_texture_identity(path).is_some() && matches!(role, TextureSemanticRole::NormalGloss) {
        Some("smoothness")
    } else {
        None
    }
}

fn ddna_alpha_channel(path: &str, role: TextureSemanticRole) -> Option<&'static str> {
    if ddna_alpha_semantic(path, role).is_some() {
        Some("a")
    } else {
        None
    }
}

fn exported_ddna_smoothness_sources(derivations: &[TextureDerivationStatus]) -> HashSet<String> {
    derivations
        .iter()
        .filter(|derivation| {
            derivation.export_kind == "derived_ddna_alpha"
                && derivation.status == "exported"
                && derivation.derived_from_texture_identity.as_deref() == Some("ddna_normal")
                && derivation.derived_from_semantic.as_deref() == Some("smoothness")
                && derivation.derived_from_channel.as_deref() == Some("a")
        })
        .map(|derivation| derivation.source_path.to_ascii_lowercase())
        .collect()
}

fn ddna_alpha_semantic_for_exported_source(
    p4k: &MappedP4k,
    path: &str,
    role: TextureSemanticRole,
    exported_sources: &HashSet<String>,
) -> Option<&'static str> {
    let semantic = ddna_alpha_semantic(path, role)?;
    let source_path = normalize_source_path(p4k, path).to_ascii_lowercase();
    exported_sources.contains(&source_path).then_some(semantic)
}

fn ddna_alpha_channel_for_exported_source(
    p4k: &MappedP4k,
    path: &str,
    role: TextureSemanticRole,
    exported_sources: &HashSet<String>,
) -> Option<&'static str> {
    if ddna_alpha_semantic_for_exported_source(p4k, path, role, exported_sources).is_some() {
        Some("a")
    } else {
        None
    }
}

/// The file of `TexSlot2`, if it is the normal map of the material: the slot has
/// that role, or the file is a normal map. In a `MeshDecal` the slot is the
/// specular slot, so a specular image there is not one (WOR-3984).
fn direct_normal_path<'a>(p4k: &MappedP4k, material: &'a SubMaterial) -> Option<&'a str> {
    material.normal_tex.as_ref()?;
    direct_normal_path_from_slots(p4k, material, &material.semantic_texture_slots())
}

fn direct_normal_path_from_slots<'a>(
    p4k: &MappedP4k,
    material: &'a SubMaterial,
    slots: &[SemanticTextureBinding],
) -> Option<&'a str> {
    let path = material.normal_tex.as_deref()?;
    let has_role = slots.iter().any(|binding| {
        binding.slot == "TexSlot2" && binding.role == TextureSemanticRole::NormalGloss
    });
    (has_role || crate::pipeline::is_normal_map(p4k, path)).then_some(path)
}

fn normal_gloss_ddna_source_paths(material: &SubMaterial) -> Vec<String> {
    ddna_source_paths_from_slots(material, material.semantic_texture_slots())
}

fn ddna_source_paths_from_slots(
    material: &SubMaterial,
    slots: Vec<SemanticTextureBinding>,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for binding in slots {
        if !matches!(binding.role, TextureSemanticRole::NormalGloss) {
            continue;
        }
        if ddna_texture_identity(&binding.path).is_none() {
            continue;
        }
        if seen.insert(normalize_requested_source_path(&binding.path).to_ascii_lowercase()) {
            paths.push(binding.path);
        }
    }
    if let Some(path) = material.normal_tex.as_deref()
        && ddna_texture_identity(path).is_some()
        && seen.insert(normalize_requested_source_path(path).to_ascii_lowercase())
    {
        paths.push(path.to_string());
    }
    paths
}

fn texture_transform_json(blocks: &[crate::mtl::AuthoredBlock]) -> Option<serde_json::Value> {
    let texmod = blocks.iter().find(|block| block.tag == "TexMod")?;
    let attributes = texmod
        .attributes
        .iter()
        .map(|attribute| {
            (
                attribute.name.clone(),
                string_value_to_json(&attribute.value),
            )
        })
        .collect::<serde_json::Map<_, _>>();

    let mut value = serde_json::Map::from_iter([(
        "attributes".to_string(),
        serde_json::Value::Object(attributes),
    )]);
    if let Some(scale) = texmod_pair(&texmod.attributes, "TileU", "TileV") {
        value.insert("scale".to_string(), serde_json::json!(scale));
    }
    if let Some(offset) = texmod_pair(&texmod.attributes, "OffsetU", "OffsetV") {
        value.insert("offset".to_string(), serde_json::json!(offset));
    }
    if !texmod.children.is_empty() {
        value.insert(
            "children".to_string(),
            authored_blocks_json(&texmod.children),
        );
    }
    Some(serde_json::Value::Object(value))
}

fn texmod_pair(
    attributes: &[crate::mtl::AuthoredAttribute],
    first: &str,
    second: &str,
) -> Option<[f32; 2]> {
    let first_value = texmod_float(attributes, first)?;
    let second_value = texmod_float(attributes, second)?;
    Some([first_value, second_value])
}

fn texmod_float(attributes: &[crate::mtl::AuthoredAttribute], name: &str) -> Option<f32> {
    attributes
        .iter()
        .find(|attribute| attribute.name == name)
        .and_then(|attribute| attribute.value.parse::<f32>().ok())
}

fn slot_texture_flavor(role: TextureSemanticRole) -> TextureFlavor {
    match role {
        TextureSemanticRole::NormalGloss => TextureFlavor::Normal,
        _ => TextureFlavor::Generic,
    }
}

/// The mip that a slot of `role` exports. The shader cuts a stencil at a
/// threshold (CalcStencilParams in stencilLib), so a smaller mip does not blur
/// the shape: it closes thin gaps and drops thin lines. A stencil is exported
/// at full size whatever mip the export asks for (WOR-3490).
fn slot_texture_mip(role: TextureSemanticRole, texture_mip: u32) -> u32 {
    match role {
        TextureSemanticRole::Stencil => 0,
        _ => texture_mip,
    }
}

/// Identity of a UI binding's rendered image. Two bindings with equal
/// `UiRenderKey` produce byte-identical PNGs within one export, because the
/// draw uses these binding fields and export-wide inputs (localization, ship
/// data, manufacturer and root entity). Helper name, dashboard view index and
/// screen slot belong to the screen record and do not affect its pixels.
/// `f32` aspect is stored as raw bits so the key is `Hash + Eq`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct UiRenderKey {
    canvas_guid: Option<String>,
    content_canvas_guid: Option<String>,
    binding_kind: String,
    screen_name_loc_key: Option<String>,
    /// Per-floor transit location: two lift-call consoles on different floors
    /// render different headings, so the loc key is part of render identity.
    transit_location_loc_key: Option<String>,
    /// The dashboard's MFD background gate: the same content canvas renders
    /// with or without the body background (WOR-2158).
    mfd_background_enabled: Option<bool>,
    /// The screen item's `isHolographic`: a holographic MFD keeps the
    /// grounding fill a physical one hides (WOR-2169).
    mfd_holographic: Option<bool>,
    owner_source_file: Option<String>,
    /// The owning item's brand style picks the canvas brand (WOR-2228).
    owner_brand_style: Option<String>,
    screen_aspect_bits: Option<u32>,
    /// The RTT camera of a metre-space canvas (WOR-2179) changes its layout.
    rtt_stage_bits: Option<(u32, u32)>,
}

/// Build the render-identity key for `binding` (see [`UiRenderKey`]).
fn ui_render_key(binding: &UiBinding) -> UiRenderKey {
    UiRenderKey {
        canvas_guid: binding.canvas_guid.clone(),
        content_canvas_guid: binding.content_canvas_guid.clone(),
        binding_kind: binding.binding_kind.clone(),
        screen_name_loc_key: binding.screen_name_loc_key.clone(),
        transit_location_loc_key: binding.transit_location_loc_key.clone(),
        mfd_background_enabled: binding.mfd_background_enabled,
        mfd_holographic: binding.mfd_holographic,
        owner_source_file: binding.owner_source_file.clone(),
        owner_brand_style: binding.owner_brand_style.clone(),
        screen_aspect_bits: binding.ui_screen_aspect_w_over_h.map(f32::to_bits),
        rtt_stage_bits: binding
            .ui_rtt_stage
            .map(|s| (s.field_of_view_deg.to_bits(), s.card_stage_radius_m.to_bits())),
    }
}

/// The export's pre-rendered UI screens (see [`prerender_ui_bindings`]).
#[derive(Default)]
struct UiRenderCache {
    /// Render key to the rendered PNG (or the render error).
    renders: HashMap<UiRenderKey, UiRenderOutcome>,
    /// Generated asset names that more than one brand style renders in this
    /// export; their PNG names take a brand suffix (WOR-2366).
    brand_split_names: HashSet<String>,
}

/// Asset names (see [`generated_ui_asset_name`]) that bindings with more than
/// one distinct `owner_brand_style` share in `bindings`.
fn ui_brand_split_names(bindings: &[&UiBinding]) -> HashSet<String> {
    let mut brands: HashMap<String, HashSet<Option<&str>>> = HashMap::new();
    for binding in bindings {
        brands
            .entry(generated_ui_asset_name(binding))
            .or_default()
            .insert(binding.owner_brand_style.as_deref());
    }
    brands
        .into_iter()
        .filter(|(_, styles)| styles.len() > 1)
        .map(|(name, _)| name)
        .collect()
}

/// Render each DISTINCT UI binding once, in parallel, returning a map from
/// render key to the rendered PNG (or the render error), plus the names that
/// need a brand suffix. Bindings that share a
/// [`UiRenderKey`] render identically, so a representative is rendered once and
/// every instance reuses the result. This collapses the per-instance render
/// work (hundreds of screens, mostly duplicates) to one render per unique
/// screen. Output is unchanged: the per-binding record builder still computes
/// each binding's own export path and provenance.
fn prerender_ui_bindings(
    bindings: &[&UiBinding],
    p4k: &MappedP4k,
    texture_mip: u32,
    root_entity_name: &str,
    root_manufacturer_id: Option<&str>,
    export_data: &crate::ui_pipeline::UiExportData<'_>,
    defaults_registry: &starbreaker_ui::DefaultValueRegistry,
    ship_data: &crate::ui_pipeline::UiShipData,
) -> UiRenderCache {
    render_unique_ui_bindings(bindings, |binding| {
        crate::ui_pipeline::draw_ui_binding_png(
            binding,
            p4k,
            texture_mip,
            root_manufacturer_id,
            export_data,
            ship_data,
            Some(defaults_registry),
            Some(root_entity_name),
            true,
        )
    })
}

fn render_unique_ui_bindings(
    bindings: &[&UiBinding],
    draw: impl Fn(&UiBinding) -> UiRenderOutcome + Sync,
) -> UiRenderCache {
    let mut representatives: HashMap<UiRenderKey, &UiBinding> = HashMap::new();
    for &binding in bindings {
        representatives.entry(ui_render_key(binding)).or_insert(binding);
    }
    let renders = representatives
        .into_par_iter()
        .map(|(key, binding)| (key, draw(binding)))
        .collect();
    UiRenderCache { renders, brand_split_names: ui_brand_split_names(bindings) }
}

/// Decode, in parallel, every source texture the decomposed sidecar writer will
/// need, returning a pre-filled `png_cache` and the source-material `mtl_cache`
/// built while resolving slot paths (so the writer can reuse it instead of
/// re-parsing the same `.mtl` files). `assets` carries one
/// `(materials, material_path, geometry_path)` per root/child/interior asset.
///
/// For each asset we resolve the same canonical source `.mtl` the serial writer
/// uses (so the slot paths match exactly), collect `(path, flavor)` keys, then
/// decode the unique set across the rayon pool. Keys are written in the exact
/// `cached_load_keyed` format (`""` for Generic, `"@n"` for Normal), so the
/// serial `export_texture_asset` calls hit the cache and skip decoding. Because
/// the cache is flavor-aware and the values are identical to what the serial
/// path would compute, this never changes output; an unenumerated path simply
/// decodes serially as before.
pub(crate) fn prewarm_decomposed_textures(
    p4k: &MappedP4k,
    assets: &[(MtlFile, String, String)],
    texture_mip: u32,
    texture_container: TextureContainer,
    existing_asset_paths: Option<&ExistingAssetPaths>,
) -> (PngCache, MtlCache, Vec<String>) {
    let mut mtl_cache = MtlCache::new();
    let prewarm_requests::PrewarmRequests {
        textures: requests,
        ddna_sources,
    } = collect_prewarm_requests(p4k, assets, texture_mip, &mut mtl_cache);
    // Honour `--skip-existing-assets`: the writer short-circuits on
    // `existing_asset_paths` BEFORE consulting the cache, so decoding those
    // textures here would be paid in full and never consulted. The few that
    // `existing_image_fits` refuses are decoded by the writer.
    let jobs: Vec<(String, TextureFlavor, u32)> = requests
        .into_iter()
        .filter(|(path, flavor, mip)| {
            !existing_asset_paths.is_some_and(|paths| {
                // The PNG cache is consulted only on the writer's PNG path, so
                // the skip key is the PNG one for either container.
                paths.contains_key(
                    &texture_relative_path(p4k, path, *flavor, *mip, TextureContainer::Png)
                        .to_ascii_lowercase(),
                )
            })
        })
        .collect();
    let png_cache: PngCache = jobs
        .par_iter()
        .filter(|(path, flavor, mip)| {
            texture_container != TextureContainer::Dds
                || load_texture_dds(p4k, path, *flavor, *mip).is_none()
        })
        .map(|(path, flavor, mip)| match flavor {
            TextureFlavor::Generic => (
                crate::pipeline::png_cache_key(path, *mip, ""),
                crate::pipeline::load_diffuse_texture(p4k, path, *mip),
            ),
            TextureFlavor::Normal => (
                crate::pipeline::png_cache_key(path, *mip, "@n"),
                crate::pipeline::load_normal_texture(p4k, path, *mip),
            ),
            TextureFlavor::Roughness => (
                crate::pipeline::png_cache_key(path, *mip, "@r"),
                crate::pipeline::load_roughness_texture(p4k, path, *mip),
            ),
        })
        .collect();
    // Return the source-material memo too: the serial writer seeds its own
    // `mtl_cache` from it so each `.mtl` is parsed once per export, not again
    // during sidecar writing. `ddna_sources` feeds `prewarm_decomposed_roughness`.
    (png_cache, mtl_cache, ddna_sources.into_iter().collect())
}

/// Parallel pre-decode of the DDNA→roughness sources the decomposed writer will
/// process, returning a cache keyed by RAW `binding.path` (via the same
/// `normal_gloss_ddna_source_paths` enumerator the writer uses, so keys match
/// `export_ddna_roughness_asset_with_status`'s `source_path` exactly). Holds ONLY
/// the pure decode `Result`; the serial writer still performs all
/// `files`/`texture_cache`/`ddna_status_cache` inserts, so output is unchanged and
/// a cache miss simply decodes serially as before.
///
/// The source set comes from `prewarm_decomposed_textures`' canonical-material
/// walk (including layer submaterials — the former raw-material enumeration
/// missed both, ledger amendment-11). NOT filtered by `existing_asset_paths`:
/// the writer needs the decoded statistics for the sidecar status even when the
/// roughness PNG itself is skipped as already-existing.
pub(crate) fn prewarm_decomposed_roughness(
    p4k: &MappedP4k,
    sources: &[String],
    texture_mip: u32,
    texture_container: TextureContainer,
) -> RoughnessCache {
    use rayon::prelude::*;
    sources
        .par_iter()
        .map(|src| {
            (
                src.clone(),
                crate::pipeline::load_roughness_texture_status_result(
                    p4k,
                    src,
                    texture_mip,
                    texture_container,
                ),
            )
        })
        .collect()
}

fn texture_export_kind(flavor: TextureFlavor) -> &'static str {
    match flavor {
        TextureFlavor::Generic => "source",
        TextureFlavor::Normal => "source",
        TextureFlavor::Roughness => "derived_ddna_alpha",
    }
}

fn ddna_roughness_texture_ref(
    p4k: &MappedP4k,
    source_path: &str,
    export_path: String,
    container: TextureContainer,
) -> TextureExportRef {
    TextureExportRef {
        role: "roughness".to_string(),
        source_path: normalize_source_path(p4k, source_path),
        export_path,
        export_kind: texture_export_kind(TextureFlavor::Roughness).to_string(),
        texture_identity: None,
        alpha_semantic: None,
        alpha_channel: None,
        derived_from_texture_identity: ddna_texture_identity(source_path).map(str::to_string),
        derived_from_semantic: ddna_alpha_semantic(source_path, TextureSemanticRole::NormalGloss)
            .map(str::to_string),
        derived_from_channel: ddna_alpha_channel(source_path, TextureSemanticRole::NormalGloss)
            .map(str::to_string),
        value_channel: Some("r".to_string()),
        value_transform: Some(
            if container == TextureContainer::Dds {
                "identity"
            } else {
                "sqrt_one_minus"
            }
            .to_string(),
        ),
        packed_texture_format: Some(
            if container == TextureContainer::Dds {
                "smoothness"
            } else {
                "roughness_grayscale"
            }
            .to_string(),
        ),
        packed_channel_semantics: Some(if container == TextureContainer::Dds {
            BTreeMap::from([("r".into(), "smoothness".into())])
        } else {
            roughness_grayscale_channel_semantics()
        }),
        constant_channel_values: if container == TextureContainer::Dds {
            None
        } else {
            Some(roughness_grayscale_constant_channels())
        },
    }
}

fn roughness_grayscale_channel_semantics() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("r".to_string(), "roughness".to_string()),
        ("g".to_string(), "roughness".to_string()),
        ("b".to_string(), "roughness".to_string()),
        ("a".to_string(), "unused".to_string()),
    ])
}

fn roughness_grayscale_constant_channels() -> BTreeMap<String, String> {
    BTreeMap::from([("a".to_string(), "1.0".to_string())])
}

fn export_ddna_roughness_asset_with_status(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    ddna_status_cache: &mut HashMap<String, (Option<TextureExportRef>, TextureDerivationStatus)>,
    roughness_cache: &mut RoughnessCache,
    source_path: &str,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    texture_container: TextureContainer,
) -> (Option<TextureExportRef>, TextureDerivationStatus) {
    let Some(_) = ddna_texture_identity(source_path) else {
        return (
            None,
            ddna_roughness_derivation_status(
                p4k,
                source_path,
                "missing",
                Some("not_ddna_normal"),
                None,
                Some(texture_mip),
                None,
                Some("unavailable"),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
        );
    };

    // The derivation result — the exported ref AND the rich status metadata —
    // is a pure function of the source path (the mip is constant across one
    // export). Without this memo every sidecar referencing the same DDNA paid a
    // FULL mip-level decode + smoothness-statistics pass + PNG encode
    // (`load_roughness_texture_result` runs before the byte-level
    // `texture_cache` check because the status needs the decoded statistics),
    // which turned capital-ship exports from minutes into hours. Keyed by the
    // RAW source path so a cache hit replays exactly what an uncached repeat
    // call would have produced.
    if let Some(cached) = ddna_status_cache.get(source_path) {
        return cached.clone();
    }

    let normalized_source = normalize_source_path(p4k, source_path);
    let cache_key = texture_cache_key(
        &normalized_source,
        TextureFlavor::Roughness,
        texture_mip,
        texture_container,
    );
    // Consult the prewarmed pure-decode cache (keyed by RAW source path) before
    // decoding. This is the ONLY roughness_cache use — the `ddna_status_cache`
    // memo above and all `files`/`texture_cache` inserts below stay serial, so a
    // cache hit replays exactly what a cold decode would produce. The entry is
    // REMOVED on consumption (the status memo above short-circuits every repeat
    // touch of the same raw path) so the two decoded PNG buffers per source do
    // not stay resident for the rest of the write; a re-consult would fall back
    // to the identical serial decode.
    let result = match roughness_cache
        .remove(source_path)
        .unwrap_or_else(|| {
            crate::pipeline::load_roughness_texture_status_result(
                p4k,
                source_path,
                texture_mip,
                texture_container,
            )
        }) {
        Ok(loaded) => {
            let requested_path = texture_relative_path(
                p4k,
                source_path,
                TextureFlavor::Roughness,
                texture_mip,
                loaded.container,
            );
            let selected_mip = loaded.selected_mip;
            let requested_mip = loaded.requested_mip;
            let mip_selection = loaded.mip_selection;
            let alpha_mip_format = loaded.alpha_mip_format;
            let alpha_mip_layout = loaded.alpha_mip_layout;
            let width = loaded.width;
            let height = loaded.height;
            let alpha_mip_count = loaded.alpha_mip_count;
            let smoothness_min = loaded.smoothness_min;
            let smoothness_max = loaded.smoothness_max;
            let smoothness_mean = loaded.smoothness_mean;
            let roughness_min = loaded.roughness_min;
            let roughness_max = loaded.roughness_max;
            let roughness_mean = loaded.roughness_mean;
            let stored_path = if let Some(cached_path) = texture_cache.get(&cache_key) {
                cached_path.clone()
            } else {
                let stored_path = existing_asset(existing_asset_paths, &requested_path)
                    .unwrap_or_else(|| insert_binary_file(files, requested_path, loaded.package_bytes));
                texture_cache.insert(cache_key, stored_path.clone());
                stored_path
            };
            (
                Some(ddna_roughness_texture_ref(
                    p4k,
                    source_path,
                    stored_path.clone(),
                    loaded.container,
                )),
                ddna_roughness_derivation_status(
                    p4k,
                    source_path,
                    "exported",
                    None,
                    Some(stored_path),
                    Some(requested_mip),
                    Some(selected_mip),
                    Some(mip_selection),
                    Some(alpha_mip_format),
                    Some(alpha_mip_layout),
                    Some(width),
                    Some(height),
                    Some(alpha_mip_count),
                    smoothness_min,
                    smoothness_max,
                    smoothness_mean,
                    roughness_min,
                    roughness_max,
                    roughness_mean,
                ),
            )
        }
        Err(error) => (
            None,
            ddna_roughness_derivation_status(
                p4k,
                source_path,
                "missing",
                Some(error.as_str()),
                None,
                Some(texture_mip),
                None,
                Some("unavailable"),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
        ),
    };
    ddna_status_cache.insert(source_path.to_string(), result.clone());
    result
}

fn ddna_roughness_derivation_status(
    p4k: &MappedP4k,
    source_path: &str,
    status: &str,
    reason: Option<&str>,
    export_path: Option<String>,
    requested_mip: Option<u32>,
    selected_mip: Option<u32>,
    mip_selection: Option<&str>,
    alpha_mip_format: Option<&str>,
    alpha_mip_layout: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
    alpha_mip_count: Option<u32>,
    smoothness_min: Option<u8>,
    smoothness_max: Option<u8>,
    smoothness_mean: Option<u8>,
    roughness_min: Option<u8>,
    roughness_max: Option<u8>,
    roughness_mean: Option<u8>,
) -> TextureDerivationStatus {
    let container = if export_path
        .as_deref()
        .is_some_and(|path| path.ends_with(".dds"))
    {
        TextureContainer::Dds
    } else {
        TextureContainer::Png
    };
    TextureDerivationStatus {
        role: "roughness".to_string(),
        source_path: normalize_source_path(p4k, source_path),
        export_kind: texture_export_kind(TextureFlavor::Roughness).to_string(),
        texture_identity: None,
        derived_from_texture_identity: ddna_texture_identity(source_path).map(str::to_string),
        derived_from_semantic: ddna_alpha_semantic(source_path, TextureSemanticRole::NormalGloss)
            .map(str::to_string),
        derived_from_channel: ddna_alpha_channel(source_path, TextureSemanticRole::NormalGloss)
            .map(str::to_string),
        value_channel: Some("r".to_string()),
        value_transform: Some(
            if container == TextureContainer::Dds {
                "identity"
            } else {
                "sqrt_one_minus"
            }
            .to_string(),
        ),
        packed_texture_format: Some(
            if container == TextureContainer::Dds {
                "smoothness"
            } else {
                "roughness_grayscale"
            }
            .to_string(),
        ),
        packed_channel_semantics: Some(if container == TextureContainer::Dds {
            BTreeMap::from([("r".into(), "smoothness".into())])
        } else {
            roughness_grayscale_channel_semantics()
        }),
        constant_channel_values: if container == TextureContainer::Dds {
            None
        } else {
            Some(roughness_grayscale_constant_channels())
        },
        status: status.to_string(),
        reason: reason.map(str::to_string),
        export_path,
        requested_mip,
        selected_mip,
        mip_selection: mip_selection.map(str::to_string),
        alpha_mip_format: alpha_mip_format.map(str::to_string),
        alpha_mip_layout: alpha_mip_layout.map(str::to_string),
        width,
        height,
        alpha_mip_count,
        smoothness_min,
        smoothness_max,
        smoothness_mean,
        roughness_min,
        roughness_max,
        roughness_mean,
    }
}

pub(crate) fn string_value_to_json(value: &str) -> serde_json::Value {
    if value.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }
    if value.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }
    if let Ok(integer) = value.parse::<i64>() {
        return serde_json::json!(integer);
    }
    if let Ok(float) = value.parse::<f64>() {
        return serde_json::json!(float);
    }
    serde_json::json!(value)
}

/// Per-entity-type clip key for socpak interior animations. Different entity
/// types never collide (so their identically-named clips — e.g. every door's
/// `door_open` — no longer merge into one), while instances of the same
/// entity-type share a key (so they still merge into a single clip). The double
/// underscore separates the entity stem from the action unambiguously.
pub(crate) fn interior_clip_key(entity_stem: &str, clip_name: &str) -> String {
    format!("{entity_stem}__{clip_name}")
}

/// Human-readable panel label for a socpak interior animation: the title-cased
/// entity stem plus the title-cased clip action. Purely generic (split on `_`,
/// capitalise each token) — no asset-specific token stripping.
pub(crate) fn humanize_animation_label(entity_stem: &str, clip_name: &str) -> String {
    fn titlecase(value: &str) -> String {
        value
            .split('_')
            .filter(|token| !token.is_empty())
            .map(|token| {
                let mut chars = token.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    format!("{} — {}", titlecase(entity_stem), titlecase(clip_name))
}

pub(crate) fn merge_animation_channel_values(
    existing_value: &mut serde_json::Value,
    incoming_value: serde_json::Value,
    clip_name: &str,
    channel_key: &str,
) {
    // A channel entry is one channel or a flat list of variants. An incoming list joins
    // variant by variant, so a list never ends up nested inside a list.
    if let serde_json::Value::Array(incoming_variants) = incoming_value {
        for variant in incoming_variants {
            merge_animation_channel_values(existing_value, variant, clip_name, channel_key);
        }
        return;
    }
    if *existing_value == incoming_value {
        return;
    }

    if let Some(existing_variants) = existing_value.as_array_mut() {
        if !existing_variants
            .iter()
            .any(|variant| *variant == incoming_value)
        {
            existing_variants.push(incoming_value);
        }
        return;
    }

    let previous_value = existing_value.take();
    if previous_value == incoming_value {
        *existing_value = previous_value;
        return;
    }

    log::debug!(
        "[anim] duplicate channel '{}' for clip '{}' while merging skeleton outputs; preserving both variants",
        channel_key,
        clip_name
    );
    *existing_value = serde_json::Value::Array(vec![previous_value, incoming_value]);
}

/// Parse an animation channel bone-key (e.g. `"0x6B65934C"` or a decimal
/// string) into its raw CRC32 hash.
fn parse_animation_channel_hash(key: &str) -> Option<u32> {
    let trimmed = key.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }
    trimmed.parse::<u32>().ok()
}

/// Walk every channel variant in a `bones` map, invoking `f(bone_key, channel_obj)`.
fn for_each_animation_channel(
    clips: &mut [serde_json::Value],
    mut f: impl FnMut(&str, &mut serde_json::Map<String, serde_json::Value>),
) {
    for clip in clips {
        let Some(bones) = clip.get_mut("bones").and_then(|b| b.as_object_mut()) else {
            continue;
        };
        for (bone_key, channel_value) in bones.iter_mut() {
            if let Some(obj) = channel_value.as_object_mut() {
                f(bone_key, obj);
            } else if let Some(variants) = channel_value.as_array_mut() {
                for variant in variants {
                    if let Some(obj) = variant.as_object_mut() {
                        f(bone_key, obj);
                    }
                }
            }
        }
    }
}

/// Collect the bone-key hashes of every channel that still lacks a
/// `source_node_name` (i.e. the rig it was stamped with could not name it).
fn collect_unresolved_channel_hashes(
    clips: &[serde_json::Value],
) -> std::collections::HashSet<u32> {
    let mut unresolved = std::collections::HashSet::new();
    for clip in clips {
        let Some(bones) = clip.get("bones").and_then(|b| b.as_object()) else {
            continue;
        };
        for (bone_key, channel_value) in bones {
            let variants: Vec<&serde_json::Value> = match channel_value {
                serde_json::Value::Array(items) => items.iter().collect(),
                other => vec![other],
            };
            for variant in variants {
                let resolved = variant
                    .get("source_node_name")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty());
                if !resolved {
                    if let Some(hash) = parse_animation_channel_hash(bone_key) {
                        unresolved.insert(hash);
                    }
                }
            }
        }
    }
    unresolved
}

/// Owner of a channel hash among the entity's own rigs.
///
/// Because the hash is `crc32(node_name)`, a hash present in several rigs means
/// those rigs share a node with the *same name* — so the name is unambiguous
/// even when the owning CGA is not.
enum ChannelOwner {
    /// Exactly one rig owns the node: both `source_node_name` and
    /// `source_skeleton_path` are safe to rewrite.
    Unique { node_name: String, source_path: String },
    /// Several rigs contain a node with the same name (e.g. a generic `shutter_*`
    /// node shared by multiple door CGAs). The name is certain; the owning CGA
    /// is not, so only `source_node_name` is stamped.
    SharedName { node_name: String },
    /// A genuine hash collision between two *different* names — never guessed.
    Conflicting,
}

impl ChannelOwner {
    fn merge_candidate(&mut self, name: String, source_path: String) {
        match self {
            ChannelOwner::Unique { node_name, source_path: existing_path } => {
                if *node_name != name {
                    *self = ChannelOwner::Conflicting;
                } else if *existing_path != source_path {
                    // Same node name, different rig → name is certain, path is not.
                    *self = ChannelOwner::SharedName { node_name: name };
                }
                // else: exact same (name, rig) → no change.
            }
            ChannelOwner::SharedName { node_name } => {
                if *node_name != name {
                    *self = ChannelOwner::Conflicting;
                }
            }
            ChannelOwner::Conflicting => {}
        }
    }
}

/// Re-stamp animation channels that the root rig could not name with the
/// correct owning rig, chosen from the entity's *own* interior/child geometry.
///
/// Star Citizen ships keep their per-component animation tracks (doors, ladders,
/// beds, …) in a shared `.dba`. The root-skeleton extraction sweeps every block
/// (`include_unmatched`), so component blocks whose nodes are not in the root
/// NMC end up stamped with the exterior hull CGA and no `source_node_name`. This
/// pass resolves each such channel's CRC32 hash against the NMC/rig node names of
/// the interior + child CGAs we are already exporting, and rewrites
/// `source_node_name` + `source_skeleton_path` to the rig that actually owns the
/// node. It only fills genuinely-unresolved channels and never overrides a hash
/// owned by more than one rig, so it cannot mis-bind an already-correct track.
///
/// Returns the number of channels re-stamped.
fn restamp_unresolved_animation_channels<'a>(
    clips: &mut [serde_json::Value],
    p4k: &starbreaker_p4k::MappedP4k,
    rig_source_paths: impl IntoIterator<Item = &'a str>,
) -> usize {
    let unresolved = collect_unresolved_channel_hashes(clips);
    if unresolved.is_empty() {
        return 0;
    }

    // Build hash -> owner from the entity's own rigs, restricted to the hashes
    // that are actually unresolved so we never parse more than necessary.
    let mut owner_by_hash: std::collections::HashMap<u32, ChannelOwner> =
        std::collections::HashMap::new();
    let mut seen_paths: std::collections::HashSet<String> = std::collections::HashSet::new();

    for rig_path in rig_source_paths {
        if rig_path.is_empty() || !seen_paths.insert(rig_path.to_string()) {
            continue;
        }
        let p4k_path = crate::pipeline::datacore_path_to_p4k(rig_path);
        let Some(names) = p4k
            .entry_case_insensitive(&p4k_path)
            .and_then(|e| p4k.read(e).ok())
            .and_then(|data| crate::skeleton::parse_rig_node_names(&data))
        else {
            continue;
        };
        let normalized_source = normalize_source_path(p4k, rig_path);
        for name in names {
            let hash = crate::animation::bone_name_hash(&name);
            if !unresolved.contains(&hash) {
                continue;
            }
            match owner_by_hash.get_mut(&hash) {
                None => {
                    owner_by_hash.insert(
                        hash,
                        ChannelOwner::Unique {
                            node_name: name,
                            source_path: normalized_source.clone(),
                        },
                    );
                }
                Some(owner) => owner.merge_candidate(name, normalized_source.clone()),
            }
        }
    }

    if owner_by_hash.is_empty() {
        return 0;
    }

    apply_channel_owner_restamp(clips, &owner_by_hash)
}

/// Apply a hash→owner map to every still-unresolved channel. Pure (no I/O) so
/// it can be unit-tested. Only fills channels that lack a `source_node_name`
/// and whose hash has a unique owner.
fn apply_channel_owner_restamp(
    clips: &mut [serde_json::Value],
    owner_by_hash: &std::collections::HashMap<u32, ChannelOwner>,
) -> usize {
    let mut restamped = 0usize;
    for_each_animation_channel(clips, |bone_key, channel_obj| {
        let already_named = channel_obj
            .get("source_node_name")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty());
        if already_named {
            return;
        }
        let Some(hash) = parse_animation_channel_hash(bone_key) else {
            return;
        };
        match owner_by_hash.get(&hash) {
            Some(ChannelOwner::Unique { node_name, source_path }) => {
                channel_obj.insert(
                    "source_node_name".to_string(),
                    serde_json::Value::String(node_name.clone()),
                );
                channel_obj.insert(
                    "source_skeleton_path".to_string(),
                    serde_json::Value::String(source_path.clone()),
                );
                restamped += 1;
            }
            Some(ChannelOwner::SharedName { node_name }) => {
                // Name is certain across rigs; the owning CGA is not, so leave
                // the existing source_skeleton_path in place.
                channel_obj.insert(
                    "source_node_name".to_string(),
                    serde_json::Value::String(node_name.clone()),
                );
                restamped += 1;
            }
            Some(ChannelOwner::Conflicting) | None => {}
        }
    });
    clips.iter_mut().for_each(crate::animation::rig_sources::realign_channel_sources);
    restamped
}

fn hash_vec3(hasher: &mut std::collections::hash_map::DefaultHasher, values: &[f32; 3]) {
    values[0].to_bits().hash(hasher);
    values[1].to_bits().hash(hasher);
    values[2].to_bits().hash(hasher);
}

fn hash_finish_entry(
    hasher: &mut std::collections::hash_map::DefaultHasher,
    entry: &crate::mtl::TintPaletteFinishEntry,
) {
    entry.specular.is_some().hash(hasher);
    if let Some(specular) = entry.specular.as_ref() {
        hash_vec3(hasher, specular);
    }
    entry.glossiness.is_some().hash(hasher);
    if let Some(glossiness) = entry.glossiness {
        glossiness.to_bits().hash(hasher);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mtl;

    #[test]
    fn collect_unresolved_channel_hashes_collects_only_unnamed() {
        let clips = vec![serde_json::json!({
            "name": "door_open",
            "bones": {
                "0x00000001": { "has_rotation": true, "source_node_name": "shutter_15" },
                "0x00000002": { "has_rotation": true, "source_skeleton_path": "Exterior/Hull.cga" },
            }
        })];
        let unresolved = collect_unresolved_channel_hashes(&clips);
        assert!(!unresolved.contains(&1), "named channel must not be unresolved");
        assert!(unresolved.contains(&2), "channel without source_node_name is unresolved");
    }

    #[test]
    fn apply_channel_owner_restamp_handles_unique_shared_and_conflicting() {
        let mut clips = vec![serde_json::json!({
            "name": "door_open",
            "bones": {
                "0x00000002": { "has_rotation": true, "source_skeleton_path": "Exterior/Hull.cga" },
                "0x00000003": { "has_rotation": true, "source_skeleton_path": "Exterior/Hull.cga" },
                "0x00000005": { "has_rotation": true, "source_skeleton_path": "Exterior/Hull.cga" },
                "0x00000004": { "has_rotation": true, "source_node_name": "already" },
            }
        })];
        let mut owner = std::collections::HashMap::new();
        // Unique: one rig owns it → both fields rewritten.
        owner.insert(
            2u32,
            ChannelOwner::Unique {
                node_name: "lever_01".to_string(),
                source_path: "Interior/Bridge/Avionics_door.cga".to_string(),
            },
        );
        // SharedName: same node name in several door CGAs → name only, path kept.
        owner.insert(3u32, ChannelOwner::SharedName { node_name: "shutter_15".to_string() });
        // Conflicting: a genuine cross-name hash collision → never guessed.
        owner.insert(5u32, ChannelOwner::Conflicting);

        let restamped = apply_channel_owner_restamp(&mut clips, &owner);
        assert_eq!(restamped, 2);

        let bones = clips[0]["bones"].as_object().unwrap();
        // Unique owner: both fields rewritten to the owning interior CGA.
        assert_eq!(bones["0x00000002"]["source_node_name"], "lever_01");
        assert_eq!(
            bones["0x00000002"]["source_skeleton_path"],
            "Interior/Bridge/Avionics_door.cga"
        );
        // Shared name: name set, original skeleton path left untouched.
        assert_eq!(bones["0x00000003"]["source_node_name"], "shutter_15");
        assert_eq!(bones["0x00000003"]["source_skeleton_path"], "Exterior/Hull.cga");
        // Conflicting: left unresolved.
        assert!(bones["0x00000005"].get("source_node_name").is_none());
        // Already-named channel: untouched.
        assert_eq!(bones["0x00000004"]["source_node_name"], "already");
    }

    #[test]
    fn a_restamped_channel_moves_its_source_record_to_the_owning_rig() {
        let hull = |frames: u64| serde_json::json!({"skeleton_path": "Ship\\Hull.cga", "fps": 30, "frame_count": frames});
        let foot = serde_json::json!({"skeleton_path": "Data/Ship/Foot.chr", "fps": 30, "frame_count": 40});
        let on_hull = serde_json::json!({"source": 0, "source_skeleton_path": "Ship/Hull.cga"});
        let own_foot = serde_json::json!({"source": 1, "source_skeleton_path": "ship/foot.chr", "source_node_name": "toe"});
        let mut clips = vec![
            // Every channel belongs to the foot: the hull plays nothing in this clip.
            serde_json::json!({"sources": [hull(40)], "bones": {"0x2": on_hull, "0x3": [on_hull]}}),
            // One channel stays on the hull.
            serde_json::json!({"sources": [hull(40)], "bones": {"0x2": on_hull, "0x9": on_hull}}),
            // The foot already has an equal record of its own, spelt differently.
            serde_json::json!({"sources": [hull(40), {"skeleton_path": "Ship\\Foot.chr", "fps": 30, "frame_count": 40}],
                "bones": {"0x2": on_hull, "0x4": own_foot}}),
            // The foot's own animation has another length, so the timing stays apart.
            serde_json::json!({"sources": [hull(70), foot], "bones": {"0x2": on_hull, "0x4": own_foot}}),
            // A clip that was not merged has no `sources`, and gets none.
            serde_json::json!({"bones": {"0x2": {}}}),
        ];
        let owner = |name: &str| ChannelOwner::Unique {
            node_name: name.to_string(),
            source_path: "Data/Ship/Foot.chr".to_string(),
        };
        let owners = std::collections::HashMap::from([(2u32, owner("heel")), (3u32, owner("arch"))]);
        apply_channel_owner_restamp(&mut clips, &owners);

        assert_eq!(clips[0]["sources"], serde_json::json!([foot]));
        assert_eq!((&clips[0]["bones"]["0x2"]["source"], &clips[0]["bones"]["0x3"][0]["source"]), (&0.into(), &0.into()));

        assert_eq!(clips[1]["sources"], serde_json::json!([hull(40), foot]));
        assert_eq!((&clips[1]["bones"]["0x9"]["source"], &clips[1]["bones"]["0x2"]["source"]), (&0.into(), &1.into()));

        assert_eq!(clips[2]["sources"].as_array().unwrap().len(), 1);
        assert_eq!((&clips[2]["bones"]["0x2"]["source"], &clips[2]["bones"]["0x4"]["source"]), (&0.into(), &0.into()));

        let mut long_foot = foot.clone();
        long_foot["frame_count"] = 70.into();
        assert_eq!(clips[3]["sources"], serde_json::json!([foot, long_foot]));
        assert_eq!((&clips[3]["bones"]["0x4"]["source"], &clips[3]["bones"]["0x2"]["source"]), (&0.into(), &1.into()));

        assert!(clips[4].get("sources").is_none());
    }

    #[test]
    fn channel_owner_merge_demotes_to_shared_then_conflicting() {
        // Same name from a second rig → SharedName.
        let mut owner = ChannelOwner::Unique {
            node_name: "shutter_15".to_string(),
            source_path: "a.cga".to_string(),
        };
        owner.merge_candidate("shutter_15".to_string(), "b.cga".to_string());
        assert!(matches!(owner, ChannelOwner::SharedName { .. }));
        // A different name colliding on the same hash → Conflicting.
        owner.merge_candidate("totally_other".to_string(), "c.cga".to_string());
        assert!(matches!(owner, ChannelOwner::Conflicting));
    }

    #[test]
    fn merge_animation_channel_values_promotes_duplicates_to_variant_array() {
        let mut existing = serde_json::json!({"position": [[1.0, 2.0, 3.0]]});
        let incoming = serde_json::json!({"position": [[4.0, 5.0, 6.0]]});

        merge_animation_channel_values(
            &mut existing,
            incoming.clone(),
            "landing_gear_retract",
            "0x2522C378",
        );

        let arr = existing
            .as_array()
            .expect("channel entry should become a variant array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0], serde_json::json!({"position": [[1.0, 2.0, 3.0]]}));
        assert_eq!(arr[1], incoming);
    }

    #[test]
    fn merge_animation_channel_values_deduplicates_existing_variant_array() {
        let mut existing = serde_json::json!([
            {"position": [[1.0, 2.0, 3.0]]},
            {"position": [[4.0, 5.0, 6.0]]}
        ]);
        let incoming = serde_json::json!({"position": [[4.0, 5.0, 6.0]]});

        merge_animation_channel_values(
            &mut existing,
            incoming,
            "landing_gear_retract",
            "0x2522C378",
        );

        let arr = existing
            .as_array()
            .expect("channel entry should remain an array");
        assert_eq!(arr.len(), 2);
    }

    #[test]
    fn merge_animation_channel_values_joins_an_incoming_variant_list_flat() {
        let (a, b, c) = (
            serde_json::json!({"position": [[1.0, 2.0, 3.0]], "source": 0}),
            serde_json::json!({"position": [[4.0, 5.0, 6.0]], "source": 1}),
            serde_json::json!({"position": [[7.0, 8.0, 9.0]], "source": 1}),
        );
        // One channel meets a variant list: three variants, never a list inside a list.
        let mut existing = a.clone();
        merge_animation_channel_values(
            &mut existing,
            serde_json::json!([b.clone(), c.clone()]),
            "open",
            "0x1",
        );
        assert_eq!(existing, serde_json::json!([a.clone(), b.clone(), c.clone()]));
        // Two lists that share a variant: each distinct variant once, in merge order.
        let mut existing = serde_json::json!([a.clone(), b.clone()]);
        merge_animation_channel_values(
            &mut existing,
            serde_json::json!([b.clone(), c.clone()]),
            "open",
            "0x1",
        );
        assert_eq!(existing, serde_json::json!([a, b, c]));
    }

    pub(super) fn sample_submaterial() -> SubMaterial {
        SubMaterial {
            editable: Default::default(),
            cover: None,
            layers_without_file: Vec::new(),
            decal_alpha: None,
            name: "hull_panel".into(),
            shader: "LayerBlend_V2".into(),
            diffuse: [0.7, 0.7, 0.7],
            opacity: 1.0,
            alpha_test: 0.0,
            string_gen_mask: "%STENCIL_MAP%VERTCOLORS".into(),
            is_nodraw: false,
            specular: [0.04, 0.04, 0.04],
            shininess: 128.0,
            emissive: [0.0, 0.0, 0.0],
            glow: 0.0,
            surface_type: String::new(),
            diffuse_tex: Some("Objects/Ships/Test/hull_diff.dds".into()),
            normal_tex: Some("Objects/Ships/Test/hull_ddna.dds".into()),
            layers: vec![mtl::MatLayer {
                file_missing: false,
                name: "Primary".into(),
                path: "libs/materials/metal/test_layer.mtl".into(),
                sub_material: "paint".into(),
                authored_attributes: vec![mtl::AuthoredAttribute {
                    name: "CustomBlendMode".into(),
                    value: "Additive".into(),
                }],
                authored_child_blocks: vec![mtl::AuthoredBlock {
                    tag: "CustomAnimation".into(),
                    attributes: vec![mtl::AuthoredAttribute {
                        name: "Duration".into(),
                        value: "2.0".into(),
                    }],
                    children: Vec::new(),
                }],
                tint_color: [1.0, 0.5, 0.25],
                wear_tint: [0.2, 0.3, 0.4],
                palette_tint: 1,
                gloss_mult: 0.7,
                wear_gloss: 0.8,
                uv_tiling: 2.0,
                height_bias: 0.05,
                height_scale: 1.1,
                snapshot: Some(mtl::MatLayerSnapshot {
                    shader: "Layer".into(),
                    diffuse: [0.6, 0.6, 0.6],
                    specular: [0.1, 0.2, 0.3],
                    shininess: 233.0,
                    wear_specular_color: Some([0.7, 0.7, 0.7]),
                    wear_glossiness: Some(0.91),
                    surface_type: Some("metal_shell".into()),
                    metallic: 0.0,
                }),
                resolved_material: Some(mtl::ResolvedLayerMaterial {
                    name: "paint".into(),
                    shader: "Layer".into(),
                    shader_family: "Layer".into(),
                    authored_attributes: vec![mtl::AuthoredAttribute {
                        name: "MatTemplate".into(),
                        value: "layer_shell".into(),
                    }],
                    public_params: vec![mtl::PublicParam {
                        name: "WearGlossiness".into(),
                        value: "0.91".into(),
                    }],
                    authored_child_blocks: vec![mtl::AuthoredBlock {
                        tag: "VertexDeform".into(),
                        attributes: vec![mtl::AuthoredAttribute {
                            name: "DividerX".into(),
                            value: "0.5".into(),
                        }],
                        children: Vec::new(),
                    }],
                }),
            }],
            palette_tint: 2,
            texture_slots: vec![
                mtl::TextureSlotBinding {
                    slot: "TexSlot1".into(),
                    path: "Objects/Ships/Test/hull_diff.dds".into(),
                    is_virtual: false,
                },
                mtl::TextureSlotBinding {
                    slot: "TexSlot2".into(),
                    path: "Objects/Ships/Test/hull_ddna.dds".into(),
                    is_virtual: false,
                },
                mtl::TextureSlotBinding {
                    slot: "TexSlot7".into(),
                    path: "$TintPaletteDecal".into(),
                    is_virtual: true,
                },
            ],
            public_params: vec![mtl::PublicParam {
                name: "WearBlendBase".into(),
                value: "0.5".into(),
            }],
            authored_attributes: vec![mtl::AuthoredAttribute {
                name: "MtlFlags".into(),
                value: "524544".into(),
            }],
            authored_textures: vec![mtl::AuthoredTexture {
                slot: "TexSlot1".into(),
                path: "Objects/Ships/Test/hull_diff.dds".into(),
                is_virtual: false,
                attributes: vec![
                    mtl::AuthoredAttribute {
                        name: "Map".into(),
                        value: "TexSlot1".into(),
                    },
                    mtl::AuthoredAttribute {
                        name: "Used".into(),
                        value: "1".into(),
                    },
                ],
                child_blocks: vec![mtl::AuthoredBlock {
                    tag: "TexMod".into(),
                    attributes: vec![mtl::AuthoredAttribute {
                        name: "TileU".into(),
                        value: "2".into(),
                    }],
                    children: Vec::new(),
                }],
            }],
            authored_child_blocks: vec![mtl::AuthoredBlock {
                tag: "VertexDeform".into(),
                attributes: vec![mtl::AuthoredAttribute {
                    name: "DividerX".into(),
                    value: "0.5".into(),
                }],
                children: vec![mtl::AuthoredBlock {
                    tag: "WaveX".into(),
                    attributes: vec![mtl::AuthoredAttribute {
                        name: "Amp".into(),
                        value: "0.25".into(),
                    }],
                    children: Vec::new(),
                }],
            }],
        }
    }

    pub(super) fn sample_mesh(submeshes: Vec<crate::types::SubMesh>) -> Mesh {
        let index_count = submeshes
            .iter()
            .map(|submesh| submesh.first_index + submesh.num_indices)
            .max()
            .unwrap_or(0) as usize;
        Mesh {
            positions: Vec::new(),
            indices: (0..index_count as u32).collect(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes,
            model_min: [0.0, 0.0, 0.0],
            model_max: [0.0, 0.0, 0.0],
            scaling_min: [0.0, 0.0, 0.0],
            scaling_max: [0.0, 0.0, 0.0],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    fn sample_nmc(node_names: &[&str]) -> NodeMeshCombo {
        NodeMeshCombo {
            nodes: node_names
                .iter()
                .map(|name| crate::nmc::NmcNode {
                    name: (*name).to_string(),
                    parent_index: None,
                    world_to_bone: [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                    ],
                    bone_to_world: [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                    ],
                    scale: [1.0, 1.0, 1.0],
                    geometry_type: 0,
                    properties: Default::default(),
                })
                .collect(),
            material_indices: vec![0; node_names.len()],
        }
    }

    #[test]
    fn normalize_source_paths_keep_data_prefix_and_slashes() {
        assert_eq!(
            normalize_requested_source_path("Objects/Ships/Test/hull_diff.dds"),
            "Data/Objects/Ships/Test/hull_diff.dds"
        );
        assert_eq!(
            normalize_requested_source_path("Data\\Objects\\Ships\\Test\\hull_diff.dds"),
            "Data/Objects/Ships/Test/hull_diff.dds"
        );
    }

    #[test]
    fn an_engine_texture_exports_under_data() {
        // The export writes all assets under Data/. An engine texture keeps
        // its game path under it, as the shader graph engine textures do.
        assert_eq!(
            normalize_requested_source_path("Data/engineassets/textures/perlinnoise2d.dds"),
            "Data/Engine/engineassets/textures/perlinnoise2d.dds"
        );
        assert_eq!(
            export_rooted_source_path("Engine\\EngineAssets\\Textures\\perlinNoise2d.dds"),
            "Data/Engine/EngineAssets/Textures/perlinNoise2d.dds"
        );
        assert_eq!(
            export_rooted_source_path("Data\\Objects\\Ships\\Test\\hull_diff.dds"),
            "Data/Objects/Ships/Test/hull_diff.dds"
        );
        assert_eq!(
            texture_relative_path_from_normalized(
                &normalize_requested_source_path("engineassets/textures/perlinnoise2d.dds"),
                TextureFlavor::Generic,
                0,
                TextureContainer::Png
            ),
            "Data/Engine/engineassets/textures/perlinnoise2d_TEX0.png"
        );
    }

    #[test]
    fn texture_relative_paths_preserve_source_filenames() {
        assert_eq!(
            replace_extension(
                &normalize_requested_source_path("Objects/Ships/Test/hull_diff.dds"),
                ".png"
            ),
            "Data/Objects/Ships/Test/hull_diff.png"
        );
        assert_eq!(
            replace_extension(
                &normalize_requested_source_path("Objects/Ships/Test/hull_ddna.dds"),
                ".png"
            ),
            "Data/Objects/Ships/Test/hull_ddna.png"
        );
    }

    /// Item-2 invariant (case-canonicalization): the mesh-asset and material
    /// sidecar path builders must adopt the P4K-entry casing (the same
    /// authority `texture_relative_path` already uses), independent of the
    /// casing of the caller-supplied source string. Data-gated because there
    /// is no in-memory `MappedP4k` constructor — the only source of authentic
    /// P4K-entry casing is a real archive.
    #[test]
    #[ignore = "needs SC_DATA_P4K"]
    fn path_builders_use_p4k_entry_casing_regardless_of_input_case() {
        let Ok(p) = std::env::var("SC_DATA_P4K") else {
            return;
        };
        let p4k = MappedP4k::open(&p).expect("open SC_DATA_P4K");
        // A real .cgf whose entry name carries lowercase characters, so
        // uppercasing the input genuinely diverges from the P4K authority.
        let cgf = p4k
            .entries()
            .iter()
            .map(|e| e.name.replace('\\', "/"))
            .find(|n| n.to_ascii_lowercase().ends_with(".cgf") && n != &n.to_ascii_uppercase())
            .expect("a mixed-case .cgf entry");
        let canonical = normalize_source_path(&p4k, &cgf);
        let canonical_stem = replace_extension(&canonical, "");
        // Vary only the path *body*, preserving a strippable `Data/` prefix —
        // that is the shape real source strings take (a recognizable prefix,
        // arbitrary-cased interior). Uppercasing the prefix itself is a
        // separate `datacore_path_to_p4k` concern outside this invariant.
        let body = cgf.strip_prefix("Data/").expect("Data/ prefix");
        let upper = format!("Data/{}", body.to_ascii_uppercase());
        let lower = format!("Data/{}", body.to_ascii_lowercase());

        // Mesh asset builder: case-stable and P4K-authoritative.
        let m_up = mesh_asset_relative_path(&p4k, &upper, "n", 0, ExportFormat::Blend);
        let m_lo = mesh_asset_relative_path(&p4k, &lower, "n", 0, ExportFormat::Blend);
        assert_eq!(m_up, m_lo, "mesh asset path must be case-stable");
        assert!(
            m_up.starts_with(&canonical_stem),
            "mesh asset must adopt P4K-entry casing ({canonical_stem}), got {m_up}"
        );

        // Material sidecar builder: same authority; also encodes the mip and
        // is independent of the fallback name when a real source is supplied.
        let s_up = material_sidecar_relative_path(&p4k, &upper, "a", 0);
        let s_lo = material_sidecar_relative_path(&p4k, &lower, "b", 0);
        assert_eq!(
            s_up, s_lo,
            "material sidecar path must be case- and fallback-stable"
        );
        assert!(
            s_up.starts_with(&canonical_stem),
            "material sidecar must adopt P4K-entry casing ({canonical_stem}), got {s_up}"
        );
        let s_mip2 = material_sidecar_relative_path(&p4k, &cgf, "a", 2);
        assert!(s_up.ends_with("_TEX0.materials.json"), "mip suffix, got {s_up}");
        assert!(
            s_mip2.ends_with("_TEX2.materials.json"),
            "mip suffix, got {s_mip2}"
        );
        assert_ne!(s_up, s_mip2, "mip level must change the sidecar path");
    }

    #[test]
    fn roughness_texture_relative_path_marks_ddna_alpha_derivation() {
        assert_eq!(
            texture_relative_path_from_normalized(
                "Data/Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna.dds",
                TextureFlavor::Roughness,
                2,
                TextureContainer::Png,
            ),
            "Data/Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna_roughness_TEX2.png"
        );
        assert_eq!(
            texture_export_kind(TextureFlavor::Roughness),
            "derived_ddna_alpha"
        );
    }

    #[test]
    fn ddna_texture_identity_uses_filename_tokens() {
        assert_eq!(
            ddna_texture_identity("Data/Objects/Test/panel-ddna.tif"),
            Some("ddna_normal")
        );
        assert_eq!(
            ddna_texture_identity("Data/Objects/Test_ddna_cache/panel_diff.tif"),
            None
        );
    }

    #[test]
    fn normal_gloss_ddna_sources_include_semantic_slots_outside_texslot2() {
        let mut material = sample_submaterial();
        material.shader = "HardSurface".into();
        material.normal_tex = None;
        material.texture_slots = vec![mtl::TextureSlotBinding {
            slot: "TexSlot1".into(),
            path: "Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna.tif".into(),
            is_virtual: false,
        }];

        assert_eq!(
            normal_gloss_ddna_source_paths(&material),
            vec!["Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna.tif".to_string()]
        );
    }

    #[test]
    fn normal_gloss_ddna_sources_deduplicate_normalized_paths() {
        let mut material = sample_submaterial();
        material.shader = "HardSurface".into();
        material.normal_tex =
            Some("Data\\Objects\\FPS_Weapons\\Test\\brfl_fps_behr_p6lr_ddna.tif".into());
        material.texture_slots = vec![mtl::TextureSlotBinding {
            slot: "TexSlot1".into(),
            path: "Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna.tif".into(),
            is_virtual: false,
        }];

        assert_eq!(
            normal_gloss_ddna_source_paths(&material),
            vec!["Objects/FPS_Weapons/Test/brfl_fps_behr_p6lr_ddna.tif".to_string()]
        );
    }

    #[test]
    fn texture_cache_key_normalizes_case_by_flavor() {
        assert_eq!(
            texture_cache_key("Data/Objects/Test/PANEL_DDNA.dds", TextureFlavor::Roughness, 1, TextureContainer::Png),
            (
                "data/objects/test/panel_ddna.dds@mip1".to_string(),
                TextureFlavor::Roughness,
                TextureContainer::Png
            )
        );
        assert_ne!(
            texture_cache_key("Data/Objects/Test/PANEL_DDNA.dds", TextureFlavor::Normal, 1, TextureContainer::Png),
            texture_cache_key("Data/Objects/Test/PANEL_DDNA.dds", TextureFlavor::Roughness, 1, TextureContainer::Png)
        );
    }

    #[test]
    #[ignore = "needs SC_DATA_P4K"]
    fn prewarmed_roughness_matches_cold_and_emits_png() {
        let Ok(p) = std::env::var("SC_DATA_P4K") else {
            return;
        };
        let p4k = MappedP4k::open(&p).unwrap();
        // Pick a DDNA source that actually decodes so the PNG-emission assertion
        // is meaningful (a source that errors emits no roughness PNG on either path).
        let src = p4k
            .entries()
            .iter()
            .map(|e| e.name.clone())
            .find(|n| {
                n.to_ascii_lowercase().ends_with("_ddna.dds")
                    && crate::pipeline::load_roughness_texture_status_result(&p4k, n, 0,
                    TextureContainer::Png,
                ).is_ok()
            })
            .expect("a decodable ddna source");

        // Cold path: empty prewarm cache, writer decodes serially.
        let mut f0 = OutputFiles::new();
        let mut tc0 = HashMap::new();
        let mut sc0 = HashMap::new();
        let mut empty = RoughnessCache::new();
        let cold = export_ddna_roughness_asset_with_status(
            &mut f0, &p4k, &mut tc0, &mut sc0, &mut empty, &src, 0, None,
            TextureContainer::Png,
        );

        // Prewarmed path: cache pre-seeded with the pure decode result (the
        // status variant, exactly what `prewarm_decomposed_roughness` stores).
        let mut warm_cache: RoughnessCache = std::iter::once((
            src.clone(),
            crate::pipeline::load_roughness_texture_status_result(&p4k, &src, 0,
            TextureContainer::Png,
        ),
        ))
        .collect();
        let mut f1 = OutputFiles::new();
        let mut tc1 = HashMap::new();
        let mut sc1 = HashMap::new();
        let warm = export_ddna_roughness_asset_with_status(
            &mut f1, &p4k, &mut tc1, &mut sc1, &mut warm_cache, &src, 0, None,
            TextureContainer::Png,
        );

        assert_eq!(cold.0, warm.0, "exported ref must match the cold path");
        assert_eq!(cold.1, warm.1, "derivation status must match the cold path");
        let rel = texture_relative_path(&p4k, &src, TextureFlavor::Roughness, 0,
        TextureContainer::Png,
    );
        assert!(
            f1.contains_key(&rel),
            "roughness PNG must be inserted on the prewarmed path"
        );
        assert!(
            warm_cache.is_empty(),
            "the prewarmed entry must be consumed (drained) on first touch"
        );
    }

    #[test]
    #[ignore = "needs SC_DATA_P4K"]
    fn gobo_exr_export_accepts_datacore_style_paths() {
        let Ok(p) = std::env::var("SC_DATA_P4K") else {
            return;
        };
        let p4k = MappedP4k::open(&p).unwrap();
        // Find a BC6H gobo by probing `export_gobo_as_exr` itself with the
        // P4K-native (backslashed) entry name — that form resolves on both the
        // broken and fixed lookup — then assert the DataCore path style
        // (forward slashes, no `Data\` prefix) that `light.projector_texture`
        // actually carries also exports.
        let candidate = p4k
            .entries()
            .iter()
            .map(|e| e.name.clone())
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".dds") && (l.contains("gobo") || l.contains("projector"))
            })
            .find(|n| export_gobo_as_exr(&p4k, n, 0).is_some());
        let Some(name) = candidate else {
            panic!("no BC6H gobo/projector DDS found in this P4K — probe needs widening");
        };
        let datacore_style = name
            .strip_prefix("Data\\")
            .unwrap_or(&name)
            .replace('\\', "/");
        assert!(
            export_gobo_as_exr(&p4k, &datacore_style, 0).is_some(),
            "BC6H gobo '{datacore_style}' must export as EXR when addressed in DataCore path style"
        );
    }

    #[test]
    fn a_cdf_and_a_same_stem_cga_do_not_reuse_each_others_mesh_asset() {
        // LIVE has argo_atls_ikti.cdf and argo_atls_ikti.cga in one folder; a physics-enabled GLB export names the
        // CDF's asset (its model plus attachments and their colliders) by the CDF.
        // No mesh source claims a CDF's path either, whatever its name or folder.
        let cdf = "Data/Objects/Ships/Test/part.cdf";
        let path = |source| mesh_asset_path_for_source(source, 0, ExportFormat::Glb);
        for cga in [
            "Data/Objects/Ships/Test/part.cga",
            "Data/Objects/Ships/Test/part_cdf.cga",
            "Data/Objects/Ships/Test/part_LOD0_cdf.cga",
            "Data/Objects/Ships/Test/PART.CGA",
            "Data/Objects/Ships/Test/part/part.cga",
            "Data/Objects/Ships/Test/part_cdf/part.cga",
        ] {
            for (first, second) in [(cga, cdf), (cdf, cga)] {
                let existing = ExistingAssetPaths::from([(path(first).to_ascii_lowercase(), path(first))]);
                assert!(existing_asset(Some(&existing), &path(first)).is_some(), "{first} reuses its own asset");
                assert!(existing_asset(Some(&existing), &path(second)).is_none(), "{second} after {first}: {}", path(second));
            }
        }
        assert_eq!(path("Data/Objects/Ships/Test/part.cga"), "Data/Objects/Ships/Test/part_LOD0.glb", "a model's path is unchanged");
        // The file name keeps the `<stem>_LOD<n>` form the add-on strips to match a skeleton by stem.
        assert_eq!(path(cdf), "Data/Objects/Ships/Test/part.cdf/part_LOD0.glb");
    }

    #[test]
    fn a_mesh_inside_a_socpak_gets_valid_asset_paths() {
        // The doubled separator marks the `.socpak`; the source path keeps it, or the mesh is not found.
        let source = normalize_requested_source_path("Data\\ObjectContainers\\hangar_xltop_001\\\\Brush\\designer_0.cgf");
        assert_eq!(source, "Data/ObjectContainers/hangar_xltop_001//Brush/designer_0.cgf");

        let mesh = mesh_asset_path_for_source(&source, 1, ExportFormat::Blend);
        assert_eq!(mesh, "Data/ObjectContainers/hangar_xltop_001/Brush/designer_0_LOD1.blend");
        let sidecar = material_sidecar_path_for_source(&replace_extension(&source, ".mtl"), 2);
        assert_eq!(sidecar, "Data/ObjectContainers/hangar_xltop_001/Brush/designer_0_TEX2.materials.json");
        for path in [mesh, sidecar] {
            starbreaker_common::export_path::validate(&path).expect("a valid export path");
        }
    }

    #[test]
    fn insert_stem_suffix_handles_simple_and_compound_extensions() {
        // Simple extension: suffix lands before the dot.
        assert_eq!(
            insert_stem_suffix("Data/Objects/Test/hull.glb", "_LOD0"),
            "Data/Objects/Test/hull_LOD0.glb"
        );
        assert_eq!(
            insert_stem_suffix("Data/Textures/Test/hull_diff.png", "_TEX2"),
            "Data/Textures/Test/hull_diff_TEX2.png"
        );
        // Compound extension: suffix lands before the FIRST dot so the full
        // .materials.json suffix is preserved.
        assert_eq!(
            insert_stem_suffix("Data/Materials/Test/hull.materials.json", "_TEX1"),
            "Data/Materials/Test/hull_TEX1.materials.json"
        );
        // Directory segments with dots must not be disturbed.
        assert_eq!(
            insert_stem_suffix("Data/foo.bar/hull.glb", "_LOD3"),
            "Data/foo.bar/hull_LOD3.glb"
        );
    }

    #[test]
    fn decomposed_blend_exports_classify_blend_mesh_assets() {
        assert_eq!(
            mesh_asset_extension(ExportFormat::Blend),
            ".blend",
            "native decomposed Blend exports should request .blend mesh asset paths directly",
        );
        assert_eq!(
            classify_exported_file_kind("Data/Objects/Test/hull_LOD0.blend"),
            ExportedFileKind::MeshAsset,
        );
    }

    #[test]
    fn package_directory_name_encodes_lod_and_tex() {
        assert_eq!(
            package_directory_name("EntityClassDefinition.RSI_Aurora_Mk2", 0, 0),
            "RSI Aurora Mk2_LOD0_TEX0"
        );
        assert_eq!(
            package_directory_name("EntityClassDefinition.RSI_Aurora_Mk2", 2, 1),
            "RSI Aurora Mk2_LOD2_TEX1"
        );
    }

    #[test]
    fn normalize_package_subdir_filters_invalid_segments() {
        assert_eq!(normalize_package_subdir("ship"), Some("ship".to_string()));
        assert_eq!(
            normalize_package_subdir("vehicle/test"),
            Some("vehicle/test".to_string())
        );
        assert_eq!(
            normalize_package_subdir("../ship"),
            Some("ship".to_string())
        );
        assert_eq!(normalize_package_subdir(""), None);
    }

    #[test]
    fn ui_render_key_ignores_record_fields_but_tracks_draw_fields() {
        let base = UiBinding {
            binding_kind: "mfd".to_string(),
            canvas_guid: Some("guid-a".to_string()),
            helper_name: Some("screen_a".to_string()),
            ..Default::default()
        };
        // Same view fields, different non-view field (canvas_record_name, used
        // only for provenance) -> equal key.
        let mut same = base.clone();
        same.canvas_record_name = Some("SomeOtherRecordName".to_string());
        assert_eq!(ui_render_key(&base), ui_render_key(&same));
        // A different canvas GUID changes the draw.
        let mut different = base.clone();
        different.canvas_guid = Some("guid-b".to_string());
        assert_ne!(ui_render_key(&base), ui_render_key(&different));
    }

    #[test]
    fn ui_render_cache_reuses_success_and_failure_for_screen_record_fields() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Synthetic bindings. Only one field changes within each pair.
        let first = UiBinding {
            helper_name: Some("screen_a".into()),
            dashboard_view_index: Some(0),
            dashboard_screen_slot: Some(0),
            ..Default::default()
        };
        let variants = [
            UiBinding {
                helper_name: Some("screen_b".into()),
                ..first.clone()
            },
            UiBinding {
                dashboard_view_index: Some(1),
                ..first.clone()
            },
            UiBinding {
                dashboard_screen_slot: Some(1),
                ..first.clone()
            },
        ];
        let png = vec![1, 2, 3];
        let error = "synthetic draw failure";
        for second in &variants {
            for result in [Ok(png.clone()), Err(error.to_string())] {
                let calls = AtomicUsize::new(0);
                let cache = render_unique_ui_bindings(&[&first, second], |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    UiRenderOutcome::from_test_result(result.clone())
                });
                assert_eq!(calls.load(Ordering::Relaxed), 1);
                let mut paths = Vec::new();
                for binding in [&first, second] {
                    let outcome = cache.renders.get(&ui_render_key(binding)).unwrap().clone();
                    assert_eq!(outcome.result, result);
                    let (record, image) = finish_ui_binding_record(
                        binding,
                        "test_ship",
                        "",
                        "test_scene.json",
                        None,
                        &cache.brand_split_names,
                        outcome,
                    );
                    assert_eq!(record.helper_name, binding.helper_name);
                    assert_eq!(record.dashboard_view_index, binding.dashboard_view_index);
                    assert_eq!(record.dashboard_screen_slot, binding.dashboard_screen_slot);
                    if result.is_ok() {
                        let (path, bytes) = image.unwrap();
                        assert_eq!(record.generated_image_path.as_ref(), Some(&path));
                        assert_eq!(bytes, png);
                        paths.push(path);
                    } else {
                        assert_eq!(&record, binding);
                        assert!(image.is_none());
                    }
                }
                if result.is_ok() {
                    // Both records keep their generated paths. View/slot-only
                    // pairs already request the same file within one export.
                    assert_eq!(paths[0] == paths[1], first.helper_name == second.helper_name);
                }
            }
        }
    }

    #[test]
    fn prewarm_collects_distinct_slots_for_meshes_sharing_a_source_path() {
        // Synthetic meshes that reference the same unavailable source. Each
        // mesh supplies its own final slots when the file cannot be loaded.
        let source = "Data/Test/shared.mtl";
        let mut first = MtlFile {
            materials: vec![sample_submaterial()],
            source_path: Some(source.into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        first.materials[0].texture_slots.clear();
        let mut second = first.clone();
        second.materials[0].normal_tex = Some("Data/Test/second_ddna.dds".into());
        second.materials[0].texture_slots.push(mtl::TextureSlotBinding {
            slot: "TexSlot1".into(),
            path: "Data/Test/second_diff.dds".into(),
            is_virtual: false,
        });
        let assets = [
            (first, source.into(), "Data/Test/first.cgf".into()),
            (second, source.into(), "Data/Test/second.cgf".into()),
        ];
        let layer = crate::test_xml::encode(
            r#"<Material Name="paint" Shader="Layer"><Textures>
              <Texture Map="TexSlot1" File="Data/Test/layer_diff.dds"/>
            </Textures></Material>"#,
        );
        let fixture = super::texture_container_tests::fixture::archive_with_extra(vec![(
            r"Data\libs\materials\metal\test_layer.mtl",
            layer,
        )]);
        let requests = collect_prewarm_requests(&fixture.p4k, &assets, 1, &mut MtlCache::new());

        assert!(requests.textures.contains(&(
            "Objects/Ships/Test/hull_diff.dds".into(),
            TextureFlavor::Generic,
            1,
        )));
        assert!(requests.textures.contains(&(
            "Data/Test/second_diff.dds".into(),
            TextureFlavor::Generic,
            1,
        )));
        assert!(requests.textures.contains(&(
            "Objects/Ships/Test/hull_ddna.dds".into(),
            TextureFlavor::Normal,
            1,
        )));
        assert!(requests.textures.contains(&(
            "Data/Test/layer_diff.dds".into(),
            TextureFlavor::Generic,
            1,
        )));
        assert!(requests.ddna_sources.contains("Objects/Ships/Test/hull_ddna.dds"));
        assert!(requests.ddna_sources.contains("Data/Test/second_ddna.dds"));
    }

    #[test]
    fn material_default_is_exported_when_only_the_sidecar_variant_is_referenced() {
        let source = "Data/Objects/Test/component.mtl";
        let requested = "Data/Objects/Test/component_TEX0.materials.json";
        let mut files = OutputFiles::new();
        let first = insert_material_sidecar(
            &mut files, requested.into(), source.into(), serde_json::json!({"slots": [0]}),
        );
        let variant = insert_material_sidecar(
            &mut files, requested.into(), source.into(), serde_json::json!({"slots": [0, 1]}),
        );
        assert_ne!(first, variant);
        assert_eq!(files.material_sidecar_sources[&variant], source);

        let material = Arc::new(MtlFile {
            materials: vec![sample_submaterial()],
            source_path: Some(source.into()),
            merged: None,
            paint_override: None,
            material_set: crate::mtl::MaterialSetAuthoredData {
                attributes: vec![crate::mtl::AuthoredAttribute {
                    name: "DefaultPalette".into(),
                    value: "palettes/component_default".into(),
                }],
                ..Default::default()
            },
        });
        // A new export carries the source forward. A reused interior from a
        // prior TEX0 package can be reused by a TEX1 export.
        for sources in [&files.material_sidecar_sources, &HashMap::new()] {
            let mut palettes = BTreeMap::new();
            register_material_default_palettes(
                &mut palettes,
                sources,
                std::iter::once(variant.as_str()),
                |path| (path == source).then(|| material.clone()),
                |path| {
                    assert_eq!(path, "palettes/component_default");
                    Some(TintPalette::default())
                },
            );
            let manifest = build_palette_manifest_value(&palettes);
            assert_eq!(manifest["palettes"][0]["id"], "palette/component_default");
            assert_eq!(manifest["palettes"][0]["role"], "material_default");
        }
    }

    fn part(sidecar: &str, palette_id: Option<&str>) -> SceneInstanceRecord {
        SceneInstanceRecord {
            landing_gear_index: None,
            item_type: None,
            thruster_anim_driver: None,
            entity_name: sidecar.into(),
            geometry_path: String::new(),
            material_path: String::new(),
            mesh_asset: String::new(),
            material_sidecar: Some(sidecar.into()),
            palette_id: palette_id.map(Into::into),
            parent_node_name: None,
            parent_entity_name: None,
            source_transform_basis: None,
            local_transform_sc: None,
            resolved_no_rotation: false,
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            ui_bindings: Vec::new(),
        }
    }

    /// The root's palette does not hide the material default of a part without
    /// one, but it goes before the default of an interior placement. A part that
    /// wears the root's paint (`pipeline::root_paint`) carries the root's ID and
    /// must not bring its material default.
    #[test]
    fn a_part_without_a_palette_brings_its_material_default_also_under_a_root_palette() {
        let root = Some("palette/root");
        let children = [part("plain", None), part("wears_root_paint", root), part("own", Some("palette/own"))];
        let interiors = [InteriorContainerRecord {
            name: "interior".into(),
            parent_entity_name: None,
            parent_node_name: None,
            palette_id: None,
            container_transform: [[0.0; 4]; 4],
            placements: vec![InteriorPlacementRecord {
                cgf_path: String::new(),
                material_path: None,
                mesh_asset: String::new(),
                material_sidecar: Some("placement".into()),
                identity: Default::default(),
                ui_bindings: Vec::new(),
                transform: [[0.0; 4]; 4],
                palette_id: None,
            }],
            lights: Vec::new(),
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            room_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            proximity_sensors: Vec::new(),
        }];
        assert_eq!(material_default_sidecars(root, &children, &interiors), ["plain"]);
        assert_eq!(material_default_sidecars(None, &children, &interiors), ["plain", "placement"]);
    }

    /// A part can wear the ship's palette in the scene and none in a paint: the paint brings
    /// the hull another file, and the part keeps its own. `palettes.json` must then have the
    /// default of the kept file, or a reader takes a palette with a similar name.
    #[test]
    fn a_part_that_loses_its_palette_in_a_paint_brings_the_default_of_the_file_it_keeps() {
        let root = Some("palette/root");
        let children = [part("kept", root), part("replaced", root), part("not_in_the_paint", root)];
        let parts = BTreeSet::from([(0, None), (1, Some("brought".to_string()))]);
        assert_eq!(paint_default_sidecars(&parts, &children).collect::<Vec<_>>(), ["kept", "brought"]);
    }

    #[test]
    fn material_sidecar_json_preserves_phase_three_semantics() {
        let materials = MtlFile {
            materials: vec![sample_submaterial()],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: Some(crate::mtl::PaintOverrideInfo {
                paint_item_name: "paint_black_gold".into(),
                subgeometry_tag: "BlackGold".into(),
                subgeometry_index: 2,
                material_path: Some("Data/Objects/Ships/Test/hull_variant.mtl".into()),
            }),
            material_set: crate::mtl::MaterialSetAuthoredData {
                sub_materials: true,
                attributes: vec![crate::mtl::AuthoredAttribute {
                    name: "DefaultPalette".into(),
                    value: "vehicle_palette_test".into(),
                }],
                public_params: vec![crate::mtl::PublicParam {
                    name: "RootGlowScale".into(),
                    value: "2.0".into(),
                }],
                child_blocks: vec![crate::mtl::AuthoredBlock {
                    tag: "VertexDeform".into(),
                    attributes: vec![crate::mtl::AuthoredAttribute {
                        name: "DividerY".into(),
                        value: "0.25".into(),
                    }],
                    children: Vec::new(),
                }],
            },
        };
        let extracted = vec![ExtractedMaterialEntry {
            cover_slot_exports: None,
            slot_exports: vec![serde_json::json!({
                "slot": "TexSlot1",
                "role": "base_color",
                "is_virtual": false,
                "source_path": "Data/Objects/Ships/Test/hull_diff.dds",
                "export_path": "Data/Objects/Ships/Test/hull_diff.png",
                "export_kind": "source",
                "authored_attributes": [
                    {
                        "name": "Map",
                        "value": "TexSlot1",
                    },
                    {
                        "name": "Used",
                        "value": "1",
                    }
                ],
                "authored_child_blocks": [
                    {
                        "tag": "TexMod",
                        "attributes": [
                            {
                                "name": "TileU",
                                "value": "2",
                            }
                        ],
                        "children": [],
                    }
                ],
            })],
            direct_texture_exports: vec![TextureExportRef {
                role: "diffuse".into(),
                source_path: "Data/Objects/Ships/Test/hull_diff.dds".into(),
                export_path: "Data/Objects/Ships/Test/hull_diff.png".into(),
                export_kind: "source".into(),
                texture_identity: None,
                alpha_semantic: None,
                alpha_channel: None,
                derived_from_texture_identity: None,
                derived_from_semantic: None,
                derived_from_channel: None,
                value_channel: None,
                value_transform: None,
                packed_texture_format: None,
                packed_channel_semantics: None,
                constant_channel_values: None,
            }],
            layer_exports: vec![LayerTextureExport {
                source_material_path: "Data/libs/materials/metal/test_layer.mtl".into(),
                diffuse_export_path: Some("Data/libs/materials/metal/test_layer.png".into()),
                normal_export_path: Some("Data/libs/materials/metal/test_layer.png".into()),
                roughness_export_path: Some(
                    "Data/libs/materials/metal/test_layer_roughness_TEX0.png".into(),
                ),
                roughness_texture: Some(TextureExportRef {
                    role: "roughness".into(),
                    source_path: "Data/libs/materials/metal/test_layer_ddna.dds".into(),
                    export_path: "Data/libs/materials/metal/test_layer_roughness_TEX0.png".into(),
                    export_kind: "derived_ddna_alpha".into(),
                    texture_identity: None,
                    alpha_semantic: None,
                    alpha_channel: None,
                    derived_from_texture_identity: Some("ddna_normal".into()),
                    derived_from_semantic: Some("smoothness".into()),
                    derived_from_channel: Some("a".into()),
                    value_channel: Some("r".into()),
                    value_transform: Some("sqrt_one_minus".into()),
                    packed_texture_format: Some("roughness_grayscale".into()),
                    packed_channel_semantics: Some(roughness_grayscale_channel_semantics()),
                    constant_channel_values: Some(roughness_grayscale_constant_channels()),
                }),
                ddna_derivations: vec![TextureDerivationStatus {
                    role: "roughness".into(),
                    source_path: "Data/libs/materials/metal/test_layer_ddna.dds".into(),
                    export_kind: "derived_ddna_alpha".into(),
                    texture_identity: None,
                    derived_from_texture_identity: Some("ddna_normal".into()),
                    derived_from_semantic: Some("smoothness".into()),
                    derived_from_channel: Some("a".into()),
                    value_channel: Some("r".into()),
                    value_transform: Some("sqrt_one_minus".into()),
                    packed_texture_format: Some("roughness_grayscale".into()),
                    packed_channel_semantics: Some(roughness_grayscale_channel_semantics()),
                    constant_channel_values: Some(roughness_grayscale_constant_channels()),
                    status: "exported".into(),
                    reason: None,
                    export_path: Some(
                        "Data/libs/materials/metal/test_layer_roughness_TEX0.png".into(),
                    ),
                    requested_mip: Some(0),
                    selected_mip: Some(0),
                    mip_selection: Some("requested".into()),
                    alpha_mip_format: Some("bc4_unorm".into()),
                    alpha_mip_layout: Some("numbered_sibling".into()),
                    width: Some(256),
                    height: Some(128),
                    alpha_mip_count: Some(8),
                    smoothness_min: Some(12),
                    smoothness_max: Some(240),
                    smoothness_mean: Some(128),
                    roughness_min: Some(125),
                    roughness_max: Some(250),
                    roughness_mean: Some(180),
                }],
                slot_exports: vec![serde_json::json!({
                    "slot": "TexSlot3",
                    "role": "normal_gloss",
                    "is_virtual": false,
                    "source_path": "Data/libs/materials/metal/test_layer_ddna.dds",
                    "export_path": "Data/libs/materials/metal/test_layer.png",
                    "export_kind": "source",
                    "texture_identity": "ddna_normal",
                    "alpha_semantic": "smoothness",
                    "alpha_channel": "a",
                    "texture_transform": {
                        "attributes": {
                            "OffsetU": 0.25,
                            "OffsetV": 0.5,
                            "TileU": 2,
                            "TileV": 3
                        },
                        "offset": [0.25, 0.5],
                        "scale": [2.0, 3.0]
                    },
                })],
            }],
            derived_texture_exports: vec![TextureExportRef {
                role: "roughness".into(),
                source_path: "Data/libs/materials/metal/test_layer_ddna.dds".into(),
                export_path: "Data/libs/materials/metal/test_layer_roughness_TEX0.png".into(),
                export_kind: "derived_ddna_alpha".into(),
                texture_identity: None,
                alpha_semantic: None,
                alpha_channel: None,
                derived_from_texture_identity: Some("ddna_normal".into()),
                derived_from_semantic: Some("smoothness".into()),
                derived_from_channel: Some("a".into()),
                value_channel: Some("r".into()),
                value_transform: Some("sqrt_one_minus".into()),
                packed_texture_format: Some("roughness_grayscale".into()),
                packed_channel_semantics: Some(roughness_grayscale_channel_semantics()),
                constant_channel_values: Some(roughness_grayscale_constant_channels()),
            }],
            ddna_derivations: vec![TextureDerivationStatus {
                role: "roughness".into(),
                source_path: "Data/libs/materials/metal/test_layer_ddna.dds".into(),
                export_kind: "derived_ddna_alpha".into(),
                texture_identity: None,
                derived_from_texture_identity: Some("ddna_normal".into()),
                derived_from_semantic: Some("smoothness".into()),
                derived_from_channel: Some("a".into()),
                value_channel: Some("r".into()),
                value_transform: Some("sqrt_one_minus".into()),
                packed_texture_format: Some("roughness_grayscale".into()),
                packed_channel_semantics: Some(roughness_grayscale_channel_semantics()),
                constant_channel_values: Some(roughness_grayscale_constant_channels()),
                status: "missing".into(),
                reason: Some("missing_alpha_mips".into()),
                export_path: None,
                requested_mip: Some(0),
                selected_mip: None,
                mip_selection: Some("unavailable".into()),
                alpha_mip_format: None,
                alpha_mip_layout: None,
                width: None,
                height: None,
                alpha_mip_count: None,
                smoothness_min: None,
                smoothness_max: None,
                smoothness_mean: None,
                roughness_min: None,
                roughness_max: None,
                roughness_mean: None,
            }],
        }];

        let value = build_material_sidecar_value(
            &materials,
            "Data/Objects/Ships/Test/hull.mtl",
            "Data/Objects/Ships/Test/hull.materials.json",
            "Packages/ARGO MOLE/palettes.json",
            &extracted,
            &[0],
        );

        assert_eq!(
            value["source_material_path"],
            serde_json::json!("Data/Objects/Ships/Test/hull.mtl")
        );
        assert!(value.get("geometry_path").is_none());
        assert_eq!(
            value["authored_material_set"]["attributes"][0]["name"],
            serde_json::json!("DefaultPalette")
        );
        assert_eq!(
            value["authored_material_set"]["public_params"][0]["name"],
            serde_json::json!("RootGlowScale")
        );
        assert_eq!(
            value["authored_material_set"]["child_blocks"][0]["tag"],
            serde_json::json!("VertexDeform")
        );
        assert_eq!(
            value["paint_override"]["subgeometry_tag"],
            serde_json::json!("BlackGold")
        );
        assert_eq!(
            value["submaterials"][0]["blender_material_name"],
            serde_json::json!("hull:hull_panel")
        );
        assert_eq!(
            value["submaterials"][0]["shader_family"],
            serde_json::json!("LayerBlend_V2")
        );
        assert_eq!(
            value["submaterials"][0]["authored_attributes"][0]["name"],
            serde_json::json!("MtlFlags")
        );
        assert_eq!(
            value["submaterials"][0]["authored_public_params"][0]["name"],
            serde_json::json!("WearBlendBase")
        );
        assert_eq!(
            value["submaterials"][0]["authored_child_blocks"][0]["tag"],
            serde_json::json!("VertexDeform")
        );
        assert_eq!(
            value["submaterials"][0]["texture_slots"][0]["authored_child_blocks"][0]["tag"],
            serde_json::json!("TexMod")
        );
        assert_eq!(
            value["submaterials"][0]["palette_routing"]["material_channel"]["name"],
            serde_json::json!("secondary")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["palette_channel"]["name"],
            serde_json::json!("primary")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["name"],
            serde_json::json!("Primary")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["submaterial_name"],
            serde_json::json!("paint")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["resolved_material"]["shader_family"],
            serde_json::json!("Layer")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["resolved_material"]["authored_attributes"]
                [0]["name"],
            serde_json::json!("MatTemplate")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["resolved_material"]["authored_public_params"]
                [0]["name"],
            serde_json::json!("WearGlossiness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["resolved_material"]["authored_child_blocks"]
                [0]["tag"],
            serde_json::json!("VertexDeform")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["authored_attributes"][0]["name"],
            serde_json::json!("CustomBlendMode")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["authored_child_blocks"][0]["tag"],
            serde_json::json!("CustomAnimation")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["texture_slots"][0]["role"],
            serde_json::json!("normal_gloss")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["texture_slots"][0]["texture_identity"],
            serde_json::json!("ddna_normal")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["texture_slots"][0]["alpha_semantic"],
            serde_json::json!("smoothness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["texture_slots"][0]["alpha_channel"],
            serde_json::json!("a")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["texture_slots"][0]["texture_transform"]
                ["scale"],
            serde_json::json!([2.0, 3.0])
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_export_path"],
            serde_json::json!("Data/libs/materials/metal/test_layer_roughness_TEX0.png")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["role"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["export_kind"],
            serde_json::json!("derived_ddna_alpha")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["derived_from_texture_identity"],
            serde_json::json!("ddna_normal")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["derived_from_semantic"],
            serde_json::json!("smoothness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["derived_from_channel"],
            serde_json::json!("a")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["value_transform"],
            serde_json::json!("sqrt_one_minus")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["value_channel"],
            serde_json::json!("r")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["packed_texture_format"],
            serde_json::json!("roughness_grayscale")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["packed_channel_semantics"]
                ["r"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["packed_channel_semantics"]
                ["g"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["packed_channel_semantics"]
                ["b"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["roughness_texture"]["constant_channel_values"]
                ["a"],
            serde_json::json!("1.0")
        );
        let gloss_mult = value["submaterials"][0]["layer_manifest"][0]["gloss_mult"]
            .as_f64()
            .expect("gloss_mult should be numeric");
        assert!((gloss_mult - 0.7).abs() < 1e-6);
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["layer_snapshot"]["shader"],
            serde_json::json!("Layer")
        );
        let wear_glossiness =
            value["submaterials"][0]["layer_manifest"][0]["layer_snapshot"]["wear_glossiness"]
                .as_f64()
                .expect("wear_glossiness should be numeric");
        assert!((wear_glossiness - 0.91).abs() < 1e-6);
        assert_eq!(
            value["submaterials"][0]["public_params"]["WearBlendBase"],
            serde_json::json!(0.5)
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["role"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["export_kind"],
            serde_json::json!("derived_ddna_alpha")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["derived_from_texture_identity"],
            serde_json::json!("ddna_normal")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["derived_from_semantic"],
            serde_json::json!("smoothness")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["derived_from_channel"],
            serde_json::json!("a")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["value_transform"],
            serde_json::json!("sqrt_one_minus")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["value_channel"],
            serde_json::json!("r")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["packed_texture_format"],
            serde_json::json!("roughness_grayscale")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["packed_channel_semantics"]["r"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["packed_channel_semantics"]["g"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["derived_textures"][0]["constant_channel_values"]["a"],
            serde_json::json!("1.0")
        );
        assert_eq!(
            value["submaterials"][0]["ddna_derivations"][0]["status"],
            serde_json::json!("missing")
        );
        assert_eq!(
            value["submaterials"][0]["ddna_derivations"][0]["reason"],
            serde_json::json!("missing_alpha_mips")
        );
        assert_eq!(
            value["submaterials"][0]["ddna_derivations"][0]["requested_mip"],
            serde_json::json!(0)
        );
        assert_eq!(
            value["submaterials"][0]["ddna_derivations"][0]["mip_selection"],
            serde_json::json!("unavailable")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["status"],
            serde_json::json!("exported")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["value_transform"],
            serde_json::json!("sqrt_one_minus")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["value_channel"],
            serde_json::json!("r")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["packed_texture_format"],
            serde_json::json!("roughness_grayscale")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["packed_channel_semantics"]
                ["r"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["packed_channel_semantics"]
                ["g"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["packed_channel_semantics"]
                ["b"],
            serde_json::json!("roughness")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["constant_channel_values"]
                ["a"],
            serde_json::json!("1.0")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["requested_mip"],
            serde_json::json!(0)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["selected_mip"],
            serde_json::json!(0)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["mip_selection"],
            serde_json::json!("requested")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["width"],
            serde_json::json!(256)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["height"],
            serde_json::json!(128)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["alpha_mip_count"],
            serde_json::json!(8)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["alpha_mip_format"],
            serde_json::json!("bc4_unorm")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["alpha_mip_layout"],
            serde_json::json!("numbered_sibling")
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["smoothness_min"],
            serde_json::json!(12)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["smoothness_max"],
            serde_json::json!(240)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["smoothness_mean"],
            serde_json::json!(128)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["roughness_min"],
            serde_json::json!(125)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["roughness_max"],
            serde_json::json!(250)
        );
        assert_eq!(
            value["submaterials"][0]["layer_manifest"][0]["ddna_derivations"][0]["roughness_mean"],
            serde_json::json!(180)
        );
        assert_eq!(
            value["submaterials"][0]["virtual_inputs"][0],
            serde_json::json!("$TintPaletteDecal")
        );
    }

    #[test]
    fn material_sidecar_json_preserves_iridescence_support_fields() {
        let mut material = sample_submaterial();
        material.shader = "HardSurface".into();
        material.string_gen_mask = "%IRIDESCENCE".into();
        material.public_params = vec![crate::mtl::PublicParam {
            name: "IridescenceIntensity".into(),
            value: "0.75".into(),
        }];

        let materials = MtlFile {
            materials: vec![material],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let extracted = vec![ExtractedMaterialEntry {
            slot_exports: vec![serde_json::json!({
                "slot": "TexSlot10",
                "role": "iridescence",
                "is_virtual": false,
                "source_path": "Data/Objects/Ships/Test/hull_iridescence.dds",
                "export_path": "Data/Objects/Ships/Test/hull_iridescence.png",
                "export_kind": "source",
                "authored_attributes": [],
                "authored_child_blocks": [],
            })],
            direct_texture_exports: Vec::new(),
            layer_exports: Vec::new(),
            derived_texture_exports: Vec::new(),
            ddna_derivations: Vec::new(),
            cover_slot_exports: None,
        }];

        let value = build_material_sidecar_value(
            &materials,
            "Data/Objects/Ships/Test/hull.mtl",
            "Data/Objects/Ships/Test/hull.materials.json",
            "Packages/ARGO MOLE/palettes.json",
            &extracted,
            &[0],
        );

        assert_eq!(
            value["submaterials"][0]["decoded_feature_flags"]["has_iridescence"],
            serde_json::json!(true)
        );
        assert_eq!(
            value["submaterials"][0]["texture_slots"][0]["role"],
            serde_json::json!("iridescence")
        );
        assert_eq!(
            value["submaterials"][0]["public_params"]["IridescenceIntensity"],
            serde_json::json!(0.75)
        );
        assert_eq!(
            value["submaterials"][0]["authored_public_params"][0]["name"],
            serde_json::json!("IridescenceIntensity")
        );
    }

    #[test]
    fn material_sidecar_json_marks_screen_crt_from_pixel_layout_slot() {
        let mut material = sample_submaterial();
        material.shader = "UIPlane".into();
        material.texture_slots = vec![crate::mtl::TextureSlotBinding {
            slot: "TexSlot17".into(),
            path: "Data/EngineAssets/Textures/ScreenInterference/pixel_layout_crt.tif".into(),
            is_virtual: false,
        }];
        material.public_params = vec![
            crate::mtl::PublicParam {
                name: "PixelGridTilingX".into(),
                value: "300".into(),
            },
            crate::mtl::PublicParam {
                name: "PixelGridTilingY".into(),
                value: "120".into(),
            },
        ];

        let materials = MtlFile {
            materials: vec![material],
            source_path: Some("Data/Materials/UI/rtt_comms_opaque_hightech.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let extracted = vec![ExtractedMaterialEntry {
            slot_exports: vec![serde_json::json!({
                "slot": "TexSlot17",
                "role": "screen_pixel_layout",
                "is_virtual": false,
                "source_path": "Data/EngineAssets/Textures/ScreenInterference/pixel_layout_crt.tif",
                "export_path": null,
                "export_kind": "source",
                "authored_attributes": [],
                "authored_child_blocks": [],
            })],
            direct_texture_exports: Vec::new(),
            layer_exports: Vec::new(),
            derived_texture_exports: Vec::new(),
            ddna_derivations: Vec::new(),
            cover_slot_exports: None,
        }];

        let value = build_material_sidecar_value(
            &materials,
            "Data/Materials/UI/rtt_comms_opaque_hightech.mtl",
            "Data/Materials/UI/rtt_comms_opaque_hightech.materials.json",
            "Packages/ARGO MOLE/palettes.json",
            &extracted,
            &[0],
        );

        let effects = &value["submaterials"][0]["screen_effects"];
        assert_eq!(effects["apply_crt"], serde_json::json!(true));
        assert_eq!(effects["source"], serde_json::json!("screen_pixel_layout"));
        assert_eq!(effects["pixel_layout_slot"], serde_json::json!("TexSlot17"));
        assert_eq!(effects["pixel_grid_tiling"], serde_json::json!({"x": 300.0, "y": 120.0}));
    }

    #[test]
    fn texture_transform_json_extracts_texmod_scale_and_offset() {
        let value = texture_transform_json(&[crate::mtl::AuthoredBlock {
            tag: "TexMod".into(),
            attributes: vec![
                crate::mtl::AuthoredAttribute {
                    name: "TileU".into(),
                    value: "2".into(),
                },
                crate::mtl::AuthoredAttribute {
                    name: "TileV".into(),
                    value: "3".into(),
                },
                crate::mtl::AuthoredAttribute {
                    name: "OffsetU".into(),
                    value: "0.25".into(),
                },
                crate::mtl::AuthoredAttribute {
                    name: "OffsetV".into(),
                    value: "0.5".into(),
                },
            ],
            children: Vec::new(),
        }])
        .expect("structured texture transform");

        assert_eq!(value["scale"], serde_json::json!([2.0, 3.0]));
        assert_eq!(value["offset"], serde_json::json!([0.25, 0.5]));
        assert_eq!(value["attributes"]["TileU"], serde_json::json!(2));
    }

    #[test]
    fn duplicate_submaterial_names_get_stable_blender_suffixes() {
        let first = sample_submaterial();
        let mut second = sample_submaterial();
        second.shader = "Illum".into();
        second.palette_tint = 0;
        second.layers.clear();

        let materials = MtlFile {
            materials: vec![first, second],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let extracted = vec![
            ExtractedMaterialEntry::default(),
            ExtractedMaterialEntry::default(),
        ];

        let value = build_material_sidecar_value(
            &materials,
            "Data/Objects/Ships/Test/hull.mtl",
            "Data/Objects/Ships/Test/hull.materials.json",
            "Packages/ARGO MOLE/palettes.json",
            &extracted,
            &[0, 1],
        );

        assert_eq!(
            value["submaterials"][0]["blender_material_name"],
            serde_json::json!("hull:hull_panel_0")
        );
        assert_eq!(
            value["submaterials"][1]["blender_material_name"],
            serde_json::json!("hull:hull_panel_1")
        );
    }

    #[test]
    fn virtual_slot_source_paths_preserve_virtual_identifier() {
        let binding = SemanticTextureBinding {
            slot: "TexSlot7".into(),
            role: TextureSemanticRole::TintPaletteDecal,
            path: "$TintPaletteDecal".into(),
            is_virtual: true,
            authored_attributes: Vec::new(),
            authored_child_blocks: Vec::new(),
        };

        assert_eq!(slot_source_path(None, &binding), "$TintPaletteDecal");
    }

    #[test]
    fn livery_manifest_groups_scene_entries_by_shared_palette() {
        let mut records = BTreeMap::new();
        records.insert(
            "palette/test".to_string(),
            LiveryUsage {
                palette_id: "palette/test".to_string(),
                palette_source_name: Some("vehicle.palette.test".to_string()),
                entity_names: ["child_a".to_string(), "child_b".to_string()]
                    .into_iter()
                    .collect(),
                material_sidecars: [
                    "Data/Objects/A.materials.json".to_string(),
                    "Data/Objects/B.materials.json".to_string(),
                ]
                .into_iter()
                .collect(),
            },
        );

        let value = build_livery_manifest_value(&records);
        assert_eq!(
            value["liveries"][0]["palette_source_name"],
            serde_json::json!("vehicle.palette.test")
        );
        assert_eq!(
            value["liveries"][0]["entity_names"]
                .as_array()
                .map(|items| items.len()),
            Some(2)
        );
        assert_eq!(
            value["liveries"][0]["material_sidecars"]
                .as_array()
                .map(|items| items.len()),
            Some(2)
        );
    }

    #[test]
    fn no_palette_default_is_one_record_with_its_own_role() {
        let game_record = |name: &str| {
            Some(TintPalette { source_name: Some(name.into()), primary: [0.25; 3], ..Default::default() })
        };
        let ship = TintPalette { source_name: Some("test_ship".into()), ..Default::default() };
        // With and without a part that already uses the same record.
        for used_by_a_part in [false, true] {
            let mut records = BTreeMap::new();
            register_palette(&mut records, &ship);
            if used_by_a_part {
                register_palette(&mut records, &game_record("default").unwrap());
            }
            register_no_palette_default(&mut records, game_record);

            let value = build_palette_manifest_value(&records);
            let palettes = value["palettes"].as_array().unwrap();
            assert_eq!(palettes.len(), 2);
            assert_eq!(palettes[0]["id"], "palette/default");
            assert_eq!(palettes[0]["role"], "no_palette_default");
            assert_eq!(palettes[0]["primary"], serde_json::json!([0.25, 0.25, 0.25]));
            assert!(palettes[1].get("role").is_none(), "{:#}", palettes[1]);
        }
    }

    /// Live data (skips without `Data.p4k`): the name finds the record itself,
    /// not a `*_default` one. Primary is brighter than secondary, than tertiary.
    #[test]
    fn live_no_palette_default_is_read_from_datacore() {
        let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
        let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb).unwrap();
        let mut records = BTreeMap::new();
        register_no_palette_default(&mut records, |name| {
            crate::pipeline::resolve_tint_palette_path(&db, name)
        });
        let palette = &records["palette/default"].palette;
        assert!(palette.primary[0] > palette.secondary[0], "{palette:?}");
        assert!(palette.secondary[0] > palette.tertiary[0], "{palette:?}");
    }

    #[test]
    fn palette_manifest_preserves_shared_palette_ids() {
        let mut records = BTreeMap::new();
        let palette = TintPalette {
            source_name: Some("vehicle.palette.test".into()),
            display_name: Some("Vehicle Palette Test".into()),
            primary: [0.1, 0.2, 0.3],
            secondary: [0.3, 0.2, 0.1],
            tertiary: [0.4, 0.5, 0.6],
            glass: [0.6, 0.7, 0.8],
            decal_color_r: Some([0.7, 0.6, 0.5]),
            decal_color_g: Some([0.4, 0.5, 0.6]),
            decal_color_b: Some([0.1, 0.2, 0.3]),
            decal_texture: Some("Data/Textures/branding/test_decal.png".into()),
            finish: crate::mtl::TintPaletteFinish {
                primary: crate::mtl::TintPaletteFinishEntry {
                    specular: Some([0.9, 0.8, 0.7]),
                    glossiness: Some(0.42),
                },
                ..Default::default()
            },
        };
        let palette_id = register_palette(&mut records, &palette);

        let value = build_palette_manifest_value(&records);
        assert_eq!(palette_id, "palette/vehicle_palette_test");
        assert_eq!(
            value["palettes"][0]["id"],
            serde_json::json!("palette/vehicle_palette_test")
        );
        assert_eq!(
            value["palettes"][0]["source_name"],
            serde_json::json!("vehicle.palette.test")
        );
        assert_eq!(
            value["palettes"][0]["display_name"],
            serde_json::json!("Vehicle Palette Test")
        );
        assert_eq!(
            value["palettes"][0]["glass"]
                .as_array()
                .map(|items| items.len()),
            Some(3)
        );
        assert_eq!(
            value["palettes"][0]["decal"]["source_path"],
            serde_json::json!("Data/Textures/branding/test_decal.png")
        );
        assert_eq!(
            value["palettes"][0]["decal"]["red"]
                .as_array()
                .map(|items| items.len()),
            Some(3)
        );
        let specular = value["palettes"][0]["finish"]["primary"]["specular"]
            .as_array()
            .expect("primary finish specular should be an array");
        assert_eq!(specular.len(), 3);
        assert!((specular[0].as_f64().unwrap() - 0.9).abs() < 1e-6);
        assert!((specular[1].as_f64().unwrap() - 0.8).abs() < 1e-6);
        assert!((specular[2].as_f64().unwrap() - 0.7).abs() < 1e-6);
        let glossiness = value["palettes"][0]["finish"]["primary"]["glossiness"]
            .as_f64()
            .expect("primary finish glossiness should be numeric");
        assert!((glossiness - 0.42).abs() < 1e-6);
    }

    #[test]
    fn paint_variant_palette_manifest_uses_variant_palette_id() {
        let mut records = BTreeMap::new();
        let variant = crate::mtl::PaintVariant {
            subgeometry_tag: "Paint_Vulture_coramor_2956_purple_pink_green_iridecence".into(),
            palette_id: Some("palette/vulture_coramor_2956_purple_pink_green_iridecence".into()),
            palette: Some(TintPalette {
                source_name: Some("coramor_2956_purple_pink_green_iridecence".into()),
                display_name: Some("Vulture Heartthrob Livery".into()),
                primary: [0.1, 0.2, 0.3],
                secondary: [0.3, 0.2, 0.1],
                tertiary: [0.4, 0.5, 0.6],
                glass: [0.6, 0.7, 0.8],
                decal_color_r: None,
                decal_color_g: None,
                decal_color_b: None,
                decal_texture: None,
                finish: crate::mtl::TintPaletteFinish::default(),
            }),
            display_name: Some("Vulture Heartthrob Livery".into()),
            material_path: None,
            materials: None,
            parts: Vec::new(),
            is_equipped: false,
        };

        let palette_id = register_paint_variant_palette(&mut records, &variant)
            .expect("paint variant palette should register");

        let value = build_palette_manifest_value(&records);
        assert_eq!(
            palette_id,
            "palette/vulture_coramor_2956_purple_pink_green_iridecence"
        );
        assert_eq!(
            value["palettes"][0]["id"],
            serde_json::json!("palette/vulture_coramor_2956_purple_pink_green_iridecence")
        );
        assert_eq!(
            value["palettes"][0]["source_name"],
            serde_json::json!("coramor_2956_purple_pink_green_iridecence")
        );
        assert_eq!(
            value["palettes"][0]["display_name"],
            serde_json::json!("Vulture Heartthrob Livery")
        );
    }

    #[test]
    fn material_source_request_prefers_loaded_source_path() {
        let materials = MtlFile {
            materials: Vec::new(),
            source_path: Some("Data\\Objects\\Ships\\Test\\canonical.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };

        let path = material_source_request(
            &materials,
            "Data/objects/ships/test/canonical",
            "Data/Objects/Ships/Test/hull.skin",
        );

        assert_eq!(path, "Data\\Objects\\Ships\\Test\\canonical.mtl");
    }

    #[test]
    fn material_source_request_adds_missing_mtl_extension() {
        let materials = MtlFile {
            materials: Vec::new(),
            source_path: None,
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };

        let path = material_source_request(
            &materials,
            "Data/objects/ships/test/canonical",
            "Data/Objects/Ships/Test/hull.skin",
        );

        assert_eq!(path, "Data/objects/ships/test/canonical.mtl");
    }

    #[test]
    fn decomposed_material_view_excludes_nodraw_and_renumbers_submeshes() {
        let mut nodraw = sample_submaterial();
        nodraw.name = "proxy".into();
        nodraw.shader = "NoDraw".into();
        nodraw.is_nodraw = true;

        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let mut glass = sample_submaterial();
        glass.name = "glass".into();
        glass.shader = "GlassPBR".into();

        let materials = MtlFile {
            materials: vec![nodraw, hull, glass],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("proxy".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("glass".into()),
                material_id: 2,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 1,
                source_material_id: None,
                first_index: 6,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
        ]);

        let view = build_decomposed_material_view(&mesh, Some(&materials), None, false, true, &BTreeSet::new());
        let filtered_materials = view.sidecar_materials.expect("filtered sidecar materials");
        let glb_materials = view.glb_materials.expect("filtered glb materials");

        assert_eq!(filtered_materials.materials.len(), 2);
        assert_eq!(
            filtered_materials
                .materials
                .iter()
                .map(|material| material.name.as_str())
                .collect::<Vec<_>>(),
            vec!["hull", "glass"]
        );
        assert_eq!(glb_materials.materials.len(), 2);
        assert_eq!(view.mesh.submeshes.len(), 2);
        assert_eq!(
            view.mesh
                .submeshes
                .iter()
                .map(|submesh| submesh.material_id)
                .collect::<Vec<_>>(),
            vec![1, 0]
        );
    }

    #[test]
    fn decomposed_material_view_drops_unused_proxy_after_helper_filter() {
        let mut proxy = sample_submaterial();
        proxy.name = "proxy".into();
        proxy.shader = "Illum".into();
        proxy.is_nodraw = false;

        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let mut decal = sample_submaterial();
        decal.name = "decal".into();

        let materials = MtlFile {
            materials: vec![proxy, hull, decal],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("proxy".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 1,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 1,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("decal".into()),
                material_id: 2,
                source_material_id: None,
                first_index: 6,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
        ]);
        let nmc = sample_nmc(&["body", "proxy_mount"]);

        let view = build_decomposed_material_view(&mesh, Some(&materials), Some(&nmc), false, true, &BTreeSet::new());
        let sidecar = view.sidecar_materials.expect("sidecar materials");
        let glb_materials = view.glb_materials.expect("glb materials (used-only)");

        // Phase 58: sidecar holds the FULL non-hidden set (all 3 — none are hidden/NoDraw).
        assert_eq!(sidecar.materials.len(), 3);
        assert_eq!(
            sidecar
                .materials
                .iter()
                .map(|material| material.name.as_str())
                .collect::<Vec<_>>(),
            vec!["proxy", "hull", "decal"]
        );
        // Original indices are identity (no hidden materials).
        assert_eq!(view.sidecar_original_indices, vec![0u32, 1u32, 2u32]);

        // GLB receives only the used-material compacted set (proxy is excluded by NMC).
        assert_eq!(glb_materials.materials.len(), 2);
        assert_eq!(
            glb_materials
                .materials
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            vec!["hull", "decal"]
        );
        assert_eq!(view.mesh.submeshes.len(), 2);
        assert_eq!(
            view.mesh
                .submeshes
                .iter()
                .map(|submesh| submesh.material_id)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
    }

    #[test]
    fn decomposed_material_view_preserves_materials_when_nmc_has_no_nodes() {
        let mut hull = sample_submaterial();
        hull.name = "hull".into();
        let mut trim = sample_submaterial();
        trim.name = "trim".into();

        let materials = MtlFile {
            materials: vec![hull, trim],
            source_path: Some("Data/Objects/Ships/Test/interior.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("trim".into()),
                material_id: 1,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
        ]);
        let empty_nmc = NodeMeshCombo {
            nodes: Vec::new(),
            material_indices: Vec::new(),
        };

        let view =
            build_decomposed_material_view(&mesh, Some(&materials), Some(&empty_nmc), false, true, &BTreeSet::new());

        assert_eq!(view.mesh.submeshes.len(), 2);
        assert_eq!(
            view.mesh
                .submeshes
                .iter()
                .map(|submesh| submesh.material_id)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert!(view.glb_nmc.is_none());
    }

    #[test]
    fn decomposed_material_view_drops_out_of_range_submeshes_without_restoring_hidden_materials() {
        let mut nodraw = sample_submaterial();
        nodraw.name = "proxy_shield".into();
        nodraw.shader = "NoDraw".into();
        nodraw.is_nodraw = true;

        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let materials = MtlFile {
            materials: vec![nodraw, hull],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("proxy_shield".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("broken".into()),
                material_id: 9,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 1,
                source_material_id: None,
                first_index: 6,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
        ]);

        let view = build_decomposed_material_view(&mesh, Some(&materials), None, false, true, &BTreeSet::new());
        let filtered_materials = view.sidecar_materials.expect("filtered sidecar materials");
        let glb_materials = view.glb_materials.expect("filtered glb materials");

        assert_eq!(filtered_materials.materials.len(), 1);
        assert_eq!(filtered_materials.materials[0].name, "hull");
        assert_eq!(glb_materials.materials.len(), 1);
        assert_eq!(view.mesh.submeshes.len(), 1);
        assert_eq!(view.mesh.submeshes[0].material_id, 0);
        assert_eq!(
            view.mesh.submeshes[0].material_name.as_deref(),
            Some("hull")
        );
    }

    #[test]
    fn decomposed_material_view_preserves_shield_named_submeshes_by_default() {
        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let materials = MtlFile {
            materials: vec![hull],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 1,
            },
        ]);
        let nmc = sample_nmc(&["body", "shield_geo"]);

        let filtered =
            build_decomposed_material_view(&mesh, Some(&materials), Some(&nmc), false, false, &BTreeSet::new());
        assert_eq!(filtered.mesh.submeshes.len(), 2);
        assert_eq!(
            filtered.glb_nmc.as_ref().map(|combo| combo.nodes.len()),
            Some(2)
        );
    }

    #[test]
    fn decomposed_material_view_preserves_sheild_named_submeshes_by_default() {
        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let materials = MtlFile {
            materials: vec![hull],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 0,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 1,
            },
        ]);
        let nmc = sample_nmc(&["body", "sheild_arm_a_geo"]);

        let filtered =
            build_decomposed_material_view(&mesh, Some(&materials), Some(&nmc), false, false, &BTreeSet::new());
        assert_eq!(filtered.mesh.submeshes.len(), 2);
        assert_eq!(
            filtered.glb_nmc.as_ref().map(|combo| combo.nodes.len()),
            Some(2)
        );
    }

    #[test]
    fn decomposed_material_view_preserves_non_excluded_helper_nodes_without_submeshes() {
        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let materials = MtlFile {
            materials: vec![hull],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("hull".into()),
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);
        let nmc = sample_nmc(&["body", "hardpoint_weapon_mining"]);

        let filtered =
            build_decomposed_material_view(&mesh, Some(&materials), Some(&nmc), false, false, &BTreeSet::new());

        assert_eq!(filtered.mesh.submeshes.len(), 1);
        assert_eq!(
            filtered.glb_nmc.as_ref().map(|combo| combo.nodes.len()),
            Some(2)
        );
        assert_eq!(
            filtered
                .glb_nmc
                .as_ref()
                .and_then(|combo| combo.nodes.get(1))
                .map(|node| node.name.as_str()),
            Some("hardpoint_weapon_mining")
        );
    }

    #[test]
    fn ui_export_stamp_written_when_generated_ui_files_exist() {
        let mut files = OutputFiles::new();
        insert_binary_file(
            &mut files,
            "Data/UI/Generated/ship/test/Test/screen.png".to_string(),
            vec![0u8],
        );
        insert_ui_export_stamp(&mut files, "Packages/Synthetic", "synthetic-build", "synthetic-entity", &ExportOptions::default()).unwrap();
        // Each package carries its own stamp: ships exported to one root share
        // Data/, so a stamp there was overwritten by every later export.
        assert!(!files.contains_key("Data/UI/Generated/.export_stamp.json"), "not in the shared Data/ tree");
        let stamp = files
            .get("Packages/Synthetic/.export_stamp.json")
            .expect("stamp written in the package");
        let value: serde_json::Value = serde_json::from_slice(&stamp).expect("stamp parses");
        assert_eq!(value["schema_version"], 2);
        assert_eq!(value["archive_build_id"], "synthetic-build");
        assert_eq!(value["exporter"]["source_sha256"], crate::export_stamp::SOURCE_SHA256);
        assert!(value["generated_files"]["Data/UI/Generated/ship/test/Test/screen.png"].is_string());
        assert!(value.get("written_at_epoch_s").is_none());
    }

    #[test]
    fn ui_export_stamp_skipped_without_generated_ui_files() {
        let mut files = OutputFiles::new();
        insert_binary_file(
            &mut files,
            "Packages/Test/scene.json".to_string(),
            b"{}".to_vec(),
        );
        insert_ui_export_stamp(&mut files, "Packages/Test", "synthetic-build", "synthetic-entity", &ExportOptions::default()).unwrap();
        assert!(!files.contains_key("Packages/Test/.export_stamp.json"));
    }

    #[test]
    fn output_files_canonicalizes_segment_case_from_first_insert() {
        let mut of = OutputFiles::new();
        // First insert establishes "Data/Foo" casing.
        of.insert_canonical("Data/Foo/a.bin".to_string(), vec![1]);
        // A later path with different case on existing segments adopts the first casing.
        let p = of.insert_canonical("data/foo/b.bin".to_string(), vec![2]);
        assert_eq!(p, "Data/Foo/b.bin");
        // Identical bytes at an existing path dedupe to that path.
        let p2 = of.insert_canonical("Data/Foo/a.bin".to_string(), vec![1]);
        assert_eq!(p2, "Data/Foo/a.bin");
        assert_eq!(of.len(), 2);
    }

    #[test]
    fn insert_binary_file_reuses_identical_content_and_hashes_collisions() {
        let mut files = OutputFiles::new();
        let first = insert_binary_file(&mut files, "scene.json".to_string(), b"a".to_vec());
        let second = insert_binary_file(&mut files, "scene.json".to_string(), b"a".to_vec());
        let third = insert_binary_file(&mut files, "scene.json".to_string(), b"b".to_vec());

        assert_eq!(first, "scene.json");
        assert_eq!(second, "scene.json");
        assert_ne!(third, "scene.json");
        assert_eq!(files.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn stream_writer_rejects_linked_directories() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("Data")).unwrap();

        let files = OutputFiles::with_stream_root(Some(root.path().to_path_buf()));
        assert!(files.stream_write("Data/texture.png", b"bytes").is_err());
        assert!(!other.path().join("texture.png").exists());
    }

    #[test]
    fn streamed_inserts_write_to_disk_and_keep_dedup_semantics() {
        let root = std::env::temp_dir().join(format!(
            "sb_stream_test_{}_{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("t").replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut of = OutputFiles::with_stream_root(Some(root.clone()));

        // Streamed insert lands on disk immediately; map keeps only a marker.
        let p = of.insert_canonical_streamed("Data/Tex/a.png".to_string(), vec![1, 2, 3]);
        assert_eq!(p, "Data/Tex/a.png");
        assert_eq!(std::fs::read(root.join("Data/Tex/a.png")).unwrap(), vec![1, 2, 3]);
        assert_eq!(of.get("Data/Tex/a.png"), Some(vec![1, 2, 3]));

        // Identical re-insert dedupes to the same path without a rewrite.
        let p2 = of.insert_canonical_streamed("Data/Tex/a.png".to_string(), vec![1, 2, 3]);
        assert_eq!(p2, "Data/Tex/a.png");
        // Different bytes at the same path hash to a variant, matching the
        // in-memory collision semantics.
        let p3 = of.insert_canonical_streamed("Data/Tex/a.png".to_string(), vec![9]);
        assert_ne!(p3, "Data/Tex/a.png");
        assert_eq!(std::fs::read(root.join(&p3)).unwrap(), vec![9]);

        // Mixed: a mem insert colliding with a streamed entry compares
        // byte-exactly via read-back.
        let p4 = of.insert_canonical("Data/Tex/a.png".to_string(), vec![1, 2, 3]);
        assert_eq!(p4, "Data/Tex/a.png");

        // Case canonicalization applies before the disk write.
        let p5 = of.insert_canonical_streamed("data/tex/b.png".to_string(), vec![7]);
        assert_eq!(p5, "Data/Tex/b.png");
        assert!(root.join("Data/Tex/b.png").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_manifest_uses_relative_asset_paths_for_children_and_interiors() {
        let child = SceneInstanceRecord {
            landing_gear_index: None,
            item_type: Some("Seat".into()), // synthetic category fixture
            thruster_anim_driver: Some("Nutcracker".into()),
            entity_name: "child_a".into(),
            geometry_path: "Data/Objects/Ships/Test/child.skin".into(),
            material_path: "Data/Objects/Ships/Test/child.mtl".into(),
            mesh_asset: "Data/Objects/Ships/Test/child.glb".into(),
            material_sidecar: Some("Data/Objects/Ships/Test/child.materials.json".into()),
            palette_id: Some("palette/test".into()),
            parent_node_name: Some("hardpoint_weapon_left".into()),
            parent_entity_name: Some("root".into()),
            source_transform_basis: Some("gltf_y_up".into()),
            local_transform_sc: Some(crate::socpak::build_container_transform(
                [1.0, 2.0, 3.0],
                [0.0, 90.0, 0.0],
            )),
            resolved_no_rotation: false,
            no_rotation: false,
            offset_position: [1.0, 2.0, 3.0],
            offset_rotation: [0.0, 90.0, 0.0],
            detach_direction: [0.0, 0.0, -1.0],
            port_flags: "invisible uneditable".into(),
            ui_bindings: Vec::new(),
        };
        assert!(scene_instance_json(&child).as_object().unwrap().contains_key("item_type"));
        assert_eq!(scene_instance_json(&child)["item_type"], "Seat");
        assert_eq!(scene_instance_json(&child)["thruster_anim_driver"], "Nutcracker");
        let unknown = SceneInstanceRecord { item_type: None, thruster_anim_driver: None, ..child.clone() };
        assert!(scene_instance_json(&unknown)["item_type"].is_null());
        assert!(scene_instance_json(&unknown).as_object().unwrap().contains_key("thruster_anim_driver"));
        assert!(scene_instance_json(&unknown)["thruster_anim_driver"].is_null());
        let interior = InteriorContainerRecord {
            name: "interior_main".into(),
            parent_entity_name: Some("child_entity".into()),
            parent_node_name: Some("child_root".into()),
            palette_id: Some("palette/interior".into()),
            container_transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            placements: vec![InteriorPlacementRecord {
                cgf_path: "Data/Objects/Ships/Test/interior_panel.cgf".into(),
                material_path: Some("Data/Objects/Ships/Test/interior_panel.mtl".into()),
                mesh_asset: "Data/Objects/Ships/Test/interior_panel.glb".into(),
                material_sidecar: Some(
                    "Data/Objects/Ships/Test/interior_panel.materials.json".into(),
                ),
                identity: crate::types::PlacementIdentity {
                    entity_id: Some("door-id".into()),
                    entity_class_guid: Some("1234".into()),
                    links: vec!["target-id".into()],
                    loadout_owner_entity_id: None,
                    item_port_name: None,
                    brush_key: None,
                },
                ui_bindings: Vec::new(),
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [4.0, 5.0, 6.0, 1.0],
                ],
                palette_id: None,
            }],
            lights: vec![serde_json::json!({ "name": "light_a" })],
            environment_probes: vec![serde_json::json!({ "name": "probe_a" })],
            fog_volumes: vec![serde_json::json!({ "name": "fog_a" })],
            room_volumes: vec![serde_json::json!({ "kind": "box" })],
            projector_refusals: vec![crate::SceneProjectorRefusal {
                source_soc: "synthetic.soc".into(), source_chunk_id: 71,
                refusal: crate::ProjectorRefusal { record_offset: Some(77), reason: "synthetic_refusal".into() },
            }],
            projectors: vec![crate::SceneProjector {
                 source_to_container_transform: glam::Mat4::from_translation(
                    glam::Vec3::new(23., 34., 45.)
                ).to_cols_array_2d(),
                 ..crate::SceneProjector::new("synthetic.soc".into(), 71, crate::IncludedObjects::from_bytes(
                    &crate::included_objects::projector_tests::chunk(
                        &crate::included_objects::projector_tests::record(), 136
                    )
                ).unwrap().projectors.remove(0), None)
            }],
            proximity_sensors: vec![serde_json::json!({ "entity_id": "sensor-id", "links": ["door-id"] })],
        };

        let value = build_scene_manifest_value(
            "root",
            "ARGO MOLE",
            "Data/Objects/Ships/Test/root.skin",
            "Data/Objects/Ships/Test/root.mtl",
            Some("Data/Objects/Ships/Test/root.glb"),
            Some("Data/Objects/Ships/Test/root.materials.json"),
            Some("palette/root"),
            None,
            &[child],
            &[interior],
            &[],
            None,
            None,
            &ExportOptions::default(),
        );

        assert_eq!(
            value["root_entity"]["mesh_asset"],
            serde_json::json!("Data/Objects/Ships/Test/root.glb")
        );
        assert_eq!(
            value["children"][0]["mesh_asset"],
            serde_json::json!("Data/Objects/Ships/Test/child.glb")
        );
        assert_eq!(
            value["children"][0]["parent_node_name"],
            serde_json::json!("hardpoint_weapon_left")
        );
        assert_eq!(
            value["children"][0]["source_transform_basis"],
            serde_json::json!("gltf_y_up")
        );
        assert!(value["children"][0]["local_transform_sc"].is_array());
        assert_eq!(
            value["children"][0]["resolved_no_rotation"],
            serde_json::json!(false)
        );
        assert_eq!(
            value["interiors"][0]["parent_entity_name"],
            serde_json::json!("child_entity")
        );
        assert_eq!(
            value["interiors"][0]["parent_node_name"],
            serde_json::json!("child_root")
        );
        assert_eq!(
            value["interiors"][0]["placements"][0]["mesh_asset"],
            serde_json::json!("Data/Objects/Ships/Test/interior_panel.glb")
        );
        // Container entity identity: joins links, sensors and loadout items.
        let refusal = &value["interiors"][0]["projector_refusals"][0];
        assert_eq!(refusal["source_soc"], "synthetic.soc");
        assert_eq!(refusal["source_chunk_id"], 71);
        assert_eq!(refusal["refusal"]["record_offset"], 77);
        assert_eq!(refusal["refusal"]["reason"], "synthetic_refusal");
        let projector = &value["interiors"][0]["projectors"][0];
        assert_eq!(projector["source_soc"], "synthetic.soc");
        assert_eq!(projector["source_chunk_id"], 71);
        assert_eq!(projector["authored"]["position"], serde_json::json!([3.25, -7.5, 2.125]));
        assert_eq!(projector["authored"]["material_path"], "synthetic/projector");
        assert_eq!(projector["authored"]["unknown_tail"], serde_json::json!([1,2,3,4,5,6]));
        assert_eq!(projector["source_to_container_transform"][3], serde_json::json!([23.,34.,45.,1.]));
        assert_eq!(projector["refusals"], serde_json::json!([
            "projector_unknown_fields", "projector_instance_opacity_unavailable",
            "projector_draw_order_unproved", "projector_box_unproved"
        ]));
        assert!(projector["projection_box"].is_null());
        let placement = &value["interiors"][0]["placements"][0];
        assert_eq!(placement["entity_id"], "door-id");
        assert_eq!(placement["entity_class_guid"], "1234");
        assert_eq!(placement["links"], serde_json::json!(["target-id"]));
        assert!(placement["loadout_owner_entity_id"].is_null());
        assert!(placement["item_port_name"].is_null());
        assert_eq!(
            value["interiors"][0]["proximity_sensors"][0]["links"],
            serde_json::json!(["door-id"])
        );
        assert_eq!(value["interiors"][0]["environment_probes"][0]["name"], "probe_a");
        assert_eq!(value["interiors"][0]["fog_volumes"][0]["name"], "fog_a");
        assert_eq!(
            value["package_rule"]["package_dir"],
            serde_json::json!("Packages/ARGO MOLE")
        );
        assert_eq!(
            value["package_rule"]["normalized_p4k_relative_paths"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn scene_manifest_includes_weapon_assembly_section_when_present() {
        let weapon_assembly = serde_json::json!({
            "root": { "entity_name": "BEHR_P4AR" },
            "parts": [
                {
                    "role": "magazine",
                    "attach_slot": "magazine",
                    "attach_bone": "magAttach",
                    "transform_source": "alias"
                }
            ],
            "unresolved_slots": [],
        });

        let value = build_scene_manifest_value(
            "BEHR_P4AR",
            "BEHR_P4AR_LOD0_MIP0",
            "Data/Objects/Weapons/FPS_Weapons/BEHR/P4AR/p4ar.cdf",
            "Data/Objects/Weapons/FPS_Weapons/BEHR/P4AR/p4ar.mtl",
            Some("Data/Objects/Weapons/FPS_Weapons/BEHR/P4AR/p4ar.blend"),
            None,
            None,
            None,
            &[],
            &[],
            &[],
            Some("fps_weapon"),
            Some(&weapon_assembly),
            &ExportOptions::default(),
        );

        assert_eq!(value["assembly_kind"], serde_json::json!("fps_weapon"));
        assert_eq!(
            value["weapon_assembly"]["parts"][0]["attach_bone"],
            serde_json::json!("magAttach")
        );
    }

    fn synthetic_glow_link(multiplier: f32, minimum: f32, maximum: f32) -> crate::pipeline::engine_glow::GlowPropertyLink {
        use crate::pipeline::engine_glow::{GlowPropertyLink, GlowModifier};
        GlowPropertyLink { effect_kind: "tagEffects".into(), effect_index: 0, property_link_index: 0,
            submesh_name: "arbitrary".into(), parameter_record_id: None, tag_record_id: None,
            modifiers: vec![GlowModifier::Multiplier { multiplier }, GlowModifier::MinMax { minimum, maximum }],
            multiplier: Some(multiplier), minimum: Some(minimum), maximum: Some(maximum) }
    }

    #[test]
    fn scene_manifest_includes_engine_glow_controls() {
        let value = build_scene_manifest_value(
            "root",
            "DRAK Clipper",
            "Data/Objects/Ships/Test/root.skin",
            "Data/Objects/Ships/Test/root.mtl",
            Some("Data/Objects/Ships/Test/root.glb"),
            Some("Data/Objects/Ships/Test/root.materials.json"),
            Some("palette/root"),
            None,
            &[],
            &[],
            &[EngineGlowTargetRecord {
                property_links: vec![synthetic_glow_link(3.0, 2.0, 17.0), synthetic_glow_link(7.0, 4.0, 29.0)],
                static_glow: 0.0,
                material_sidecar: "Data/Objects/Ships/Test/root.materials.json".into(),
                entity_name: "DRAK_Clipper_Thruster_Main".into(),
                geometry_path: "Data/Objects/Spaceships/Thrusters/DRAK/test_thruster.cga".into(),
                mesh_asset: "Data/Objects/Spaceships/Thrusters/DRAK/test_thruster_LOD0.blend"
                    .into(),
                source_material_index: 7,
                submaterial_name: "Glow_Thrusters".into(),
                blender_material_name: "root:Glow_Thrusters".into(),
            }],
            None,
            None,
            &ExportOptions::default(),
        );

        assert_eq!(
            value["controls"]["engine_glow"]["default_strength"],
            serde_json::json!(2.0)
        );
        assert_eq!(
            value["controls"]["engine_glow"]["targets"][0]["geometry_path"],
            serde_json::json!("Data/Objects/Spaceships/Thrusters/DRAK/test_thruster.cga")
        );
        assert_eq!(value["controls"]["engine_glow"]["min_strength"], 2.0);
        assert_eq!(value["controls"]["engine_glow"]["max_strength"], 29.0);
        assert_eq!(value["controls"]["engine_glow"]["targets"][0]["multiplier"], serde_json::json!([3.0, 7.0]));
        assert_eq!(value["controls"]["engine_glow"]["targets"][0]["minimum"], serde_json::json!([2.0, 4.0]));
        assert_eq!(value["controls"]["engine_glow"]["targets"][0]["maximum"], serde_json::json!([17.0, 29.0]));
        assert_eq!(
            value["controls"]["engine_glow"]["targets"][0]["source_material_index"],
            serde_json::json!(7)
        );
        // WOR-1958: the links are tag effects (`Thrust`, `AfterBurn`); an idle
        // ship has no tag set, so no link writes Glow and each target keeps
        // its `static_glow`. The export's state is that idle ship.
        assert_eq!(value["controls"]["engine_glow"]["default_state"], "idle");
    }

    #[test]
    fn static_emission_without_glow_link_is_not_engine_control_target() {
        let mut glow_material = sample_submaterial();
        glow_material.name = "Glow_Thrusters".into();
        glow_material.shader = "Illum".into();
        glow_material.glow = 1.0;
        glow_material.emissive = [0.5, 0.25, 0.75]; // Synthetic positive emission.

        let materials = MtlFile {
            materials: vec![glow_material],
            source_path: Some("Data/Objects/Ships/Test/root.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("Glow_Thrusters".into()),
            material_id: 0,
            source_material_id: Some(5),
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 1,
        }]);
        let targets = build_thruster_engine_glow_targets(
            &mesh,
            Some(&materials),
            Some("Data/Objects/Ships/Test/root.materials.json"),
            &[5],
            &HashMap::new(),
            "DRAK_Test_Thruster_Main",
            "Objects/Spaceships/Thrusters/DRAK/test_thruster.cga",
            "Data/Objects/Spaceships/Thrusters/DRAK/test_thruster_LOD0.blend",
        );

        assert!(targets.is_empty(), "static emission is not a runtime Glow link");
    }

    #[test]
    fn authored_glow_effect_enables_zero_static_emission_on_bound_material_only() {
        let mut material = sample_submaterial();
        material.name = "arbitrary".into();
        material.shader = "Illum".into();
        material.emissive = [0.0; 3];
        material.glow = 0.0;
        assert_eq!(material.emissive_factor(), [0.0; 3]);
        let materials = MtlFile {
            materials: vec![material],
            source_path: None,
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let mesh = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: None,
            material_id: 0,
            source_material_id: Some(7),
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);
        for (ids, expected) in [(HashMap::from([(7, vec![synthetic_glow_link(3.0, 2.0, 17.0)])]), 1), (HashMap::from([(9, vec![synthetic_glow_link(3.0, 2.0, 17.0)])]), 0), (HashMap::new(), 0)] {
            let targets = build_thruster_engine_glow_targets(
                &mesh, Some(&materials), Some("synthetic.materials.json"),
                &[7], &ids, "synthetic", "synthetic.cga", "synthetic.glb",
            );
            assert_eq!(targets.len(), expected);
        }
    }

    #[test]
    fn engine_glow_targets_require_main_thruster_attach_def_type() {
        let child = EntityPayload {
            mesh: sample_mesh(vec![]),
            materials: None,
            textures: None,
            nmc: None,
            palette: None,
            geometry_path: String::new(),
            material_path: String::new(),
            bones: Vec::new(),
            skeleton_source_path: None,
            entity_name: "thruster".into(),
            entity_category: Some("Thruster".into()),
            attach_def_type: Some("MainThruster".into()),
            thruster_anim_driver: None,
            landing_gear_index: None,
            docking_collar_port: None,
            parent_node_name: "bone".into(),
            parent_entity_name: "parent".into(),
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            ui_bindings: Vec::new(),
        };
        assert!(should_export_engine_glow_targets(&child));

        let maneuver_child = EntityPayload {
            attach_def_type: Some("ManneuverThruster".into()),
            thruster_anim_driver: None,
            ..child
        };
        assert!(!should_export_engine_glow_targets(&maneuver_child));
    }

    #[test]
    fn resolve_no_rotation_local_matrix_suppresses_duplicate_zero_rotation_offset() {
        let parent_world =
            glam::Mat4::from_translation(glam::Vec3::new(3.0, 0.0, 0.0)).to_cols_array();
        let resolved =
            resolve_no_rotation_local_matrix(parent_world, glam::Quat::IDENTITY, [3.0, 0.0, 0.0], [0.0, 0.0, 0.0]);

        assert_eq!(resolved[12], 0.0);
        assert_eq!(resolved[13], 0.0);
        assert_eq!(resolved[14], 0.0);
    }

    #[test]
    fn resolve_no_rotation_local_matrix_treats_tiny_rotation_as_zero() {
        let parent_world =
            glam::Mat4::from_translation(glam::Vec3::new(3.0, 0.0, 0.0)).to_cols_array();
        let resolved =
            resolve_no_rotation_local_matrix(parent_world, glam::Quat::IDENTITY, [3.0, 0.0, 0.0], [1e-7, 0.0, 0.0]);

        assert_eq!(resolved[12], 0.0);
        assert_eq!(resolved[13], 0.0);
        assert_eq!(resolved[14], 0.0);
    }

    fn test_nmc_node(
        name: &str,
        parent_index: Option<u16>,
        bone_to_world: [[f32; 4]; 3],
    ) -> crate::nmc::NmcNode {
        crate::nmc::NmcNode {
            name: name.to_string(),
            parent_index,
            world_to_bone: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            bone_to_world,
            scale: [1.0, 1.0, 1.0],
            geometry_type: 0,
            properties: HashMap::new(),
        }
    }

    fn empty_test_mesh() -> Mesh {
        Mesh {
            positions: Vec::new(),
            indices: Vec::new(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes: Vec::new(),
            model_min: [0.0; 3],
            model_max: [0.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [0.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    #[test]
    fn docking_entity_attachment_uses_parent_host_and_child_vehicle_attach_point() {
        let root_nmc = NodeMeshCombo {
            nodes: vec![
                test_nmc_node(
                    "root",
                    None,
                    [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                    ],
                ),
                test_nmc_node(
                    "hardpoint_docking_module",
                    Some(0),
                    [
                        [0.0, -1.0, 0.0, -18.9],
                        [1.0, 0.0, 0.0, -18.38946],
                        [0.0, 0.0, 1.0, 5.51615],
                    ],
                ),
                test_nmc_node(
                    "hardpoint_docking_host",
                    Some(0),
                    [
                        [1.0, 0.0, 0.0, -19.15725],
                        [0.0, 1.0, 0.0, -18.37498],
                        [0.0, 0.0, 1.0, 7.30487],
                    ],
                ),
            ],
            material_indices: Vec::new(),
        };
        let child_nmc = NodeMeshCombo {
            nodes: vec![test_nmc_node(
                "hardpoint_docking_vehicle",
                None,
                [
                    [1.0, 0.0, 0.0, 2.98941],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 1.0474],
                ],
            )],
            material_indices: Vec::new(),
        };
        let mut builder = GlbBuilder::new();
        let dummy_packed = PackedMeshInfo {
            mesh_idx: None,
            newly_added_flat_mesh: false,
            vertex: crate::gltf::VertexAccessors::default(),
            submesh_mat_indices: Vec::new(),
            submesh_idx_accessors: Vec::new(),
            submesh_color_is_paint: Vec::new(),
        };
        builder.build_nmc_hierarchy(&dummy_packed, &root_nmc, &[], false);
        let target_idx = *builder
            .node_name_to_idx
            .get("hardpoint_docking_module")
            .expect("target node should exist") as usize;
        let child = EntityPayload {
            mesh: empty_test_mesh(),
            materials: None,
            textures: None,
            nmc: Some(child_nmc),
            palette: None,
            geometry_path: "Objects/Spaceships/Ships/DRAK/command_module/exterior/test.cga"
                .to_string(),
            material_path: String::new(),
            bones: Vec::new(),
            skeleton_source_path: None,
            entity_name: "DRAK_Test_Command_Module".to_string(),
            entity_category: None,
            attach_def_type: None,
            thruster_anim_driver: None,
            landing_gear_index: None,
            docking_collar_port: None,
            parent_node_name: "hardpoint_docking_module".to_string(),
            parent_entity_name: "root".to_string(),
            no_rotation: true,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: "Docking_Request_Accepting".to_string(),
            ui_bindings: Vec::new(),
        };

        let offset = docking_entity_attachment_offset(&builder, target_idx, &child)
            .expect("docking offset should be derived");

        assert!((offset.x - 0.01448).abs() < 0.0001);
        assert!((offset.y - 3.24666).abs() < 0.0001);
        assert!((offset.z - 0.74132).abs() < 0.0001);
    }

    /// A docked ship with no `docking_vehicle` helper meets its host collar to
    /// collar and keeps the host's rotation. Its collar node is nested, and the
    /// port's empty helper offset must not put it at the host's origin (WOR-3489).
    #[test]
    fn docked_ship_meets_the_host_collar_with_its_own_collar() {
        // Collar frame of both ships: z points to the rear.
        let collar = |t: [f32; 3]| {
            [[1.0, 0.0, 0.0, t[0]], [0.0, 0.0, -1.0, t[1]], [0.0, 1.0, 0.0, t[2]]]
        };
        let moved = |t: [f32; 3]| {
            [[1.0, 0.0, 0.0, t[0]], [0.0, 1.0, 0.0, t[1]], [0.0, 0.0, 1.0, t[2]]]
        };
        let nmc = |nodes| NodeMeshCombo { nodes, material_indices: Vec::new() };
        let host = nmc(vec![
            test_nmc_node("host", None, moved([0.0; 3])),
            test_nmc_node("tail", Some(0), moved([0.0, -20.0, 1.0])),
            test_nmc_node("hardpoint_rear", Some(1), collar([0.0, -6.0, 1.0])),
            // A door helper beside the port must not win over the port itself.
            test_nmc_node("hardpoint_docking_door", Some(1), moved([0.0, -9.0, 5.0])),
        ]);
        let mut child = crate::character::shared::part_payload(
            "host",
            "docked".to_string(),
            String::new(),
            empty_test_mesh(),
            None,
            None,
        );
        child.nmc = Some(nmc(vec![
            test_nmc_node("docked", None, moved([0.0; 3])),
            test_nmc_node("body", Some(0), moved([0.0, 0.5, -1.0])),
            test_nmc_node("hardpoint_top", Some(1), collar([0.0, -2.0, 2.0])),
        ]));
        child.parent_node_name = "hardpoint_rear".to_string();
        child.no_rotation = true;
        child.offset_in_owner_frame = true;
        child.port_flags = "Docking_Request_Accepting".to_string();
        child.docking_collar_port = Some("hardpoint_top".to_string());

        let mut builder = GlbBuilder::new();
        let dummy_packed = PackedMeshInfo {
            mesh_idx: None,
            newly_added_flat_mesh: false,
            vertex: crate::gltf::VertexAccessors::default(),
            submesh_mat_indices: Vec::new(),
            submesh_idx_accessors: Vec::new(),
            submesh_color_is_paint: Vec::new(),
        };
        let scene: Vec<_> = builder
            .build_nmc_hierarchy(&dummy_packed, &host, &[], false)
            .into_iter()
            .map(json::Index::new)
            .collect();
        let port = builder.node_name_to_idx["hardpoint_rear"] as usize;
        let world = glam::Mat4::from_cols_array(&builder.compute_node_world_matrix(port))
            * glam::Mat4::from_cols_array(&no_rotation_child_local_matrix(&builder, &scene, &child));

        // host collar (0, -26, 2) - docked collar (0, -1.5, 1)
        let expected = glam::Mat4::from_translation(glam::Vec3::new(0.0, -24.5, 1.0));
        assert!(world.abs_diff_eq(expected, 1e-4), "{world:?}");
    }

    /// A component port with no helper (an entity attachment) authors its offset
    /// in the ship's frame. Here the offset equals the world transform of the
    /// `hardpoint_cooler_02` helper under a displaced `body` node, so the item
    /// must land on the helper, not at helper + offset (WOR-1640, Hyun coolers).
    #[test]
    fn owner_frame_offset_is_not_applied_on_top_of_the_port_helper() {
        let body = glam::Mat4::from_translation(glam::Vec3::new(0.0, -6.48, 7.86));
        let helper_local = glam::Mat4::from_rotation_translation(
            glam::Quat::from_euler(
                glam::EulerRot::XYZ,
                137.793_f32.to_radians(),
                (-61.996_f32).to_radians(),
                38.687_f32.to_radians(),
            ),
            glam::Vec3::new(-2.31, -8.949, 4.791),
        );
        let helper_world = body * helper_local;
        let rows = |m: glam::Mat4| {
            let r = m.transpose().to_cols_array_2d();
            [r[0], r[1], r[2]]
        };
        let identity = rows(glam::Mat4::IDENTITY);
        let root_nmc = NodeMeshCombo {
            nodes: vec![
                test_nmc_node("ship", None, identity),
                test_nmc_node("body", Some(0), rows(body)),
                // NMC `bone_to_world` holds the parent-relative transform.
                test_nmc_node("hardpoint_cooler_02", Some(1), rows(helper_local)),
            ],
            material_indices: Vec::new(),
        };
        let mut builder = GlbBuilder::new();
        let dummy_packed = PackedMeshInfo {
            mesh_idx: None,
            newly_added_flat_mesh: false,
            vertex: crate::gltf::VertexAccessors::default(),
            submesh_mat_indices: Vec::new(),
            submesh_idx_accessors: Vec::new(),
            submesh_color_is_paint: Vec::new(),
        };
        let scene_nodes: Vec<json::Index<json::Node>> = builder
            .build_nmc_hierarchy(&dummy_packed, &root_nmc, &[], false)
            .into_iter()
            .map(json::Index::new)
            .collect();
        let (_, _, helper_translation) = helper_world.to_scale_rotation_translation();
        let child = EntityPayload {
            mesh: empty_test_mesh(),
            materials: None,
            textures: None,
            nmc: None,
            palette: None,
            geometry_path: String::new(),
            material_path: String::new(),
            bones: Vec::new(),
            skeleton_source_path: None,
            entity_name: "cooler".to_string(),
            entity_category: None,
            attach_def_type: None,
            thruster_anim_driver: None,
            landing_gear_index: None,
            docking_collar_port: None,
            parent_node_name: "hardpoint_cooler_02".to_string(),
            parent_entity_name: "EntityClassDefinition.Ship".to_string(),
            no_rotation: true,
            offset_position: helper_translation.to_array(),
            offset_rotation: [137.793, -61.996, 38.687],
            offset_in_owner_frame: true,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            ui_bindings: Vec::new(),
        };

        let local = glam::Mat4::from_cols_array(&no_rotation_child_local_matrix(
            &builder,
            &scene_nodes,
            &child,
        ));

        assert!(
            local.abs_diff_eq(glam::Mat4::IDENTITY, 1e-3),
            "item should sit on its helper, got local {local:?}"
        );
    }

    #[test]
    fn normalized_relative_paths_join_beneath_selected_base_directory() {
        let base_dir = std::path::PathBuf::from("/tmp/export-root");
        let texture_path = replace_extension(
            &normalize_requested_source_path("Objects/Ships/Test/hull_diff.dds"),
            ".png",
        );
        let full_path = base_dir.join(texture_path);

        // Normalize separators: Path::join uses '\\' on Windows.
        assert_eq!(
            full_path.to_string_lossy().replace('\\', "/"),
            "/tmp/export-root/Data/Objects/Ships/Test/hull_diff.png"
        );
    }

    // --- Phase 58 tests -------------------------------------------------------

    #[test]
    fn source_material_id_is_set_to_original_index_after_hide_filter() {
        // Material 0 is hidden (NoDraw); material 1 and 2 are visible.
        // After filtering, the submesh that referenced material 2 should have:
        //   material_id        = 1  (compacted post-hide index)
        //   source_material_id = Some(2)  (original source index)
        let mut hidden = sample_submaterial();
        hidden.name = "proxy".into();
        hidden.shader = "NoDraw".into();
        hidden.is_nodraw = true;

        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let mut decal = sample_submaterial();
        decal.name = "decal".into();

        let materials = MtlFile {
            materials: vec![hidden.clone(), hull.clone(), decal.clone()],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };

        let mesh = sample_mesh(vec![
            crate::types::SubMesh { zone: None,
                material_name: Some("hull".into()),
                material_id: 1,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
            crate::types::SubMesh { zone: None,
                material_name: Some("decal".into()),
                material_id: 2,
                source_material_id: None,
                first_index: 3,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            },
        ]);

        let view = build_decomposed_material_view(&mesh, Some(&materials), None, false, false, &BTreeSet::new());

        // GLB submesh 0 → hull (original index 1)
        assert_eq!(
            view.mesh.submeshes[0].material_id, 0,
            "compacted material_id for hull"
        );
        assert_eq!(
            view.mesh.submeshes[0].source_material_id,
            Some(1),
            "source index for hull"
        );

        // GLB submesh 1 → decal (original index 2)
        assert_eq!(
            view.mesh.submeshes[1].material_id, 1,
            "compacted material_id for decal"
        );
        assert_eq!(
            view.mesh.submeshes[1].source_material_id,
            Some(2),
            "source index for decal"
        );
    }

    #[test]
    fn sidecar_original_indices_reflect_source_mtl_positions() {
        // hidden material at index 1; visible at 0 and 2.
        let mut hull = sample_submaterial();
        hull.name = "hull".into();

        let mut hidden = sample_submaterial();
        hidden.name = "proxy".into();
        hidden.shader = "NoDraw".into();
        hidden.is_nodraw = true;

        let mut decal = sample_submaterial();
        decal.name = "decal".into();

        let materials = MtlFile {
            materials: vec![hull.clone(), hidden.clone(), decal.clone()],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };

        // Only hull (0) is referenced by the mesh.
        let mesh = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("hull".into()),
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);

        let view = build_decomposed_material_view(&mesh, Some(&materials), None, false, false, &BTreeSet::new());

        // sidecar should contain the non-hidden set: hull (orig 0) + decal (orig 2)
        let sidecar = view.sidecar_materials.as_ref().expect("sidecar materials");
        assert_eq!(sidecar.materials.len(), 2, "non-hidden material count");
        assert_eq!(sidecar.materials[0].name, "hull");
        assert_eq!(sidecar.materials[1].name, "decal");

        // original indices: hull→0, decal→2
        assert_eq!(view.sidecar_original_indices, vec![0u32, 2u32]);
    }

    #[test]
    fn two_meshes_sharing_same_mtl_produce_identical_sidecar_content() {
        // Mesh A uses only material 0; Mesh B uses only material 1.
        // Both share the same MtlFile.  After Phase 58 the sidecar for both
        // must be identical (the full non-hidden set with stable original indices).
        let mut mat0 = sample_submaterial();
        mat0.name = "exterior".into();

        let mut mat1 = sample_submaterial();
        mat1.name = "interior".into();

        let materials = MtlFile {
            materials: vec![mat0.clone(), mat1.clone()],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };

        let mesh_a = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("exterior".into()),
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);
        let mesh_b = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("interior".into()),
            material_id: 1,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);

        let view_a = build_decomposed_material_view(&mesh_a, Some(&materials), None, false, false, &BTreeSet::new());
        let view_b = build_decomposed_material_view(&mesh_b, Some(&materials), None, false, false, &BTreeSet::new());

        // Both sidecars must contain the same non-hidden set and same original indices.
        let sidecar_a = view_a.sidecar_materials.as_ref().expect("sidecar A");
        let sidecar_b = view_b.sidecar_materials.as_ref().expect("sidecar B");
        assert_eq!(
            sidecar_a
                .materials
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            sidecar_b
                .materials
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            "sidecar material lists should be identical"
        );
        assert_eq!(
            view_a.sidecar_original_indices, view_b.sidecar_original_indices,
            "sidecar original indices should be identical"
        );
        assert_eq!(view_a.sidecar_original_indices, vec![0u32, 1u32]);
    }

    #[test]
    fn sidecar_material_view_matches_full_view() {
        // The mesh-free helper must reproduce the full view's sidecar pair for
        // every branch: no materials, include_nodraw, hidden materials, and a
        // mesh-triggered compaction (which the helper never sees — the full
        // view returns the pre-compaction non-hidden set for the sidecar).
        let mut hull = sample_submaterial();
        hull.name = "hull".into();
        let mut hidden = sample_submaterial();
        hidden.name = "proxy".into();
        hidden.shader = "NoDraw".into();
        hidden.is_nodraw = true;
        let mut decal = sample_submaterial();
        decal.name = "decal".into();

        let materials = MtlFile {
            materials: vec![hull, hidden, decal],
            source_path: Some("Data/Objects/Ships/Test/hull.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        // Mesh referencing only material 0 → hide-filter AND compaction fire.
        let mesh = sample_mesh(vec![crate::types::SubMesh { zone: None,
            material_name: Some("hull".into()),
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }]);

        for include_nodraw in [false, true] {
            let full =
                build_decomposed_material_view(&mesh, Some(&materials), None, include_nodraw, false, &BTreeSet::new());
            let (sidecar, indices) = sidecar_material_view(Some(&materials), include_nodraw, &BTreeSet::new());
            assert_eq!(
                format!("{sidecar:?}"),
                format!("{:?}", full.sidecar_materials),
                "sidecar materials must match full view (include_nodraw={include_nodraw})"
            );
            assert_eq!(
                indices, full.sidecar_original_indices,
                "sidecar indices must match full view (include_nodraw={include_nodraw})"
            );
        }

        // No materials → (None, []) on both paths.
        let full = build_decomposed_material_view(&mesh, None, None, false, false, &BTreeSet::new());
        let (sidecar, indices) = sidecar_material_view(None, false, &BTreeSet::new());
        assert_eq!(format!("{sidecar:?}"), format!("{:?}", full.sidecar_materials));
        assert_eq!(indices, full.sidecar_original_indices);
    }

    // Phase 58 invariants (source-vs-geometry identity, mip encoding) and the
    // former `_normalizes_case` casing check now live in the data-gated
    // `path_builders_use_p4k_entry_casing_regardless_of_input_case` test above:
    // they require a real `MappedP4k` because the builders adopt P4K-entry
    // casing (there is no in-memory archive to assert literal casing against).
}

#[path = "decomposed_holo_card.rs"]
mod holo_card;

#[path = "decomposed_record_key.rs"]
mod record_key;

#[path = "decomposed_env_probes.rs"]
pub(crate) mod env_probes;

#[path = "decomposed_palette_decal.rs"]
mod palette_decal;

#[path = "decomposed_projector_texture.rs"]
mod projector_texture;

#[cfg(test)]
#[path = "decomposed_path_case_tests.rs"]
mod path_case_tests;

#[cfg(test)]
#[path = "decomposed_texture_tests.rs"]
pub(crate) mod texture_container_tests;

#[cfg(test)]
#[path = "decomposed_paint_drawn_tests.rs"]
mod paint_drawn_tests;

#[cfg(test)]
#[path = "decomposed_material_slot_tests.rs"]
mod material_slot_tests;

#[path = "decomposed_prewarm_requests.rs"]
mod prewarm_requests;
use prewarm_requests::collect_prewarm_requests;
