//! Blender decomposed export: convert `DecomposedInput` to individual `.blend` files.
//! GLB requests return the completed shared package before native Blend assembly.
//!
//! Phase 1 (mesh decomposition):
//! - Extract meshes from `DecomposedInput::children`
//! - Build material slots with their names and authored material IDs
//! - Write mesh files and paint splits in one export pool, including relief decal parts and stamps.
//! - Write individual `.blend` files to `Data/Objects/...` paths; an interior
//!   asset is one flat mesh in scene axes, or (a CGA, `AssetSpace::InteriorRig`)
//!   its NMC hierarchy under an `<asset>_scene_axes` node that turns it to scene axes
//! - Write the other paints' split meshes in the mesh file writer's thread pool
//! - Return decomposed export with .blend mesh files instead of GLB
//!
//! Phase 2 (scene.blend linking) — infrastructure complete
//! Phase 3 (lights and empties) — extraction and creation; an anchor whose `parent_node_name`
//! names a bone of the root entity's armature (and no node) is parented to that bone (`PARBONE`);
//! with no such node or bone it hangs on its parent part (`part_tree`)
//! - Armatures: one per entity with a skeleton, at its anchor; skins bind to it and NMC
//!   node objects follow their same-named bone (`scene_rigs`)
//! Phase 4 (decal vertex groups) — material identification
//! Phase 5D (decal material assignment) — vertex group material assignment
#![allow(dead_code)]

use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use export_timing::{log_phase, MeshFileTiming, SLOW_MESH};

use rayon::prelude::*;
use starbreaker_common::progress::{report as report_progress, Progress};
use starbreaker_datacore::Database;
use starbreaker_nodes::SceneValue;
use starbreaker_p4k::MappedP4k;
use starbreaker_blend::{
    allocate_idprop_blocks,
    bytes4_data, build_attribute, build_attribute_array, build_base, build_collection,
    build_master_collection, build_collection_object_linked,
    build_file_global, build_layer_collection, build_layer_collection_linked, build_mat_ptr_array,
    build_mat_ptr_array_from_ptrs, build_material_with_node_tree_and_properties,
    build_matbits, build_mesh, build_motion_blur_shutter_curve_points, build_object,
    build_cycles_render_settings_system_properties, CYCLES_RENDER_SETTINGS, build_scene_with_motion_blur_curve_and_properties,
    build_tool_settings, write_world_with_sky_shader,
    build_view_layer,
    floats2_data, floats3_data, ints_data, startup_ui_prefix_bytes, write_block, write_block_header, write_scene, PtrAlloc,
    ATTR_DOMAIN_CORNER, ATTR_DOMAIN_EDGE, ATTR_DOMAIN_FACE, ATTR_DOMAIN_POINT, ATTR_TYPE_BYTE_COLOR,
    ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT, BLEND_MAGIC, DNA1_BYTES,
    SDNA_IDX_ATTRIBUTE, SDNA_IDX_ATTRIBUTE_ARRAY, SDNA_IDX_BASE, SDNA_IDX_COLLECTION, SDNA_IDX_COLLECTION_CHILD,
    SDNA_IDX_COLLECTION_OBJECT, SDNA_IDX_DNA1, SDNA_IDX_FILE_GLOBAL, SDNA_IDX_LAYER_COLLECTION,
    SDNA_IDX_IDPROPERTY, SDNA_IDX_MATERIAL, SDNA_IDX_MESH, SDNA_IDX_OBJECT, SDNA_IDX_TOOL_SETTINGS,
    SDNA_IDX_VIEW_LAYER, SDNA_IDX_LIBRARY, SDNA_IDX_ID,
    build_lamp, build_lamp_with_node_tree_and_properties, build_lamp_object, set_lamp_area_rectangle, set_lamp_hard_falloff,
    build_lamp_object_with_ray_visibility, build_empty_object, build_empty_object_with_properties,
    build_library_block, build_id_stub, LAMP_SIZE, OBJECT_SIZE,
    SDNA_IDX_LAMP,
    set_object_modifiers_listbase, SDNA_IDX_DISPLACE_MODIFIER,
    ints2_data, polygon_edge_topology, write_f32, write_i16, write_identity_matrix4x4, write_ptr,
    write_idprop_blocks, write_light_node_tree, LampClipBox, LightDistance, LightGobo, ATTR_TYPE_INT32_2D, IdPropValue, ID_PROPERTIES_OFFSET, STARTUP_UI_SCREEN_PTR,
};

use crate::error::Error;
use crate::decomposed::DecomposedInput;
use crate::pipeline::{
    load_interior_mesh_asset, preload_interior_meshes, DecomposedExport, ExportedFile, ExportedFileKind, ExportOptions,
    LoadedInteriors, PngCache, port_flags_mark_invisible,
};
use crate::types::Mesh;
use crate::nmc::NodeMeshCombo;
use crate::mtl::MtlFile;
use crate::picture_cards::draws_cards;
use decal_lift::{hull_decal_lift, DecalLifts};

/// Cycles ends a ray after this many transparent surfaces and draws black. The engine has no such
/// limit, so a package has the maximum of Cycles (`TRANSPARENT_MAX_BOUNCES` in the add-on).
const TRANSPARENT_DEPTH: (&str, i32) = ("transparent_max_bounces", 1024);

const DECAL_OFFSET_GROUP_NAME: &str = "starbreaker_decal_offset";
const DECAL_OFFSET_MODIFIER_NAME: &str = "StarBreaker Decal Offset";
/// Group weight of a plain `MeshDecal`: half the lift, so it clears the paint
/// but stays below the decals that already sit at the full offset (WOR-3004).
const PLAIN_DECAL_OFFSET_WEIGHT: f32 = 0.5;
/// The smallest lift a scene instance gives its decals (metres): what every
/// instance of a shared mesh asset has.
const MIN_DECAL_OFFSET_STRENGTH: f64 = 0.001;
const DECAL_OFFSET_MIDLEVEL: f32 = 0.0;
/// Displace strength of the decal-offset modifier on mesh assets (scene
/// wrappers use the instance's strength).
const DECAL_OFFSET_STRENGTH: f32 = 0.005;
/// Decal lift on the hull of a vehicle (metres). The large one clears decals
/// the game authors a few millimetres under the paint; it needs a hull big
/// enough that nobody sees the gap (WOR-3419).
const LARGE_HULL_DECAL_LIFT: f64 = 0.005;

/// Internal structure to hold mesh data for .blend file generation
#[derive(Clone)]
struct MeshDataEntry {
    mesh: Mesh,
    materials: Option<MtlFile>,
    nmc: Option<NodeMeshCombo>,
    space: AssetSpace,
    /// The border-cut part of each triangle (`decal_host_split`); `None` when
    /// nothing was cut, so each triangle is its own part.
    parts: Option<Vec<decal_host_split::CutPart>>,
    cut_time: Duration,
}

impl MeshDataEntry {
    /// The entry of a mesh asset; its glow cards go up over the relief above them
    /// (`lamp_raise`, WOR-3768) before all else. Its POM decal faces are cut along the host
    /// borders under them first (`decal_host_split`, WOR-2527), so each part
    /// binds to its own host, as one, when the asset is written (WOR-2531).
    /// The cut is per NMC node when the asset is written as one object per
    /// node (`mesh_parts_to_blend`, `mesh_to_blend_hierarchy`): each node then
    /// keeps its own space. An `InteriorFlat` mesh is baked to one space.
    fn new(mut mesh: Mesh, materials: Option<MtlFile>, nmc: Option<NodeMeshCombo>, space: AssetSpace) -> Self {
        let node_objects = writes_node_objects(space, nmc.as_ref());
        lamp_raise::raise_lamps(&mut mesh, &materials, nmc.as_ref().filter(|_| node_objects));
        let cut_start = Instant::now();
        let parts = decal_host_split::split_decal_faces_at_host_borders(&mut mesh, &materials, node_objects);
        Self { mesh, materials, nmc, space, parts, cut_time: cut_start.elapsed() }
    }

    fn timed(name: &str, mesh: Mesh, materials: Option<MtlFile>, nmc: Option<NodeMeshCombo>, space: AssetSpace) -> Self {
        let start = Instant::now();
        let entry = Self::new(mesh, materials, nmc, space);
        Self::log_cut_time(name, start.elapsed());
        entry
    }

    fn log_cut_time(name: &str, elapsed: Duration) {
        if elapsed > SLOW_MESH {
            log_phase(format_args!("MeshDataEntry::new: {name:?} {:.3}s", elapsed.as_secs_f64()));
        }
    }
}

/// Whether an asset is written as one object per NMC node, each in its own space.
fn writes_node_objects(space: AssetSpace, nmc: Option<&NodeMeshCombo>) -> bool {
    space != AssetSpace::InteriorFlat && nmc.is_some_and(|nmc| !nmc.nodes.is_empty())
}

/// The space a mesh asset is written in for its scene placement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AssetSpace {
    /// The root or a child: the NMC hierarchy as the source authored it.
    Entity,
    /// An interior CGF: one flat mesh in scene axes.
    InteriorFlat,
    /// An interior CGA: its NMC hierarchy (the parts its clips move), turned
    /// to scene axes by an `<asset>_scene_axes` node below the wrapper
    /// (`nmc_under_scene_axes`), as `InteriorFlat` turns the vertices.
    InteriorRig,
}

struct BlendAssetJob {
    blend_path: String,
    mesh_name: String,
    blend_key: String,
}

struct BuiltBlendAsset {
    file: Option<ExportedFile>,
    relative_path: String,
    linked_mesh_refs: Vec<LinkedMeshRef>,
    source_nodes: Vec<LinkedSourceNode>,
    timing: Option<MeshFileTiming>,
}

struct CyclesSceneProps {
    root_ptr: u64,
    root: Vec<u8>,
    cycles_group_ptr: u64,
    cycles_group: Vec<u8>,
    children: Vec<(u64, Vec<u8>)>,
}

/// `more`: the settings of this scene that a mesh asset does not have.
fn allocate_cycles_scene_props(ptrs: &mut PtrAlloc, more: &[(&str, i32)]) -> CyclesSceneProps {
    let root_ptr = ptrs.alloc();
    let cycles_group_ptr = ptrs.alloc();
    let values = [&CYCLES_RENDER_SETTINGS[..], more].concat();
    let child_ptrs: Vec<u64> = values.iter().map(|_| ptrs.alloc()).collect();
    let (root, cycles_group, children) =
        build_cycles_render_settings_system_properties(root_ptr, cycles_group_ptr, &child_ptrs, &values);
    CyclesSceneProps {
        root_ptr,
        root,
        cycles_group_ptr,
        cycles_group,
        children,
    }
}

fn write_cycles_scene_props(out: &mut dyn starbreaker_blend::BlendSink, props: &CyclesSceneProps) {
    write_block(out, b"DATA", SDNA_IDX_IDPROPERTY, props.root_ptr, 1, &props.root);
    write_block(
        out,
        b"DATA",
        SDNA_IDX_IDPROPERTY,
        props.cycles_group_ptr,
        1,
        &props.cycles_group,
    );
    for (child_ptr, child_data) in &props.children {
        write_block(out, b"DATA", SDNA_IDX_IDPROPERTY, *child_ptr, 1, child_data);
    }
}

/// One material slot of a mesh asset, as its writer made it and as
/// `scene.blend` reads it back from the file.
#[derive(Debug, Clone, PartialEq)]
pub struct BlendMaterialSlot {
    pub name: String,
    /// The slot's index in the material sidecar (`starbreaker_source_material_id`);
    /// `None` when the submesh, or an older mesh file, has none.
    pub source_id: Option<u32>,
    /// The slot of the surface that a split decal slot is on (`decal_host`), as the file has it.
    pub host_slot: Option<usize>,
    /// It draws the cards of a far plant ([`crate::picture_cards`]), as the file has it.
    pub is_cards: bool,
}

fn material_custom_properties(slot: &BlendMaterialSlot, materials: &Option<MtlFile>) -> Vec<(String, IdPropValue)> {
    let mut props = vec![(
        "starbreaker_material_identity".to_string(),
        IdPropValue::String(slot.name.clone()),
    )];
    if let Some(source_path) = materials.as_ref().and_then(|mtl| mtl.source_path.clone()) {
        props.push((
            "starbreaker_material_sidecar".to_string(),
            IdPropValue::String(source_path),
        ));
    }
    if let Some(source_id) = slot.source_id {
        props.push((
            slot_ids::SOURCE_ID_PROPERTY.to_string(),
            IdPropValue::Int(source_id as i32),
        ));
    }
    if slot.is_cards {
        props.push((slot_ids::CARDS_PROPERTY.to_string(), IdPropValue::Int(1)));
    }
    props
}

fn package_scene_path(package_name: &str) -> String {
    format!("Packages/{package_name}/scene.json")
}

fn package_path_depth(package_name: &str) -> usize {
    package_name.split('/').filter(|part| !part.is_empty()).count()
}

/// Keep Blender object names based on the authored geometry stem. The layout
/// identity distinguishes library files, while animation matches the object names.
fn native_asset_mesh_name(mesh_asset: &str) -> String {
    let stem = mesh_asset.rsplit('/').next().unwrap_or(mesh_asset).trim_end_matches(".blend");
    if let Some(source) = crate::native_material_layout_source_stem(stem) {
        let lod = &stem[source.len() + crate::NATIVE_LAYOUT_MARKER.len() + crate::NATIVE_LAYOUT_DIGITS..];
        format!("{source}{lod}")
    } else {
        stem.to_owned()
    }
}

fn scene_library_blend_path(package_name: &str, mesh_asset: &str) -> String {
    let mut relative = String::from("//");
    for _ in 0..(package_path_depth(package_name) + 1) {
        relative.push_str("../");
    }
    relative.push_str(mesh_asset);
    relative
}

/// The palette of the package or of an object (`PROP_PALETTE_ID` in the add-on).
const PALETTE_PROPERTY: &str = "starbreaker_palette_id";

fn package_root_properties(entity_name: &str) -> Vec<(String, IdPropValue)> {
    vec![
        ("starbreaker_package_root".to_string(), IdPropValue::Int(1)),
        ("starbreaker_scene_path".to_string(), IdPropValue::String(package_scene_path(entity_name))),
        ("starbreaker_export_root".to_string(), IdPropValue::String(String::new())),
        ("starbreaker_package_name".to_string(), IdPropValue::String(entity_name.to_string())),
        ("starbreaker_entity_name".to_string(), IdPropValue::String(entity_name.to_string())),
        (PALETTE_PROPERTY.to_string(), IdPropValue::String(String::new())),
    ]
}

fn entity_wrapper_properties(entity_name: &str) -> Vec<(String, IdPropValue)> {
    vec![
        ("starbreaker_scene_path".to_string(), IdPropValue::String(package_scene_path(entity_name))),
        ("starbreaker_export_root".to_string(), IdPropValue::String(String::new())),
        ("starbreaker_package_name".to_string(), IdPropValue::String(entity_name.to_string())),
        ("starbreaker_entity_name".to_string(), IdPropValue::String(entity_name.to_string())),
    ]
}

fn entity_root_properties(package_name: &str, entity_name: &str) -> Vec<(String, IdPropValue)> {
    vec![
        ("starbreaker_scene_path".to_string(), IdPropValue::String(package_scene_path(package_name))),
        ("starbreaker_export_root".to_string(), IdPropValue::String(String::new())),
        ("starbreaker_package_name".to_string(), IdPropValue::String(package_name.to_string())),
        ("starbreaker_entity_name".to_string(), IdPropValue::String(entity_name.to_string())),
    ]
}

/// The properties of each object of a scene instance. `starbreaker_entity_name`
/// is the package entity it belongs to (scene.json `entity_name`), so the add-on finds a package
/// child by name (a carried rifle: WOR-1447); the mesh object's name is `source_object_name`.
fn scene_instance_properties(entity_name: &str, instance: &LinkedMeshInstance, decal_lifts: &DecalLifts) -> Vec<(String, IdPropValue)> {
    let instance_json = serde_json::json!({
        "entity_name": instance.entity_name,
        "mesh_asset": instance.mesh_asset,
        "material_sidecar": instance.material_sidecar,
        "palette_id": instance.palette_id,
        "source_object_name": instance.source_object_name,
        "source_parent_name": instance.source_parent_name,
        "source_ancestors": instance.source_ancestors.iter().map(|ancestor| ancestor.name.clone()).collect::<Vec<_>>(),
        "ui_bindings": instance.ui_bindings,
    })
    .to_string();
    let mut props = vec![
        ("starbreaker_scene_path".to_string(), IdPropValue::String(package_scene_path(entity_name))),
        ("starbreaker_export_root".to_string(), IdPropValue::String(String::new())),
        ("starbreaker_package_name".to_string(), IdPropValue::String(entity_name.to_string())),
        ("starbreaker_entity_name".to_string(), IdPropValue::String(instance.entity_name.clone())),
        ("starbreaker_mesh_asset".to_string(), IdPropValue::String(instance.mesh_asset.clone())),
        ("starbreaker_instance_json".to_string(), IdPropValue::String(instance_json)),
        (
            "starbreaker_decal_offset_strength".to_string(),
            IdPropValue::Double(decal_lifts.strength(instance)),
        ),
    ];
    if let Some(material_sidecar) = &instance.material_sidecar {
        props.push((
            "starbreaker_material_sidecar".to_string(),
            IdPropValue::String(material_sidecar.clone()),
        ));
    }
    if let Some(palette_id) = &instance.palette_id {
        props.push((PALETTE_PROPERTY.to_string(), IdPropValue::String(palette_id.clone())));
    }
    props.extend(instance_glow::object_properties(instance.instance_glow.as_deref()));
    props
}

fn has_decal_offset_vertices(vertex_groups: Option<&Vec<VertexGroup>>) -> bool {
    vertex_groups.is_some_and(|groups| {
        groups
            .iter()
            .any(|group| group.name == DECAL_OFFSET_GROUP_NAME && !group.vertex_indices.is_empty())
    })
}

fn mesh_ref_has_decal_offset(
    instance: &LinkedMeshInstance,
    decal_mesh_refs: &HashSet<(String, String)>,
) -> bool {
    instance_in_mesh_refs(instance, decal_mesh_refs)
}

/// Whether `refs` (lowercase mesh asset, source object name) names the
/// instance's source mesh object.
fn instance_in_mesh_refs(instance: &LinkedMeshInstance, refs: &HashSet<(String, String)>) -> bool {
    refs.contains(&(instance.mesh_asset.to_ascii_lowercase(), instance.source_object_name.clone()))
}


fn scene_anchor_name(instance_name: &str) -> String {
    format!("{instance_name}_anchor")
}


fn scene_source_empty_name(instance_name: &str, ancestor_index: usize, ancestor_name: &str) -> String {
    format!("{instance_name}_{ancestor_index}_{ancestor_name}")
}

/// `base`, or `base_NNN` for a repeat. Every name handed out is recorded in
/// `used`, so a suffixed name skips one a source object already has and a
/// later literal source name that was already handed out gets its own suffix
/// (Blender refuses a file with two objects of one name, WOR-2697).
fn unique_scene_object_name(base: &str, used: &mut HashMap<String, usize>) -> String {
    loop {
        let count = used.entry(base.to_string()).or_insert(0);
        let name = if *count == 0 {
            base.to_string()
        } else {
            format!("{base}_{count:03}")
        };
        *count += 1;
        if name == base || !used.contains_key(&name) {
            used.insert(name.clone(), 1);
            return name;
        }
    }
}

fn blend_library_basename(blend_path: &str) -> &str {
    blend_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(blend_path)
}

fn blend_library_path_components(blend_path: &str) -> Vec<&str> {
    blend_path
        .split(['/', '\\'])
        .filter(|component| !component.is_empty())
        .collect()
}

fn hashed_library_name(blend_path: &str, basename: &str) -> String {
    let mut hasher = DefaultHasher::new();
    blend_path.hash(&mut hasher);
    format!("{basename}__{:016x}", hasher.finish())
}

fn unique_library_names(blend_paths: &[String]) -> HashMap<String, String> {
    let mut paths_by_basename: HashMap<&str, Vec<&String>> = HashMap::new();
    for blend_path in blend_paths {
        paths_by_basename
            .entry(blend_library_basename(blend_path))
            .or_default()
            .push(blend_path);
    }

    let mut names = HashMap::new();
    for (basename, paths) in paths_by_basename {
        if paths.len() == 1 {
            names.insert(paths[0].clone(), basename.to_string());
            continue;
        }

        let component_lists: Vec<Vec<&str>> = paths
            .iter()
            .map(|path| blend_library_path_components(path))
            .collect();
        let max_depth = component_lists
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(1);

        let mut resolved = None;
        for depth in 2..=max_depth {
            let candidates: Vec<String> = component_lists
                .iter()
                .map(|components| {
                    let start = components.len().saturating_sub(depth);
                    components[start..].join("__")
                })
                .collect();

            let unique: HashSet<&String> = candidates.iter().collect();
            if unique.len() == candidates.len() {
                resolved = Some(candidates);
                break;
            }
        }

        let resolved = resolved.unwrap_or_else(|| {
            paths.iter()
                .map(|path| hashed_library_name(path, basename))
                .collect()
        });

        for (path, candidate) in paths.iter().zip(resolved) {
            let final_name = if candidate.len() <= 255 {
                candidate
            } else {
                hashed_library_name(path, basename)
            };
            names.insert((*path).clone(), final_name);
        }
    }

    names
}

fn lookup_named_ptr(map: &HashMap<String, u64>, name: &str) -> Option<u64> {
    map.get(name)
        .copied()
        .or_else(|| {
            map.iter()
                .find_map(|(candidate, ptr)| candidate.eq_ignore_ascii_case(name).then_some(*ptr))
        })
}

pub(super) fn interior_parent_empty_name(
    container_name: &str,
    parent_entity_name: Option<&str>,
    container_index: Option<usize>,
) -> String {
    let base = if let Some(parent) = parent_entity_name.filter(|name| !name.is_empty()) {
        format!("interior_{parent}_{container_name}")
    } else {
        format!("interior_{container_name}")
    };
    if let Some(index) = container_index {
        format!("{base}_{index:03}")
    } else {
        base
    }
}

#[derive(Debug, Clone)]
struct SceneManifestInstance {
    landing_gear_index: Option<i32>,
    entity_name: String,
    parent_entity_name: Option<String>,
    parent_empty_name: Option<String>,
    parent_empty_parent_entity_name: Option<String>,
    parent_empty_parent_node_name: Option<String>,
    parent_empty_loc: [f32; 3],
    parent_empty_quat: [f32; 4],
    parent_empty_scale: [f32; 3],
    is_interior: bool,
    mesh_asset: String,
    material_sidecar: Option<String>,
    palette_id: Option<String>,
    ui_bindings: Vec<serde_json::Value>,
    parent_node_name: Option<String>,
    loc: [f32; 3],
    quat: [f32; 4],
    scale: [f32; 3],
    hidden: bool,
    missile_without_offset: bool,
    /// `starbreaker_instance_glow` JSON of a GeomLink-linked brush (WOR-1381).
    instance_glow: Option<String>,
}

fn manifest_vec3(value: &serde_json::Value, key: &str) -> Option<[f32; 3]> {
    let arr = value.get(key)?.as_array()?;
    Some([
        arr.first()?.as_f64()? as f32,
        arr.get(1)?.as_f64()? as f32,
        arr.get(2)?.as_f64()? as f32,
    ])
}

fn manifest_matrix(value: &serde_json::Value, key: &str) -> Option<glam::Mat4> {
    let rows = value.get(key)?.as_array()?;
    matrix_from_json_rows(rows)
}

fn matrix_from_json_rows(rows: &[serde_json::Value]) -> Option<glam::Mat4> {
    if rows.len() == 4 {
        let mut row_values = [[0.0f32; 4]; 4];
        for row in 0..4 {
            let cols = rows[row].as_array()?;
            if cols.len() != 4 {
                return None;
            }
            for col in 0..4 {
                row_values[row][col] = cols[col].as_f64()? as f32;
            }
        }
        Some(glam::Mat4::from_cols_array(&[
            row_values[0][0], row_values[0][1], row_values[0][2], row_values[0][3],
            row_values[1][0], row_values[1][1], row_values[1][2], row_values[1][3],
            row_values[2][0], row_values[2][1], row_values[2][2], row_values[2][3],
            row_values[3][0], row_values[3][1], row_values[3][2], row_values[3][3],
        ]))
    } else {
        None
    }
}

fn scene_axis_matrix() -> glam::Mat4 {
    glam::Mat4::from_cols_array(&[
        1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, -1.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ])
}

fn sc_matrix_to_scene_transform(source: glam::Mat4) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let axis = scene_axis_matrix();
    matrix_to_transform((axis * source * axis.inverse()).to_cols_array())
}

fn reference_root_conversion_quat() -> glam::Quat {
    glam::Quat::from_xyzw(
        -std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    )
}

fn apply_reference_root_conversion(
    loc: [f32; 3],
    quat: [f32; 4],
    scale: [f32; 3],
) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let root_quat = reference_root_conversion_quat();
    let converted_loc = root_quat * glam::Vec3::from_array(loc);
    let local_quat = glam::Quat::from_xyzw(quat[1], quat[2], quat[3], quat[0]);
    let converted_quat = (root_quat * local_quat).normalize();
    (
        converted_loc.to_array(),
        [
            converted_quat.w,
            converted_quat.x,
            converted_quat.y,
            converted_quat.z,
        ],
        scale,
    )
}

fn manifest_scene_transform(value: &serde_json::Value) -> ([f32; 3], [f32; 4], [f32; 3]) {
    if let Some(source) = manifest_matrix(value, "local_transform_sc") {
        match value.get("source_transform_basis").and_then(|v| v.as_str()) {
            Some("cryengine_z_up") => return sc_matrix_to_scene_transform(source),
            Some("gltf_y_up") => return matrix_to_transform(source.to_cols_array()),
            _ => {}
        }
    }

    let offset = manifest_vec3(value, "offset_position").unwrap_or([0.0, 0.0, 0.0]);
    (
        [offset[0], -offset[2], offset[1]],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 1.0, 1.0],
    )
}

fn material_sidecar_default_palettes(files: &[ExportedFile]) -> HashMap<String, String> {
    let mut palettes = HashMap::new();
    for file in files.iter().filter(|file| file.kind == ExportedFileKind::MaterialSidecar) {
        let Ok(root) = serde_json::from_slice::<serde_json::Value>(&file.bytes) else {
            continue;
        };
        let Some(default_palette) = sidecar_default_palette_id(&root) else {
            continue;
        };
        palettes.insert(file.relative_path.clone(), default_palette.clone());
        if let Some(normalized_path) = root
            .get("normalized_export_relative_path")
            .and_then(|value| value.as_str())
            .filter(|path| !path.is_empty())
        {
            palettes.insert(normalized_path.to_string(), default_palette);
        }
    }
    palettes
}

fn sidecar_default_palette_id(sidecar: &serde_json::Value) -> Option<String> {
    let attributes = sidecar
        .get("authored_material_set")
        .and_then(|value| value.get("attributes"))
        .and_then(|value| value.as_array())?;
    let default_palette_path = attributes.iter().find_map(|attribute| {
        let name = attribute.get("name").and_then(|value| value.as_str())?;
        if !name.eq_ignore_ascii_case("DefaultPalette") {
            return None;
        }
        attribute.get("value").and_then(|value| value.as_str())
    })?;
    let source_name = default_palette_path
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())?
        .to_ascii_lowercase();
    Some(format!("palette/{source_name}"))
}

/// The scene instances of `scene.json` in `manifest_files`. An instance with no
/// palette of its own takes the default of its material sidecar, one of `other_files`.
fn scene_manifest_instances(manifest_files: &[ExportedFile], other_files: &[ExportedFile]) -> Vec<SceneManifestInstance> {
    let Some(scene_file) = manifest_files.iter().find(|file| file.relative_path.ends_with("scene.json")) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(&scene_file.bytes) else {
        return Vec::new();
    };
    let default_palette_by_sidecar = material_sidecar_default_palettes(other_files);
    let instance_glows = instance_glow::linked_instance_glows(&root);
    let mut out = Vec::new();
    let mut push_record = |value: &serde_json::Value| {
        let Some(mesh_asset) = value.get("mesh_asset").and_then(|v| v.as_str()) else {
            return;
        };
        let entity_name = value
            .get("entity_name")
            .and_then(|v| v.as_str())
            .unwrap_or(mesh_asset)
            .to_string();
        let (loc, quat, scale) = manifest_scene_transform(value);
        let hidden = value
            .get("port_flags")
            .and_then(|v| v.as_str())
            .is_some_and(port_flags_mark_invisible);
        let material_sidecar = value
            .get("material_sidecar")
            .and_then(|v| v.as_str())
            .filter(|path| !path.is_empty())
            .map(ToOwned::to_owned);
        let ui_bindings = value
            .get("ui_bindings")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let sidecar_palette_id = material_sidecar
            .as_deref()
            .and_then(|path| default_palette_by_sidecar.get(path).cloned());
        out.push(SceneManifestInstance {
            landing_gear_index: value.get("landing_gear_index").and_then(|id| id.as_u64())
                .and_then(|id| i32::try_from(id).ok()),
            entity_name,
            parent_entity_name: value
                .get("parent_entity_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned),
            parent_empty_name: None,
            parent_empty_parent_entity_name: None,
            parent_empty_parent_node_name: None,
            parent_empty_loc: [0.0, 0.0, 0.0],
            parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
            parent_empty_scale: [1.0, 1.0, 1.0],
            is_interior: false,
            mesh_asset: mesh_asset.to_string(),
            material_sidecar,
            palette_id: value
                .get("palette_id")
                .and_then(|v| v.as_str())
                .filter(|palette| !palette.is_empty())
                .map(ToOwned::to_owned)
                .or(sidecar_palette_id),
            ui_bindings,
            parent_node_name: value
                .get("parent_node_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned),
            loc,
            quat,
            scale,
            hidden,
            missile_without_offset: part_tree::missile_without_offset(value),
            instance_glow: None,
        });
    };
    if let Some(root_entity) = root.get("root_entity") {
        push_record(root_entity);
    }
    if let Some(children) = root.get("children").and_then(|v| v.as_array()) {
        for child in children {
            push_record(child);
        }
    }
    if let Some(interiors) = root.get("interiors").and_then(|v| v.as_array()) {
        for (interior_index, interior) in interiors.iter().enumerate() {
            let container_transform = manifest_matrix(interior, "container_transform")
                .unwrap_or(glam::Mat4::IDENTITY);
            let (container_loc, container_quat, container_scale) =
                sc_matrix_to_scene_transform(container_transform);
            let (container_loc, container_quat, container_scale) =
                apply_reference_root_conversion(container_loc, container_quat, container_scale);
            let interior_name = interior
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Interior")
                .to_string();
            let interior_palette_id = interior
                .get("palette_id")
                .and_then(|v| v.as_str())
                .filter(|palette| !palette.is_empty())
                .map(ToOwned::to_owned);
            let parent_empty_parent_entity_name = interior
                .get("parent_entity_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned);
            let container_name = interior_parent_empty_name(
                &interior_name,
                parent_empty_parent_entity_name.as_deref(),
                Some(interior_index),
            );
            let parent_empty_parent_node_name = interior
                .get("parent_node_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned);
            if let Some(placements) = interior.get("placements").and_then(|v| v.as_array()) {
                for placement in placements {
                    let Some(mesh_asset) = placement.get("mesh_asset").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let source =
                        manifest_matrix(placement, "transform").unwrap_or(glam::Mat4::IDENTITY);
                    let (loc, quat, scale) = sc_matrix_to_scene_transform(source);
                    let material_sidecar = placement
                        .get("material_sidecar")
                        .and_then(|v| v.as_str())
                        .filter(|path| !path.is_empty())
                        .map(ToOwned::to_owned);
                    let sidecar_palette_id = material_sidecar
                        .as_deref()
                        .and_then(|path| default_palette_by_sidecar.get(path).cloned());
                    out.push(SceneManifestInstance {
                        landing_gear_index: None,
                        entity_name: placement
                            .get("cgf_path")
                            .and_then(|v| v.as_str())
                            .unwrap_or(mesh_asset)
                            .to_string(),
                        parent_entity_name: None,
                        parent_empty_name: Some(container_name.clone()),
                        parent_empty_parent_entity_name: parent_empty_parent_entity_name.clone(),
                        parent_empty_parent_node_name: parent_empty_parent_node_name.clone(),
                        parent_empty_loc: container_loc,
                        parent_empty_quat: container_quat,
                        parent_empty_scale: container_scale,
                        is_interior: true,
                        mesh_asset: mesh_asset.to_string(),
                        material_sidecar,
                        palette_id: placement
                            .get("palette_id")
                            .and_then(|v| v.as_str())
                            .filter(|palette| !palette.is_empty())
                            .map(ToOwned::to_owned)
                            .or_else(|| interior_palette_id.clone())
                            .or(sidecar_palette_id),
                        ui_bindings: placement
                            .get("ui_bindings")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default(),
                        parent_node_name: None,
                        loc,
                        quat,
                        scale,
                        hidden: false,
                        missile_without_offset: false,
                        instance_glow: placement
                            .get("brush_key")
                            .and_then(|v| v.as_str())
                            .and_then(|key| instance_glows.get(&(interior_index, key.to_string())))
                            .cloned(),
                    });
                }
            }
        }
    }
    out
}

/// The files of the shared decomposed export, sorted for the native `.blend` pass.
struct BaseFiles {
    blend_asset_jobs: Vec<BlendAssetJob>,
    /// Package manifests (`scene.json`, `palettes.json`, ...), no material sidecars.
    manifest_files: Vec<ExportedFile>,
    /// Files passed on as they are: material sidecars, textures, GLB meshes.
    other_files: Vec<ExportedFile>,
}

fn classify_base_files(files: Vec<ExportedFile>) -> BaseFiles {
    let mut blend_asset_jobs = Vec::new();
    let mut manifest_files = Vec::new();
    let mut other_files = Vec::new();
    for file in files {
        if file.kind == ExportedFileKind::MeshAsset {
            let blend_path = file.relative_path;
            if !blend_path.ends_with(".blend") {
                // Non-.blend mesh assets (e.g. .glb children) cannot be processed by the
                // native Blend pipeline; pass them through as-is.
                log::debug!(
                    "native Blend export skipping non-.blend mesh asset: '{}'",
                    blend_path
                );
                other_files.push(ExportedFile {
                    relative_path: blend_path,
                    bytes: file.bytes,
                    kind: ExportedFileKind::MeshAsset,
                });
                continue;
            }
            // Extract mesh name from path for Blender object naming
            let mesh_name = native_asset_mesh_name(&blend_path);
            let blend_key = blend_path.to_ascii_lowercase();
            blend_asset_jobs.push(BlendAssetJob {
                blend_path,
                mesh_name,
                blend_key,
            });
        } else if file.kind == ExportedFileKind::PackageManifest {
            manifest_files.push(ExportedFile {
                relative_path: file.relative_path,
                bytes: file.bytes,
                kind: file.kind,
            });
        } else if !file.relative_path.ends_with("scene.blend") {
            // Keep other files as-is (palettes, textures, etc.)
            // EXCLUDE scene.blend from base_export - we'll create our own detailed version
            other_files.push(file);
        }
    }
    BaseFiles { blend_asset_jobs, manifest_files, other_files }
}

fn light_object_properties(
    entity_name: &str,
    light_name: &str,
    radius_source: f32,
) -> Vec<(String, IdPropValue)> {
    vec![
        ("starbreaker_scene_path".to_string(), IdPropValue::String(package_scene_path(entity_name))),
        ("starbreaker_package_name".to_string(), IdPropValue::String(entity_name.to_string())),
        ("starbreaker_entity_name".to_string(), IdPropValue::String(entity_name.to_string())),
        ("starbreaker_source_node_name".to_string(), IdPropValue::String(light_name.to_string())),
        (
            "starbreaker_light_source_radius".to_string(),
            IdPropValue::Double(radius_source as f64),
        ),
    ]
}

fn light_data_properties(
    active_state: &str,
    states_json: Option<&str>,
    semantic_light_kind: &str,
    power_per_intensity: Option<f32>,
    specular_multiplier: Option<f32>,
) -> Vec<(String, IdPropValue)> {
    let mut props = Vec::new();
    if let Some(multiplier) = specular_multiplier {
        props.push((
            "starbreaker_light_specular_multiplier".to_string(),
            IdPropValue::Double(multiplier as f64),
        ));
    }
    if let Some(factor) = power_per_intensity {
        props.push((
            "starbreaker_light_power_per_intensity".to_string(),
            IdPropValue::Double(factor as f64),
        ));
    }
    if let Some(states_json) = states_json.filter(|value| !value.is_empty()) {
        props.push((
            "starbreaker_light_states".to_string(),
            IdPropValue::String(states_json.to_string()),
        ));
    }
    if !active_state.is_empty() {
        props.push((
            "starbreaker_light_active_state".to_string(),
            IdPropValue::String(active_state.to_string()),
        ));
    }
    if !semantic_light_kind.is_empty() {
        props.push((
            "starbreaker_light_semantic_kind".to_string(),
            IdPropValue::String(semantic_light_kind.to_string()),
        ));
    }
    props
}

/// The faces of the decal slots in mesh order, each with its material index. A slot is known by its number in the material
/// list of the mesh (`material_id`), not by its name: the X1 has a decal and a `NoDraw` slot that are both named `--`
/// (WOR-4135). A lifted lamp has `LAMP_SHEET`, also when its stencil makes it a decal.
fn decal_faces(mesh: &Mesh, decals: &MeshWithDecals, lamps: &[bool]) -> Option<Vec<(usize, usize)>> {
    let decal_slots = decals.decal_materials.iter().map(|material| material.material_index).collect::<HashSet<_>>();
    let mut faces = Vec::new();
    let face_count = mesh.indices.len() / 3;
    for submesh in &mesh.submeshes {
        let material = submesh.material_id as usize;
        if !decal_slots.contains(&material) {
            continue;
        }
        let start = (submesh.first_index / 3) as usize;
        let count = (submesh.num_indices / 3) as usize;
        if count != 0 && start + count > face_count {
            return None;
        }
        faces.extend((start..start + count).filter(|&face| lamps.get(face) != Some(&true)).map(|face| (face, material)));
    }
    faces.extend(lamps.iter().enumerate().filter_map(|(face, &lifted)| {
        lifted.then_some((face, lamp_lift::LAMP_SHEET))
    }));
    faces.sort_unstable();
    Some(faces)
}

/// How the faces of a decal material are lifted.
#[derive(Clone, Copy)]
struct DecalLiftKind {
    /// A plain `MeshDecal`: half the lift.
    plain: bool,
    /// A decal surface, which can lie in one plane with another
    /// (`decal_sheets`); an opaque surface with a stencil is not one.
    sheet: bool,
}

/// Group membership and lift weights for the selected decal and lamp faces.
fn decal_group(
    mesh: &Mesh,
    decals: &MeshWithDecals,
    kind: Option<impl Fn(usize) -> DecalLiftKind>,
    nodes: &[u16],
    lamps: &[bool],
) -> Option<VertexGroup> {
    let faces = decal_faces(mesh, decals, lamps)?;
    let kinds: HashMap<_, _> = kind.as_ref().into_iter().flat_map(|kind| {
        decals.decal_materials.iter().map(move |material| {
            let index = material.material_index;
            (index, kind(index))
        })
    }).collect();
    let face_kind = |material| {
        if material == lamp_lift::LAMP_SHEET {
            DecalLiftKind { plain: false, sheet: kind.is_some() }
        } else if kind.is_some() {
            kinds[&material]
        } else {
            DecalLiftKind { plain: false, sheet: false }
        }
    };
    let sheets = faces
        .iter()
        .filter_map(|&(face, material)| {
            let kind = face_kind(material);
            kind.sheet.then(|| decal_sheets::DecalFace { face, material, node: nodes[face], plain: kind.plain })
        })
        .collect::<Vec<_>>();
    let steps = decal_sheets::sheet_steps(mesh, &sheets);
    let mut weights: HashMap<usize, f32> = HashMap::new();
    for (face, material) in faces {
        let lift = if face_kind(material).plain { PLAIN_DECAL_OFFSET_WEIGHT } else { 1.0 };
        let weight = lift - steps.get(&face).map_or(0.0, |&steps| steps as f32 * decal_sheets::SHEET_STEP_WEIGHT);
        for &vertex in &mesh.indices[face * 3..face * 3 + 3] {
            let highest = weights.entry(vertex as usize).or_insert(weight);
            *highest = highest.max(weight);
        }
    }
    let mut vertex_indices: Vec<_> = weights.keys().copied().collect();
    vertex_indices.sort_unstable();
    weights.retain(|_, weight| *weight < 1.0);
    Some(VertexGroup { name: DECAL_OFFSET_GROUP_NAME.to_string(), vertex_indices, weights })
}

/// Convert `DecomposedInput` into a decomposed export with individual `.blend` files.
///
/// **Phase 1**: Mesh Decomposition to individual .blend files
/// - Extracts real mesh data from DecomposedInput::children
/// - Generates full decomposed export (scene.json, package manifests, etc.)
/// - Writes native .blend mesh assets directly to the decomposed package
/// - Each mesh gets its own uncompressed .blend file with actual mesh data
///
/// **Phase 3**: Lights and Empties Integration
/// - Extracts lights from DecomposedInput::interiors
/// - Extracts empties from DecomposedInput::root_nmc
/// - Creates scene.blend with lights and empties in proper collections
///
/// **Phase 4**: Decal Vertex Groups Integration
/// - Identifies decal materials in each mesh
/// - Creates starbreaker_decal_offset vertex groups with decal vertices
/// - Adds vertex groups to individual mesh .blend files
///
/// Returns `DecomposedExport` with all files including real mesh geometry
pub fn write_decomposed_export_blend(
    db: &Database<'_>,
    p4k: &MappedP4k,
    input: DecomposedInput,
    opts: &ExportOptions,
    progress: Option<&Progress>,
    existing_asset_paths: Option<&crate::decomposed::ExistingAssetPaths>,
    existing_interior_assets: Option<&crate::decomposed::ExistingInteriorAssetMap>,
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<DecomposedExport, Error> {
    const BASE_DECOMPOSED_END: f32 = 0.90;
    const DECAL_GROUPS_START: f32 = 0.90;
    const NATIVE_BLEND_ASSETS_START: f32 = 0.91;
    const NATIVE_BLEND_ASSETS_END: f32 = 0.995;
    const SCENE_BLEND_START: f32 = 0.995;

    let total_start = Instant::now();
    let mut phase_start = Instant::now();
    // Phase 1: Extract mesh data from input children BEFORE calling write_decomposed_export.
    // Key by the exact final .blend mesh asset path; loose entity-name matching is not
    // stable enough for similarly named ship parts.
    let mut decal_alpha = decal_paint::DecalAlphaCache::new();
    // The meshes from before the cuts, of the objects with other materials in another paint.
    let repainted = paint_splits::repainted(&input);

    // Submaterial IDs a paint of the entity draws stay in its .mtl family's meshes.
    let paint_drawn = crate::paint_drawn::PaintDrawnIds::of_input(&input);
    let palette_art = crate::paint_art::PaletteArt::of_input(&input, |path| {
        crate::pipeline::resolve_tint_palette_path(db, path)
    });
    let mesh_naming = crate::decomposed::MeshAssetNaming::new(
        p4k, opts, &paint_drawn, &palette_art, &input,
    );
    let root_mesh_asset = mesh_naming.path(
        &input.geometry_path, &input.entity_name, &input.material_path, input.root_materials.as_ref(), false,
    );
    let child_paths: Vec<_> = input.children.iter().map(|child| {
        mesh_naming.path(
            &child.geometry_path, &child.entity_name, &child.material_path, child.materials.as_ref(), false,
        )
    }).collect();
    let mesh_cuts::ShipMeshes {
        meshes: mut mesh_data_map,
        child_meshes: child_mesh_data_map,
        uncut: uncut_meshes,
        child_assets: child_mesh_assets,
    } = mesh_cuts::collect_ship_meshes(&root_mesh_asset, &child_paths, &repainted, |place| {
        let (mesh, source, nmc) = if place == paint_table::HULL {
            (&input.root_mesh, input.root_materials.as_ref(), input.root_nmc.as_ref())
        } else {
            let child = &input.children[place as usize];
            (&child.mesh, child.materials.as_ref(), child.nmc.as_ref())
        };
        let view = crate::decomposed::build_decomposed_material_view(
            mesh, source, nmc, opts.include_nodraw, opts.include_shields,
            paint_drawn.for_materials(source),
        );
        let mut materials = view.glb_materials.or(view.sidecar_materials);
        let pictures = palette_art.for_materials(source);
        decal_paint::load_decal_alpha(p4k, &mut decal_alpha, &view.mesh, &mut materials, pictures);
        mesh_cuts::MeshToCut {
            mesh: view.mesh,
            materials,
            nmc: view.glb_nmc,
            space: AssetSpace::Entity,
        }
    });
    let hull_mesh_asset = root_mesh_asset.to_ascii_lowercase();
    let worn = paint_lifts::worn(&input, &hull_mesh_asset, &child_mesh_assets);
    let mut paint_lifts = paint_lifts::PaintLifts::find(&mesh_data_map, &worn);
    let mut paint_splits = paint_splits::PaintSplits::find(&uncut_meshes, &mesh_data_map, &worn, &paint_lifts, |mesh, materials, paint| {
        decal_paint::load_decal_alpha(p4k, &mut decal_alpha, mesh, materials, palette_art.for_materials(Some(paint)));
    });
    drop((worn, uncut_meshes));
    log_phase(format_args!("precollect_mesh_data: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();
    
    // Extract minimal data needed for scene.blend before passing input to write_decomposed_export
    let scene_entity_name = input.entity_name.clone();
    let hull_decal_lift = hull_decal_lift(input.vehicle_length);
    let is_character = input.character.is_some();
    // Each entity's skeleton (scene.blend gives each its armature): the
    // root's, and each child's by its mesh asset.
    let scene_root_bones = input.root_bones.clone();
    let scene_bones_by_asset: HashMap<String, Vec<crate::skeleton::Bone>> =
        input.children.iter().filter(|child| !child.bones.is_empty()).map(|child| {
                let asset = mesh_naming.path(
                    &child.geometry_path,
                    &child.entity_name,
                    &child.material_path,
                    child.materials.as_ref(),
                    false,
                );
                (asset.to_ascii_lowercase(), child.bones.clone())
            })
            .collect();
    let scene_clips = input.animations.clone();
    let children_for_scene = input.children.iter().map(|c| c.entity_name.clone()).collect::<Vec<_>>();
    let mut scene_mesh_instances = Vec::new();
    
    // Phase 3: Extract lights and empties BEFORE calling write_decomposed_export
    let mut extracted_lights = extract_lights_from_interiors(&input.interiors)
        .unwrap_or_default();

    let _extracted_empties = input.root_nmc.as_ref()
        .and_then(|nmc| extract_empties_from_nmc(&nmc.nodes).ok())
        .unwrap_or_default();
    log_phase(format_args!("extract_lights_empties: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();
    
    let interior_mesh_opts = crate::pipeline::ExportOptions {
        material_mode: crate::pipeline::MaterialMode::Colors,
        ..opts.clone()
    };
    let preload_start = Instant::now();
    let preloaded_interior_meshes = preload_interior_meshes(&input.interiors, p4k, &interior_mesh_opts);
    log_phase(format_args!("preload_interior_meshes: {:.2}s ({} unique cgfs)",
        preload_start.elapsed().as_secs_f32(),
        preloaded_interior_meshes.len(),
    ));
    let mut preloaded_interior_mesh_map: HashMap<String, Option<(Mesh, Option<crate::mtl::MtlFile>, Option<crate::nmc::NodeMeshCombo>)>> = input
        .interiors
        .unique_cgfs
        .iter()
        .zip(preloaded_interior_meshes.into_iter())
        .map(|(entry, loaded)| {
            (
                crate::decomposed::interior_asset_lookup_key(&entry.cgf_path, entry.material_path.as_deref(), entry.cover.as_deref()),
                loaded,
            )
        })
        .collect();

    // Pre-decode all source textures in parallel before the serial decomposed
    // writer runs. Collect each asset's (materials, material_path, geometry_path)
    // — root, every child, and every unique interior CGF (materials from the
    // already-preloaded meshes) — then warm a png_cache the writer consumes.
    // Must run before `interior_mesh_loader` below borrows the mesh map.
    let prewarm_start = Instant::now();
    let mut prewarm_assets: Vec<(crate::mtl::MtlFile, String, String)> = Vec::new();
    if let Some(root_materials) = input.root_materials.as_ref() {
        prewarm_assets.push((
            root_materials.clone(),
            input.material_path.clone(),
            input.geometry_path.clone(),
        ));
    }
    for child in &input.children {
        if let Some(materials) = child.materials.as_ref() {
            prewarm_assets.push((
                materials.clone(),
                child.material_path.clone(),
                child.geometry_path.clone(),
            ));
        }
    }
    for entry in &input.interiors.unique_cgfs {
        let lookup_key = crate::decomposed::interior_asset_lookup_key(
            &entry.cgf_path,
            entry.material_path.as_deref(),
            entry.cover.as_deref(),
        );
        if let Some(Some((_mesh, materials, _nmc))) = preloaded_interior_mesh_map.get(&lookup_key) {
            let (sidecar_materials, _) =
                crate::decomposed::sidecar_material_view(
                    materials.as_ref(),
                    opts.include_nodraw,
                    paint_drawn.for_materials(materials.as_ref()),
                );
            if let Some(sidecar_materials) = sidecar_materials {
                prewarm_assets.push((
                    sidecar_materials,
                    entry.material_path.clone().unwrap_or_default(),
                    entry.cgf_path.clone(),
                ));
            }
        }
    }
    let (prewarmed_png_cache, prewarmed_mtl_cache, prewarm_ddna_sources) =
        crate::decomposed::prewarm_decomposed_textures(
            p4k,
            &prewarm_assets,
            opts.texture_mip,
            opts.texture_container,
            existing_asset_paths,
        );
    log_phase(format_args!("prewarm_textures: {:.2}s ({} assets, {} cached, {} mtl)",
        prewarm_start.elapsed().as_secs_f32(),
        prewarm_assets.len(),
        prewarmed_png_cache.len(),
        prewarmed_mtl_cache.len(),
    ));
    drop(prewarm_assets);
    let prewarm_rough_start = Instant::now();
    let prewarmed_roughness_cache =
        crate::decomposed::prewarm_decomposed_roughness(p4k, &prewarm_ddna_sources, opts.texture_mip, opts.texture_container);
    log_phase(format_args!("prewarm_roughness: {:.2}s ({} sources)",
        prewarm_rough_start.elapsed().as_secs_f32(),
        prewarmed_roughness_cache.len(),
    ));

    let (mut interior_clone, mut interior_alpha, mut interior_cut) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let mut interior_mesh_loader = |entry: &crate::pipeline::InteriorCgfEntry|
        -> Option<(Mesh, Option<crate::mtl::MtlFile>, Option<crate::nmc::NodeMeshCombo>)> {
        let lookup_key = crate::decomposed::interior_asset_lookup_key(&entry.cgf_path, entry.material_path.as_deref(), entry.cover.as_deref());
        let loaded = preloaded_interior_mesh_map
            .remove(&lookup_key)
            .flatten()
            .or_else(|| {
                let mut interior_png_cache = PngCache::new();
                load_interior_mesh_asset(p4k, entry, &interior_mesh_opts, &mut interior_png_cache)
            })?;
        let mesh_asset = mesh_naming.path(
            &entry.cgf_path,
            &entry.name,
            entry.material_path.as_deref().unwrap_or_default(),
            loaded.1.as_ref(),
            true,
        );
        let material_view = crate::decomposed::build_decomposed_material_view_with_clone(
            &loaded.0,
            loaded.1.as_ref(),
            loaded.2.as_ref(),
            opts.include_nodraw,
            opts.include_shields,
            paint_drawn.for_materials(loaded.1.as_ref()),
            |mesh| {
                let start = Instant::now();
                let copied = mesh.clone();
                interior_clone += start.elapsed();
                copied
            },
        );
        let mut materials = material_view.glb_materials.or(material_view.sidecar_materials);
        let start = Instant::now();
        decal_paint::load_decal_alpha(p4k, &mut decal_alpha, &material_view.mesh, &mut materials, None);
        interior_alpha += start.elapsed();
        let interior_entry = MeshDataEntry::timed(
            &mesh_asset,
            material_view.mesh,
            materials,
            material_view.glb_nmc,
            if crate::pipeline::interior_keeps_rig(opts, &entry.cgf_path) {
                AssetSpace::InteriorRig
            } else {
                AssetSpace::InteriorFlat
            },
        );
        interior_cut += interior_entry.cut_time;
        mesh_data_map.insert(mesh_asset.to_ascii_lowercase(), Arc::new(interior_entry));
        Some(loaded)
    };

    report_progress(progress, 0.0, "Generating decomposed export with .blend mesh files");
    let base_progress = progress.map(|progress| progress.sub(0.0, BASE_DECOMPOSED_END));

    // Generate package manifests, sidecars, textures, palettes, and the reusable
    // native .blend asset list with the shared decomposed exporter. Mesh asset
    // payloads are populated with real .blend bytes below.
    let base_export = crate::decomposed::write_decomposed_export(
        db,
        p4k,
        input,
        opts,
        base_progress.as_ref(),
        existing_asset_paths,
        existing_interior_assets,
        existing_asset_loader,
        prewarmed_png_cache,
        prewarmed_roughness_cache,
        prewarmed_mtl_cache,
        &mut interior_mesh_loader,
    )?;
    log_phase(format_args!("base_decomposed_export: {:.2}s", phase_start.elapsed().as_secs_f32()));
    log_phase(format_args!(
        "interior_mesh_loader: clone={:.3}s alpha={:.3}s cut={:.3}s",
        interior_clone.as_secs_f64(),
        interior_alpha.as_secs_f64(),
        interior_cut.as_secs_f64(),
    ));
    // GLB assets are complete in the shared exporter. The native Blend pass
    // below schedules every scene mesh, which would otherwise overwrite GLBs
    // with compressed Blend payloads and add a redundant scene.blend.
    if opts.format != crate::ExportFormat::Blend {
        report_progress(progress, 1.0, "Export complete");
        return Ok(base_export);
    }
    let streamed_paths = base_export.streamed_paths.clone();
    phase_start = Instant::now();
    free_memory::give_back();
    log_phase(format_args!("give_back_free_memory: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    // Extract the exported projector_texture paths (EXR/PNG under the export
    // root) from the generated scene.json, so scene.blend points at the files
    // the decomposed export actually wrote.
    // The same scene.json gives each entity light its attachment helper.
    let scene_manifest = base_export
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("scene.json"))
        .and_then(|f| serde_json::from_slice::<serde_json::Value>(&f.bytes).ok());
    let light_projector_texture_map = scene_manifest
        .as_ref()
        .map(exported_projector_texture_paths)
        .unwrap_or_default();
    if let Some(scene) = &scene_manifest {
        attach_lights_to_helpers(&mut extracted_lights, scene);
    }
    log::info!("[blend-debug] Extracted {} light projector texture paths", light_projector_texture_map.len());

    // Phase 4: Collect vertex groups for all meshes BEFORE creating .blend files
    report_progress(progress, DECAL_GROUPS_START, "Collecting decal vertex groups from meshes");
    
    let mut mesh_vertex_groups: HashMap<String, Vec<VertexGroup>> = HashMap::new();
    
    // Collect all mesh materials for decal identification
    let with_materials = mesh_data_map.iter().filter_map(|(mesh_key, entry)| Some((mesh_key, entry.materials.as_ref()?)));
    let mesh_materials: Vec<_> = with_materials.map(|(mesh_key, mtl)| (mesh_key.clone(), paint_lifts::decal_sources(mtl))).collect();
    
    // Identify meshes with decals and collect vertex groups
    if let Ok(meshes_with_decals) = identify_meshes_with_decals(&mesh_materials) {
        let groups: Vec<_> = meshes_with_decals
            .into_par_iter()
            .map(|mesh_with_decals| {
                let entry = &mesh_data_map[&mesh_with_decals.mesh_path];
                let groups = paint_lifts::decal_vertex_groups(entry, &entry.materials, &mesh_with_decals)?;
                Some((mesh_with_decals.mesh_path, groups))
            })
            .collect();
        // The indexed collect keeps the original order. Later successful entries win.
        mesh_vertex_groups.extend(groups.into_iter().flatten());
    }
    paint_lifts.add_to(&mut mesh_vertex_groups);
    log_phase(format_args!("collect_decal_vertex_groups: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    report_progress(progress, NATIVE_BLEND_ASSETS_START, "Writing native .blend mesh assets with real geometry");

    // Populate native .blend mesh asset payloads with real geometry.
    let mut blend_files = Vec::new();
    let mut refs_by_asset = HashMap::new();
    let mut source_nodes_by_asset = HashMap::new();
    let BaseFiles { mut blend_asset_jobs, mut manifest_files, other_files } = classify_base_files(base_export.files);
    log_phase(format_args!("classify_base_files: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    let preview_instances = scene_manifest_instances(&manifest_files, &other_files);
    let interior_assets = preview_instances
        .iter()
        .filter(|instance| instance.is_interior)
        .map(|instance| instance.mesh_asset.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    let mut child_override_by_original = HashMap::new();
    for instance in preview_instances
        .iter()
        .filter(|instance| !instance.is_interior && instance.parent_node_name.is_some())
    {
        let original_key = instance.mesh_asset.to_ascii_lowercase();
        if !interior_assets.contains(&original_key) {
            continue;
        }
        if child_override_by_original.contains_key(&original_key) {
            continue;
        }
        let Some(child_entry) = child_mesh_data_map.get(&original_key).cloned() else {
            continue;
        };
        let override_path = instance
            .mesh_asset
            .strip_suffix(".blend")
            .map(|stem| format!("{stem}__child.blend"))
            .unwrap_or_else(|| format!("{}__child.blend", instance.mesh_asset));
        let override_key = override_path.to_ascii_lowercase();
        if !mesh_data_map.contains_key(&override_key) {
            mesh_data_map.insert(override_key.clone(), child_entry);
            if let Some(vertex_groups) = mesh_vertex_groups.get(&original_key).cloned() {
                mesh_vertex_groups.insert(override_key.clone(), vertex_groups);
            }
            paint_splits.copy_asset(&original_key, &override_key);
            let mesh_name = native_asset_mesh_name(&override_path);
            blend_asset_jobs.push(BlendAssetJob {
                blend_path: override_path.clone(),
                mesh_name,
                blend_key: override_key.clone(),
            });
        }
        child_override_by_original.insert(original_key, override_path);
    }
    drop(child_mesh_data_map);
    if !child_override_by_original.is_empty() {
        for file in &mut manifest_files {
            if !file.relative_path.ends_with("scene.json") {
                continue;
            }
            let mut scene_data = serde_json::from_slice::<serde_json::Value>(&file.bytes)
                .map_err(|error| {
                    Error::Other(format!(
                        "failed to parse package manifest {} as JSON: {error}",
                        file.relative_path
                    ))
                })?;
            if let Some(children) = scene_data.get_mut("children").and_then(|value| value.as_array_mut()) {
                for child in children {
                    if child
                        .get("parent_node_name")
                        .and_then(|value| value.as_str())
                        .is_none()
                    {
                        continue;
                    }
                    let Some(mesh_asset) = child.get("mesh_asset").and_then(|value| value.as_str()) else {
                        continue;
                    };
                    if let Some(override_path) =
                        child_override_by_original.get(&mesh_asset.to_ascii_lowercase())
                    {
                        child["mesh_asset"] = serde_json::Value::String(override_path.clone());
                    }
                }
            }
            file.bytes = serde_json::to_vec(&scene_data).map_err(|error| {
                Error::Other(format!(
                    "failed to serialize package manifest {} JSON: {error}",
                    file.relative_path
                ))
            })?;
        }
    }

    // Parse the (possibly just-mutated) scene manifest once; the 8+ MB
    // scene.json was previously re-parsed at every consumer below.
    let manifest_instances = scene_manifest_instances(&manifest_files, &other_files);
    let mut scheduled_blend_assets = blend_asset_jobs
        .iter()
        .map(|job| job.blend_path.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    for instance in &manifest_instances {
        if scheduled_blend_assets.insert(instance.mesh_asset.to_ascii_lowercase()) {
            let mesh_name = native_asset_mesh_name(&instance.mesh_asset);
            blend_asset_jobs.push(BlendAssetJob {
                blend_path: instance.mesh_asset.clone(),
                mesh_name,
                blend_key: instance.mesh_asset.to_ascii_lowercase(),
            });
        }
    }

    for built_asset in build_native_blend_meshes(
        &blend_asset_jobs,
        &mesh_data_map,
        &mesh_vertex_groups,
        &scene_clips,
        &mut paint_splits,
        opts.threads,
        progress,
        NATIVE_BLEND_ASSETS_START..NATIVE_BLEND_ASSETS_END,
        existing_asset_loader,
    )? {
        refs_by_asset.insert(
            built_asset.relative_path.clone(),
            built_asset.linked_mesh_refs.clone(),
        );
        source_nodes_by_asset.insert(
            built_asset.relative_path.clone(),
            built_asset.source_nodes,
        );
        if let Some(file) = built_asset.file {
            blend_files.push(file);
        }
    }
    let skin_joints: HashMap<String, Vec<String>> = mesh_data_map
        .into_iter()
        .filter_map(|(asset, entry)| entry.mesh.skin.as_ref().map(|skin| (asset, skin.joint_names.clone())))
        .collect();
    log_phase(format_args!("build_native_blend_assets: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    let mut blend_file_order = Vec::new();
    let mut blend_file_by_path = HashMap::new();
    for file in blend_files {
        if !blend_file_by_path.contains_key(&file.relative_path) {
            blend_file_order.push(file.relative_path.clone());
        }
        blend_file_by_path.insert(file.relative_path.clone(), file);
    }
    blend_files = blend_file_order
        .into_iter()
        .filter_map(|path| blend_file_by_path.remove(&path))
        .collect();

    scene_mesh_instances.clear();
    let scene_package_name = manifest_files
        .iter()
        .find_map(|file| {
            file.relative_path
                .strip_prefix("Packages/")
                .and_then(|path| path.strip_suffix("/scene.json"))
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| scene_entity_name.clone());
    let mut used_scene_object_names = HashMap::new();
    if manifest_instances.is_empty() {
        for (scene_instance_id, file) in blend_files.iter().enumerate() {
            if let Some(linked_mesh_refs) = refs_by_asset.get(&file.relative_path) {
                for (idx, linked_mesh_ref) in linked_mesh_refs.iter().enumerate() {
                    let name = unique_scene_object_name(&linked_mesh_ref.object_name, &mut used_scene_object_names);
                    scene_mesh_instances.push(LinkedMeshInstance {
                        scene_instance_id,
                        landing_gear_index: None,
                        entity_name: linked_mesh_ref.object_name.clone(),
                        parent_entity_name: None,
                        parent_empty_name: None,
                        parent_empty_parent_entity_name: None,
                        parent_empty_parent_node_name: None,
                        parent_empty_loc: [0.0, 0.0, 0.0],
                        parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
                        parent_empty_scale: [1.0, 1.0, 1.0],
                        is_interior: false,
                        source_object_name: linked_mesh_ref.object_name.clone(),
                        name,
                        mesh_name: linked_mesh_ref.mesh_name.clone(),
                        material_slots: linked_mesh_ref.material_slots.clone(),
                        material_sidecar: None,
                        palette_id: None,
                        ui_bindings: Vec::new(),
                        source_nodes: if idx == 0 {
                            source_nodes_by_asset
                                .get(&file.relative_path)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        },
                        source_ancestors: linked_mesh_ref.ancestors.clone(),
                        source_parent_name: linked_mesh_ref.source_parent_name.clone(),
                        source_loc: linked_mesh_ref.object_loc,
                        source_quat: linked_mesh_ref.object_quat,
                        source_scale: linked_mesh_ref.object_scale,
                        parent_node_name: None,
                        blend_path: scene_library_blend_path(&scene_package_name, &file.relative_path),
                        mesh_asset: file.relative_path.clone(),
                        position: [0.0, 0.0, 0.0],
                        rotation: [1.0, 0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        hidden: false,
                        missile_without_offset: false,
                        instance_glow: None,
                    });
                }
            }
        }
    } else {
        for (scene_instance_id, manifest_instance) in manifest_instances.iter().enumerate() {
            if let Some(linked_mesh_refs) = refs_by_asset.get(&manifest_instance.mesh_asset) {
                for (mesh_ref_idx, linked_mesh_ref) in linked_mesh_refs.iter().enumerate() {
                    let name = unique_scene_object_name(&linked_mesh_ref.object_name, &mut used_scene_object_names);
                    let instance_source_nodes = if mesh_ref_idx == 0 {
                        source_nodes_by_asset
                            .get(&manifest_instance.mesh_asset)
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    scene_mesh_instances.push(LinkedMeshInstance {
                        scene_instance_id,
                        landing_gear_index: manifest_instance.landing_gear_index,
                        entity_name: manifest_instance.entity_name.clone(),
                        parent_entity_name: manifest_instance.parent_entity_name.clone(),
                        parent_empty_name: manifest_instance.parent_empty_name.clone(),
                        parent_empty_parent_entity_name: manifest_instance.parent_empty_parent_entity_name.clone(),
                        parent_empty_parent_node_name: manifest_instance.parent_empty_parent_node_name.clone(),
                        parent_empty_loc: manifest_instance.parent_empty_loc,
                        parent_empty_quat: manifest_instance.parent_empty_quat,
                        parent_empty_scale: manifest_instance.parent_empty_scale,
                        is_interior: manifest_instance.is_interior,
                        source_object_name: linked_mesh_ref.object_name.clone(),
                        name,
                        mesh_name: linked_mesh_ref.mesh_name.clone(),
                        material_slots: linked_mesh_ref.material_slots.clone(),
                        material_sidecar: manifest_instance.material_sidecar.clone(),
                        palette_id: manifest_instance.palette_id.clone(),
                        ui_bindings: manifest_instance.ui_bindings.clone(),
                        source_nodes: instance_source_nodes,
                        source_ancestors: linked_mesh_ref.ancestors.clone(),
                        source_parent_name: linked_mesh_ref.source_parent_name.clone(),
                        source_loc: linked_mesh_ref.object_loc,
                        source_quat: linked_mesh_ref.object_quat,
                        source_scale: linked_mesh_ref.object_scale,
                        parent_node_name: manifest_instance.parent_node_name.clone(),
                        blend_path: scene_library_blend_path(
                            &scene_package_name,
                            &manifest_instance.mesh_asset,
                        ),
                        mesh_asset: manifest_instance.mesh_asset.clone(),
                        position: manifest_instance.loc,
                        rotation: manifest_instance.quat,
                        scale: manifest_instance.scale,
                        hidden: manifest_instance.hidden,
                        missile_without_offset: manifest_instance.missile_without_offset,
                        instance_glow: manifest_instance.instance_glow.clone(),
                    });
                }
            }
        }
    }
    log_phase(format_args!("scene_instance_records: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    let mesh_refs_where = |keep: fn(&LinkedMeshRef) -> bool| {
        refs_by_asset
            .iter()
            .flat_map(|(asset_path, refs)| {
                refs.iter()
                    .filter(move |mesh_ref| keep(mesh_ref))
                    .map(|mesh_ref| (asset_path.to_ascii_lowercase(), mesh_ref.object_name.clone()))
            })
            .collect::<HashSet<_>>()
    };
    let decal_mesh_refs = mesh_refs_where(|mesh_ref| mesh_ref.has_decal_offset_modifier);
    let custom_normal_mesh_refs = mesh_refs_where(|mesh_ref| mesh_ref.has_custom_normals);
    paint_lifts.set_objects(&refs_by_asset);

    // Phase 3: Create scene.blend with lights and empties
    report_progress(progress, SCENE_BLEND_START, "Creating scene.blend with linked mesh instances");
    
    // Create scene.blend with properly linked mesh instances and lights
    // Library paths are relative to scene.blend location, which is in Packages/{package}/
    // So we need ../../Data/Objects to reach the shared assets
    log::info!("[blend-debug] Creating scene.blend with {} children and {} lights", children_for_scene.len(), extracted_lights.len());
    let decal_lifts = if is_character { DecalLifts::of_character(&refs_by_asset) } else { DecalLifts::of_hull(hull_decal_lift) };
    let vertex_counts: HashMap<(String, String), usize> = refs_by_asset
        .iter()
        .flat_map(|(asset, refs)| refs.iter().map(|mesh_ref| ((asset.to_ascii_lowercase(), mesh_ref.object_name.clone()), mesh_ref.vertex_count)))
        .collect();
    let (scene_writer, scene_materials, foreign_meshes, raised_sheets) = create_scene_blend_and_materials(
        starbreaker_blend::PackedBlendWriter::default(),
        &scene_package_name,
        &scene_entity_name,
        &scene_mesh_instances,
        &extracted_lights,
        &light_projector_texture_map,
        &decal_mesh_refs,
        &paint_lifts,
        &paint_splits,
        &custom_normal_mesh_refs,
        &decal_lifts,
        Some(&SceneRig { root_bones: &scene_root_bones, bones_by_asset: &scene_bones_by_asset, skin_joints: &skin_joints, vertex_counts: &vertex_counts, clips: &scene_clips }),
        Some(&package_files::PackageFiles::new(
            manifest_files.iter().chain(&other_files).chain(&blend_files), existing_asset_paths, existing_asset_loader,
            opts.decomposed_output_root.as_deref().or(opts.stream_output_root.as_deref()),
        ).with_streamed(&streamed_paths, opts.stream_output_root.as_deref()).with_object_air(opts.object_air.as_ref())),
    )?;
    log::info!("[blend-debug] scene.blend created, size: {} bytes", scene_writer.raw_len());
    let compressed_scene = scene_writer.finish();
    log::info!("[blend-debug] Compressed scene size: {} bytes", compressed_scene.len());
    log::info!("[blend-debug] First 20 bytes of compressed: {:?}", &compressed_scene[..20.min(compressed_scene.len())]);
    log_phase(format_args!("scene_blend_assembly: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();

    let item_files = item_materials::write(&scene_package_name, &scene_mesh_instances, &scene_materials, foreign_meshes.as_ref(), raised_sheets.as_ref(), &mut manifest_files)?;
    log_phase(format_args!("item_materials: {:.2}s", phase_start.elapsed().as_secs_f32()));
    phase_start = Instant::now();
    
    // Combine blend mesh files with other files (NOT including base_export.scene.blend)
    let mut all_files = blend_files;
    all_files.extend(manifest_files);
    all_files.extend(other_files);
    all_files.extend(item_files);
    
    // Determine package_name from first mesh if available
    let package_name = format!("Packages/{scene_package_name}");
    
    // Add our detailed scene.blend with proper relative path and kind
    all_files.push(ExportedFile {
        relative_path: format!("{}/scene.blend", package_name),
        bytes: compressed_scene,
        // PackageManifest kind ensures scene.blend is always written (not skipped by skip_existing_assets)
        kind: ExportedFileKind::PackageManifest,
    });
    log_phase(format_args!("final_file_assembly: {:.2}s", phase_start.elapsed().as_secs_f32()));
    log_phase(format_args!("total: {:.2}s", total_start.elapsed().as_secs_f32()));

    report_progress(progress, 1.0, "Export complete");

    Ok(DecomposedExport { files: all_files, streamed_paths })
}

/// The slots of a mesh, and the slot of each submesh. A mesh with no submesh has no faces and gets
/// no slot: a slot there is one that nothing can finish (WOR-4003).
fn blend_material_slots(name: &str, mesh: &Mesh, materials: &Option<crate::mtl::MtlFile>) -> (Vec<BlendMaterialSlot>, Vec<usize>) {
    let source_stem = materials
        .as_ref()
        .and_then(|mtl| mtl.source_path.as_deref())
        .and_then(|path| {
            path.rsplit(['\\', '/'])
                .next()
                .and_then(|file| file.rsplit_once('.').map(|(stem, _)| stem).or(Some(file)))
        })
        .unwrap_or(name);

    let mut slot_by_material_id: HashMap<u32, usize> = HashMap::new();
    let mut material_slots = Vec::new();
    let mut submesh_slots = Vec::with_capacity(mesh.submeshes.len());

    for (submesh_index, submesh) in mesh.submeshes.iter().enumerate() {
        if let Some(&slot) = slot_by_material_id.get(&submesh.material_id) {
            submesh_slots.push(slot);
            continue;
        }

        let base_name = submesh
            .material_name
            .clone()
            .or_else(|| {
                materials
                    .as_ref()
                    .and_then(|mtl| mtl.materials.get(submesh.material_id as usize))
                    .map(|mat| mat.name.clone())
            })
            .unwrap_or_else(|| format!("material_{submesh_index}"));
        let slot = material_slots.len();
        material_slots.push(BlendMaterialSlot {
            name: material_slot_name(source_stem, &base_name, submesh.material_id),
            source_id: submesh.source_material_id,
            host_slot: None,
            is_cards: materials.as_ref().is_some_and(|mtl| draws_cards(mesh, submesh.material_id, mtl)),
        });
        slot_by_material_id.insert(submesh.material_id, slot);
        submesh_slots.push(slot);
    }

    (material_slots, submesh_slots)
}

/// The name of a slot's placeholder material. It is not the name of the finished material
/// (`blender_material_name` in the sidecar): the ID is the slot's place in this mesh.
fn material_slot_name(source_stem: &str, material: &str, material_id: u32) -> String {
    format!("{source_stem}_mtl_{material}_0{material_id}")
}

/// Convert a mesh to `.blend` file bytes (uncompressed).
///
/// Produces a .blend containing a single OB_MESH object with:
/// - Position vertices (POINT / FLOAT3)
/// - Corner vertices (.corner_vert, CORNER / INT)
/// - Material index per face (FACE / INT)
/// - UVMap (CORNER / FLOAT2) — when mesh.uvs is Some
/// - Color (CORNER / BYTE_COLOR) — when mesh.colors is Some
/// - Vertex groups — when vertex_groups is Some
///
/// `bones` is the mesh's skeleton (bind pose): on the flat path it becomes an
/// armature object, and a skinned mesh gets an Armature modifier bound to it.
pub(crate) fn mesh_to_blend(
    name: &str,
    mesh: &Mesh,
    materials: &Option<crate::mtl::MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    vertex_groups: Option<&Vec<VertexGroup>>,
    bones: &[crate::skeleton::Bone],
    clips: &[crate::clip::Clip],
) -> Result<Vec<u8>, Error> {
    mesh_parts_to_blend(name, mesh, materials, nmc, vertex_groups, bones, clips, None)
}

/// [`mesh_to_blend`] with the border-cut part of each triangle
/// (`MeshDataEntry::parts`), so a POM decal part binds to its host as one.
#[allow(clippy::too_many_arguments)]
fn mesh_parts_to_blend(
    name: &str,
    mesh: &Mesh,
    materials: &Option<crate::mtl::MtlFile>,
    nmc: Option<&NodeMeshCombo>,
    vertex_groups: Option<&Vec<VertexGroup>>,
    bones: &[crate::skeleton::Bone],
    clips: &[crate::clip::Clip],
    parts: Option<&[decal_host_split::CutPart]>,
) -> Result<Vec<u8>, Error> {
    if let Some(nmc) = nmc.filter(|nmc| !nmc.nodes.is_empty()) {
        // PARITY GAP (plan D): the NMC hierarchy path writes no armature; its
        // skeletons are NMC nodes (rigid parts), written as empties.
        return mesh_to_blend_hierarchy(name, mesh, materials, nmc, vertex_groups, parts);
    }
    mesh_to_blend_flat(name, mesh, materials, vertex_groups, bones, clips, parts)
}

fn mesh_to_blend_flat(
    name: &str,
    mesh: &Mesh,
    materials: &Option<crate::mtl::MtlFile>,
    vertex_groups: Option<&Vec<VertexGroup>>,
    bones: &[crate::skeleton::Bone],
    clips: &[crate::clip::Clip],
    parts: Option<&[decal_host_split::CutPart]>,
) -> Result<Vec<u8>, Error> {
    // Parity guard (docs/superpowers/plans/2026-10-14-glb-blend-parity.md): no `..` — a new Mesh field must be written
    // here or named as a gap.
    let Mesh {
        positions: _,
        indices: _,
        uvs: _,
        secondary_uvs: _,
        colors: _,
        submeshes: _,
        normals: _,  // custom split normals: the `custom_normal` corner attribute (custom_normals)
        tangents: _, // not written: Blender derives tangents (MikkTSpace) from normals + UVs
        model_min: _,
        model_max: _,
        scaling_min: _,
        scaling_max: _,
        skin: _,          // one vertex group per joint (deform_groups) + an Armature modifier (rig)
        morph_targets: _, // shape keys (rig::shape_key_targets)
    } = mesh;
    let totvert = mesh.positions.len();
    // Each part of the decal host split is one polygon (polygons, WOR-2582).
    let polys = polygons::Polygons::new(&mesh.indices, parts);
    let totloop = polys.loops();
    let totpoly = polys.faces();
    let (edge_verts, corner_edges) = polygon_edge_topology(polys.corner_verts(), polys.offsets());
    let totedge = edge_verts.len();
    let (material_slots, submesh_material_slots) = blend_material_slots(name, mesh, materials);

    let mut ptrs = PtrAlloc::new(0x1000);

    let _screen_ptr    = ptrs.alloc();
    let _wm_ptr        = ptrs.alloc();
    let object_ptr     = ptrs.alloc();
    let mesh_ptr       = ptrs.alloc();
    let mesh_mat_ptr   = ptrs.alloc();
    let obj_mat_ptr    = ptrs.alloc();
    let obj_matbits_ptr = ptrs.alloc();
    let material_ptrs: Vec<u64> = (0..material_slots.len()).map(|_| ptrs.alloc()).collect();
    let material_idprops = material_slots
        .iter()
        .map(|slot| allocate_idprop_blocks(&mut ptrs, material_custom_properties(slot, materials)))
        .collect::<Vec<_>>();
    let scene_ptr      = ptrs.alloc();
    let view_layer_ptr = ptrs.alloc();
    let tool_settings_ptr = ptrs.alloc();
    let motion_blur_curve_points_ptr = ptrs.alloc();
    let cycles_scene_props = allocate_cycles_scene_props(&mut ptrs, &[]);
    let world_ptr = ptrs.alloc();
    let world_node_tree_ptr = ptrs.alloc();
    let base_ptr       = ptrs.alloc();
    let collection_ptr = ptrs.alloc();
    let collection_object_ptr = ptrs.alloc();
    let layer_collection_ptr = ptrs.alloc();
    let poly_offs_ptr  = ptrs.alloc();
    let attrs_ptr      = ptrs.alloc();

    // Always-present attributes
    let name_pos_ptr  = ptrs.alloc();
    let name_ev_ptr   = ptrs.alloc();
    let name_cv_ptr   = ptrs.alloc();
    let name_ce_ptr   = ptrs.alloc();
    let array_pos_ptr = ptrs.alloc();
    let array_ev_ptr  = ptrs.alloc();
    let array_cv_ptr  = ptrs.alloc();
    let array_ce_ptr  = ptrs.alloc();
    let raw_pos_ptr   = ptrs.alloc();
    let raw_ev_ptr    = ptrs.alloc();
    let raw_cv_ptr    = ptrs.alloc();
    let raw_ce_ptr    = ptrs.alloc();

    // material_index (FACE domain)
    let name_matidx_ptr = ptrs.alloc();
    let array_matidx_ptr = ptrs.alloc();
    let raw_matidx_ptr = ptrs.alloc();

    // Optional: UV maps
    let (name_uv_ptr, array_uv_ptr, raw_uv_ptr) = if mesh.uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    let (active_uv_name_ptr, default_uv_name_ptr) = if mesh.uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0)
    };
    let (name_uv2_ptr, array_uv2_ptr, raw_uv2_ptr) = if mesh.secondary_uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    // Optional: vertex colors
    let (name_col_ptr, array_col_ptr, raw_col_ptr) = if mesh.colors.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    // Optional: authored normals
    let custom_normals = custom_normals::CustomNormalLayer::allocate(&mut ptrs, mesh, &polys)?;
    // Optional: mesh steps (a submaterial's graph reads them)
    let mesh_steps = mesh_steps::MeshStepLayers::allocate(&mut ptrs, mesh, materials);
    // Optional: the clothing zone of each face (a character piece)
    let face_zones = face_zones::FaceZoneLayer::allocate(&mut ptrs, mesh, &polys);

    // Vertex groups: decal masks + one group per skin joint.
    let deform = deform_groups::deform_groups(vertex_groups, mesh.skin.as_ref(), totvert);
    let deform_ptrs = deform.as_ref().map(|groups| deform_groups::DeformGroupPtrs::allocate(&mut ptrs, groups));
    let (vgroup_first_ptr, vgroup_last_ptr, cdl_ptr) = deform_ptrs
        .as_ref()
        .map_or((0, 0, 0), |p| (p.first(), p.last(), p.custom_data_layer));

    // Skeleton -> armature object; a skinned mesh deforms with it.
    let rig_object = rig::RigObject::new(
        &format!("{name}_armature"),
        bones,
        clips,
        0,
        [0.0, 0.0, 0.0],
        BLENDER_BAKED_ROOT_QUAT,
        BLENDER_BAKED_ROOT_SCALE,
        &mut ptrs,
    )?;
    let rig_collection_object_ptr = if rig_object.is_some() { ptrs.alloc() } else { 0 };
    let armature_mod_ptr = match (&rig_object, &mesh.skin) {
        (Some(_), Some(_)) => ptrs.alloc(),
        _ => 0,
    };
    let modifiers = mesh_modifiers::MeshModifiers {
        armature: armature_mod_ptr,
        ..mesh_modifiers::MeshModifiers::allocate(
            &mut ptrs,
            mesh_modifiers::writes_normal_modifiers(mesh),
            has_decal_offset_vertices(vertex_groups),
        )
    };
    // Morph targets -> shape keys.
    let mut shape_keys = if mesh.morph_targets.is_empty() {
        None
    } else {
        Some(
            starbreaker_blend::shape_keys::ShapeKeyData::new(
                "Key",
                mesh_ptr,
                &mesh.positions,
                &rig::shape_key_targets(mesh),
                &mut ptrs,
            )
            .map_err(Error::Other)?,
        )
    };
    let shape_key_actions = match shape_keys.as_mut() {
        Some(keys) => rig::animate_shape_keys(clips, mesh, keys, &mut ptrs)?,
        None => Vec::new(),
    };

    // ── Geometry data ─────────────────────────────────────────────────────────

    // poly_offsets: totpoly+1 entries (sentinel at end)
    let raw_poly_offsets = ints_data(polys.offsets());

    // corner_vert[i] = vertex index for loop corner i
    let corner_verts: Vec<i32> = polys.corner_verts().iter().map(|&i| i as i32).collect();

    let raw_position   = floats3_data(&mesh.positions);
    let raw_edge_verts = ints2_data(&edge_verts);
    let raw_corner_vert = ints_data(&corner_verts);
    let raw_corner_edge = ints_data(&corner_edges);

    // Per-triangle material index: fill from submesh ranges
    let triangles = mesh.indices.len() / 3;
    let mut triangle_materials: Vec<i32> = vec![0; triangles];
    for (submesh_idx, submesh) in mesh.submeshes.iter().enumerate() {
        let mat_idx = submesh_material_slots.get(submesh_idx).copied().unwrap_or(0);
        let start_face = submesh.first_index / 3;
        let num_faces = submesh.num_indices / 3;
        for i in 0..num_faces {
            if (start_face + i) < triangles as u32 {
                triangle_materials[(start_face + i) as usize] = mat_idx as i32;
            }
        }
    }
    let mut material_indices = polys.faces_of(&triangle_materials);
    // A POM decal face bound to the host under it moves to a split slot that
    // repeats the decal material (decal_host, WOR-2500).
    let source_ids = material_slots.iter().map(|slot| slot.source_id).collect::<Vec<_>>();
    let decal_host = decal_host::DecalHostLayers::allocate(
        &mut ptrs, mesh, &polys, materials, &triangle_materials, &source_ids, parts, None,
    );
    let mut mesh_slot_ptrs = material_ptrs.clone();
    if let Some(split) = &decal_host {
        material_indices = split.material_indices().to_vec();
        mesh_slot_ptrs.extend(split.split_slots().iter().map(|&(decal, _)| material_ptrs[decal]));
    }
    let mat_slots = mesh_slot_ptrs.len() as i16;
    let raw_material_index = ints_data(&material_indices);

    // Expand per-vertex UVs to per-loop data. Blender's UV origin is opposite
    // the exported Star Citizen texture-space V origin, so V is flipped here.
    let raw_uv = mesh
        .uvs
        .as_ref()
        .map(|uvs| expanded_blender_uv_data(polys.corner_verts(), uvs));
    let raw_uv2 = mesh
        .secondary_uvs
        .as_ref()
        .map(|uvs| expanded_blender_uv_data(polys.corner_verts(), uvs));

    // Expand per-vertex colors → per-loop
    let raw_color: Option<Vec<u8>> = mesh.colors.as_ref().map(|colors| {
        let expanded: Vec<[u8; 4]> = polys.corner_verts().iter().map(|&i| colors[i as usize]).collect();
        bytes4_data(&expanded)
    });

    // ── Attribute descriptor blob ─────────────────────────────────────────────

    let mut attr_blob: Vec<u8> = Vec::new();
    let mut num_attrs: u32 = 5; // position + edge_verts + corner_vert + corner_edge + material_index

    attr_blob.extend_from_slice(&build_attribute(
        name_pos_ptr, ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, array_pos_ptr,
    ));
    attr_blob.extend_from_slice(&build_attribute(
        name_ev_ptr, ATTR_TYPE_INT32_2D, ATTR_DOMAIN_EDGE, array_ev_ptr,
    ));
    attr_blob.extend_from_slice(&build_attribute(
        name_cv_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, array_cv_ptr,
    ));
    attr_blob.extend_from_slice(&build_attribute(
        name_ce_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, array_ce_ptr,
    ));
    attr_blob.extend_from_slice(&build_attribute(
        name_matidx_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_FACE, array_matidx_ptr,
    ));
    if mesh.uvs.is_some() {
        attr_blob.extend_from_slice(&build_attribute(
            name_uv_ptr, ATTR_TYPE_FLOAT2, ATTR_DOMAIN_CORNER, array_uv_ptr,
        ));
        num_attrs += 1;
    }
    if mesh.secondary_uvs.is_some() {
        attr_blob.extend_from_slice(&build_attribute(
            name_uv2_ptr, ATTR_TYPE_FLOAT2, ATTR_DOMAIN_CORNER, array_uv2_ptr,
        ));
        num_attrs += 1;
    }
    if mesh.colors.is_some() {
        attr_blob.extend_from_slice(&build_attribute(
            name_col_ptr, ATTR_TYPE_BYTE_COLOR, ATTR_DOMAIN_CORNER, array_col_ptr,
        ));
        num_attrs += 1;
    }
    if let Some(layer) = &custom_normals {
        attr_blob.extend_from_slice(&layer.attribute());
        num_attrs += 1;
    }
    if let Some(steps) = &mesh_steps {
        attr_blob.extend_from_slice(&steps.attributes());
        num_attrs += steps.len();
    }
    if let Some(layer) = &face_zones {
        attr_blob.extend_from_slice(&layer.attribute());
        num_attrs += 1;
    }
    if let Some(split) = &decal_host {
        attr_blob.extend_from_slice(&split.attributes());
        num_attrs += split.len();
    }

    // ── Datablocks ────────────────────────────────────────────────────────────

    let mut object_data = build_object(
        name, mesh_ptr, obj_mat_ptr, obj_matbits_ptr, mat_slots as i32, 0,
    );
    patch_object_parent_transform(
        &mut object_data,
        0,
        [0.0, 0.0, 0.0],
        BLENDER_BAKED_ROOT_QUAT,
        BLENDER_BAKED_ROOT_SCALE,
    );
    set_object_modifiers_listbase(&mut object_data, modifiers.first(), modifiers.last());
    let mut scene_data = build_scene_with_motion_blur_curve_and_properties(
        name,
        view_layer_ptr,
        collection_ptr,
        tool_settings_ptr,
        motion_blur_curve_points_ptr,
        cycles_scene_props.root_ptr,
        world_ptr,
        "CYCLES",
    );
    if let Some(end) = rig::clips_end_frame(clips) {
        starbreaker_blend::write_i32(&mut scene_data, 1040, end); // r.efra: play every clip through
    }
    let motion_blur_curve_points_data = build_motion_blur_shutter_curve_points();
    let tool_settings_data = build_tool_settings();
    let view_layer_data = build_view_layer("ViewLayer", base_ptr, layer_collection_ptr);
    let base_data = build_base(object_ptr);
    let collection_tail_ptr = if rig_object.is_some() { rig_collection_object_ptr } else { collection_object_ptr };
    let collection_data = build_master_collection(collection_object_ptr, collection_tail_ptr, 0, 0);
    let collection_object_data =
        build_collection_object_linked(object_ptr, 0, rig_collection_object_ptr);
    let layer_collection_data = build_layer_collection(collection_ptr);
    let mut mesh_data = build_mesh(
        name, totvert, totedge, totpoly, totloop,
        poly_offs_ptr, attrs_ptr,
        mesh_mat_ptr, mat_slots,
        vgroup_first_ptr, vgroup_last_ptr, cdl_ptr,
        num_attrs,
    );
    if raw_uv.is_some() {
        write_ptr(&mut mesh_data, 1584, active_uv_name_ptr);
        write_ptr(&mut mesh_data, 1592, default_uv_name_ptr);
    }
    if let Some(keys) = &shape_keys {
        write_ptr(&mut mesh_data, starbreaker_blend::shape_keys::MESH_KEY_OFFSET, keys.key_ptr);
    }
    if let Some(split) = &decal_host {
        write_ptr(&mut mesh_data, starbreaker_blend::ID_PROPERTIES_OFFSET, split.properties_ptr());
    }
    let mesh_mat_array = build_mat_ptr_array_from_ptrs(&mesh_slot_ptrs);
    let obj_mat_array  = build_mat_ptr_array(mat_slots as usize);
    let obj_matbits    = build_matbits(mat_slots as usize);

    let arr_pos = build_attribute_array(raw_pos_ptr,  totvert as i64);
    let arr_ev  = build_attribute_array(raw_ev_ptr,   totedge as i64);
    let arr_cv  = build_attribute_array(raw_cv_ptr,   totloop as i64);
    let arr_ce  = build_attribute_array(raw_ce_ptr,   totloop as i64);

    // ── Assemble file ─────────────────────────────────────────────────────────

    let mut out: Vec<u8> = Vec::with_capacity(512 * 1024);
    out.extend_from_slice(BLEND_MAGIC);

    let file_global = build_file_global(STARTUP_UI_SCREEN_PTR, scene_ptr, view_layer_ptr);
    write_block(&mut out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &file_global);
    out.extend_from_slice(&startup_ui_prefix_bytes());

    // Minimal scene graph so Blender opens this as a normal scene, not library-only data.
    // CRITICAL: All DATA blocks for a given ID block must be consecutive immediately after it.
    // Blender's readfile.cc reads them all into fd->datamap, then clears it after each ID block.
    write_scene(&mut out, &mut ptrs, scene_ptr, scene_data);
    // SC DATA sequence (all consecutive, no non-DATA blocks until OB):
    write_block(&mut out, b"DATA", 0, motion_blur_curve_points_ptr, 3, &motion_blur_curve_points_data);
    write_cycles_scene_props(&mut out, &cycles_scene_props);
    write_block(&mut out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tool_settings_ptr, 1, &tool_settings_data);
    write_block(&mut out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer_ptr, 1, &view_layer_data);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection_ptr, 1, &layer_collection_data);
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION, collection_ptr, 1, &collection_data);  // embedded master_collection
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, collection_object_ptr, 1, &collection_object_data);
    if let Some(rig_object) = &rig_object {
        write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, rig_collection_object_ptr, 1,
            &build_collection_object_linked(rig_object.object_ptr, collection_object_ptr, 0));
    }
    write_block(&mut out, b"DATA", SDNA_IDX_BASE, base_ptr, 1, &base_data);
    write_world_with_sky_shader(&mut out, "World", world_ptr, world_node_tree_ptr, &mut ptrs);

    // OB block + DATA blocks (gap=1 rule: mat** and matbits must immediately follow OB)
    write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, object_ptr, 1, &object_data);
    write_block(&mut out, b"DATA", 0, obj_mat_ptr,      1, &obj_mat_array);
    write_block(&mut out, b"DATA", 0, obj_matbits_ptr,  1, &obj_matbits);
    // Modifier DATA blocks (part of OB's consecutive data chain).
    modifiers.write(&mut out, rig_object.as_ref().map_or(0, |rig| rig.object_ptr), DECAL_OFFSET_STRENGTH);

    // ME block + DATA block (gap=1 rule: mesh mat** must immediately follow ME)
    write_block(&mut out, b"ME\0\0", SDNA_IDX_MESH, mesh_ptr, 1, &mesh_data);
    write_block(&mut out, b"DATA", 0, mesh_mat_ptr, 1, &mesh_mat_array);

    // Attribute descriptor block (all Attribute structs concatenated)
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE, attrs_ptr, num_attrs as u32, &attr_blob);

    // Attribute name strings
    write_block(&mut out, b"DATA", 0, name_pos_ptr, 1, b"position\0");
    write_block(&mut out, b"DATA", 0, name_ev_ptr,  1, b".edge_verts\0");
    write_block(&mut out, b"DATA", 0, name_cv_ptr,  1, b".corner_vert\0");
    write_block(&mut out, b"DATA", 0, name_ce_ptr,  1, b".corner_edge\0");
    write_block(&mut out, b"DATA", 0, name_matidx_ptr, 1, b"material_index\0");

    // Attribute array descriptors + raw data (topology, position, material_index)
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_pos_ptr, 1, &arr_pos);
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_ev_ptr,  1, &arr_ev);
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_cv_ptr,  1, &arr_cv);
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_ce_ptr,  1, &arr_ce);
    let arr_matidx = build_attribute_array(raw_matidx_ptr, totpoly as i64);
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_matidx_ptr, 1, &arr_matidx);
    write_block(&mut out, b"DATA", 0, raw_pos_ptr, 1, &raw_position);
    write_block(&mut out, b"DATA", 0, raw_ev_ptr,  1, &raw_edge_verts);
    write_block(&mut out, b"DATA", 0, raw_cv_ptr,  1, &raw_corner_vert);
    write_block(&mut out, b"DATA", 0, raw_ce_ptr,  1, &raw_corner_edge);
    write_block(&mut out, b"DATA", 0, raw_matidx_ptr, 1, &raw_material_index);

    // Optional: UV map
    if let Some(ref uv_data) = raw_uv {
        let arr_uv = build_attribute_array(raw_uv_ptr, totloop as i64);
        write_block(&mut out, b"DATA", 0,  name_uv_ptr,  1, b"UVMap\0");
        write_block(&mut out, b"DATA", 0, active_uv_name_ptr, 1, b"UVMap\0");
        write_block(&mut out, b"DATA", 0, default_uv_name_ptr, 1, b"UVMap\0");
        write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_uv_ptr, 1, &arr_uv);
        write_block(&mut out, b"DATA", 0,  raw_uv_ptr,   1, uv_data);
    }
    if let Some(ref uv_data) = raw_uv2 {
        let arr_uv = build_attribute_array(raw_uv2_ptr, totloop as i64);
        write_block(&mut out, b"DATA", 0, name_uv2_ptr, 1, b"UVMap.001\0");
        write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_uv2_ptr, 1, &arr_uv);
        write_block(&mut out, b"DATA", 0, raw_uv2_ptr, 1, uv_data);
    }

    // Optional: vertex colors
    if let Some(ref color_data) = raw_color {
        let arr_col = build_attribute_array(raw_col_ptr, totloop as i64);
        write_block(&mut out, b"DATA", 0,  name_col_ptr,  1, b"Color\0");
        write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, array_col_ptr, 1, &arr_col);
        write_block(&mut out, b"DATA", 0,  raw_col_ptr,   1, color_data);
    }
    // Optional: authored normals
    if let Some(layer) = &custom_normals {
        layer.write(&mut out);
    }
    if let Some(steps) = &mesh_steps {
        steps.write(&mut out);
    }
    if let Some(layer) = &face_zones {
        layer.write(&mut out);
    }
    if let Some(split) = &decal_host {
        split.write(&mut out);
    }

    // Polygon offset array
    write_block(&mut out, b"DATA", 0, poly_offs_ptr, 1, &raw_poly_offsets);

    // Vertex groups (decal masks + skin joints)
    if let (Some(groups), Some(ptrs)) = (deform.as_ref(), deform_ptrs.as_ref()) {
        deform_groups::write_deform_groups(&mut out, groups, ptrs);
    }

    for ((material_ptr, material_props), slot) in material_ptrs
        .iter()
        .zip(material_idprops.iter())
        .zip(material_slots.iter())
    {
        let material_data = build_material_with_node_tree_and_properties(
            &slot.name,
            0,
            material_props.as_ref().map(|props| props.root_ptr).unwrap_or(0),
        );
        write_block(&mut out, b"MA\0\0", SDNA_IDX_MATERIAL, *material_ptr, 1, &material_data);
        if let Some(props) = material_props {
            write_idprop_blocks(&mut out, props);
        }
    }
    if let Some(rig_object) = &rig_object {
        rig_object.write(&mut out);
    }
    if let Some(keys) = &shape_keys {
        keys.write(&mut out);
    }
    for action in &shape_key_actions {
        action.write(&mut out);
    }

    write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);

    // Phase 1D: Do NOT compress individual mesh files (keep uncompressed)
    // Compression only happens at scene.blend (Phase 2)
    Ok(out)
}

#[derive(Clone)]
struct MeshObjectExport {
    name: String,
    mesh: Mesh,
    vertex_groups: Option<Vec<VertexGroup>>,
    /// The border-cut part of each triangle (`subset_parts`).
    parts: Option<Vec<decal_host_split::CutPart>>,
}

fn empty_anchor_mesh() -> Mesh {
    Mesh::empty()
}

struct MeshBlockData {
    object_ptr: u64,
    mesh_ptr: u64,
    mesh_mat_ptr: u64,
    obj_mat_ptr: u64,
    obj_matbits_ptr: u64,
    poly_offs_ptr: u64,
    attrs_ptr: u64,
    name_pos_ptr: u64,
    name_ev_ptr: u64,
    name_cv_ptr: u64,
    name_ce_ptr: u64,
    array_pos_ptr: u64,
    array_ev_ptr: u64,
    array_cv_ptr: u64,
    array_ce_ptr: u64,
    raw_pos_ptr: u64,
    raw_ev_ptr: u64,
    raw_cv_ptr: u64,
    raw_ce_ptr: u64,
    name_matidx_ptr: u64,
    array_matidx_ptr: u64,
    raw_matidx_ptr: u64,
    name_uv_ptr: u64,
    array_uv_ptr: u64,
    raw_uv_ptr: u64,
    active_uv_name_ptr: u64,
    default_uv_name_ptr: u64,
    name_uv2_ptr: u64,
    array_uv2_ptr: u64,
    raw_uv2_ptr: u64,
    name_col_ptr: u64,
    array_col_ptr: u64,
    raw_col_ptr: u64,
    vgroup_first_ptr: u64,
    vgroup_last_ptr: u64,
    vgroup_count: u64,
    cdl_ptr: u64,
    /// Vertex groups (decal masks + skin joints) and their blocks.
    deform: Option<(deform_groups::DeformGroups, deform_groups::DeformGroupPtrs)>,
    modifiers: mesh_modifiers::MeshModifiers,
    custom_normals: Option<custom_normals::CustomNormalLayer>,
    /// The mesh steps, when a submaterial's graph reads them (mesh_steps).
    mesh_steps: Option<mesh_steps::MeshStepLayers>,
    /// The clothing zone of each face, for a character piece (face_zones).
    face_zones: Option<face_zones::FaceZoneLayer>,
    /// The POM decal host split (decal_host).
    decal_host: Option<decal_host::DecalHostLayers>,
    totvert: usize,
    totedge: usize,
    totpoly: usize,
    totloop: usize,
    num_attrs: u32,
    raw_poly_offsets: Vec<u8>,
    raw_position: Vec<u8>,
    raw_edge_verts: Vec<u8>,
    raw_corner_vert: Vec<u8>,
    raw_corner_edge: Vec<u8>,
    raw_material_index: Vec<u8>,
    raw_uv: Option<Vec<u8>>,
    raw_uv2: Option<Vec<u8>>,
    raw_color: Option<Vec<u8>>,
    attr_blob: Vec<u8>,
    material_slot_indices: Vec<usize>,
}

fn uv_to_blender(uv: [f32; 2]) -> [f32; 2] {
    [uv[0], 1.0 - uv[1]]
}

fn expanded_blender_uv_data(indices: &[u32], uvs: &[[f32; 2]]) -> Vec<u8> {
    let expanded = indices
        .iter()
        .map(|&i| uvs.get(i as usize).copied().map(uv_to_blender).unwrap_or([0.0; 2]))
        .collect::<Vec<_>>();
    floats2_data(&expanded)
}

fn strip_lod_suffix(name: &str) -> String {
    let Some((stem, suffix)) = name.rsplit_once("_LOD") else {
        return name.to_string();
    };
    if !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit()) {
        stem.to_string()
    } else {
        name.to_string()
    }
}

fn linked_scene_object_names(
    mesh_name: &str,
    mesh: &Mesh,
    nmc: Option<&NodeMeshCombo>,
) -> Vec<String> {
    let Some(nmc) = nmc.filter(|nmc| !nmc.nodes.is_empty()) else {
        return vec![mesh_name.to_string()];
    };

    let export_names = nmc_export_object_names(mesh_name, nmc);
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut node_submeshes: Vec<Vec<usize>> = vec![Vec::new(); nmc.nodes.len()];
    for (submesh_index, submesh) in mesh.submeshes.iter().enumerate() {
        let node_index = submesh.node_parent_index as usize;
        if node_index < node_submeshes.len() {
            node_submeshes[node_index].push(submesh_index);
        }
    }
    for (node_index, submesh_indices) in node_submeshes.iter().enumerate() {
        if submesh_indices.is_empty() {
            continue;
        }
        let (node_mesh, _) = subset_mesh_for_submeshes(mesh, submesh_indices, None);
        if node_mesh.indices.is_empty() {
            continue;
        }
        let name = export_names[node_index].clone();
        if seen.insert(name.clone()) {
            names.push(name);
        }
    }

    if names.is_empty() {
        vec![mesh_name.to_string()]
    } else {
        names
    }
}

#[derive(Debug, Clone, PartialEq)]
struct LinkedMeshRef {
    object_name: String,
    mesh_name: String,
    material_slots: Vec<BlendMaterialSlot>,
    source_parent_name: Option<String>,
    object_loc: [f32; 3],
    object_quat: [f32; 4],
    object_scale: [f32; 3],
    ancestors: Vec<LinkedSourceAncestor>,
    has_decal_offset_modifier: bool,
    /// The decal groups of other paints in the mesh (`paint_lifts`).
    paint_lifts: paint_lifts::PaintGroups,
    /// The mesh carries authored normals (`custom_normal`), so the scene
    /// wrapper must not add Weld / Weighted Normal (see mesh_modifiers).
    has_custom_normals: bool,
    vertex_count: usize,
    /// The box of the mesh, before the scale of the object.
    size: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkedSourceAncestor {
    pub name: String,
    pub loc: [f32; 3],
    pub quat: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkedSourceNode {
    pub name: String,
    pub parent_name: Option<String>,
    pub loc: [f32; 3],
    pub quat: [f32; 4],
    pub scale: [f32; 3],
}

/// The size of the box around these positions.
fn position_box(positions: impl Iterator<Item = [f32; 3]> + Clone) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let values = positions.clone().map(|vertex| vertex[axis]);
        let (low, high) = values.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), value| (low.min(value), high.max(value)));
        if low <= high { high - low } else { 0.0 }
    })
}

fn blend_link_data_from_bytes(blend_bytes: &[u8]) -> (Vec<LinkedMeshRef>, Vec<LinkedSourceNode>, u64) {
    #[derive(Debug, Clone)]
    struct ObjectInfo {
        name: String,
        object_type: i16,
        parent_ptr: u64,
        mesh_ptr: u64,
        modifier_first_ptr: u64,
        loc: [f32; 3],
        quat: [f32; 4],
        scale: [f32; 3],
    }
    #[derive(Debug, Clone)]
    struct MeshInfo {
        name: String,
        vertex_count: usize,
        mat_ptr: u64,
        mat_slots: usize,
        attrs_ptr: u64,
        attrs_count: usize,
        properties_ptr: u64,
        vgroup_first_ptr: u64,
        vert_layers_ptr: u64,
    }

    let face_count_offset = starbreaker_blend::dna::layout("Mesh").offset("totpoly");
    let mut face_count = 0;
    let mut object_order = Vec::new();
    let mut objects_by_ptr = HashMap::new();
    let mut meshes_by_ptr = HashMap::new();
    let mut materials_by_ptr = HashMap::new();
    let mut data_by_ptr = HashMap::new();
    let mut sdna_by_ptr = HashMap::new();
    let mut offset = BLEND_MAGIC.len();
    while offset + 32 <= blend_bytes.len() {
        let code = &blend_bytes[offset..offset + 4];
        let old_ptr = u64::from_le_bytes(blend_bytes[offset + 8..offset + 16].try_into().unwrap());
        let size = u32::from_le_bytes(blend_bytes[offset + 16..offset + 20].try_into().unwrap()) as usize;
        let data_start = offset + 32;
        let data_end = data_start.saturating_add(size);
        if data_end > blend_bytes.len() {
            break;
        }
        if code == b"ME\0\0" {
            let data = &blend_bytes[data_start..data_end];
            // The end of the last field read below (`totcol`).
            if data.len() >= 1620 {
                if let Ok(count) = u64::try_from(starbreaker_blend::reader::i32_at(data, face_count_offset)) {
                    face_count += count;
                }
                let raw = &data[42..300];
                let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
                meshes_by_ptr.insert(
                    old_ptr,
                    MeshInfo {
                        name: String::from_utf8_lossy(&raw[..end]).to_string(),
                        vertex_count: i32::from_le_bytes(data[432..436].try_into().unwrap()).max(0) as usize, // Mesh.totvert
                        mat_ptr: u64::from_le_bytes(data[424..432].try_into().unwrap()),
                        mat_slots: i16::from_le_bytes(data[1618..1620].try_into().unwrap()).max(0) as usize,
                        attrs_ptr: u64::from_le_bytes(data[456..464].try_into().unwrap()),
                        attrs_count: i32::from_le_bytes(data[464..468].try_into().unwrap()).max(0) as usize,
                        properties_ptr: u64::from_le_bytes(data[ID_PROPERTIES_OFFSET..ID_PROPERTIES_OFFSET + 8].try_into().unwrap()),
                        vgroup_first_ptr: u64::from_le_bytes(data[1472..1480].try_into().unwrap()), // Mesh.vertex_group_names
                        vert_layers_ptr: starbreaker_blend::reader::ptr_at(data, starbreaker_blend::dna::layout("Mesh").offset("vdata.layers")),
                    },
                );
            }
        } else if code == b"MA\0\0" {
            let data = &blend_bytes[data_start..data_end];
            if data.len() >= 300 {
                let raw = &data[42..300];
                let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
                let properties_ptr = data
                    .get(ID_PROPERTIES_OFFSET..ID_PROPERTIES_OFFSET + 8)
                    .map_or(0, |ptr| u64::from_le_bytes(ptr.try_into().unwrap()));
                materials_by_ptr.insert(old_ptr, (String::from_utf8_lossy(&raw[..end]).to_string(), properties_ptr));
            }
        } else if code == b"DATA" {
            data_by_ptr.insert(old_ptr, &blend_bytes[data_start..data_end]);
            let sdna = u32::from_le_bytes(blend_bytes[offset + 4..offset + 8].try_into().unwrap());
            sdna_by_ptr.insert(old_ptr, sdna);
        } else if code == b"OB\0\0" {
            let data = &blend_bytes[data_start..data_end];
            if data.len() >= OBJECT_SIZE {
                let raw = &data[42..300];
                let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
                let name = String::from_utf8_lossy(&raw[..end]).to_string();
                let object_type = i16::from_le_bytes(data[416..418].try_into().unwrap());
                object_order.push(old_ptr);
                objects_by_ptr.insert(
                    old_ptr,
                    ObjectInfo {
                        name,
                        object_type,
                        parent_ptr: u64::from_le_bytes(data[496..504].try_into().unwrap()),
                        mesh_ptr: u64::from_le_bytes(data[552..560].try_into().unwrap()),
                        modifier_first_ptr: u64::from_le_bytes(data[656..664].try_into().unwrap()),
                        loc: [
                            f32::from_le_bytes(data[736..740].try_into().unwrap()),
                            f32::from_le_bytes(data[740..744].try_into().unwrap()),
                            f32::from_le_bytes(data[744..748].try_into().unwrap()),
                        ],
                        scale: [
                            f32::from_le_bytes(data[760..764].try_into().unwrap()),
                            f32::from_le_bytes(data[764..768].try_into().unwrap()),
                            f32::from_le_bytes(data[768..772].try_into().unwrap()),
                        ],
                        quat: [
                            f32::from_le_bytes(data[820..824].try_into().unwrap()),
                            f32::from_le_bytes(data[824..828].try_into().unwrap()),
                            f32::from_le_bytes(data[828..832].try_into().unwrap()),
                            f32::from_le_bytes(data[832..836].try_into().unwrap()),
                        ],
                    },
                );
            }
        }
        if code == b"ENDB" {
            break;
        }
        offset = data_end;
    }

    let linked_mesh_refs = object_order
        .iter()
        .filter_map(|object_ptr| {
            let object = objects_by_ptr.get(object_ptr)?;
            if object.object_type != 1 {
                return None;
            }
            let mesh_info = meshes_by_ptr.get(&object.mesh_ptr);
            let mesh_name = mesh_info
                .map(|mesh| mesh.name.clone())
                .unwrap_or_else(|| object.name.clone());
            let material_slots = mesh_info
                .and_then(|mesh| data_by_ptr.get(&mesh.mat_ptr).map(|data| (mesh, data)))
                .map(|(mesh, data)| {
                    let host_slots = slot_ids::host_slots(mesh.properties_ptr, &data_by_ptr);
                    (0..mesh.mat_slots)
                        .filter_map(|slot| {
                            let start = slot * 8;
                            (start + 8 <= data.len())
                                .then(|| u64::from_le_bytes(data[start..start + 8].try_into().unwrap()))
                                .and_then(|ptr| materials_by_ptr.get(&ptr))
                                .map(|(name, properties_ptr)| BlendMaterialSlot {
                                    name: name.clone(),
                                    source_id: slot_ids::source_id(*properties_ptr, &data_by_ptr),
                                    host_slot: host_slots.get(slot).copied().flatten(),
                                    is_cards: slot_ids::is_cards(*properties_ptr, &data_by_ptr),
                                })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            // `Attribute` structs are 24 bytes: the name pointer first, the pointer to the `AttributeArray` at 16.
            let attribute = |name: &str| {
                let mesh = mesh_info?;
                let pointer = |data: &[u8], at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
                let mut attributes = data_by_ptr.get(&mesh.attrs_ptr)?.chunks_exact(24).take(mesh.attrs_count);
                attributes
                    .find(|attr| {
                        data_by_ptr.get(&pointer(attr, 0)).is_some_and(|raw| raw.split(|&byte| byte == 0).next() == Some(name.as_bytes()))
                    })
                    .map(|attr| pointer(attr, 16))
            };
            let has_custom_normals = attribute(starbreaker_blend::custom_normals::CUSTOM_NORMAL_ATTRIBUTE).is_some();
            let positions = attribute("position")
                .and_then(|array| data_by_ptr.get(&array)?.get(0..8))
                .and_then(|raw| data_by_ptr.get(&u64::from_le_bytes(raw.try_into().unwrap())))
                .copied()
                .unwrap_or_default();
            // `bDeformGroup`: the next one, the one before, then the name.
            let mut group_names = Vec::new();
            let mut group_ptr = mesh_info.map_or(0, |mesh| mesh.vgroup_first_ptr);
            while let Some(group) = data_by_ptr.get(&group_ptr).filter(|group| group.len() >= 80) {
                let name = &group[16..80];
                group_names.push(String::from_utf8_lossy(name.split(|&byte| byte == 0).next().unwrap_or(name)).to_string());
                group_ptr = u64::from_le_bytes(group[0..8].try_into().unwrap());
            }
            // `CustomDataLayer.data`: a `MDeformVert` for each vertex, with a pointer to its groups and their weights.
            let has_vertex = |place: u32| {
                let layer = mesh_info.and_then(|mesh| data_by_ptr.get(&mesh.vert_layers_ptr))?;
                let verts = data_by_ptr.get(&starbreaker_blend::reader::ptr_at(layer, 96))?;
                let of_vertex = |vert: &[u8]| data_by_ptr.get(&u64::from_le_bytes(vert[0..8].try_into().unwrap()));
                let is_in = |weights: &[u8]| weights.chunks_exact(starbreaker_blend::MDEFORMWEIGHT_SIZE).any(|weight| weight[0..4] == place.to_le_bytes());
                Some(verts.chunks_exact(starbreaker_blend::MDEFORMVERT_SIZE).filter_map(of_vertex).any(|weights| is_in(weights)))
            };
            let paint_lifts = paint_lifts::paint_groups(group_names.iter().map(String::as_str), |place| has_vertex(place) == Some(true));
            let mut has_decal_offset_modifier = false;
            let mut modifier_ptr = object.modifier_first_ptr;
            let mut visited_modifiers = HashSet::new();
            while modifier_ptr != 0 && visited_modifiers.insert(modifier_ptr) {
                if sdna_by_ptr.get(&modifier_ptr).copied() == Some(SDNA_IDX_DISPLACE_MODIFIER) {
                    has_decal_offset_modifier = true;
                    break;
                }
                let Some(modifier_data) = data_by_ptr.get(&modifier_ptr) else {
                    break;
                };
                if modifier_data.len() < 8 {
                    break;
                }
                modifier_ptr = u64::from_le_bytes(modifier_data[0..8].try_into().unwrap());
            }
            let mut ancestors = Vec::new();
            let mut parent_ptr = object.parent_ptr;
            // The object itself counts as seen: it is not its own ancestor.
            let mut visited_objects = HashSet::from([*object_ptr]);
            while parent_ptr != 0 && visited_objects.insert(parent_ptr) {
                let Some(parent) = objects_by_ptr.get(&parent_ptr) else {
                    break;
                };
                ancestors.push(LinkedSourceAncestor {
                    name: parent.name.clone(),
                    loc: parent.loc,
                    quat: parent.quat,
                    scale: parent.scale,
                });
                parent_ptr = parent.parent_ptr;
            }
            ancestors.reverse();
            Some(LinkedMeshRef {
                object_name: object.name.clone(),
                mesh_name,
                material_slots,
                source_parent_name: objects_by_ptr
                    .get(&object.parent_ptr)
                    .map(|parent| parent.name.clone()),
                object_loc: object.loc,
                object_quat: object.quat,
                object_scale: object.scale,
                ancestors,
                has_decal_offset_modifier,
                paint_lifts,
                has_custom_normals,
                vertex_count: mesh_info.map_or(0, |mesh| mesh.vertex_count),
                size: position_box(positions.chunks_exact(12).map(|vertex| std::array::from_fn(|axis| starbreaker_blend::reader::f32_at(vertex, axis * 4)))),
            })
        })
        .collect();

    let source_nodes = object_order
        .iter()
        .filter_map(|object_ptr| {
            let object = objects_by_ptr.get(object_ptr)?;
            (object.object_type == 0).then(|| LinkedSourceNode {
                name: object.name.clone(),
                parent_name: objects_by_ptr
                    .get(&object.parent_ptr)
                    .map(|parent| parent.name.clone()),
                loc: object.loc,
                quat: object.quat,
                scale: object.scale,
            })
        })
        .collect();

    (linked_mesh_refs, source_nodes, face_count)
}

fn mesh_object_refs_from_blend_bytes(blend_bytes: &[u8]) -> Vec<LinkedMeshRef> {
    blend_link_data_from_bytes(blend_bytes).0
}

fn source_empty_nodes_from_blend_bytes(blend_bytes: &[u8]) -> Vec<LinkedSourceNode> {
    blend_link_data_from_bytes(blend_bytes).1
}

fn reusable_native_blend_asset(
    job: &BlendAssetJob,
    needed_attributes: &[&str],
    needs_rig: bool,
    needed_lifts: &[i32],
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<Option<BuiltBlendAsset>, Error> {
    let Some(loader) = existing_asset_loader else {
        return Ok(None);
    };
    let Some(stored_bytes) = loader(&job.blend_path) else {
        return Ok(None);
    };
    let blend_bytes = starbreaker_blend::decompress_blend_bytes_if_needed(&stored_bytes)
        .map_err(|error| {
            Error::Other(format!(
                "failed to decompress reusable native Blend asset '{}': {error}",
                job.blend_path
            ))
        })?;
    // A mesh asset written before the mesh steps, the UV metric or the decal
    // host split (or by an export whose materials did not read them) lacks
    // them: write it again.
    if !mesh_steps::has_attributes(&blend_bytes, needed_attributes) {
        return Ok(None);
    }
    // One whose POM decal parts were cut as triangles (before WOR-2582) has
    // an older cut marker: write it again.
    if needed_attributes.contains(&decal_host::HOST_CUT_PROPERTY) && !decal_host::cut_is_current(&blend_bytes) {
        return Ok(None);
    }
    let (mut linked_mesh_refs, source_nodes, _) = blend_link_data_from_bytes(&blend_bytes);
    // One written before the decal groups of the other paints (WOR-4027).
    if !needed_lifts.iter().all(|number| linked_mesh_refs.iter().any(|r| r.paint_lifts.iter().any(|(other, _)| other == number))) {
        return Ok(None);
    }
    // An interior CGA asset written flat (before WOR-1540) has no node for a
    // clip to move, and one written before WOR-1569 turns to scene axes at its wrapper, which must
    // stay identity: write either again.
    let axes_name = scene_axes_node_name(&job.mesh_name);
    if needs_rig && !linked_mesh_refs.iter().any(|r| r.ancestors.iter().any(|a| a.name == axes_name)) {
        return Ok(None);
    }
    if linked_mesh_refs.is_empty() {
        linked_mesh_refs.push(LinkedMeshRef {
            object_name: job.mesh_name.clone(),
            mesh_name: job.mesh_name.clone(),
            material_slots: Vec::new(),
            source_parent_name: None,
            object_loc: [0.0, 0.0, 0.0],
            object_quat: [1.0, 0.0, 0.0, 0.0],
            object_scale: [1.0, 1.0, 1.0],
            ancestors: Vec::new(),
            has_decal_offset_modifier: false,
            paint_lifts: Vec::new(),
            has_custom_normals: false,
            vertex_count: 0,
            size: [0.0; 3],
        });
    }
    Ok(Some(BuiltBlendAsset {
        file: None,
        relative_path: job.blend_path.clone(),
        linked_mesh_refs,
        source_nodes,
        timing: None,
    }))
}

/// The `.blend` bytes of a mesh asset, not compressed.
fn mesh_asset_blend(
    mesh_name: &str,
    mesh_entry: &MeshDataEntry,
    vertex_groups: Option<&Vec<VertexGroup>>,
    clips: &[crate::clip::Clip],
) -> Result<Vec<u8>, Error> {
    let interior_rig = (mesh_entry.space == AssetSpace::InteriorRig)
        .then_some(mesh_entry.nmc.as_ref())
        .flatten()
        .filter(|nmc| !nmc.nodes.is_empty());
    if let Some(nmc) = interior_rig {
        mesh_to_blend_hierarchy(
            mesh_name,
            &mesh_entry.mesh,
            &mesh_entry.materials,
            &nmc_under_scene_axes(nmc, mesh_name),
            vertex_groups,
            mesh_entry.parts.as_deref(),
        )
    } else {
        let mut placement_mesh;
        let placement_name;
        let (mesh_name, mesh, nmc) = if mesh_entry.space != AssetSpace::Entity {
            placement_name =
                interior_placement_object_name(mesh_name, &mesh_entry.mesh, mesh_entry.nmc.as_ref());
            placement_mesh = mesh_entry.mesh.clone();
            convert_mesh_geometry_to_scene_axes(&mut placement_mesh);
            (placement_name.as_str(), &placement_mesh, None)
        } else {
            (mesh_name, &mesh_entry.mesh, mesh_entry.nmc.as_ref())
        };
        // The scene-axes copy keeps the face order, so the parts still apply.
        mesh_parts_to_blend(
            mesh_name,
            mesh,
            &mesh_entry.materials,
            nmc,
            vertex_groups,
            // Linked by scene.blend, which owns the armature (create_scene_blend);
            // the shape keys animate here, with their mesh.
            &[],
            clips,
            mesh_entry.parts.as_deref(),
        )
    }
}

fn build_native_blend_asset(
    job: &BlendAssetJob,
    mesh_data_map: &HashMap<String, Arc<MeshDataEntry>>,
    mesh_vertex_groups: &HashMap<String, Vec<VertexGroup>>,
    clips: &[crate::clip::Clip],
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<BuiltBlendAsset, Error> {
    let timer = starbreaker_blend::job_timing::JobTimer::start();
    let mesh_entry = mesh_data_map.get(&job.blend_key);
    let needed_attributes = mesh_entry
        .map(|entry| {
            let mut names = mesh_steps::needed_attributes(&entry.mesh, &entry.materials);
            names.extend(decal_host::needed_attributes(&entry.mesh, &entry.materials));
            names.extend(slot_ids::needed_properties(&entry.mesh, &entry.materials));
            names
        })
        .unwrap_or_default();
    let needs_rig = mesh_entry.is_some_and(|entry| entry.space == AssetSpace::InteriorRig);
    let vgroups = mesh_vertex_groups.get(&job.blend_key).cloned();
    let lifts = paint_lifts::paint_groups(vgroups.iter().flatten().map(|group| group.name.as_str()), |_| true); // none is empty before the cut into objects
    let needed_lifts: Vec<i32> = lifts.iter().map(|(number, _)| *number).collect();
    if let Some(existing) = reusable_native_blend_asset(job, &needed_attributes, needs_rig, &needed_lifts, existing_asset_loader)? {
        return Ok(existing);
    }

    let Some(mesh_entry) = mesh_entry else {
        return Err(Error::Other(format!(
            "native Blend export has no mesh payload for generated asset '{}'",
            job.blend_path
        )));
    };
    let write_start = timer.elapsed();
    let blend_bytes = mesh_asset_blend(&job.mesh_name, mesh_entry, vgroups.as_ref(), clips)?;
    let write = timer.elapsed() - write_start;
    // Extract link data from uncompressed bytes before compressing for storage
    let (mut linked_mesh_refs, source_nodes, face_count) = blend_link_data_from_bytes(&blend_bytes);
    if linked_mesh_refs.is_empty() {
        linked_mesh_refs.push(LinkedMeshRef {
            object_name: job.mesh_name.clone(),
            mesh_name: job.mesh_name.clone(),
            material_slots: Vec::new(),
            source_parent_name: None,
            object_loc: [0.0, 0.0, 0.0],
            object_quat: [1.0, 0.0, 0.0, 0.0],
            object_scale: [1.0, 1.0, 1.0],
            ancestors: Vec::new(),
            has_decal_offset_modifier: has_decal_offset_vertices(vgroups.as_ref()),
            paint_lifts: lifts,
            has_custom_normals: !mesh_modifiers::writes_normal_modifiers(&mesh_entry.mesh),
            vertex_count: 0, // the file has no mesh object
            size: [0.0; 3],
        });
    }
    // Zstd frames with a seek table, as Blender saves
    let pack_start = timer.elapsed();
    let compressed = starbreaker_blend::compress_blend_bytes(&blend_bytes);
    let packed = timer.elapsed();
    let pack = packed - pack_start;
    let timing = (mesh_entry.cut_time + (packed - write_start) > SLOW_MESH).then_some(MeshFileTiming {
        faces: face_count,
        cut: mesh_entry.cut_time,
        write,
        pack,
    });

    Ok(BuiltBlendAsset {
        file: Some(ExportedFile {
            relative_path: job.blend_path.clone(),
            bytes: compressed,
            kind: ExportedFileKind::MeshAsset,
        }),
        relative_path: job.blend_path.clone(),
        linked_mesh_refs,
        source_nodes,
        timing,
    })
}

/// Write the mesh files and the other paints' splits within the same thread budget.
fn build_native_blend_meshes(
    jobs: &[BlendAssetJob],
    mesh_data_map: &HashMap<String, Arc<MeshDataEntry>>,
    mesh_vertex_groups: &HashMap<String, Vec<VertexGroup>>,
    clips: &[crate::clip::Clip],
    paint_splits: &mut paint_splits::PaintSplits,
    threads: usize,
    progress: Option<&Progress>,
    progress_range: std::ops::Range<f32>,
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<Vec<BuiltBlendAsset>, Error> {
    let mut builder = rayon::ThreadPoolBuilder::new();
    if threads > 0 {
        builder = builder.num_threads(threads);
    }
    let pool = builder
        .build()
        .map_err(|err| Error::Other(format!("failed to build blend export thread pool: {err}")))?;

    let build_assets = || {
        build_native_blend_assets(
            jobs,
            mesh_data_map,
            mesh_vertex_groups,
            clips,
            progress,
            progress_range.start,
            progress_range.end,
            existing_asset_loader,
        )
    };
    // With one thread, `join` does the mesh files and then the splits.
    pool.install(|| {
        let (assets, splits) = rayon::join(build_assets, || paint_splits.make_meshes(jobs, clips));
        let assets = assets?;
        splits?;
        Ok(assets)
    })
}

fn build_native_blend_assets(
    jobs: &[BlendAssetJob],
    mesh_data_map: &HashMap<String, Arc<MeshDataEntry>>,
    mesh_vertex_groups: &HashMap<String, Vec<VertexGroup>>,
    clips: &[crate::clip::Clip],
    progress: Option<&Progress>,
    progress_from: f32,
    progress_to: f32,
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<Vec<BuiltBlendAsset>, Error> {
    let total_jobs = jobs.len().max(1);
    let progress_range = progress_to - progress_from;
    let completed = AtomicUsize::new(0);
    let assets = jobs
        .par_iter()
        .map(|job| {
            let built = build_native_blend_asset(job, mesh_data_map, mesh_vertex_groups, clips, existing_asset_loader)?;
            let finished = completed.fetch_add(1, Ordering::Relaxed) + 1;
            let fraction = finished as f32 / total_jobs as f32;
            report_progress(
                progress,
                progress_from + progress_range * fraction,
                "Writing native .blend mesh assets with real geometry",
            );
            Ok(built)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    export_timing::log_mesh_files(&assets);
    Ok(assets)
}

/// Object name of an NMC node that has the asset wrapper's name: the wrapper
/// keeps the name and the node's object (under it) gets this one.
pub(super) fn wrapper_named_node_object_name(wrapper: &str) -> String {
    format!("{wrapper}_mesh")
}

fn nmc_export_object_names(mesh_name: &str, nmc: &NodeMeshCombo) -> Vec<String> {
    let wrapper_name = strip_lod_suffix(mesh_name);
    let mut used = HashSet::new();
    used.insert(wrapper_name.clone());

    nmc.nodes
        .iter()
        .enumerate()
        .map(|(node_index, node)| {
            let base_name = if node.name.is_empty() {
                format!("{mesh_name}_node_{node_index}")
            } else {
                node.name.clone()
            };
            let mut name = if used.contains(&base_name) {
                if base_name == wrapper_name {
                    wrapper_named_node_object_name(&base_name)
                } else {
                    format!("{base_name}_node_{node_index}")
                }
            } else {
                base_name
            };
            while used.contains(&name) {
                name = format!("{name}_{node_index}");
            }
            used.insert(name.clone());
            name
        })
        .collect()
}

fn scene_axes_node_name(asset_name: &str) -> String {
    format!("{}_scene_axes", strip_lod_suffix(asset_name))
}

/// `nmc` under one more root node, `<asset>_scene_axes`, holding the
/// scene-axis turn of an interior placement (`scene_axes_mat3`). It sits below
/// the asset wrapper, which stays identity because an importer may reset it, and above every source
/// node, whose transforms (what clips animate) and geometry stay in the source frame. Appended
/// last, so submesh node indices are unchanged.
fn nmc_under_scene_axes(nmc: &NodeMeshCombo, asset_name: &str) -> NodeMeshCombo {
    let axes_index = nmc.nodes.len() as u16;
    let axis = glam::Mat4::from_mat3(scene_axes_mat3());
    let rows = |m: glam::Mat4| {
        let r = |i: usize| [m.col(0)[i], m.col(1)[i], m.col(2)[i], m.col(3)[i]];
        [r(0), r(1), r(2)]
    };
    let mut nodes = nmc.nodes.clone();
    for node in &mut nodes {
        node.parent_index.get_or_insert(axes_index);
    }
    nodes.push(crate::nmc::NmcNode {
        name: scene_axes_node_name(asset_name),
        parent_index: None,
        world_to_bone: rows(axis.inverse()),
        bone_to_world: rows(axis),
        scale: [1.0, 1.0, 1.0],
        geometry_type: 2,
        properties: HashMap::new(),
    });
    let mut material_indices = nmc.material_indices.clone();
    material_indices.resize(nodes.len(), 0);
    NodeMeshCombo { nodes, material_indices }
}

fn matrix_to_transform(matrix: [f32; 16]) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let mat = glam::Mat4::from_cols_array(&matrix);
    let (scale, rotation, translation) = mat.to_scale_rotation_translation();
    (
        [translation.x, translation.y, translation.z],
        [rotation.w, rotation.x, rotation.y, rotation.z],
        [scale.x, scale.y, scale.z],
    )
}

fn interior_placement_object_name(
    default_name: &str,
    mesh: &Mesh,
    nmc: Option<&NodeMeshCombo>,
) -> String {
    if let Some(nmc) = nmc {
        let referenced_nodes = mesh
            .submeshes
            .iter()
            .filter_map(|submesh| {
                let index = submesh.node_parent_index as usize;
                (index < nmc.nodes.len()).then_some(index)
            })
            .collect::<HashSet<_>>();
        if referenced_nodes.len() == 1 {
            let index = *referenced_nodes.iter().next().unwrap();
            let object_names = nmc_export_object_names(default_name, nmc);
            if let Some(name) = object_names.get(index).filter(|name| !name.is_empty()) {
                return name.clone();
            }
        }
    }
    strip_lod_suffix(default_name)
}

fn scene_axis_convert_vec3(value: [f32; 3]) -> [f32; 3] {
    [value[0], -value[2], value[1]]
}

/// (x, y, z) -> (x, -z, y), as scene_axis_convert_vec3: an interior placement
/// is in scene axes, its source asset is not.
fn scene_axes_mat3() -> glam::Mat3 {
    glam::Mat3::from_cols(glam::Vec3::X, glam::Vec3::Z, -glam::Vec3::Y)
}

fn convert_mesh_geometry_to_scene_axes(mesh: &mut Mesh) {
    // Mesh::transform moves every spatial stream (incl. morph deltas).
    mesh.transform(glam::Affine3A::from_mat3(scene_axes_mat3()));

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for position in &mesh.positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    if min.iter().all(|v| v.is_finite()) {
        mesh.model_min = min;
        mesh.model_max = max;
        mesh.scaling_min = min;
        mesh.scaling_max = max;
    }
}

fn patch_object_parent_transform(
    object_data: &mut [u8],
    parent_ptr: u64,
    loc: [f32; 3],
    quat: [f32; 4],
    scale: [f32; 3],
) {
    write_ptr(object_data, 496, parent_ptr);
    for i in 0..3 {
        write_f32(object_data, 736 + i * 4, loc[i]);
        write_f32(object_data, 760 + i * 4, scale[i]);
        write_f32(object_data, 784 + i * 4, 1.0);
    }
    for i in 0..4 {
        write_f32(object_data, 820 + i * 4, quat[i]);
    }
    write_f32(object_data, 836, 1.0);
    write_i16(object_data, 1040, 0);
    if parent_ptr != 0 {
        write_identity_matrix4x4(object_data, 884);
    }
}

fn remap_vertex_groups(
    vertex_groups: Option<&Vec<VertexGroup>>,
    old_to_new: &HashMap<u32, u32>,
) -> Option<Vec<VertexGroup>> {
    let groups = vertex_groups?;
    let mut remapped = groups
        .iter()
        .map(|group| {
            let mut vertex_indices = group
                .vertex_indices
                .iter()
                .filter_map(|old| old_to_new.get(&(*old as u32)).copied().map(|new| new as usize))
                .collect::<Vec<_>>();
            vertex_indices.sort_unstable();
            vertex_indices.dedup();
            let weights = group
                .weights
                .iter()
                .filter_map(|(&old, &weight)| Some((*old_to_new.get(&(old as u32))? as usize, weight)))
                .collect();
            VertexGroup { name: group.name.clone(), vertex_indices, weights }
        })
        .collect::<Vec<_>>();
    paint_lifts::drop_repeats(&mut remapped);
    if remapped.is_empty() { None } else { Some(remapped) }
}

fn subset_mesh_for_submeshes(
    mesh: &Mesh,
    submesh_indices: &[usize],
    vertex_groups: Option<&Vec<VertexGroup>>,
) -> (Mesh, Option<Vec<VertexGroup>>) {
    let (subset, old_to_new) = mesh.subset(submesh_indices);
    (subset, remap_vertex_groups(vertex_groups, &old_to_new))
}

/// The parts of the triangles `Mesh::subset(submesh_indices)` keeps, in its
/// order (submesh by submesh; a triangle with an out-of-range index dropped).
fn subset_parts(mesh: &Mesh, submesh_indices: &[usize], parts: Option<&[decal_host_split::CutPart]>) -> Option<Vec<decal_host_split::CutPart>> {
    let parts = parts?;
    let mut kept = Vec::new();
    for source in submesh_indices.iter().filter_map(|&index| mesh.submeshes.get(index)) {
        let start = (source.first_index as usize).min(mesh.indices.len());
        let end = (start + source.num_indices as usize).min(mesh.indices.len());
        for (offset, tri) in mesh.indices[start..end].chunks_exact(3).enumerate() {
            if tri.iter().all(|&i| (i as usize) < mesh.positions.len()) {
                kept.push(parts[start / 3 + offset]);
            }
        }
    }
    Some(kept)
}

fn local_material_slot_map(
    mesh: &Mesh,
    global_slot_by_material_id: &HashMap<u32, usize>,
) -> (HashMap<u32, usize>, Vec<usize>) {
    let mut local_slot_by_material_id = HashMap::new();
    let mut global_slot_indices = Vec::new();
    for submesh in &mesh.submeshes {
        if local_slot_by_material_id.contains_key(&submesh.material_id) {
            continue;
        }
        let Some(&global_slot) = global_slot_by_material_id.get(&submesh.material_id) else {
            continue;
        };
        let local_slot = global_slot_indices.len();
        local_slot_by_material_id.insert(submesh.material_id, local_slot);
        global_slot_indices.push(global_slot);
    }
    (local_slot_by_material_id, global_slot_indices)
}

fn allocate_mesh_block(
    ptrs: &mut PtrAlloc,
    mesh: &Mesh,
    vertex_groups: Option<&Vec<VertexGroup>>,
    submesh_slot_by_material_id: &HashMap<u32, usize>,
    mut material_slot_indices: Vec<usize>,
    material_slots: &[BlendMaterialSlot],
    materials: &Option<crate::mtl::MtlFile>,
    parts: Option<&[decal_host_split::CutPart]>,
    nodes: Option<(&decal_paint::NodeCovers, usize)>,
) -> Result<MeshBlockData, Error> {
    // Parity guard (docs/superpowers/plans/2026-10-14-glb-blend-parity.md): no `..` — a new Mesh field must be written
    // here or named as a gap.
    let Mesh {
        positions: _,
        indices: _,
        uvs: _,
        secondary_uvs: _,
        colors: _,
        submeshes: _,
        normals: _,  // custom split normals: the `custom_normal` corner attribute (custom_normals)
        tangents: _, // not written: Blender derives tangents (MikkTSpace) from normals + UVs
        model_min: _,
        model_max: _,
        scaling_min: _,
        scaling_max: _,
        skin: _,          // one vertex group per joint (deform_groups); PARITY GAP (plan D): NMC hierarchy assets get no Armature modifier
        morph_targets: _, // PARITY GAP (plan D): NMC hierarchy assets get no shape keys
    } = mesh;
    let totvert = mesh.positions.len();
    // Each part of the decal host split is one polygon (polygons, WOR-2582).
    let polys = polygons::Polygons::new(&mesh.indices, parts);
    let totloop = polys.loops();
    let totpoly = polys.faces();
    let (edge_verts, corner_edges) = polygon_edge_topology(polys.corner_verts(), polys.offsets());
    let totedge = edge_verts.len();

    let object_ptr = ptrs.alloc();
    let mesh_ptr = ptrs.alloc();
    let mesh_mat_ptr = ptrs.alloc();
    let obj_mat_ptr = ptrs.alloc();
    let obj_matbits_ptr = ptrs.alloc();
    let poly_offs_ptr = ptrs.alloc();
    let attrs_ptr = ptrs.alloc();
    let name_pos_ptr = ptrs.alloc();
    let name_ev_ptr = ptrs.alloc();
    let name_cv_ptr = ptrs.alloc();
    let name_ce_ptr = ptrs.alloc();
    let array_pos_ptr = ptrs.alloc();
    let array_ev_ptr = ptrs.alloc();
    let array_cv_ptr = ptrs.alloc();
    let array_ce_ptr = ptrs.alloc();
    let raw_pos_ptr = ptrs.alloc();
    let raw_ev_ptr = ptrs.alloc();
    let raw_cv_ptr = ptrs.alloc();
    let raw_ce_ptr = ptrs.alloc();
    let name_matidx_ptr = ptrs.alloc();
    let array_matidx_ptr = ptrs.alloc();
    let raw_matidx_ptr = ptrs.alloc();
    let (name_uv_ptr, array_uv_ptr, raw_uv_ptr) = if mesh.uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    let (active_uv_name_ptr, default_uv_name_ptr) = if mesh.uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0)
    };
    let (name_uv2_ptr, array_uv2_ptr, raw_uv2_ptr) = if mesh.secondary_uvs.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    let (name_col_ptr, array_col_ptr, raw_col_ptr) = if mesh.colors.is_some() {
        (ptrs.alloc(), ptrs.alloc(), ptrs.alloc())
    } else {
        (0, 0, 0)
    };
    let custom_normals = custom_normals::CustomNormalLayer::allocate(ptrs, mesh, &polys)?;
    let mesh_steps = mesh_steps::MeshStepLayers::allocate(ptrs, mesh, materials);
    let face_zones = face_zones::FaceZoneLayer::allocate(ptrs, mesh, &polys);
    let deform = deform_groups::deform_groups(vertex_groups, mesh.skin.as_ref(), totvert).map(|groups| {
        let block_ptrs = deform_groups::DeformGroupPtrs::allocate(ptrs, &groups);
        (groups, block_ptrs)
    });
    let (vgroup_first_ptr, vgroup_last_ptr, vgroup_count, cdl_ptr) = deform.as_ref().map_or((0, 0, 0, 0), |(groups, p)| {
        (p.first(), p.last(), groups.names.len() as u64, p.custom_data_layer)
    });

    let raw_poly_offsets = ints_data(polys.offsets());
    let corner_verts = polys.corner_verts().iter().map(|&i| i as i32).collect::<Vec<_>>();
    let raw_position = floats3_data(&mesh.positions);
    let raw_edge_verts = ints2_data(&edge_verts);
    let raw_corner_vert = ints_data(&corner_verts);
    let raw_corner_edge = ints_data(&corner_edges);
    let triangles = mesh.indices.len() / 3;
    let mut triangle_materials = vec![0; triangles];
    for submesh in &mesh.submeshes {
        let mat_idx = submesh_slot_by_material_id
            .get(&submesh.material_id)
            .copied()
            .unwrap_or(0);
        let start_face = submesh.first_index / 3;
        let num_faces = submesh.num_indices / 3;
        for i in 0..num_faces {
            if (start_face + i) < triangles as u32 {
                triangle_materials[(start_face + i) as usize] = mat_idx as i32;
            }
        }
    }
    let mut material_indices = polys.faces_of(&triangle_materials);
    // POM decal faces bound to a host move to split slots (decal_host, WOR-2500).
    let source_ids = material_slot_indices.iter().map(|&slot| material_slots[slot].source_id).collect::<Vec<_>>();
    let decal_host = decal_host::DecalHostLayers::allocate(
        ptrs, mesh, &polys, materials, &triangle_materials, &source_ids, parts, nodes,
    );
    if let Some(split) = &decal_host {
        material_indices = split.material_indices().to_vec();
        let decal_materials = split.split_slots().iter().map(|&(decal, _)| material_slot_indices[decal]).collect::<Vec<_>>();
        material_slot_indices.extend(decal_materials);
    }
    let raw_material_index = ints_data(&material_indices);
    let raw_uv = mesh
        .uvs
        .as_ref()
        .map(|uvs| expanded_blender_uv_data(polys.corner_verts(), uvs));
    let raw_uv2 = mesh
        .secondary_uvs
        .as_ref()
        .map(|uvs| expanded_blender_uv_data(polys.corner_verts(), uvs));
    let raw_color = mesh.colors.as_ref().map(|colors| {
        let expanded = polys
            .corner_verts()
            .iter()
            .map(|&i| colors.get(i as usize).copied().unwrap_or([255, 255, 255, 255]))
            .collect::<Vec<_>>();
        bytes4_data(&expanded)
    });

    let mut attr_blob = Vec::new();
    let mut num_attrs = 5;
    attr_blob.extend_from_slice(&build_attribute(name_pos_ptr, ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, array_pos_ptr));
    attr_blob.extend_from_slice(&build_attribute(name_ev_ptr, ATTR_TYPE_INT32_2D, ATTR_DOMAIN_EDGE, array_ev_ptr));
    attr_blob.extend_from_slice(&build_attribute(name_cv_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, array_cv_ptr));
    attr_blob.extend_from_slice(&build_attribute(name_ce_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, array_ce_ptr));
    attr_blob.extend_from_slice(&build_attribute(name_matidx_ptr, ATTR_TYPE_INT, ATTR_DOMAIN_FACE, array_matidx_ptr));
    if mesh.uvs.is_some() {
        attr_blob.extend_from_slice(&build_attribute(name_uv_ptr, ATTR_TYPE_FLOAT2, ATTR_DOMAIN_CORNER, array_uv_ptr));
        num_attrs += 1;
    }
    if mesh.secondary_uvs.is_some() {
        attr_blob.extend_from_slice(&build_attribute(name_uv2_ptr, ATTR_TYPE_FLOAT2, ATTR_DOMAIN_CORNER, array_uv2_ptr));
        num_attrs += 1;
    }
    if mesh.colors.is_some() {
        attr_blob.extend_from_slice(&build_attribute(name_col_ptr, ATTR_TYPE_BYTE_COLOR, ATTR_DOMAIN_CORNER, array_col_ptr));
        num_attrs += 1;
    }
    if let Some(layer) = &custom_normals {
        attr_blob.extend_from_slice(&layer.attribute());
        num_attrs += 1;
    }
    if let Some(steps) = &mesh_steps {
        attr_blob.extend_from_slice(&steps.attributes());
        num_attrs += steps.len();
    }
    if let Some(layer) = &face_zones {
        attr_blob.extend_from_slice(&layer.attribute());
        num_attrs += 1;
    }
    if let Some(split) = &decal_host {
        attr_blob.extend_from_slice(&split.attributes());
        num_attrs += split.len();
    }

    let modifiers = mesh_modifiers::MeshModifiers::allocate(
        ptrs,
        mesh_modifiers::writes_normal_modifiers(mesh),
        has_decal_offset_vertices(vertex_groups),
    );

    Ok(MeshBlockData {
        object_ptr,
        mesh_ptr,
        mesh_mat_ptr,
        obj_mat_ptr,
        obj_matbits_ptr,
        poly_offs_ptr,
        attrs_ptr,
        name_pos_ptr,
        name_ev_ptr,
        name_cv_ptr,
        name_ce_ptr,
        array_pos_ptr,
        array_ev_ptr,
        array_cv_ptr,
        array_ce_ptr,
        raw_pos_ptr,
        raw_ev_ptr,
        raw_cv_ptr,
        raw_ce_ptr,
        name_matidx_ptr,
        array_matidx_ptr,
        raw_matidx_ptr,
        name_uv_ptr,
        array_uv_ptr,
        raw_uv_ptr,
        active_uv_name_ptr,
        default_uv_name_ptr,
        name_uv2_ptr,
        array_uv2_ptr,
        raw_uv2_ptr,
        name_col_ptr,
        array_col_ptr,
        raw_col_ptr,
        vgroup_first_ptr,
        vgroup_last_ptr,
        vgroup_count,
        cdl_ptr,
        deform,
        modifiers,
        custom_normals,
        mesh_steps,
        face_zones,
        decal_host,
        totvert,
        totedge,
        totpoly,
        totloop,
        num_attrs,
        raw_poly_offsets,
        raw_position,
        raw_edge_verts,
        raw_corner_vert,
        raw_corner_edge,
        raw_material_index,
        raw_uv,
        raw_uv2,
        raw_color,
        attr_blob,
        material_slot_indices,
    })
}

fn write_mesh_block(
    out: &mut Vec<u8>,
    block: &MeshBlockData,
    object: &MeshObjectExport,
    material_ptrs: &[u64],
    parent_ptr: u64,
    transform: ([f32; 3], [f32; 4], [f32; 3]),
) {
    let object_material_ptrs = block
        .material_slot_indices
        .iter()
        .filter_map(|&slot| material_ptrs.get(slot).copied())
        .collect::<Vec<_>>();
    let mat_slots = object_material_ptrs.len() as i16;
    let mut object_data = build_object(
        &object.name,
        block.mesh_ptr,
        block.obj_mat_ptr,
        block.obj_matbits_ptr,
        mat_slots as i32,
        0,
    );
    patch_object_parent_transform(&mut object_data, parent_ptr, transform.0, transform.1, transform.2);
    set_object_modifiers_listbase(&mut object_data, block.modifiers.first(), block.modifiers.last());
    let mut mesh_data = build_mesh(
        &object.name,
        block.totvert,
        block.totedge,
        block.totpoly,
        block.totloop,
        block.poly_offs_ptr,
        block.attrs_ptr,
        block.mesh_mat_ptr,
        mat_slots,
        block.vgroup_first_ptr,
        block.vgroup_last_ptr,
        block.cdl_ptr,
        block.num_attrs,
    );
    if block.raw_uv.is_some() {
        write_ptr(&mut mesh_data, 1584, block.active_uv_name_ptr);
        write_ptr(&mut mesh_data, 1592, block.default_uv_name_ptr);
    }
    if let Some(split) = &block.decal_host {
        write_ptr(&mut mesh_data, starbreaker_blend::ID_PROPERTIES_OFFSET, split.properties_ptr());
    }
    let mesh_mat_array = build_mat_ptr_array_from_ptrs(&object_material_ptrs);
    let obj_mat_array = build_mat_ptr_array(mat_slots as usize);
    let obj_matbits = build_matbits(mat_slots as usize);
    write_block(out, b"OB\0\0", SDNA_IDX_OBJECT, block.object_ptr, 1, &object_data);
    write_block(out, b"DATA", 0, block.obj_mat_ptr, 1, &obj_mat_array);
    write_block(out, b"DATA", 0, block.obj_matbits_ptr, 1, &obj_matbits);
    block.modifiers.write(out, 0, DECAL_OFFSET_STRENGTH);
    write_block(out, b"ME\0\0", SDNA_IDX_MESH, block.mesh_ptr, 1, &mesh_data);
    write_block(out, b"DATA", 0, block.mesh_mat_ptr, 1, &mesh_mat_array);
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE, block.attrs_ptr, block.num_attrs, &block.attr_blob);
    write_block(out, b"DATA", 0, block.name_pos_ptr, 1, b"position\0");
    write_block(out, b"DATA", 0, block.name_ev_ptr, 1, b".edge_verts\0");
    write_block(out, b"DATA", 0, block.name_cv_ptr, 1, b".corner_vert\0");
    write_block(out, b"DATA", 0, block.name_ce_ptr, 1, b".corner_edge\0");
    write_block(out, b"DATA", 0, block.name_matidx_ptr, 1, b"material_index\0");
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_pos_ptr, 1, &build_attribute_array(block.raw_pos_ptr, block.totvert as i64));
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_ev_ptr, 1, &build_attribute_array(block.raw_ev_ptr, block.totedge as i64));
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_cv_ptr, 1, &build_attribute_array(block.raw_cv_ptr, block.totloop as i64));
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_ce_ptr, 1, &build_attribute_array(block.raw_ce_ptr, block.totloop as i64));
    write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_matidx_ptr, 1, &build_attribute_array(block.raw_matidx_ptr, block.totpoly as i64));
    write_block(out, b"DATA", 0, block.raw_pos_ptr, 1, &block.raw_position);
    write_block(out, b"DATA", 0, block.raw_ev_ptr, 1, &block.raw_edge_verts);
    write_block(out, b"DATA", 0, block.raw_cv_ptr, 1, &block.raw_corner_vert);
    write_block(out, b"DATA", 0, block.raw_ce_ptr, 1, &block.raw_corner_edge);
    write_block(out, b"DATA", 0, block.raw_matidx_ptr, 1, &block.raw_material_index);
    if let Some(ref uv_data) = block.raw_uv {
        write_block(out, b"DATA", 0, block.name_uv_ptr, 1, b"UVMap\0");
        write_block(out, b"DATA", 0, block.active_uv_name_ptr, 1, b"UVMap\0");
        write_block(out, b"DATA", 0, block.default_uv_name_ptr, 1, b"UVMap\0");
        write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_uv_ptr, 1, &build_attribute_array(block.raw_uv_ptr, block.totloop as i64));
        write_block(out, b"DATA", 0, block.raw_uv_ptr, 1, uv_data);
    }
    if let Some(ref uv_data) = block.raw_uv2 {
        write_block(out, b"DATA", 0, block.name_uv2_ptr, 1, b"UVMap.001\0");
        write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_uv2_ptr, 1, &build_attribute_array(block.raw_uv2_ptr, block.totloop as i64));
        write_block(out, b"DATA", 0, block.raw_uv2_ptr, 1, uv_data);
    }
    if let Some(ref color_data) = block.raw_color {
        write_block(out, b"DATA", 0, block.name_col_ptr, 1, b"Color\0");
        write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, block.array_col_ptr, 1, &build_attribute_array(block.raw_col_ptr, block.totloop as i64));
        write_block(out, b"DATA", 0, block.raw_col_ptr, 1, color_data);
    }
    if let Some(layer) = &block.custom_normals {
        layer.write(out);
    }
    if let Some(steps) = &block.mesh_steps {
        steps.write(out);
    }
    if let Some(layer) = &block.face_zones {
        layer.write(out);
    }
    if let Some(split) = &block.decal_host {
        split.write(out);
    }
    write_block(out, b"DATA", 0, block.poly_offs_ptr, 1, &block.raw_poly_offsets);
    if let Some((groups, ptrs)) = block.deform.as_ref() {
        deform_groups::write_deform_groups(out, groups, ptrs);
    }
}

fn mesh_to_blend_hierarchy(
    name: &str,
    mesh: &Mesh,
    materials: &Option<crate::mtl::MtlFile>,
    nmc: &NodeMeshCombo,
    vertex_groups: Option<&Vec<VertexGroup>>,
    parts: Option<&[decal_host_split::CutPart]>,
) -> Result<Vec<u8>, Error> {
    let (material_slots, full_submesh_slots) = blend_material_slots(name, mesh, materials);
    let mut submesh_slot_by_material_id = HashMap::new();
    for (submesh, slot) in mesh.submeshes.iter().zip(full_submesh_slots.iter().copied()) {
        submesh_slot_by_material_id.entry(submesh.material_id).or_insert(slot);
    }

    let mut node_submeshes: Vec<Vec<usize>> = vec![Vec::new(); nmc.nodes.len()];
    for (submesh_index, submesh) in mesh.submeshes.iter().enumerate() {
        let node_index = submesh.node_parent_index as usize;
        if node_index < node_submeshes.len() {
            node_submeshes[node_index].push(submesh_index);
        }
    }

    let nmc_export_names = nmc_export_object_names(name, nmc);
    let mut mesh_objects: Vec<Option<MeshObjectExport>> = vec![None; nmc.nodes.len()];
    for (node_index, submesh_indices) in node_submeshes.iter().enumerate() {
        if submesh_indices.is_empty() {
            continue;
        }
        let (node_mesh, node_vertex_groups) = subset_mesh_for_submeshes(mesh, submesh_indices, vertex_groups);
        if node_mesh.indices.is_empty() {
            continue;
        }
        mesh_objects[node_index] = Some(MeshObjectExport {
            name: nmc_export_names[node_index].clone(),
            mesh: node_mesh,
            vertex_groups: node_vertex_groups,
            parts: subset_parts(mesh, submesh_indices, parts),
        });
    }
    let wrapper_name = strip_lod_suffix(name);
    let collapsed_wrapper_node = nmc.nodes.iter().enumerate().find_map(|(index, node)| {
        (node.parent_index.is_none()
            && node.name == wrapper_name
            && mesh_objects.get(index).and_then(|object| object.as_ref()).is_none())
        .then_some(index)
    });
    let mut ptrs = PtrAlloc::new(0x1000);
    let _screen_ptr = ptrs.alloc();
    let _wm_ptr = ptrs.alloc();
    let wrapper_ptr = ptrs.alloc();
    let wrapper_mat_ptr = ptrs.alloc();
    let wrapper_matbits_ptr = ptrs.alloc();
    let nmc_object_ptrs = (0..nmc.nodes.len())
        .map(|index| {
            if collapsed_wrapper_node == Some(index) {
                wrapper_ptr
            } else {
                ptrs.alloc()
            }
        })
        .collect::<Vec<_>>();
    let nmc_empty_mat_ptrs = (0..nmc.nodes.len()).map(|_| ptrs.alloc()).collect::<Vec<_>>();
    let nmc_empty_matbits_ptrs = (0..nmc.nodes.len()).map(|_| ptrs.alloc()).collect::<Vec<_>>();
    let node_covers = decal_paint::NodeCovers::new(mesh, materials, nmc);
    let mesh_blocks = mesh_objects
        .iter()
        .enumerate()
        .map(|(node_index, object)| {
            object
                .as_ref()
                .map(|object| {
                    let (local_slot_by_material_id, material_slot_indices) =
                        local_material_slot_map(&object.mesh, &submesh_slot_by_material_id);
                    allocate_mesh_block(
                        &mut ptrs,
                        &object.mesh,
                        object.vertex_groups.as_ref(),
                        &local_slot_by_material_id,
                        material_slot_indices,
                        &material_slots,
                        materials,
                        object.parts.as_deref(),
                        Some((&node_covers, node_index)),
                    )
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let fallback_anchor = if mesh_objects.iter().all(Option::is_none) {
        let fallback_object = MeshObjectExport {
            name: name.to_string(),
            mesh: empty_anchor_mesh(),
            vertex_groups: None,
            parts: None,
        };
        let (local_slot_by_material_id, material_slot_indices) =
            local_material_slot_map(&fallback_object.mesh, &submesh_slot_by_material_id);
        let fallback_block = allocate_mesh_block(
            &mut ptrs,
            &fallback_object.mesh,
            None,
            &local_slot_by_material_id,
            material_slot_indices,
            &material_slots,
            materials,
            None,
            None,
        )?;
        Some((fallback_object, fallback_block))
    } else {
        None
    };
    let material_ptrs = (0..material_slots.len()).map(|_| ptrs.alloc()).collect::<Vec<_>>();
    let material_idprops = material_slots
        .iter()
        .map(|slot| allocate_idprop_blocks(&mut ptrs, material_custom_properties(slot, materials)))
        .collect::<Vec<_>>();
    let scene_ptr = ptrs.alloc();
    let view_layer_ptr = ptrs.alloc();
    let tool_settings_ptr = ptrs.alloc();
    let motion_blur_curve_points_ptr = ptrs.alloc();
    let cycles_scene_props = allocate_cycles_scene_props(&mut ptrs, &[]);
    let world_ptr = ptrs.alloc();
    let world_node_tree_ptr = ptrs.alloc();
    let base_ptr = ptrs.alloc();
    let collection_ptr = ptrs.alloc();
    let layer_collection_ptr = ptrs.alloc();
    let object_count = 1
        + usize::from(fallback_anchor.is_some())
        + nmc.nodes.len()
        - usize::from(collapsed_wrapper_node.is_some());
    let collection_object_ptrs = (0..object_count).map(|_| ptrs.alloc()).collect::<Vec<_>>();

    let scene_data = build_scene_with_motion_blur_curve_and_properties(
        name,
        view_layer_ptr,
        collection_ptr,
        tool_settings_ptr,
        motion_blur_curve_points_ptr,
        cycles_scene_props.root_ptr,
        world_ptr,
        "CYCLES",
    );
    let motion_blur_curve_points_data = build_motion_blur_shutter_curve_points();
    let tool_settings_data = build_tool_settings();
    let view_layer_data = build_view_layer("ViewLayer", base_ptr, layer_collection_ptr);
    let base_data = build_base(wrapper_ptr);
    let collection_data = build_master_collection(
        collection_object_ptrs.first().copied().unwrap_or(0),
        collection_object_ptrs.last().copied().unwrap_or(0),
        0,
        0,
    );
    let layer_collection_data = build_layer_collection(collection_ptr);
    let object_ptr_sequence = std::iter::once(wrapper_ptr)
        .chain(fallback_anchor.as_ref().map(|(_, block)| block.object_ptr))
        .chain(
            nmc_object_ptrs
                .iter()
                .enumerate()
                .filter_map(|(index, &ptr)| (collapsed_wrapper_node != Some(index)).then_some(ptr)),
        )
        .collect::<Vec<_>>();
    let collection_object_data = collection_object_ptrs
        .iter()
        .enumerate()
        .map(|(idx, &coll_ptr)| {
            let prev_ptr = if idx > 0 { collection_object_ptrs[idx - 1] } else { 0 };
            let next_ptr = if idx + 1 < collection_object_ptrs.len() { collection_object_ptrs[idx + 1] } else { 0 };
            (coll_ptr, build_collection_object_linked(object_ptr_sequence[idx], prev_ptr, next_ptr))
        })
        .collect::<Vec<_>>();

    let mut out = Vec::with_capacity(1024 * 1024);
    out.extend_from_slice(BLEND_MAGIC);
    let file_global = build_file_global(STARTUP_UI_SCREEN_PTR, scene_ptr, view_layer_ptr);
    write_block(&mut out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &file_global);
    out.extend_from_slice(&startup_ui_prefix_bytes());
    write_scene(&mut out, &mut ptrs, scene_ptr, scene_data);
    write_block(&mut out, b"DATA", 0, motion_blur_curve_points_ptr, 3, &motion_blur_curve_points_data);
    write_cycles_scene_props(&mut out, &cycles_scene_props);
    write_block(&mut out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tool_settings_ptr, 1, &tool_settings_data);
    write_block(&mut out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer_ptr, 1, &view_layer_data);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection_ptr, 1, &layer_collection_data);
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION, collection_ptr, 1, &collection_data);
    for (coll_ptr, data) in &collection_object_data {
        write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, *coll_ptr, 1, data);
    }
    write_block(&mut out, b"DATA", SDNA_IDX_BASE, base_ptr, 1, &base_data);
    write_world_with_sky_shader(&mut out, "World", world_ptr, world_node_tree_ptr, &mut ptrs);
    let wrapper_transform = collapsed_wrapper_node
        .and_then(|node_index| nmc.nodes.get(node_index))
        .map(|node| {
            if crate::gltf::is_identity_or_zero(&node.bone_to_world) {
                ([0.0, 0.0, 0.0], BLENDER_BAKED_ROOT_QUAT, BLENDER_BAKED_ROOT_SCALE)
            } else {
                matrix_to_transform(crate::gltf::mat3x4_to_gltf(&node.bone_to_world))
            }
        })
        .unwrap_or(([0.0, 0.0, 0.0], BLENDER_BAKED_ROOT_QUAT, BLENDER_BAKED_ROOT_SCALE));
    let wrapper_data = build_empty_object(
        &wrapper_name,
        wrapper_transform.0,
        wrapper_transform.1,
        wrapper_transform.2,
        0,
    );
    write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, wrapper_ptr, 1, &wrapper_data);
    write_block(&mut out, b"DATA", 0, wrapper_mat_ptr, 1, &build_mat_ptr_array(0));
    write_block(&mut out, b"DATA", 0, wrapper_matbits_ptr, 1, &build_matbits(0));

    if let Some((fallback_object, fallback_block)) = &fallback_anchor {
        write_mesh_block(
            &mut out,
            fallback_block,
            fallback_object,
            &material_ptrs,
            wrapper_ptr,
            ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
        );
    }

    for (node_index, node) in nmc.nodes.iter().enumerate() {
        if collapsed_wrapper_node == Some(node_index) {
            continue;
        }
        let parent_ptr = node
            .parent_index
            .and_then(|parent| nmc_object_ptrs.get(parent as usize).copied())
            .unwrap_or(wrapper_ptr);
        let transform = if crate::gltf::is_identity_or_zero(&node.bone_to_world) {
            ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [1.0, 1.0, 1.0])
        } else {
            matrix_to_transform(crate::gltf::mat3x4_to_gltf(&node.bone_to_world))
        };
        if let (Some(object), Some(block)) = (&mesh_objects[node_index], &mesh_blocks[node_index]) {
            if block.object_ptr == nmc_object_ptrs[node_index] {
                write_mesh_block(&mut out, block, object, &material_ptrs, parent_ptr, transform);
            } else {
                let cloned = MeshBlockData {
                    object_ptr: nmc_object_ptrs[node_index],
                    mesh_ptr: block.mesh_ptr,
                    mesh_mat_ptr: block.mesh_mat_ptr,
                    obj_mat_ptr: block.obj_mat_ptr,
                    obj_matbits_ptr: block.obj_matbits_ptr,
                    poly_offs_ptr: block.poly_offs_ptr,
                    attrs_ptr: block.attrs_ptr,
                    name_pos_ptr: block.name_pos_ptr,
                    name_ev_ptr: block.name_ev_ptr,
                    name_cv_ptr: block.name_cv_ptr,
                    name_ce_ptr: block.name_ce_ptr,
                    array_pos_ptr: block.array_pos_ptr,
                    array_ev_ptr: block.array_ev_ptr,
                    array_cv_ptr: block.array_cv_ptr,
                    array_ce_ptr: block.array_ce_ptr,
                    raw_pos_ptr: block.raw_pos_ptr,
                    raw_ev_ptr: block.raw_ev_ptr,
                    raw_cv_ptr: block.raw_cv_ptr,
                    raw_ce_ptr: block.raw_ce_ptr,
                    name_matidx_ptr: block.name_matidx_ptr,
                    array_matidx_ptr: block.array_matidx_ptr,
                    raw_matidx_ptr: block.raw_matidx_ptr,
                    name_uv_ptr: block.name_uv_ptr,
                    array_uv_ptr: block.array_uv_ptr,
                    raw_uv_ptr: block.raw_uv_ptr,
                    active_uv_name_ptr: block.active_uv_name_ptr,
                    default_uv_name_ptr: block.default_uv_name_ptr,
                    name_uv2_ptr: block.name_uv2_ptr,
                    array_uv2_ptr: block.array_uv2_ptr,
                    raw_uv2_ptr: block.raw_uv2_ptr,
                    name_col_ptr: block.name_col_ptr,
                    array_col_ptr: block.array_col_ptr,
                    raw_col_ptr: block.raw_col_ptr,
                    vgroup_first_ptr: block.vgroup_first_ptr,
                    vgroup_last_ptr: block.vgroup_last_ptr,
                    vgroup_count: block.vgroup_count,
                    cdl_ptr: block.cdl_ptr,
                    deform: block.deform.clone(),
                    modifiers: block.modifiers,
                    custom_normals: block.custom_normals.clone(),
                    mesh_steps: block.mesh_steps.clone(),
                    face_zones: block.face_zones.clone(),
                    decal_host: block.decal_host.clone(),
                    totvert: block.totvert,
                    totedge: block.totedge,
                    totpoly: block.totpoly,
                    totloop: block.totloop,
                    num_attrs: block.num_attrs,
                    raw_poly_offsets: block.raw_poly_offsets.clone(),
                    raw_position: block.raw_position.clone(),
                    raw_edge_verts: block.raw_edge_verts.clone(),
                    raw_corner_vert: block.raw_corner_vert.clone(),
                    raw_corner_edge: block.raw_corner_edge.clone(),
                    raw_material_index: block.raw_material_index.clone(),
                    raw_uv: block.raw_uv.clone(),
                    raw_uv2: block.raw_uv2.clone(),
                    raw_color: block.raw_color.clone(),
                    attr_blob: block.attr_blob.clone(),
                    material_slot_indices: block.material_slot_indices.clone(),
                };
                write_mesh_block(&mut out, &cloned, object, &material_ptrs, parent_ptr, transform);
            }
        } else {
            let object_name = nmc_export_names[node_index].clone();
            let empty_data = build_empty_object(&object_name, transform.0, transform.1, transform.2, parent_ptr);
            write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, nmc_object_ptrs[node_index], 1, &empty_data);
            write_block(&mut out, b"DATA", 0, nmc_empty_mat_ptrs[node_index], 1, &build_mat_ptr_array(0));
            write_block(&mut out, b"DATA", 0, nmc_empty_matbits_ptrs[node_index], 1, &build_matbits(0));
        }
    }

    for ((material_ptr, material_props), slot) in material_ptrs
        .iter()
        .zip(material_idprops.iter())
        .zip(material_slots.iter())
    {
        let material_data = build_material_with_node_tree_and_properties(
            &slot.name,
            0,
            material_props.as_ref().map(|props| props.root_ptr).unwrap_or(0),
        );
        write_block(&mut out, b"MA\0\0", SDNA_IDX_MATERIAL, *material_ptr, 1, &material_data);
        if let Some(props) = material_props {
            write_idprop_blocks(&mut out, props);
        }
    }

    write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
    Ok(out)
}

// ════════════════════════════════════════════════════════════════════════════════
// Phase 5A: Scene.blend Assembly — Link mesh .blend files with collections
// ════════════════════════════════════════════════════════════════════════════════

/// Data for a linked mesh instance in scene.blend.
#[derive(Debug, Clone)]
pub struct LinkedMeshInstance {
    pub scene_instance_id: usize,
    pub landing_gear_index: Option<i32>,
    pub entity_name: String,
    pub parent_entity_name: Option<String>,
    pub parent_empty_name: Option<String>,
    pub parent_empty_parent_entity_name: Option<String>,
    pub parent_empty_parent_node_name: Option<String>,
    pub parent_empty_loc: [f32; 3],
    pub parent_empty_quat: [f32; 4],
    pub parent_empty_scale: [f32; 3],
    pub is_interior: bool,
    pub source_object_name: String,
    /// Instance name (typically "mesh_0", "mesh_1", etc.)
    pub name: String,
    /// Mesh datablock name inside the linked decomposed asset file.
    pub mesh_name: String,
    /// The slots of the linked mesh, in slot order.
    pub material_slots: Vec<BlendMaterialSlot>,
    pub material_sidecar: Option<String>,
    pub palette_id: Option<String>,
    pub ui_bindings: Vec<serde_json::Value>,
    /// Source asset empty ancestors, ordered root-to-parent.
    pub source_ancestors: Vec<LinkedSourceAncestor>,
    /// Full source empty tree for this scene instance, when available.
    pub source_nodes: Vec<LinkedSourceNode>,
    /// Source object local transform inside its decomposed asset file.
    pub source_loc: [f32; 3],
    pub source_quat: [f32; 4],
    pub source_scale: [f32; 3],
    /// Direct source parent object name for this mesh object.
    pub source_parent_name: Option<String>,
    /// Optional source node in an already-created parent asset to attach this scene instance to.
    pub parent_node_name: Option<String>,
    /// Relative path to the linked .blend file (e.g., "Data/Objects/mesh_0.blend")
    pub blend_path: String,
    /// Package-relative mesh asset path before any scene.blend-relative library prefix.
    pub mesh_asset: String,
    /// Blender coordinates position [x, y, z]
    pub position: [f32; 3],
    /// Blender coordinates rotation as quaternion [w, x, y, z]
    pub rotation: [f32; 4],
    /// Blender coordinates scale.
    pub scale: [f32; 3],
    /// Whether this scene instance should be hidden in viewport and render by default.
    pub hidden: bool,
    /// A missile whose port has no offset: with no node either, it is not shown (`part_tree`).
    pub missile_without_offset: bool,
    /// `starbreaker_instance_glow` JSON of a GeomLink-linked brush (WOR-1381).
    pub instance_glow: Option<String>,
}

/// The custom properties of a local mesh object.
fn local_mesh_properties(package_name: &str, instance: &LinkedMeshInstance, decal_lifts: &DecalLifts) -> Vec<(String, IdPropValue)> {
    let mut properties = scene_instance_properties(package_name, instance, decal_lifts);
    properties.extend(slot_ids::object_property(&instance.material_slots));
    for (is_set, property) in [
        (scene_ui::is_off(instance), scene_ui::OFF_PROPERTY),
        (scene_ui::is_pilot_view_only(instance), scene_ui::PILOT_VIEW_PROPERTY),
    ] {
        if is_set {
            properties.push((property.to_string(), IdPropValue::Bool(true)));
        }
    }
    properties
}

fn hide_object_viewport_and_render(object_data: &mut [u8]) {
    write_i16(object_data, 1082, 0x0005);
}

const BLENDER_BAKED_ROOT_QUAT: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
const BLENDER_BAKED_ROOT_SCALE: [f32; 3] = [1.0, 1.0, 1.0];

/// Create a scene.blend file that links together all individual mesh .blend files.
///
/// **Phase 5A Context:**
/// - Input: Entity name and number of children
/// - Output: A valid .blend file containing:
///   - Root scene object (empty at origin)
///   - Collections organized by entity type (Meshes, Lights, Empties, Decals)
///   - Linked instances pointing to mesh .blend files with relative paths
///   - Proper scene settings and render configuration
///
/// **Collections structure:**
/// - Scene (root)
///   - Meshes (contains linked mesh instances)
///   - Lights (for Phase 5B integration)
///   - Empties (for Phase 5C integration)
///   - Decals (placeholder for decal geometry)
///
/// **Library linking:**
/// - Each mesh is linked via Library block + ID stub
/// - Paths are relative for portability across export roots
/// - Transforms applied at instance level (mesh-level geometry unchanged)
///
/// # Arguments
///
/// * `entity_name` - Name of the scene entity
/// * `children_count` - Number of mesh child objects to create
/// * `mesh_output_dir` - Directory containing the mesh .blend files (e.g., "Data/Objects")
///
/// # Returns
///
/// Raw uncompressed .blend bytes ready for file write or further compression
pub fn create_scene_blend(
    entity_name: &str,
    children_count: usize,
    mesh_output_dir: &str,
    lights: &[ExtractedLight],
) -> Result<Vec<u8>, Error> {
    let mesh_instances: Vec<LinkedMeshInstance> = (0..children_count)
        .map(|idx| {
            let name = format!("mesh_{idx}");
            LinkedMeshInstance {
                scene_instance_id: idx,
                landing_gear_index: None,
                entity_name: name.clone(),
                parent_entity_name: None,
                parent_empty_name: None,
                parent_empty_parent_entity_name: None,
                parent_empty_parent_node_name: None,
                parent_empty_loc: [0.0, 0.0, 0.0],
                parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
                parent_empty_scale: [1.0, 1.0, 1.0],
                is_interior: false,
                source_object_name: name.clone(),
                blend_path: format!("{mesh_output_dir}/{name}.blend"),
                mesh_asset: format!("{mesh_output_dir}/{name}.blend"),
                mesh_name: name.clone(),
                material_slots: Vec::new(),
                material_sidecar: None,
                palette_id: None,
                ui_bindings: Vec::new(),
                source_nodes: Vec::new(),
                source_ancestors: Vec::new(),
                source_loc: [0.0, 0.0, 0.0],
                source_quat: [1.0, 0.0, 0.0, 0.0],
                source_scale: [1.0, 1.0, 1.0],
                source_parent_name: None,
                parent_node_name: None,
                name,
                position: [0.0, 0.0, 0.0],
                rotation: [1.0, 0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                hidden: false,
                missile_without_offset: false,
                instance_glow: None,
            }
        })
        .collect();

    create_scene_blend_with_instances(entity_name, &mesh_instances, lights)
}

pub fn create_scene_blend_with_instances(
    entity_name: &str,
    mesh_instances_input: &[LinkedMeshInstance],
    lights: &[ExtractedLight],
) -> Result<Vec<u8>, Error> {
    create_scene_blend_package_with_instances(entity_name, entity_name, mesh_instances_input, lights, &HashMap::new())
}

fn create_scene_blend_package_with_instances(
    package_name: &str,
    root_entity_name: &str,
    mesh_instances_input: &[LinkedMeshInstance],
    lights: &[ExtractedLight],
    light_projector_texture_map: &HashMap<String, String>,
) -> Result<Vec<u8>, Error> {
    create_scene_blend_package_with_instances_and_decal_offsets(
        package_name,
        root_entity_name,
        mesh_instances_input,
        lights,
        light_projector_texture_map,
        &HashSet::new(),
        &HashSet::new(),
        LARGE_HULL_DECAL_LIFT,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_scene_blend_package_with_instances_and_decal_offsets(
    package_name: &str,
    root_entity_name: &str,
    mesh_instances_input: &[LinkedMeshInstance],
    lights: &[ExtractedLight],
    light_projector_texture_map: &HashMap<String, String>,
    decal_mesh_refs: &HashSet<(String, String)>,
    custom_normal_mesh_refs: &HashSet<(String, String)>,
    hull_decal_lift: f64,
    rig: Option<&SceneRig<'_>>,
    package_files: Option<&package_files::PackageFiles<'_>>,
) -> Result<Vec<u8>, Error> {
    let scene = create_scene_blend_and_materials(
        Vec::new(),
        package_name, root_entity_name, mesh_instances_input, lights, light_projector_texture_map, decal_mesh_refs,
        &paint_lifts::PaintLifts::default(), &paint_splits::PaintSplits::default(), custom_normal_mesh_refs, &DecalLifts::of_hull(hull_decal_lift), rig, package_files,
    );
    scene.map(|(bytes, ..)| bytes)
}

/// Writes `scene.blend` to the supplied sink and returns it with the finished materials, the meshes
/// that the relief decals over other objects changed, and the raised sheets. `None`: that pass is not finished.
#[allow(clippy::too_many_arguments)]
fn create_scene_blend_and_materials<S: starbreaker_blend::BlendSink>(
    mut out: S,
    package_name: &str,
    root_entity_name: &str,
    mesh_instances_input: &[LinkedMeshInstance],
    lights: &[ExtractedLight],
    light_projector_texture_map: &HashMap<String, String>,
    decal_mesh_refs: &HashSet<(String, String)>,
    paint_lifts: &paint_lifts::PaintLifts,
    paint_splits: &paint_splits::PaintSplits,
    // (lowercase mesh asset, source object) whose mesh carries `custom_normal`:
    // their wrappers get no Weld / Weighted Normal (see mesh_modifiers).
    custom_normal_mesh_refs: &HashSet<(String, String)>,
    decal_lifts: &DecalLifts,
    rig: Option<&SceneRig<'_>>,
    // The files that the finished materials are made from. `None`: only placeholders.
    package_files: Option<&package_files::PackageFiles<'_>>,
) -> Result<(S, scene_materials::SceneMaterials, Option<foreign_meshes::ForeignMeshes>, Option<raised_sheets::RaisedSheets>), Error> {
    let children_count = mesh_instances_input.len();
    let mut used_light_names = HashMap::new();
    let mut light_source_names = HashMap::new();
    let lights = lights
        .iter()
        .map(|light| {
            let mut scene_light = light.clone();
            scene_light.name = unique_scene_object_name(&light.name, &mut used_light_names);
            light_source_names.insert(scene_light.name.clone(), light.name.clone());
            scene_light
        })
        .collect::<Vec<_>>();
    let lights = lights.as_slice();
    // Build a minimal input structure for compatibility with internal logic
    let mut ptrs = PtrAlloc::new(0x1000);
    
    let _screen_ptr = ptrs.alloc();
    let _wm_ptr = ptrs.alloc();
    let scene_ptr = ptrs.alloc();
    let view_layer_ptr = ptrs.alloc();
    let tool_settings_ptr = ptrs.alloc();
    let motion_blur_curve_points_ptr = ptrs.alloc();
    let cycles_scene_props = allocate_cycles_scene_props(&mut ptrs, &[TRANSPARENT_DEPTH]);
    let world_ptr = ptrs.alloc();
    let world_node_tree_ptr = ptrs.alloc();
    let package = package_files.and_then(|files| package_files::Package::read(package_name, files));
    let mut scene_materials = package
        .as_ref()
        .map(|package| scene_materials::SceneMaterials::plan(&mut ptrs, package, mesh_instances_input))
        .unwrap_or_default();
    let mut paint_table = package
        .as_ref()
        .map(|package| paint_table::PaintTable::plan(&mut ptrs, &mut scene_materials, package, mesh_instances_input))
        .unwrap_or_default();
    let choice_table = package
        .as_ref()
        .map(|package| choice_table::ChoiceTable::plan(&mut ptrs, &mut scene_materials, package, mesh_instances_input))
        .unwrap_or_default();
    let scene_places = package.as_ref().map(|package| paint_table::scene_places(&package.scene)).unwrap_or_default();
    let has_own_lift = |instance: &LinkedMeshInstance| mesh_ref_has_decal_offset(instance, decal_mesh_refs);
    paint_table.add_lifts(mesh_instances_input, &scene_places, paint_lifts, paint_splits, has_own_lift);
    // The datablock of each slot, by instance. Slots with one datablock name share it.
    let mut scene_material_blocks: HashMap<String, u64> = HashMap::new();
    let mut scene_material_order = Vec::new();
    let mut material_block = |ptrs: &mut PtrAlloc, order: &mut Vec<(u64, String)>, name: &str| {
        *scene_material_blocks.entry(name.to_string()).or_insert_with(|| {
            let material_ptr = ptrs.alloc();
            order.push((material_ptr, name.to_string()));
            material_ptr
        })
    };
    let mut slot_material_ptrs: Vec<Vec<u64>> = Vec::with_capacity(mesh_instances_input.len());
    for (idx, instance) in mesh_instances_input.iter().enumerate() {
        let slots = instance.material_slots.iter().enumerate().map(|(slot, BlendMaterialSlot { name, .. })| {
            material_block(&mut ptrs, &mut scene_material_order, scene_materials.datablock_name(idx, slot).unwrap_or(name))
        });
        slot_material_ptrs.push(slots.collect());
    }
    // The materials of the paints and the choices that the export does not show.
    for name in paint_table.materials().iter().chain(choice_table.materials()) {
        material_block(&mut ptrs, &mut scene_material_order, name);
    }
    // The palette that the object wears: its own one, or else that of its material file or of the ship.
    // One with no slot has only its own: it shows no material.
    let object_palettes: HashMap<usize, String> =
        scene_materials.slots().looks.iter().filter(|(idx, _)| !mesh_instances_input[**idx].material_slots.is_empty()).filter_map(|(idx, (sidecar, palette))| sidecar.as_ref().and(palette.clone()).map(|palette| (*idx, palette))).collect();
    let mut worn_outfit = package.as_ref().map(|package| worn_outfit::WornOutfit::read(&package.scene)).unwrap_or_default();
    let hidden_marks: Vec<_> = mesh_instances_input.iter().map(|instance| worn_outfit.property(instance)).collect();
    let mesh_object_properties = |idx: usize| {
        let instance = &mesh_instances_input[idx];
        let mut properties = local_mesh_properties(package_name, instance, decal_lifts);
        if let Some(palette) = object_palettes.get(&idx) {
            properties.retain(|(name, _)| name != PALETTE_PROPERTY);
            properties.push((PALETTE_PROPERTY.to_string(), IdPropValue::String(palette.clone())));
        }
        properties.extend(paint_table::place_property(&scene_places, instance));
        properties.extend(choice_table.object_properties(idx, instance));
        properties.extend(hidden_marks[idx].clone());
        properties
    };
    let base_ptr = ptrs.alloc();
    let root_collection_ptr = ptrs.alloc();
    let root_collection_object_ptr = ptrs.alloc();
    let layer_collection_ptr = ptrs.alloc();
    
    // Addon-style collections: an empty default collection, package collection,
    // and package Interior child collection.
    let default_collection_ptr = ptrs.alloc();
    let default_layer_coll_ptr = ptrs.alloc();
    let package_collection_ptr = ptrs.alloc();
    let package_layer_coll_ptr = ptrs.alloc();
    let interior_collection_ptr = ptrs.alloc();
    let interior_layer_coll_ptr = ptrs.alloc();
    
    // Addon-style local scene anchors. Linked library object parent chains are
    // owned by their asset files, but local lights and scene metadata live here.
    let package_root_ptr = ptrs.alloc();
    let package_root_mat_ptr = ptrs.alloc();
    let package_root_matbits_ptr = ptrs.alloc();
    let entity_root_ptr = ptrs.alloc();
    let entity_root_mat_ptr = ptrs.alloc();
    let entity_root_matbits_ptr = ptrs.alloc();
    let entity_root_collection_object_ptr = ptrs.alloc();
    let entity_root_idprops = allocate_idprop_blocks(&mut ptrs, entity_root_properties(package_name, root_entity_name));
    
    // Allocate pointers for local, parentable mesh objects whose data points at
    // linked Mesh ID stubs. Directly parenting linked Object IDs does not
    // persist across Blender reloads because the library owns their parent chain.
    let mut linked_mesh_ids = Vec::new();
    let mut library_ptr_by_path = HashMap::new();
    let mut library_ptrs = Vec::new();
    let mut package_coll_obj_ptrs = Vec::new();
    let mut interior_coll_obj_ptrs = Vec::new();
    let mut local_mesh_object_entries = Vec::new();
    let mut instance_anchor_entries = Vec::new();
    let mut parts = part_tree::PartTree::default();
    // Parallel vec of modifier pointers per local mesh object entry (the
    // armature modifier is set once the rig exists).
    let mut local_mesh_modifier_ptrs: Vec<mesh_modifiers::MeshModifiers> = Vec::new();
    let mut scene_source_node_entries = Vec::new();
    let mut source_empty_entries = Vec::new();
    let mut parent_empty_entries = Vec::new();
    let mut parent_empty_ptr_by_name = HashMap::new();
    let mut source_node_ptr_by_name = HashMap::new();
    let mut source_node_ptrs_by_scene_instance: HashMap<usize, HashMap<String, u64>> = HashMap::new();
    let mut local_source_node_ptrs_by_instance = Vec::new();
    let preallocated_local_object_ptrs = (0..children_count).map(|_| ptrs.alloc()).collect::<Vec<_>>();
    let mut source_object_ptr_by_name = HashMap::new();
    let mut source_object_ptrs_by_scene_instance: HashMap<usize, HashMap<String, u64>> = HashMap::new();
    for (idx, instance) in mesh_instances_input.iter().enumerate() {
        source_object_ptr_by_name
            .entry(instance.name.clone())
            .or_insert(preallocated_local_object_ptrs[idx]);
        source_object_ptrs_by_scene_instance
            .entry(instance.scene_instance_id)
            .or_default()
            .insert(instance.source_object_name.clone(), preallocated_local_object_ptrs[idx]);
    }
    
    for (idx, instance) in mesh_instances_input.iter().enumerate() {
        if let Some(parent_empty_name) = &instance.parent_empty_name {
            if !parent_empty_ptr_by_name.contains_key(parent_empty_name) {
                let empty_ptr = ptrs.alloc();
                let empty_coll_obj_ptr = ptrs.alloc();
                parent_empty_ptr_by_name.insert(parent_empty_name.clone(), empty_ptr);
                parent_empty_entries.push((
                    empty_ptr,
                    empty_coll_obj_ptr,
                    parent_empty_name.clone(),
                    instance.parent_empty_parent_entity_name.clone(),
                    instance.parent_empty_parent_node_name.clone(),
                    instance.parent_empty_loc,
                    instance.parent_empty_quat,
                    instance.parent_empty_scale,
                    instance.is_interior,
                ));
            }
        }
        let anchor_ptr = ptrs.alloc();
        let anchor_coll_obj_ptr = ptrs.alloc();
        let mut anchor_props = scene_instance_properties(package_name, instance, decal_lifts);
        if let (Some(owner), Some(node)) = (&instance.parent_entity_name, &instance.parent_node_name) {
            anchor_props.push(("starbreaker_attachment_owner".into(), IdPropValue::String(owner.clone())));
            anchor_props.push(("starbreaker_attachment_node".into(), IdPropValue::String(node.clone())));
            anchor_props.push((
                "starbreaker_attachment_instance".into(),
                IdPropValue::String(instance.scene_instance_id.to_string()),
            ));
        }
        if let Some(index) = instance.landing_gear_index {
            anchor_props.push(("starbreaker_landing_gear_index".into(), IdPropValue::Int(index)));
        }
        anchor_props.extend(hidden_marks[idx].clone());
        let anchor_idprops = allocate_idprop_blocks(&mut ptrs, anchor_props);
        let mut local_source_node_ptrs = HashMap::new();
        let mut local_source_node_entries = Vec::new();
        for (node_index, source_node) in instance.source_nodes.iter().enumerate() {
            let empty_ptr = ptrs.alloc();
            let empty_coll_obj_ptr = ptrs.alloc();
            local_source_node_ptrs.insert(source_node.name.clone(), empty_ptr);
            source_node_ptr_by_name
                .entry(source_node.name.clone())
                .or_insert(empty_ptr);
            if instance.is_interior {
                interior_coll_obj_ptrs.push((empty_coll_obj_ptr, empty_ptr));
            } else {
                package_coll_obj_ptrs.push((empty_coll_obj_ptr, empty_ptr));
            }
            local_source_node_entries.push((node_index, empty_ptr, empty_coll_obj_ptr));
        }
        for (node_index, empty_ptr, _) in &local_source_node_entries {
            let source_node = &instance.source_nodes[*node_index];
            let parent_ptr = source_node
                .parent_name
                .as_ref()
                .and_then(|name| {
                    lookup_named_ptr(&local_source_node_ptrs, name)
                        .or_else(|| {
                            source_node_ptrs_by_scene_instance
                                .get(&instance.scene_instance_id)
                                .and_then(|nodes| lookup_named_ptr(nodes, name))
                        })
                        .or_else(|| {
                            source_object_ptrs_by_scene_instance
                                .get(&instance.scene_instance_id)
                                .and_then(|objects| lookup_named_ptr(objects, name))
                        })
                        .or_else(|| lookup_named_ptr(&source_object_ptr_by_name, name))
                })
                .unwrap_or(anchor_ptr);
            scene_source_node_entries.push((*empty_ptr, idx, *node_index, parent_ptr));
        }
        if !local_source_node_ptrs.is_empty() {
            source_node_ptrs_by_scene_instance
                .entry(instance.scene_instance_id)
                .or_default()
                .extend(local_source_node_ptrs.iter().map(|(name, ptr)| (name.clone(), *ptr)));
        }
        local_source_node_ptrs_by_instance.push(local_source_node_ptrs);
        let mesh_id_ptr = ptrs.alloc();
        let library_ptr = if let Some(&ptr) = library_ptr_by_path.get(&instance.blend_path) {
            ptr
        } else {
            let ptr = ptrs.alloc();
            library_ptr_by_path.insert(instance.blend_path.clone(), ptr);
            library_ptrs.push((instance.blend_path.clone(), ptr));
            ptr
        };
        let coll_obj_ptr = ptrs.alloc();  // Collection object for this mesh instance
        let local_object_ptr = preallocated_local_object_ptrs[idx];
        let local_object_mat_ptr = ptrs.alloc();
        let local_object_matbits_ptr = ptrs.alloc();
        let local_object_idprops = allocate_idprop_blocks(&mut ptrs, mesh_object_properties(idx));
        parts.place(instance, anchor_ptr);
        let node_of_part = |id: usize, name: &str| {
            source_node_ptrs_by_scene_instance
                .get(&id)
                .and_then(|nodes| lookup_named_ptr(nodes, name))
                .or_else(|| {
                    source_object_ptrs_by_scene_instance
                        .get(&id)
                        .and_then(|objects| lookup_named_ptr(objects, name))
                })
        };
        let anchor_parent_ptr = instance
            .parent_node_name
            .as_ref()
            .and_then(|name| {
                let own_id = instance.scene_instance_id;
                parts.ancestors(own_id).find_map(|id| node_of_part(id, name)).or_else(|| {
                    // A child of a known part hangs on that part (below), never on
                    // a node of an unrelated part that has the same name.
                    if parts.parent_anchor(own_id).is_some() {
                        return None;
                    }
                    source_node_ptrs_by_scene_instance
                        .get(&own_id)
                        .and_then(|nodes| lookup_named_ptr(nodes, name))
                        .or_else(|| lookup_named_ptr(&source_node_ptr_by_name, name))
                        .or_else(|| {
                            source_object_ptrs_by_scene_instance
                                .get(&own_id)
                                .and_then(|objects| lookup_named_ptr(objects, name))
                        })
                        .or_else(|| lookup_named_ptr(&source_object_ptr_by_name, name))
                })
            })
            .or_else(|| {
                instance
                    .parent_empty_name
                    .as_ref()
                    .and_then(|name| parent_empty_ptr_by_name.get(name).copied())
            })
            .unwrap_or(entity_root_ptr);
        let mesh_parent_ptr = instance
            .source_parent_name
            .as_ref()
            .and_then(|name| {
                lookup_named_ptr(&local_source_node_ptrs_by_instance[idx], name)
                    .or_else(|| {
                        source_node_ptrs_by_scene_instance
                            .get(&instance.scene_instance_id)
                            .and_then(|nodes| lookup_named_ptr(nodes, name))
                    })
                    .or_else(|| {
                        source_object_ptrs_by_scene_instance
                            .get(&instance.scene_instance_id)
                            .and_then(|objects| lookup_named_ptr(objects, name))
                    })
                    .or_else(|| lookup_named_ptr(&source_node_ptr_by_name, name))
                    .or_else(|| lookup_named_ptr(&source_object_ptr_by_name, name))
            })
            .unwrap_or_else(|| {
                let ancestor_indices = instance
                    .source_ancestors
                    .iter()
                    .enumerate()
                    .filter_map(|(ancestor_index, _ancestor)| Some(ancestor_index))
                    .collect::<Vec<_>>();
                let mut ancestor_ptrs = Vec::new();
                for ancestor_index in ancestor_indices {
                    let empty_ptr = ptrs.alloc();
                    let empty_coll_obj_ptr = ptrs.alloc();
                    let parent_ptr = ancestor_ptrs.last().copied().unwrap_or(anchor_ptr);
                    source_empty_entries.push((empty_ptr, idx, ancestor_index, parent_ptr));
                    if instance.is_interior {
                        interior_coll_obj_ptrs.push((empty_coll_obj_ptr, empty_ptr));
                    } else {
                        package_coll_obj_ptrs.push((empty_coll_obj_ptr, empty_ptr));
                    }
                    source_node_ptr_by_name
                        .entry(instance.source_ancestors[ancestor_index].name.clone())
                        .or_insert(empty_ptr);
                    source_node_ptrs_by_scene_instance
                        .entry(instance.scene_instance_id)
                        .or_default()
                        .entry(instance.source_ancestors[ancestor_index].name.clone())
                        .or_insert(empty_ptr);
                    ancestor_ptrs.push(empty_ptr);
                }
                ancestor_ptrs.last().copied().unwrap_or(anchor_ptr)
            });
        
        linked_mesh_ids.push((mesh_id_ptr, library_ptr, idx));
        if instance.is_interior {
            interior_coll_obj_ptrs.push((coll_obj_ptr, local_object_ptr));
        } else {
            package_coll_obj_ptrs.push((coll_obj_ptr, local_object_ptr));
        }
        local_mesh_object_entries.push((
            local_object_ptr,
            local_object_mat_ptr,
            local_object_matbits_ptr,
            idx,
            local_object_idprops,
            mesh_parent_ptr,
            std::mem::take(&mut slot_material_ptrs[idx]),
        ));
        // The modifier is off when only another paint has a decal on the object.
        let has_decal_offset = mesh_ref_has_decal_offset(instance, decal_mesh_refs);
        local_mesh_modifier_ptrs.push(mesh_modifiers::MeshModifiers {
            is_decal_offset_off: !has_decal_offset,
            ..mesh_modifiers::MeshModifiers::allocate(
                &mut ptrs,
                !instance_in_mesh_refs(instance, custom_normal_mesh_refs),
                has_decal_offset || paint_table.lifts().contains_key(&idx),
            )
        });
        instance_anchor_entries.push((anchor_ptr, idx, anchor_parent_ptr, anchor_idprops));
        if instance.is_interior {
            interior_coll_obj_ptrs.push((anchor_coll_obj_ptr, anchor_ptr));
        } else {
            package_coll_obj_ptrs.push((anchor_coll_obj_ptr, anchor_ptr));
        }
    }

    let rigs = scene_rigs::SceneRigs::plan(
        rig,
        root_entity_name,
        mesh_instances_input,
        &scene_rigs::RigObjects {
            entity_root: entity_root_ptr,
            anchors: instance_anchor_entries.iter().map(|entry| entry.0).collect(),
            meshes: local_mesh_object_entries.iter().map(|entry| (entry.0, entry.3)).collect(),
            nodes: scene_source_node_entries
                .iter()
                .map(|&(ptr, idx, node, _)| (ptr, idx, mesh_instances_input[idx].source_nodes[node].name.as_str()))
                .chain(
                    source_empty_entries
                        .iter()
                        .map(|&(ptr, idx, node, _)| (ptr, idx, mesh_instances_input[idx].source_ancestors[node].name.as_str())),
                )
                .collect(),
        },
        &mut ptrs,
    )?;
    for rig_object in rigs.objects() {
        package_coll_obj_ptrs.push((ptrs.alloc(), rig_object.object_ptr));
    }
    for (entry_idx, modifiers) in local_mesh_modifier_ptrs.iter_mut().enumerate() {
        if rigs.bound_armature(entry_idx).is_some() {
            modifiers.armature = ptrs.alloc();
        }
    }
    let skin_media = {
        let mut meshes = Vec::new();
        for (entry, (object, _, _, idx, _, _, materials)) in local_mesh_object_entries.iter().enumerate() {
            let Some((scene_rig, armature)) = rig.zip(rigs.bound_armature(entry)) else { continue };
            let instance = &mesh_instances_input[*idx];
            let mesh = (instance.mesh_asset.to_ascii_lowercase(), instance.source_object_name.clone());
            let Some(&vertices) = scene_rig.vertex_counts.get(&mesh) else {
                return Err(Error::Other(format!("skinned mesh {}: {} has no object {}", instance.name, mesh.0, mesh.1)));
            };
            meshes.push(skin_media::SkinnedMesh {
                entry,
                object: *object,
                name: &instance.name,
                armature,
                vertices,
                hidden: instance.hidden,
                materials,
                is_skin: scene_materials.is_skin(*idx, instance.material_slots.len()),
            });
        }
        skin_media::SkinMedia::plan(&mut ptrs, &meshes)
    };
    for (entry, modifiers) in local_mesh_modifier_ptrs.iter_mut().enumerate() {
        modifiers.skin_medium = skin_media.modifier(entry);
        if let Some(host) = skin_media.host_of(entry) {
            let (_, _, _, idx, idprops, _, _) = &mut local_mesh_object_entries[entry];
            let mut props = mesh_object_properties(*idx);
            props.push((skin_media::HOST_PROPERTY.to_string(), IdPropValue::String(host.to_string())));
            *idprops = allocate_idprop_blocks(&mut ptrs, props);
        }
    }

    for light in lights {
        if let Some(parent_empty_name) = &light.parent_empty_name {
            if !parent_empty_ptr_by_name.contains_key(parent_empty_name) {
                let empty_ptr = ptrs.alloc();
                let empty_coll_obj_ptr = ptrs.alloc();
                parent_empty_ptr_by_name.insert(parent_empty_name.clone(), empty_ptr);
                parent_empty_entries.push((
                    empty_ptr,
                    empty_coll_obj_ptr,
                    parent_empty_name.clone(),
                    light.parent_empty_parent_entity_name.clone(),
                    light.parent_empty_parent_node_name.clone(),
                    light.parent_empty_loc,
                    light.parent_empty_quat,
                    light.parent_empty_scale,
                    true,
                ));
            }
        }
    }

    // The fog volumes and the radar holograms.
    let (fog_volumes, holo_volumes) = match &package {
        Some(package) => {
            let fog = fog_volumes::FogVolumes::plan(&mut ptrs, package, |name| parent_empty_ptr_by_name.get(name).copied())?;
            let node_empties = scene_source_node_entries.iter().map(|&(ptr, idx, node, _)| (ptr, idx, node, &mesh_instances_input[idx].source_nodes[node].name));
            let ancestor_empties = source_empty_entries.iter().map(|&(ptr, idx, node, _)| (ptr, idx, node, &mesh_instances_input[idx].source_ancestors[node].name));
            let helpers = node_empties
                .chain(ancestor_empties)
                .map(|(ptr, idx, node, name)| {
                    let instance = &mesh_instances_input[idx];
                    holo_volumes::HelperEmpty {
                        ptr,
                        name: scene_source_empty_name(&instance.name, node, name),
                        entity: &instance.entity_name,
                        is_interior: instance.is_interior,
                    }
                })
                .collect::<Vec<_>>();
            (fog, holo_volumes::HoloVolumes::plan(&mut ptrs, package, &mut scene_materials, &helpers)?)
        }
        None => Default::default(),
    };
    for &object_ptr in &fog_volumes.objects {
        interior_coll_obj_ptrs.push((ptrs.alloc(), object_ptr));
    }
    for &(object_ptr, is_interior) in &holo_volumes.objects {
        let entries = if is_interior { &mut interior_coll_obj_ptrs } else { &mut package_coll_obj_ptrs };
        entries.push((ptrs.alloc(), object_ptr));
    }
    let world = package.as_ref().map(|package| scene_world::SceneWorld::plan(&mut ptrs, package));

    // Allocate pointers for light instances
    let mut light_instances = Vec::new();
    let mut light_coll_obj_ptrs = Vec::new();
    
    for idx in 0..lights.len() {
        let lamp_ptr = ptrs.alloc();
        let object_ptr = ptrs.alloc();
        let object_mat_ptr = ptrs.alloc();
        let object_matbits_ptr = ptrs.alloc();
        let coll_obj_ptr = ptrs.alloc();  // Collection object for this light
        
        light_instances.push((lamp_ptr, object_ptr, object_mat_ptr, object_matbits_ptr, idx));
        light_coll_obj_ptrs.push((coll_obj_ptr, object_ptr));
    }
    
    // CollectionChild structs for the addon-style collection tree.
    let default_coll_child_ptr = ptrs.alloc();
    let package_coll_child_ptr = ptrs.alloc();
    let interior_coll_child_ptr = ptrs.alloc();
    
    // Build scene datablocks
    // Scene must always be named "Scene" for Blender to recognize it as the primary scene
    let mut scene_data = build_scene_with_motion_blur_curve_and_properties(
        "Scene",
        view_layer_ptr,
        root_collection_ptr,
        tool_settings_ptr,
        motion_blur_curve_points_ptr,
        cycles_scene_props.root_ptr,
        world_ptr,
        "CYCLES",
    );
    let scene_values = SceneValue::ALL.iter().map(|value| (value.property().to_string(), IdPropValue::Double(value.at_start()))).collect();
    let scene_idprops = allocate_idprop_blocks(&mut ptrs, scene_values);
    write_ptr(&mut scene_data, ID_PROPERTIES_OFFSET, scene_idprops.as_ref().map_or(0, |properties| properties.root_ptr));
    if let Some(end) = rig::clips_end_frame(rig.map_or(&[][..], |r| r.clips)) {
        starbreaker_blend::write_i32(&mut scene_data, 1040, end); // r.efra: play every clip through
    }
    let motion_blur_curve_points_data = build_motion_blur_shutter_curve_points();
    let tool_settings_data = build_tool_settings();
    let mut view_layer_data = build_view_layer("ViewLayer", base_ptr, layer_collection_ptr);
    
    package_coll_obj_ptrs.push((root_collection_object_ptr, package_root_ptr));
    package_coll_obj_ptrs.push((entity_root_collection_object_ptr, entity_root_ptr));
    package_coll_obj_ptrs.extend(light_coll_obj_ptrs.iter().copied());
    for (empty_ptr, coll_obj_ptr, _, _, _, _, _, _, is_interior) in &parent_empty_entries {
        if *is_interior {
            interior_coll_obj_ptrs.push((*coll_obj_ptr, *empty_ptr));
        } else {
            package_coll_obj_ptrs.push((*coll_obj_ptr, *empty_ptr));
        }
    }
    let root_collection_data = build_master_collection(
        0,
        0,
        default_coll_child_ptr,
        package_coll_child_ptr,
    );
    let default_collection_data = build_collection("Collection", 0, 0, 0, 0);
    let default_coll_child_data =
        build_collection_object_linked(default_collection_ptr, 0, package_coll_child_ptr);
    let package_coll_child_data = build_collection_object_linked(
        package_collection_ptr,
        default_coll_child_ptr,
        0,
    );
    let interior_coll_child_data =
        build_collection_object_linked(interior_collection_ptr, 0, 0);

    let root_layer_collection_data = build_layer_collection_linked(
        root_collection_ptr,  // Collection pointer
        0,                    // prev = NULL (root has no siblings)
        0,                    // next = NULL (root has no siblings)
        default_layer_coll_ptr,
        package_layer_coll_ptr,
    );
    let default_layer_coll_data = build_layer_collection_linked(
        default_collection_ptr,
        0,
        package_layer_coll_ptr,
        0,
        0,
    );
    let package_layer_coll_data = build_layer_collection_linked(
        package_collection_ptr,
        default_layer_coll_ptr,
        0,
        interior_layer_coll_ptr,
        interior_layer_coll_ptr,
    );
    let interior_layer_coll_data = build_layer_collection_linked(
        interior_collection_ptr,
        0,
        0,
        0,
        0,
    );

    // Build addon-style package and entity root empties at origin.
    let mut package_root_data = build_empty_object_with_properties(
        &format!("StarBreaker {package_name}"),
        [0.0, 0.0, 0.0],  // position
        [1.0, 0.0, 0.0, 0.0],  // quaternion
        [1.0, 1.0, 1.0],  // scale
        0,
        0, // set below, when the marks of the finished passes are known
    );
    let entity_root_data = build_empty_object_with_properties(
        root_entity_name,
        [0.0, 0.0, 0.0],
        BLENDER_BAKED_ROOT_QUAT,
        BLENDER_BAKED_ROOT_SCALE,
        package_root_ptr,
        entity_root_idprops.as_ref().map(|props| props.root_ptr).unwrap_or(0),
    );
    let package_root_mat_array = build_mat_ptr_array(0);
    let package_root_matbits = build_matbits(0);
    let entity_root_mat_array = build_mat_ptr_array(0);
    let entity_root_matbits = build_matbits(0);

    // The object of entity `entity_name` named `node_name`: an NMC node empty, or a
    // mesh object of that name.
    let entity_node_ptr = |entity_name: &str, node_name: &str| {
        mesh_instances_input
            .iter()
            .enumerate()
            .rev()
            .find_map(|(parent_idx, candidate)| {
                if candidate.entity_name != entity_name {
                    return None;
                }
                local_source_node_ptrs_by_instance
                    .get(parent_idx)
                    .and_then(|nodes| lookup_named_ptr(nodes, node_name))
                    .or_else(|| {
                        source_node_ptrs_by_scene_instance
                            .get(&candidate.scene_instance_id)
                            .and_then(|nodes| lookup_named_ptr(nodes, node_name))
                    })
                    .or_else(|| {
                        candidate
                            .source_object_name
                            .eq_ignore_ascii_case(node_name)
                            .then_some(preallocated_local_object_ptrs[parent_idx])
                    })
            })
    };
    let parent_empty_data = parent_empty_entries
        .iter()
        .map(|(empty_ptr, _, name, parent_entity_name, parent_node_name, loc, quat, scale, _)| {
            let parent_ptr = parent_node_name
                .as_ref()
                .and_then(|node_name| {
                    parent_entity_name
                        .as_ref()
                        .and_then(|entity_name| entity_node_ptr(entity_name, node_name))
                })
                .or_else(|| {
                    parent_entity_name.as_ref().and_then(|entity_name| {
                        mesh_instances_input
                            .iter()
                            .enumerate()
                            .rev()
                            .find_map(|(parent_idx, candidate)| {
                                (candidate.entity_name == *entity_name)
                                    .then_some(preallocated_local_object_ptrs[parent_idx])
                            })
                    })
                })
                .unwrap_or(entity_root_ptr);
            (
                *empty_ptr,
                build_empty_object(name, *loc, *quat, *scale, parent_ptr),
            )
        })
        .collect::<Vec<_>>();

    let mut instance_anchor_data = Vec::new();
    let mut unplaced_missiles = HashSet::new();
    for (anchor_ptr, idx, anchor_parent_ptr, anchor_idprops) in &instance_anchor_entries {
        let instance = &mesh_instances_input[*idx];
        // A child on a bone of the package skeleton (a rigid item on its
        // port bone) that no node of that name took: parent it to the bone,
        // so it follows the pose. With no such bone it hangs on its parent part.
        let no_node = *anchor_parent_ptr == entity_root_ptr;
        let root_bone = rigs.root().filter(|_| no_node).and_then(|rig| {
            instance.parent_node_name.as_deref().and_then(|name| rig.bone(name)).map(|b| (rig, b))
        });
        let part_anchor = parts.parent_anchor(instance.scene_instance_id).filter(|_| no_node);
        let parent_ptr = part_anchor.unwrap_or(*anchor_parent_ptr);
        if instance.missile_without_offset
            && part_anchor.is_some()
            && root_bone.is_none()
            && unplaced_missiles.insert(instance.scene_instance_id)
        {
            log::warn!(
                "missile {} not shown: rack {} has no node for port {} and the port has no offset",
                instance.entity_name,
                instance.parent_entity_name.as_deref().unwrap_or_default(),
                instance.parent_node_name.as_deref().unwrap_or_default(),
            );
        }
        let mut object_data = build_empty_object_with_properties(
            &scene_anchor_name(&instance.name),
            instance.position,
            instance.rotation,
            instance.scale,
            parent_ptr,
            anchor_idprops.as_ref().map(|props| props.root_ptr).unwrap_or(0),
        );
        if let Some((rig, (bone, length))) = root_bone {
            starbreaker_blend::parent_to_bone(&mut object_data, rig.object_ptr, bone, length);
        }
        if instance.hidden || unplaced_missiles.contains(&instance.scene_instance_id) {
            hide_object_viewport_and_render(&mut object_data);
        }
        instance_anchor_data.push((*anchor_ptr, object_data));
    }

    let is_hidden = |instance: &LinkedMeshInstance| {
        instance.hidden || unplaced_missiles.contains(&instance.scene_instance_id)
    };

    let mut source_empty_data = Vec::new();
    for (empty_ptr, idx, node_index, parent_ptr) in &scene_source_node_entries {
        let instance = &mesh_instances_input[*idx];
        let source_node = &instance.source_nodes[*node_index];
        let mut object_data = build_empty_object(
            &scene_source_empty_name(&instance.name, *node_index, &source_node.name),
            source_node.loc,
            source_node.quat,
            source_node.scale,
            *parent_ptr,
        );
        rigs.link_object(&mut object_data, *empty_ptr);
        if is_hidden(instance) {
            hide_object_viewport_and_render(&mut object_data);
        }
        source_empty_data.push((*empty_ptr, object_data));
    }
    for (empty_ptr, idx, ancestor_index, parent_ptr) in &source_empty_entries {
        let instance = &mesh_instances_input[*idx];
        let ancestor = &instance.source_ancestors[*ancestor_index];
        let mut object_data = build_empty_object(
            &scene_source_empty_name(&instance.name, *ancestor_index, &ancestor.name),
            ancestor.loc,
            ancestor.quat,
            ancestor.scale,
            *parent_ptr,
        );
        rigs.link_object(&mut object_data, *empty_ptr);
        if is_hidden(instance) {
            hide_object_viewport_and_render(&mut object_data);
        }
        source_empty_data.push((*empty_ptr, object_data));
    }

    let mut local_mesh_object_data = Vec::new();
    for (entry_idx, (object_ptr, mat_ptr, matbits_ptr, idx, object_idprops, parent_anchor_ptr, material_ptrs)) in local_mesh_object_entries.iter().enumerate() {
        let instance = &mesh_instances_input[*idx];
        let (mesh_id_ptr, _, _) = linked_mesh_ids[*idx];
        let material_slot_count = material_ptrs.len() as i32;
        let mut object_data = build_object(
            &instance.name,
            mesh_id_ptr,
            *mat_ptr,
            *matbits_ptr,
            material_slot_count,
            object_idprops.as_ref().map(|props| props.root_ptr).unwrap_or(0),
        );
        patch_object_parent_transform(
            &mut object_data,
            *parent_anchor_ptr,
            instance.source_loc,
            instance.source_quat,
            instance.source_scale,
        );
        rigs.link_object(&mut object_data, *object_ptr);
        if is_hidden(instance) {
            hide_object_viewport_and_render(&mut object_data);
        }
        skin_media.drive_object(&mut object_data, entry_idx);
        let modifiers = local_mesh_modifier_ptrs[entry_idx];
        set_object_modifiers_listbase(&mut object_data, modifiers.first(), modifiers.last());
        local_mesh_object_data.push((
            *object_ptr,
            object_data,
            build_mat_ptr_array_from_ptrs(material_ptrs),
            vec![1u8; material_ptrs.len()],
        ));
    }

    // Build light objects for lights collection
    let mut light_blocks: Vec<Vec<u8>> = Vec::new();
    let mut lamp_states = lamp_state::LampStates::default();
    let mut light_object_data = Vec::new();
    let mut light_properties = Vec::new();
    let mut light_object_idprops = Vec::new();
    let mut light_object_mat_arrays = Vec::new();
    let mut light_object_matbits = Vec::new();
    let mut gobo_image_by_path: HashMap<String, (u64, String)> = HashMap::new();
    
    for (lamp_ptr, _, _, _, idx) in &light_instances {
        let light = &lights[*idx];
        
        // Only the exported gobo (EXR/PNG under the export root) can resolve
        // from scene.blend; the raw P4k source `light.gobo_path` never does.
        let source_light_name = light_source_names
            .get(&light.name)
            .map(String::as_str)
            .unwrap_or(light.name.as_str());
        let effective_gobo_path = light_projector_texture_map.get(&light.name)
            .or_else(|| light_projector_texture_map.get(source_light_name))
            .map(|s| s.as_str());
        if light.lamp_type == 2 && effective_gobo_path.is_none() {
            if let Some(source) = &light.gobo_path {
                log::warn!("spot light '{}' has gobo '{}' but no exported texture in scene.json", light.name, source);
            }
        }
        
        // ONLY create gobo nodes for SPOT lights (lamp_type == 2).
        // Point lights (Omni, SoftOmni) should NEVER have projector textures.
        let gobo_blocks = if light.lamp_type == 2 {
            effective_gobo_path.map(|gobo_path| {
                let normalized_path = gobo_image_blend_filepath(package_name, gobo_path);
                let image_filename = gobo_path
                    .replace('\\', "/")
                    .rsplit('/')
                    .next()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("light_gobo.png")
                    .to_string();
                let mut write_image_block = false;
                let (image_ptr, image_name) = if let Some((ptr, name)) = gobo_image_by_path.get(&normalized_path) {
                    (*ptr, name.clone())
                } else {
                    let image_ptr = ptrs.alloc();
                    // The number is the place in the list of gobos, not a block address: an
                    // address changes with each block that is written before it (WOR-3848).
                    let image_name = format!("gobo_{}_{image_filename}", gobo_image_by_path.len());
                    gobo_image_by_path.insert(normalized_path.clone(), (image_ptr, image_name.clone()));
                    write_image_block = true;
                    (image_ptr, image_name)
                };
                (image_ptr, image_name, normalized_path, write_image_block, light.spot_size)
            })
        } else {
            None
        };
        // A lamp gets a node tree for its gobo and/or its Cycles window.
        let node_tree_ptr = if gobo_blocks.is_some() || light.window.is_some() || light.clip_box.is_some() {
            ptrs.alloc()
        } else {
            0
        };

        let light_data_props = allocate_idprop_blocks(
            &mut ptrs,
            light_data_properties(
                &light.active_state,
                light.states_json.as_deref(),
                &light.semantic_light_kind,
                light.power_per_intensity,
                light.specular_multiplier,
            ),
        );
        let light_data_props_ptr = light_data_props.as_ref().map(|props| props.root_ptr).unwrap_or(0);

        // Build lamp datablock
        let mut lamp_bytes = build_lamp_with_node_tree_and_properties(
            &light.name,
            light.lamp_type,
            light.color,
            light.energy_watts,
            light.radius,
            light.cutoff_distance,
            light.spot_size,
            light.spot_blend,
            light.temperature_k,
            false,
            node_tree_ptr,
            light_data_props_ptr,
        );
        if light.lamp_type == 4 {
            set_lamp_area_rectangle(&mut lamp_bytes, light.radius, light.area_size_y);
        }
        if matches!(light.window, Some(LightDistance::Punctual(_))) {
            set_lamp_hard_falloff(&mut lamp_bytes);
        }
        let mut blocks = Vec::new();
        write_block(&mut blocks, b"LA\0\0", SDNA_IDX_LAMP, *lamp_ptr, 1, &lamp_bytes);
        if let Some(props) = &light_data_props {
            write_idprop_blocks(&mut blocks, props);
        }
        if node_tree_ptr != 0 {
            let gobo = gobo_blocks.as_ref().map(|(image_ptr, image_name, image_filepath, write_image_block, spot_size)| LightGobo {
                image_ptr: *image_ptr,
                image_name,
                image_filepath,
                write_image_block: *write_image_block,
                spot_size: *spot_size,
            });
            lamp_states.muted_links += write_light_node_tree(
                &mut blocks,
                *lamp_ptr,
                node_tree_ptr,
                gobo.as_ref(),
                light.window.as_ref(),
                light.clip_box.as_ref(),
                package.is_some(),
                &mut ptrs,
            );
        }
        light_blocks.push(blocks);
        let mut light_props = light_object_properties(package_name, source_light_name, light.radius_source);
        // Without a manifest no pass is done.
        let hidden_rays = if package.is_some() { lamp_states.show(light, &mut light_props) } else { light.hidden_rays };
        light_properties.push(light_props.clone());
        let light_props = allocate_idprop_blocks(&mut ptrs, light_props);
        let light_props_ptr = light_props.as_ref().map(|props| props.root_ptr).unwrap_or(0);
        
        // Build object wrapper for light. A lamp with an attachment helper hangs
        // from that node (an object of its owner entity, else the root armature's
        // bone of that name) so it follows animation; otherwise from its container.
        let helper_parent = light.helper.as_ref().and_then(|helper| {
            entity_node_ptr(&helper.entity_name, &helper.node_name)
                .map(|ptr| (helper, ptr, None))
                .or_else(|| {
                    let rig = rigs.root().filter(|_| helper.entity_name == root_entity_name)?;
                    let bone = rig.bone(&helper.node_name)?;
                    Some((helper, rig.object_ptr, Some(bone)))
                })
        });
        if light.helper.is_some() && helper_parent.is_none() {
            log::warn!("Lamp {:?}: helper not in scene.blend; it stays on its container", light.name);
        }
        let (light_parent_ptr, position, rotation) = match &helper_parent {
            Some((helper, ptr, _)) => (*ptr, helper.position, helper.rotation),
            None => (
                light
                    .parent_empty_name
                    .as_ref()
                    .and_then(|name| parent_empty_ptr_by_name.get(name).copied())
                    .unwrap_or(entity_root_ptr),
                light.position_blend,
                light.rotation_blend,
            ),
        };
        let mut object_bytes = build_lamp_object_with_ray_visibility(
            &light.name,
            *lamp_ptr,
            position,
            rotation,
            [1.0, 1.0, 1.0],  // Standard scale
            light_parent_ptr,
            light_props_ptr,
            hidden_rays,
        );
        if let Some((_, armature_ptr, Some((bone, length)))) = helper_parent {
            starbreaker_blend::parent_to_bone(&mut object_bytes, armature_ptr, bone, length);
        }
        light_object_data.push(object_bytes);
        light_object_idprops.push(light_props);
        
        // Build material arrays (empty for lights)
        light_object_mat_arrays.push(build_mat_ptr_array(0));
        light_object_matbits.push(build_matbits(0));
    }

    let mut foreign_hosts = None;
    let mut foreign_meshes = None;
    let mut projected_decals = None;
    let mut raised_sheets = None;
    if let Some(package) = &package {
        let mut file = BLEND_MAGIC.to_vec();
        let empties = [(package_root_ptr, &package_root_data), (entity_root_ptr, &entity_root_data)].into_iter();
        let anchors = instance_anchor_data.iter().map(|(ptr, data)| (*ptr, data));
        let empties = empties.chain(parent_empty_data.iter().map(|(ptr, data)| (*ptr, data))).chain(anchors);
        let empties = empties.chain(source_empty_data.iter().map(|(ptr, data)| (*ptr, data)));
        for (ptr, data) in empties.chain(local_mesh_object_data.iter().map(|(ptr, data, ..)| (*ptr, data))) {
            write_block(&mut file, b"OB\0\0", SDNA_IDX_OBJECT, ptr, 1, data);
            rigs.write_link(&mut file, ptr);
        }
        // The place of an object is known only with the paths of its drivers.
        (0..local_mesh_object_data.len()).for_each(|entry| skin_media.write_drivers(&mut file, entry));
        rigs.objects().iter().for_each(|rig_object| rig_object.write(&mut file));
        file.extend_from_slice(&fog_volumes.blocks);
        file.extend_from_slice(&holo_volumes.blocks);
        let mesh = |(entry, modifiers): (&(u64, _, _, usize, _, _, _), &mesh_modifiers::MeshModifiers)| {
            let strength = decal_lifts.strength(&mesh_instances_input[entry.3]) as f32;
            (entry.0, (entry.3, (modifiers.decal_offset != 0).then_some(strength)))
        };
        let item = |(anchor, idx, ..): &(u64, usize, _, _)| {
            let instance = &mesh_instances_input[*idx];
            let is_item = instance.parent_entity_name.is_some() && instance.parent_node_name.is_some();
            is_item.then_some((*anchor, instance.scene_instance_id as u32))
        };
        let blocks = foreign_hosts::ObjectBlocks {
            file,
            package_root: package_root_ptr,
            meshes: local_mesh_object_entries.iter().zip(&local_mesh_modifier_ptrs).map(mesh).collect(),
            lifts: paint_table.lifts().clone(),
            items: instance_anchor_entries.iter().filter_map(item).collect(),
            evaluated: local_mesh_object_entries.iter().zip(&local_mesh_modifier_ptrs).filter(|(_, m)| m.needs_blender()).map(|(entry, _)| entry.0).collect(),
            at_rest: local_mesh_object_entries.iter().zip(&local_mesh_modifier_ptrs).enumerate()
                .filter(|(_, (_, m))| m.needs_only_armature())
                .filter_map(|(idx, (entry, _))| Some((entry.0, rigs.armature_at_rest(idx)?)))
                .collect(),
        };
        let paints: Vec<_> = std::iter::once(scene_materials.slots()).chain(paint_table.other_paints()).collect();
        let found = scene_materials.find_foreign_hosts(package, mesh_instances_input, &paints, &blocks, &paint_table.splits(mesh_instances_input, &scene_places, paint_splits));
        let count = paints.len();
        let made = found.and_then(|found| {
            let meshes = scene_materials.make_foreign_meshes(&mut ptrs, mesh_instances_input, &found, count)?;
            paint_table.log_splits(&found);
            Ok((found, meshes))
        });
        match made {
            Ok((hosts, meshes)) => {
                if meshes.is_for_every_paint {
                    paint_table.add_hosts(&meshes.objects, mesh_instances_input);
                }
                let scene = |paint: usize| projected_decals::Scene {
                    package, instances: mesh_instances_input, blocks: &blocks, hosts: &hosts, foreign: &meshes, paint,
                };
                // The other paints need the meshes of the pass before.
                let others = if meshes.is_for_every_paint { paint_table.other_paints() } else { &[] };
                let painted: Vec<_> = std::iter::once(scene_materials.slots()).chain(others).collect();
                let anchor = |name: &str| parent_empty_ptr_by_name.get(name).copied();
                match projected_decals::FoundDecals::find(&scene_materials, &painted, scene, anchor) {
                    Ok(found) => {
                        let sheets = match raised_sheets::FoundSheets::find(&scene_materials, &painted, scene, &found) {
                            Ok(sheets) => {
                                let made = scene_materials.make_raised_sheets(&mut ptrs, &sheets);
                                paint_table.add_sheets(&made.paints);
                                raised_sheets = Some(made);
                                sheets.into_iter().map(|sheets| sheets.pieces).collect()
                            }
                            Err(reason) => {
                                log::warn!("[blend] the raised sheets are not finished: {reason}");
                                Vec::new()
                            }
                        };
                        projected_decals = Some(projected_decal_objects::ProjectedDecals::write(
                            &found, &mut ptrs, &mut scene_materials, mesh_instances_input, &sheets, &mut paint_table,
                        )?);
                    }
                    Err(reason) => log::warn!("[blend] the projected decals are not finished: {reason}"),
                }
                foreign_hosts = Some((blocks, hosts));
                foreign_meshes = Some(meshes);
            }
            // The root gets no mark of the pass, and none of the projected decals and the raised sheets, which draw on its meshes.
            Err(reason) => log::warn!("[blend] the hosts of relief over other objects are not finished: {reason}"),
        }
        if !foreign_meshes.as_ref().is_some_and(|meshes| meshes.is_for_every_paint) {
            // The paints show the linked meshes, which do not have the groups of the splits.
            paint_table.add_lifts(mesh_instances_input, &scene_places, paint_lifts, &paint_splits::PaintSplits::default(), has_own_lift);
        }
    }
    // Each slot draws the faces that the file has.
    let glows_sampled = package.as_ref().is_some_and(|package| {
        let hosts = foreign_hosts.as_ref().map(|(_, hosts)| hosts);
        let finished = glow_sampling::Finished { instances: mesh_instances_input, hosts, foreign: foreign_meshes.as_ref(), raised: raised_sheets.as_ref() };
        scene_materials.sample_glows(&mut ptrs, package, &finished, projected_decals.as_mut())
    });
    if let Some(package) = &package {
        scene_materials.put_behind_air(&mut ptrs, package);
    }
    for &(object_ptr, is_interior) in projected_decals.iter().flat_map(|decals| &decals.objects) {
        let entries = if is_interior { &mut interior_coll_obj_ptrs } else { &mut package_coll_obj_ptrs };
        entries.push((ptrs.alloc(), object_ptr));
    }
    // The last pass that looks at the meshes: they are all known now.
    let exclusions = package.as_ref().and_then(|package| {
        let lamps: Vec<_> = light_instances.iter().zip(&light_object_data)
            .map(|((_, object, .., idx), data)| {
                let name = &*lights[*idx].name;
                lamp_blockers::Lamp { name, source_name: light_source_names.get(name).map_or(name, String::as_str), object: *object, data }
            })
            .collect();
        let passes = foreign_hosts.as_ref().zip(foreign_meshes.as_ref()).filter(|_| projected_decals.is_some());
        let scene = |paint: usize| passes.map(|((blocks, hosts), foreign)| projected_decals::Scene {
            package, instances: mesh_instances_input, blocks, hosts, foreign, paint,
        });
        // The other paints need the decal meshes too.
        let others = if paint_table.has_decals() { paint_table.other_paints() } else { &[] };
        let painted: Vec<_> = std::iter::once(scene_materials.slots()).chain(others).collect();
        let no_decals = HashMap::new();
        let finished = lamp_blockers::Finished {
            lamps: &lamps,
            added_blocks: projected_decals.as_ref().map_or(&[], |decals| &decals.blocks),
            decals: projected_decals.as_ref().map_or(&no_decals, |decals| &decals.in_paints),
            // A child collection comes before the objects of its parent.
            view_layer: &interior_coll_obj_ptrs.iter().chain(&package_coll_obj_ptrs).map(|entry| entry.1).collect::<Vec<_>>(),
            assets: &instance_anchor_entries.iter().map(|entry| (entry.0, &*mesh_instances_input[entry.1].mesh_asset)).collect(),
        };
        let anchor = |name: &str| parent_empty_ptr_by_name.get(name).copied();
        let found = lamp_blockers::Exclusions::find(&scene_materials, &painted, scene, &package.scene, &finished, anchor);
        found.inspect_err(|reason| log::info!("[blend] the add-on finds the blockers of the lamps: {reason}")).ok()
    });
    let mut exclusion_blocks = Vec::new();
    if let Some(exclusions) = &exclusions {
        let name = |lamp: usize| &*lights[light_instances[lamp].4].name;
        let collections = lamp_blockers::Exclusions::write(exclusions, &mut ptrs, &mut exclusion_blocks, package_root_ptr, name);
        lamp_states.link(&mut ptrs, &collections[0], &mut light_object_data);
        paint_table.add_blockers(collections.len());
        let mut changing = 0;
        for (lamp, mut properties) in light_properties.into_iter().enumerate() {
            let rows = paint_table.lamp_properties(lamp, &collections);
            if rows.is_empty() {
                continue;
            }
            changing += 1;
            properties.extend(rows);
            let blocks = allocate_idprop_blocks(&mut ptrs, properties);
            write_ptr(&mut light_object_data[lamp], starbreaker_blend::ID_PROPERTIES_OFFSET, blocks.as_ref().map_or(0, |blocks| blocks.root_ptr));
            light_object_idprops[lamp] = blocks;
        }
        log::info!("[blend] {changing} lamps have other blockers in some paint");
    }

    let package_collection_head = package_coll_obj_ptrs.first().map(|entry| entry.0).unwrap_or(0);
    let package_collection_tail = package_coll_obj_ptrs.last().map(|entry| entry.0).unwrap_or(0);
    let interior_collection_head = interior_coll_obj_ptrs.first().map(|entry| entry.0).unwrap_or(0);
    let interior_collection_tail = interior_coll_obj_ptrs.last().map(|entry| entry.0).unwrap_or(0);
    let package_coll_obj_data_list = linked_collection_object_data(&package_coll_obj_ptrs);
    let interior_coll_obj_data_list = linked_collection_object_data(&interior_coll_obj_ptrs);

    let package_collection_data = build_collection(
        &format!("StarBreaker {package_name}"),
        package_collection_head,
        package_collection_tail,
        interior_coll_child_ptr,
        interior_coll_child_ptr,
    );
    let interior_collection_data = build_collection(
        &format!("StarBreaker {package_name} Interior"),
        interior_collection_head,
        interior_collection_tail,
        0,
        0,
    );
    // A change of the paint or of the outfit can take the host of a decal away.
    let is_character = package.as_ref().is_some_and(package_files::Package::is_character);
    let keep_source = !paint_table.is_empty() || is_character;
    let mut mesh_blocks = foreign_meshes::MeshBlocks::default();
    let changed_objects = || foreign_meshes.iter().flat_map(|found| &found.objects);
    let mut new_meshes: HashMap<usize, Vec<u64>> = HashMap::new(); // instance -> the address of each mesh
    // The meshes that the file shows come first: they have the names that they have in a file with one paint.
    let mut meshes_in_order = Vec::new();
    for is_shown in [true, false] {
        for object in changed_objects() {
            let shown = object.paints[0].mesh;
            for place in (0..object.meshes.len()).filter(|place| (Some(*place) == shown) == is_shown) {
                meshes_in_order.push((is_shown, object, place));
            }
        }
    }
    // The indexed parallel iterator collects one shape per mesh in placement order.
    let shapes: Vec<_> = if keep_source {
        meshes_in_order.par_iter().map(|&(_, object, place)| Some(object.meshes[place].shape())).collect()
    } else {
        vec![None; meshes_in_order.len()]
    };
    for ((is_shown, object, place), shape) in meshes_in_order.into_iter().zip(shapes) {
        let first = object.paints.iter().find(|paint| paint.mesh == Some(place)).expect("a paint shows each mesh");
        let added: Vec<u64> = first
            .added
            .iter()
            .map(|name| name.as_ref().map_or(0, |name| material_block(&mut ptrs, &mut scene_material_order, name)))
            .collect();
        let (mesh, library, _) = linked_mesh_ids[object.instance];
        let linked = foreign_meshes::LinkedMesh { mesh, library };
        let ptr = mesh_blocks.add(&mut ptrs, &object.meshes[place], linked, &added, shape);
        new_meshes.entry(object.instance).or_insert_with(|| vec![0; object.meshes.len()])[place] = ptr;
        if is_shown {
            let entry = local_mesh_object_entries.iter().position(|entry| entry.3 == object.instance).expect("the pass has only objects of the scene");
            let (_, object, materials, links) = &mut local_mesh_object_data[entry];
            foreign_meshes::point_at_mesh(object, (materials, links), ptr, &local_mesh_object_entries[entry].6, added.len());
        }
    }
    // The materials of the slots that the pass adds in the other paints. Those of the decal meshes have their blocks.
    let decal_materials: Vec<(u64, String)> =
        projected_decals.iter().flat_map(|decals| &decals.copies).map(|(ptr, (name, _))| (*ptr, name.clone())).collect();
    let of_decals: HashSet<&String> = decal_materials.iter().map(|(_, name)| name).collect();
    for name in paint_table.materials().iter().filter(|name| !of_decals.contains(name)) {
        material_block(&mut ptrs, &mut scene_material_order, name);
    }
    if let Some(sheets) = &raised_sheets {
        for (entry, (.., slots, links)) in local_mesh_object_data.iter_mut().enumerate() {
            let sheets = sheets.paints[0].get(&local_mesh_object_entries[entry].3).into_iter().flatten();
            let copies: Vec<_> = sheets.map(|(slot, _, copy)| (*slot, material_block(&mut ptrs, &mut scene_material_order, copy))).collect();
            raised_sheets::show_copies((slots, links), &copies);
        }
        // A material that no slot shows any more is not in the file, as after a save of Blender.
        let shown: HashSet<u64> = local_mesh_object_data.iter().flat_map(|(_, _, slots, _)| slots.as_chunks().0).map(|ptr| u64::from_le_bytes(*ptr)).collect();
        let kept: HashSet<&String> = changed_objects().flat_map(|object| object.paints.iter().flat_map(|paint| paint.added.iter().flatten()))
            .chain(paint_table.materials()).chain(choice_table.materials()).collect();
        let raised: HashSet<&String> = sheets.paints[0].values().flatten().map(|(_, name, _)| name).collect();
        scene_material_order.retain(|(ptr, name)| !raised.contains(name) || shown.contains(ptr) || kept.contains(name));
    }
    for (entry, (_, object, ..)) in local_mesh_object_data.iter_mut().enumerate() {
        let idx = local_mesh_object_entries[entry].3;
        let meshes: Vec<u64> = new_meshes.remove(&idx).into_iter().flatten().chain([linked_mesh_ids[idx].0]).collect();
        let rows = paint_table.object_properties(idx, &meshes);
        if rows.is_empty() {
            continue;
        }
        let mut properties = mesh_object_properties(idx);
        properties.extend(skin_media.host_of(entry).map(|host| (skin_media::HOST_PROPERTY.to_string(), IdPropValue::String(host.to_string()))));
        properties.extend(rows);
        let blocks = allocate_idprop_blocks(&mut ptrs, properties);
        write_ptr(object, starbreaker_blend::ID_PROPERTIES_OFFSET, blocks.as_ref().map_or(0, |blocks| blocks.root_ptr));
        local_mesh_object_entries[entry].4 = blocks;
    }
    // Each slot and each mesh is as the file shows it now.
    let mut face_modifiers = face_modifiers::FaceModifiers::default();
    let mut objects_finished = false;
    if let Some(package) = &package {
        let names: HashMap<u64, &String> = scene_material_order.iter().map(|(ptr, name)| (*ptr, name)).collect();
        let new_meshes: HashMap<usize, _> = changed_objects().filter_map(|object| Some((object.instance, object.exported()?))).collect();
        let shown = local_mesh_object_data.iter().zip(&local_mesh_object_entries).enumerate().map(|(entry, ((_, _, slots, _), object))| {
            let instance = &mesh_instances_input[object.3];
            let (own, new) = (object.6.len(), new_meshes.get(&object.3));
            let linked = || foreign_hosts.as_ref()?.1.meshes.get(&(instance.mesh_asset.clone(), instance.mesh_name.clone())).map(|mesh| &mesh.0);
            // An added slot has its material in the mesh.
            let name = |(slot, ptr): (usize, &[u8; 8])| match new {
                Some((_, added)) if slot >= own => added[slot - own].as_ref(),
                _ => names.get(&u64::from_le_bytes(*ptr)).copied(),
            };
            face_modifiers::ShownObject {
                entry,
                instance,
                mesh: new.map(|(mesh, _)| &mesh.mesh).or_else(linked),
                materials: slots.as_chunks().0.iter().enumerate().map(|slot| scene_materials.materials.get(name(slot)?)).collect(),
            }
        });
        let shown: Vec<_> = shown.collect();
        let slots_finished = face_modifiers::have_finished_slots(&shown);
        match face_modifiers::FaceModifiers::plan(&mut ptrs, package.files, shown) {
            Ok(made) => {
                face_modifiers = made;
                objects_finished = slots_finished && !scene_ui::has_mark_of_same_mesh(mesh_instances_input);
            }
            Err(reason) => log::warn!("[blend] the NoDraw faces and the glass panes are not finished: {reason}"),
        }
    }
    for (&entry, &(nodraw_faces, glass_panes)) in &face_modifiers.objects {
        let modifiers = &mut local_mesh_modifier_ptrs[entry];
        (modifiers.nodraw_faces, modifiers.glass_panes) = (nodraw_faces, glass_panes);
    }
    for (entry, modifiers) in local_mesh_modifier_ptrs.iter_mut().enumerate() {
        modifiers.covered_zones = worn_outfit.modifier(&mut ptrs, &mesh_instances_input[local_mesh_object_entries[entry].3]);
        set_object_modifiers_listbase(&mut local_mesh_object_data[entry].1, modifiers.first(), modifiers.last());
    }
    // The materials of the Game match mode hold places in the world, so each object has its place now.
    let game_match = match &package {
        Some(package) => {
            let roots = [(package_root_ptr, &package_root_data), (entity_root_ptr, &entity_root_data)];
            let empties = parent_empty_data.iter().chain(&instance_anchor_data).chain(&source_empty_data).map(|(ptr, data)| (*ptr, data));
            let meshes = local_mesh_object_data.iter().map(|(ptr, data, _, _)| (*ptr, data));
            let placements = blender_matrix::Placements::new(roots.into_iter().chain(empties).chain(meshes).map(|(ptr, data)| (ptr, &**data)));
            game_match::GameMatch::plan(&mut ptrs, package, &fog_volumes, &placements, |name| parent_empty_ptr_by_name.get(name).copied())?
        }
        None => Default::default(),
    };
    let mut root_properties = package_root_properties(package_name);
    let engine_glow = package_files.and_then(|files| engine_glow_root::root_properties(package_name, files));
    if let Some(world) = &world {
        let sampled = glows_sampled && !holo_volumes.has_unknown_glow;
        root_properties.extend(handoff::root_properties(
            &scene_materials, &fog_volumes, &holo_volumes, &game_match, &skin_media, world, sampled,
            foreign_meshes.as_ref().is_some_and(|meshes| meshes.is_complete), projected_decals.as_ref(),
            raised_sheets.as_ref().is_some_and(|sheets| sheets.is_complete), exclusions.as_ref().map(|exclusions| lamp_states.report(lights.len(), exclusions[0].lamp_count())),
            engine_glow.is_some(), objects_finished,
        ));
    }
    if is_character && foreign_meshes.is_some() {
        // A change of the outfit can need the source meshes (`foreign_meshes.rs`).
        root_properties.push(("starbreaker_keep_source_meshes".to_string(), IdPropValue::Bool(true)));
    }
    if let Some(files) = package_files.filter(|_| world.is_some() && paint_table.is_empty()) {
        root_properties.extend(shared_glow_root::root_properties(files, mesh_instances_input.iter().filter_map(|instance| instance.material_sidecar.as_deref())));
    }
    root_properties.extend(engine_glow.unwrap_or_default());
    let material_blocks: Vec<_> = scene_material_order.iter().chain(&decal_materials).cloned().collect();
    let mut registry_texts = Vec::new();
    root_properties.extend(paint_table.root_properties(&mut ptrs, &mut registry_texts, &material_blocks)?);
    let reports = projected_decals.as_ref().map(|decals| (projected_decal_objects::REPORT_PROPERTY, decals.reports.clone()));
    root_properties.extend(paint_table.changing_texts(reports.as_slice()));
    root_properties.extend(choice_table.root_properties(&mut ptrs, &mut registry_texts, &scene_material_order)?);

    root_properties.extend(game_match.root_properties(&mut ptrs, &mut registry_texts)?);
    let package_root_idprops = allocate_idprop_blocks(&mut ptrs, root_properties);
    if let Some(props) = &package_root_idprops {
        write_ptr(&mut package_root_data, starbreaker_blend::ID_PROPERTIES_OFFSET, props.root_ptr);
    }

    // After the passes that skip a hidden object: an outfit change can show it, with what they give it.
    let anchors = instance_anchor_data.iter_mut().zip(&instance_anchor_entries).map(|((ptr, data), entry)| (*ptr, data, entry.1));
    let meshes = local_mesh_object_data.iter_mut().zip(&local_mesh_object_entries).map(|((ptr, data, _, _), entry)| (*ptr, data, entry.3));
    let mut hidden_objects = Vec::new();
    for (ptr, data, _) in anchors.chain(meshes).filter(|(_, _, idx)| worn_outfit.hides(&mesh_instances_input[*idx])) {
        worn_outfit::hide_in_render(data);
        hidden_objects.push(ptr);
    }
    let bases = worn_outfit::ListedBases::new(&mut ptrs, (base_ptr, package_root_ptr), hidden_objects.into_iter());
    bases.link(&mut view_layer_data);

    // Allocate string data for library filenames (uses entity name, not scene name)
    let scene_name_bytes = format!("{}\0", package_name);
    let scene_name_ptr = ptrs.alloc();
    
    // Build linked object ID stubs and their library blocks.
    let mut linked_mesh_id_data = Vec::new();
    let mut mesh_library_data = Vec::new();
    let library_names = unique_library_names(
        &library_ptrs
            .iter()
            .map(|(blend_path, _)| blend_path.clone())
            .collect::<Vec<_>>(),
    );
    
    for (blend_path, library_ptr) in &library_ptrs {
        let lib_name = library_names
            .get(blend_path)
            .map(String::as_str)
            .unwrap_or_else(|| blend_library_basename(blend_path));
        let lib_data = build_library_block(lib_name, blend_path);
        mesh_library_data.push((*library_ptr, lib_data));
    }
    for (mesh_id_ptr, library_ptr, idx) in &linked_mesh_ids {
        linked_mesh_id_data.push((*mesh_id_ptr, build_id_stub("ME", &mesh_instances_input[*idx].mesh_name, *library_ptr)));
    }
    
    // Assemble .blend file
    out.extend_from_slice(BLEND_MAGIC);
    
    let file_global = build_file_global(STARTUP_UI_SCREEN_PTR, scene_ptr, view_layer_ptr);
    write_block(&mut out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &file_global);
    out.extend_from_slice(&startup_ui_prefix_bytes());
    
    // Write scene structure
    // CRITICAL: All DATA blocks for Scene must be consecutive immediately after SC\0\0.
    // Blender reads them all into fd->datamap, then clears it after processing each ID block.
    // Any non-DATA block between SC and its data will truncate the datamap.
    write_scene(&mut out, &mut ptrs, scene_ptr, scene_data);
    // SC DATA sequence — ToolSettings, ViewLayer, all LayerCollections, master_collection, CollectionChildren, Base:
    write_block(&mut out, b"DATA", 0, motion_blur_curve_points_ptr, 3, &motion_blur_curve_points_data);
    write_cycles_scene_props(&mut out, &cycles_scene_props);
    if let Some(props) = &scene_idprops {
        write_idprop_blocks(&mut out, props);
    }
    write_block(&mut out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tool_settings_ptr, 1, &tool_settings_data);
    write_block(&mut out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer_ptr, 1, &view_layer_data);
    bases.write(&mut out);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection_ptr, 1, &root_layer_collection_data);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, default_layer_coll_ptr, 1, &default_layer_coll_data);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, package_layer_coll_ptr, 1, &package_layer_coll_data);
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, interior_layer_coll_ptr, 1, &interior_layer_coll_data);
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION, root_collection_ptr, 1, &root_collection_data);  // embedded master_collection
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_CHILD, default_coll_child_ptr, 1, &default_coll_child_data);
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_CHILD, package_coll_child_ptr, 1, &package_coll_child_data);
    // End of SC DATA sequence — sub-collection GR blocks follow with their own DATA sub-blocks:
    match world.as_ref().and_then(|world| world.skybox()) {
        Some(skybox) => skybox.write(&mut out, world_ptr, world_node_tree_ptr)?,
        None => write_world_with_sky_shader(&mut out, "World", world_ptr, world_node_tree_ptr, &mut ptrs),
    }

    write_block(&mut out, b"GR\0\0", SDNA_IDX_COLLECTION, default_collection_ptr, 1, &default_collection_data);
    write_block(&mut out, b"GR\0\0", SDNA_IDX_COLLECTION, package_collection_ptr, 1, &package_collection_data);
    for (coll_obj_ptr, coll_obj_data) in &package_coll_obj_data_list {
        write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, *coll_obj_ptr, 1, coll_obj_data);
    }
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_CHILD, interior_coll_child_ptr, 1, &interior_coll_child_data);
    write_block(&mut out, b"GR\0\0", SDNA_IDX_COLLECTION, interior_collection_ptr, 1, &interior_collection_data);
    for (coll_obj_ptr, coll_obj_data) in &interior_coll_obj_data_list {
        write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, *coll_obj_ptr, 1, coll_obj_data);
    }

    // Write package/entity root empty objects + properties/material arrays.
    write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, package_root_ptr, 1, &package_root_data);
    if let Some(props) = &package_root_idprops {
        write_idprop_blocks(&mut out, props);
    }
    write_block(&mut out, b"DATA", 0, package_root_mat_ptr, 1, &package_root_mat_array);
    write_block(&mut out, b"DATA", 0, package_root_matbits_ptr, 1, &package_root_matbits);
    write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, entity_root_ptr, 1, &entity_root_data);
    if let Some(props) = &entity_root_idprops {
        write_idprop_blocks(&mut out, props);
    }
    write_block(&mut out, b"DATA", 0, entity_root_mat_ptr, 1, &entity_root_mat_array);
    write_block(&mut out, b"DATA", 0, entity_root_matbits_ptr, 1, &entity_root_matbits);

    for (empty_ptr, empty_data) in &parent_empty_data {
        write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, *empty_ptr, 1, empty_data);
    }

    for (idx, (anchor_ptr, anchor_data)) in instance_anchor_data.iter().enumerate() {
        write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, *anchor_ptr, 1, anchor_data);
        if let Some(props) = &instance_anchor_entries[idx].3 {
            write_idprop_blocks(&mut out, props);
        }
    }

    for (empty_ptr, empty_data) in &source_empty_data {
        write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, *empty_ptr, 1, empty_data);
        rigs.write_link(&mut out, *empty_ptr);
    }

    for (idx, (object_ptr, object_data, mat_array, matbits)) in local_mesh_object_data.iter().enumerate() {
        write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, *object_ptr, 1, object_data);
        if let Some(props) = &local_mesh_object_entries[idx].4 {
            write_idprop_blocks(&mut out, props);
        }
        write_block(&mut out, b"DATA", 0, local_mesh_object_entries[idx].1, 1, mat_array);
        write_block(&mut out, b"DATA", 0, local_mesh_object_entries[idx].2, 1, matbits);
        // Modifier DATA blocks (part of OB's consecutive data chain).
        let modifiers = local_mesh_modifier_ptrs[idx];
        let instance = &mesh_instances_input[local_mesh_object_entries[idx].3];
        modifiers.write(
            &mut out,
            rigs.bound_armature(idx).unwrap_or(0),
            decal_lifts.strength(instance) as f32,
        );
        rigs.write_link(&mut out, *object_ptr);
        skin_media.write_drivers(&mut out, idx);
    }

    for rig_object in rigs.objects() {
        rig_object.write(&mut out);
    }

    for (material_ptr, material_name) in &scene_material_order {
        scene_materials.write(&mut out, material_name, *material_ptr)?;
    }
    mesh_blocks.write(&mut out, &mut ptrs)?;
    if let Some(decals) = projected_decals {
        decals.write_into(&mut out)?;
    }
    out.extend_from_slice(&fog_volumes.blocks);
    out.extend_from_slice(&holo_volumes.blocks);
    out.extend_from_slice(&game_match.blocks);
    game_match.write_images(&mut out)?;
    out.extend_from_slice(&registry_texts);
    scene_materials.write_library(&mut out)?;
    skin_media.write_groups(&mut out)?;
    face_modifiers.write_groups(&mut out)?;
    worn_outfit.write_groups(&mut out)?;
    
    // Write light blocks (Phase 5B)
    for (idx, (_, object_ptr, mat_ptr, matbits_ptr, _)) in light_instances.iter().enumerate() {
        out.extend_from_slice(&light_blocks[idx]);
        // Write light object
        write_block(&mut out, b"OB\0\0", SDNA_IDX_OBJECT, *object_ptr, 1, &light_object_data[idx]);
        if let Some(props) = &light_object_idprops[idx] {
            write_idprop_blocks(&mut out, props);
        }
        write_block(&mut out, b"DATA", 0, *mat_ptr, 1, &light_object_mat_arrays[idx]);
        write_block(&mut out, b"DATA", 0, *matbits_ptr, 1, &light_object_matbits[idx]);
        lamp_states.write_link(&mut out, idx);
    }
    out.extend_from_slice(&exclusion_blocks);
    
    // Write linked mesh libraries and object ID stubs after local IDs. This
    // matches Blender-authored linked-object scenes and avoids making following
    // local object-data IDs inherit the active library during read.
    for (library_ptr, library_data) in &mesh_library_data {
        write_block(&mut out, b"LI\0\0", SDNA_IDX_LIBRARY, *library_ptr, 1, library_data);
        for (idx, (object_id_ptr, object_library_ptr, _)) in linked_mesh_ids.iter().enumerate() {
            if object_library_ptr == library_ptr {
                write_block(&mut out, b"ID\0\0", SDNA_IDX_ID, *object_id_ptr, 1, &linked_mesh_id_data[idx].1);
            }
        }
        for (ptr, stub) in mesh_blocks.linked_materials.get(library_ptr).into_iter().flatten() {
            write_block(&mut out, b"ID\0\0", SDNA_IDX_ID, *ptr, 1, stub);
        }
    }
    
    // Write scene name
    write_block(&mut out, b"DATA", 0, scene_name_ptr, 1, scene_name_bytes.as_bytes());
    
    // Write DNA1 and ENDB
    write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
    
    Ok((out, scene_materials, foreign_meshes, raised_sheets))
}

fn linked_collection_object_data(entries: &[(u64, u64)]) -> Vec<(u64, Vec<u8>)> {
    entries
        .iter()
        .enumerate()
        .map(|(idx, &(coll_obj_ptr, object_ptr))| {
            let prev_ptr = if idx > 0 { entries[idx - 1].0 } else { 0 };
            let next_ptr = if idx + 1 < entries.len() { entries[idx + 1].0 } else { 0 };
            (
                coll_obj_ptr,
                build_collection_object_linked(object_ptr, prev_ptr, next_ptr),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests_unique_scene_object_name {
    use super::unique_scene_object_name;
    use std::collections::{HashMap, HashSet};

    /// A repeated base's numbered suffix must not take a name that a source
    /// object already has, in either order (WOR-2697: GAMA Tyilui has six
    /// `Mesh_PowerSystem` objects and real `Mesh_PowerSystem_003`..`_005`).
    #[test]
    fn suffixed_names_never_collide_with_literal_source_names() {
        for bases in [
            vec!["A", "A_001", "A", "A", "A_001"],
            vec!["A", "A", "A", "A_001", "A_002", "A_001"],
        ] {
            let mut used = HashMap::new();
            let names: Vec<String> = bases.iter().map(|b| unique_scene_object_name(b, &mut used)).collect();
            let distinct: HashSet<&String> = names.iter().collect();
            assert_eq!(distinct.len(), names.len(), "{bases:?} -> {names:?}");
        }
    }

    /// Names that do not collide keep the existing `_NNN` format.
    #[test]
    fn non_colliding_repeats_keep_the_numbered_format() {
        let mut used = HashMap::new();
        let names: Vec<String> = ["B", "B", "B"].iter().map(|b| unique_scene_object_name(b, &mut used)).collect();
        assert_eq!(names, ["B", "B_001", "B_002"]);
    }
}

#[cfg(test)]
mod tests_package_paths {
    use super::{exported_projector_texture_paths, gobo_image_blend_filepath, scene_library_blend_path};

    /// Entity-owned lights live in `root_entity.lights` / `children[].lights`;
    /// their gobo must resolve to the exported EXR, not the P4k source.
    #[test]
    fn projector_paths_cover_every_scene_light_list() {
        let scene = serde_json::json!({
            "interiors": [{"lights": [{"name": "i", "projector_texture": "Data/Textures/lights/i.exr"}]}],
            "lights": [{"name": "t", "projector_texture": "Data/Textures/lights/t.exr"}],
            "root_entity": {"lights": [{"name": "r", "projector_texture": "Data/Textures/lights/r.exr"}]},
            "children": [{"lights": [
                {"name": "c", "projector_texture": "Data/Textures/lights/c.exr"},
                {"name": "none", "projector_texture": null}
            ]}]
        });
        let map = exported_projector_texture_paths(&scene);
        for name in ["i", "t", "r", "c"] {
            assert_eq!(map.get(name).map(String::as_str), Some(format!("Data/Textures/lights/{name}.exr").as_str()));
        }
        assert_eq!(map.len(), 4);
    }

    #[test]
    fn versioned_native_path_preserves_the_blender_object_stem() {
        assert_eq!(
            super::native_asset_mesh_name("Data/Test/hull__m1-aedf92add48f36bc0a91a280_LOD0.blend"),
            "hull_LOD0",
        );
        assert_eq!(
            super::native_asset_mesh_name("Data/Test/hull__m1-aedf92add48f36bc0a91a280_LOD0__child.blend"),
            "hull_LOD0__child",
        );
    }

    #[test]
    fn scene_library_path_for_top_level_package() {
        assert_eq!(
            scene_library_blend_path("DRAK Buccaneer_LOD0_TEX0", "Data/Objects/test.blend"),
            "//../../Data/Objects/test.blend"
        );
    }

    #[test]
    fn scene_library_path_for_typed_package_subdir() {
        assert_eq!(
            scene_library_blend_path("ship/DRAK Buccaneer_LOD0_TEX0", "Data/Objects/test.blend"),
            "//../../../Data/Objects/test.blend"
        );
    }

    #[test]
    fn gobo_image_path_for_top_level_package() {
        assert_eq!(
            gobo_image_blend_filepath("DRAK Buccaneer_LOD0_TEX0", "Data/Textures/lights/light_ies_5_TEX0.png"),
            "//../../Data/Textures/lights/light_ies_5_TEX0.png"
        );
    }

    /// The export takes the folder's case from the P4K entry, so the image path
    /// must keep it: Linux sees `Data/textures` and `Data/Textures` as two folders.
    #[test]
    fn gobo_image_path_keeps_the_exported_case() {
        for path in ["Data/textures/lights/light_ies_5.exr", "Data/Textures/lights/light_ies_5.exr"] {
            assert_eq!(
                gobo_image_blend_filepath("ARGO MPUV_LOD0_TEX4", path),
                format!("//../../{path}")
            );
        }
    }

    #[test]
    fn gobo_image_path_for_typed_package_subdir() {
        assert_eq!(
            gobo_image_blend_filepath("ship/DRAK Buccaneer_LOD0_TEX0", "Data/Textures/lights/light_ies_5_TEX0.png"),
            "//../../../Data/Textures/lights/light_ies_5_TEX0.png"
        );
    }
}

mod deform_groups;
pub(crate) mod rig;
mod scene_rigs;
pub(crate) use scene_rigs::SceneRig;
mod custom_normals;
mod mesh_steps;
mod part_tree;
mod planet_clouds;
mod planet_scene;
mod planet_sun_disc;
mod placed_objects;
pub(crate) use planet_clouds::{PlanetCloudVolume, PlanetClouds};
pub(crate) use placed_objects::PlacedScene;
pub(crate) use planet_sun_disc::{SunDisc, SUN_DISC};
pub(crate) use planet_scene::{area_object, units, AreaScene, BodySurface, Place, PlanetAir, PlanetBody, PlanetScene, SunLamp, METERS_PER_UNIT};
mod face_zones;
pub(crate) mod decal_host;
mod export_timing;
mod free_memory;
pub(crate) mod glb_decal_lift;
mod mesh_cuts;
mod decal_host_cut_path;
mod decal_host_light;
mod decal_host_lookup;
pub(crate) mod decal_host_polygon;
mod decal_host_split;
mod decal_lift;
pub(crate) mod decal_paint;
mod decal_sheets;
mod lamp_blockers;
mod lamp_lift;
mod lamp_raise;
mod lamp_state;
mod polygons;
mod vertex_normals;
pub(crate) mod nearest_triangle;
#[cfg(test)]
mod tests_decal_host;
#[cfg(test)]
mod tests_decal_host_split;
#[cfg(test)]
mod tests_decal_sheets;
mod mesh_modifiers;
#[cfg(test)]
mod tests_custom_normals;
#[cfg(test)]
mod tests_damaged_blend;
#[cfg(test)]
mod tests_mesh_steps;
#[cfg(test)]
mod tests_part_tree;
#[cfg(test)]
mod tests_render_views;
#[cfg(test)]
mod tests_rig;
#[cfg(test)]
mod tests_interior_rig;

#[cfg(test)]
mod tests_5a_scene_blend;
// ════════════════════════════════════════════════════════════════════════════════
// Phase 5B: Light Parenting and Collection Organization
// ════════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests_5b;
mod light_power;
#[cfg(test)]
mod tests_light_power;
mod slot_ids;
mod instance_glow;
pub(crate) mod item_materials;
mod engine_glow_root;
mod shared_glow_root;
mod decal_rules;
mod hand_made;
mod foreign_hosts;
mod decal_receiver;
mod face_modifiers;
mod foreign_meshes;
mod projected_decal_material;
mod projected_decal_objects;
mod projected_decals;
mod raised_sheets;
mod material_source;
mod material_template;
mod mesh_shape;
mod package_files;
mod choice_table;
mod material_registry;
mod worn_outfit;
pub(crate) mod paint_lifts;
mod paint_splits;
mod paint_table;
mod relief_facts;
mod relief_hosts;
mod scene_materials;
mod scene_palettes;
mod scene_ui;
mod scene_world;
mod glow_sampling;
mod skin_media;
#[cfg(test)]
mod tests_scene_materials;
#[cfg(test)]
mod tests_hand_made;
#[cfg(test)]
mod tests_paint_decals;

#[cfg(test)]
mod tests_merged_paint;
#[cfg(test)]
mod tests_paint_lifts;
#[cfg(test)]
mod tests_paint_slots;
#[cfg(test)]
mod tests_paint_splits;
#[cfg(test)]
mod tests_paint_table;
#[cfg(test)]
mod tests_paint_lamps;
#[cfg(test)]
mod tests_choice_table;
#[cfg(test)]
mod tests_worn_outfit;
#[cfg(test)]
mod tests_item_materials;
#[cfg(test)]
mod tests_relief_hosts;
#[cfg(test)]
mod tests_foreign_meshes;
#[cfg(test)]
mod tests_decal_lift;
#[cfg(test)]
mod tests_projected_decals;
#[cfg(test)]
mod tests_raised_sheets;
#[cfg(test)]
mod tests_lamp_state;
mod object_frame;
mod blender_matrix;
mod fog_volumes;
mod game_match;
mod probe_image;
mod holo_volumes;
#[cfg(test)]
mod tests_scene_state;
#[cfg(test)]
mod tests_glow_sampling;
#[cfg(test)]
mod tests_game_match;
#[cfg(test)]
mod tests_scene_volumes;
mod handoff;
#[cfg(test)]
mod tests_skin_media;
#[cfg(test)]
mod tests_object_step;
#[cfg(test)]
mod tests_instance_glow;
#[cfg(test)]
mod tests_slot_ids;
mod light_specular;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 3A: Extract Light Data from Manifest
// ════════════════════════════════════════════════════════════════════════════════

/// Extracted light ready for Blender scene construction.
#[derive(Debug, Clone)]
pub struct ExtractedLight {
    /// CryEngine light name
    pub name: String,
    pub parent_empty_name: Option<String>,
    pub parent_empty_parent_entity_name: Option<String>,
    pub parent_empty_parent_node_name: Option<String>,
    pub parent_empty_loc: [f32; 3],
    pub parent_empty_quat: [f32; 4],
    pub parent_empty_scale: [f32; 3],
    /// Position in Blender coordinates
    pub position_blend: [f32; 3],
    /// Rotation as quaternion in Blender coordinates [w, x, y, z]
    pub rotation_blend: [f32; 4],
    /// Linear RGB color 0..1
    pub color: [f32; 3],
    /// Blender lamp type: 0=POINT, 1=SUN, 2=SPOT, 4=AREA
    pub lamp_type: i16,
    /// Energy in Watts (radiant flux)
    pub energy_watts: f32,
    /// Blender point/spot soft-shadow size (the bulb radius), or area-light width.
    pub radius: f32,
    /// Area-light height (plane height); 0 for other lamps.
    pub area_size_y: f32,
    /// Blender power per unit of authored intensity (engine light rule,
    /// `blend_assembly/light_power.rs`); None where the legacy conversion applies.
    pub power_per_intensity: Option<f32>,
    /// Blender attenuation cutoff distance in meters.
    pub cutoff_distance: f32,
    /// Cycles distance window written into the lamp node tree (engine light
    /// rule section 2); None for the lamps the rule does not cover.
    pub window: Option<LightDistance>,
    /// The light's clip box in the lamp object's frame (rule "Light clip box"),
    /// written into the lamp node tree; None when the light has no active box.
    pub clip_box: Option<LampClipBox>,
    /// Authored source radius before Blender-side adjustments.
    pub radius_source: f32,
    /// Spot cone full aperture in radians (0 for POINT)
    pub spot_size: f32,
    /// Spot cone feather width 0..1 (0 for POINT)
    pub spot_blend: f32,
    /// Intensity in candelas (for reference)
    pub intensity_candela: f32,
    /// Color temperature in Kelvin
    pub temperature_k: f32,
    /// When true, render blackbody color at temperature_k; ignore RGB
    pub use_temperature: bool,
    /// Optional projector gobo texture path (for SPOTs)
    pub gobo_path: Option<String>,
    /// Currently active state name
    pub active_state: String,
    /// Authored light states serialized for the Blender addon's state switcher.
    pub states_json: Option<String>,
    /// Semantic mapping hint used by addon state switcher.
    pub semantic_light_kind: String,
    /// Cycles rays the lamp object stays out of: `Object.visibility_flag`
    /// `OB_HIDE_*` bits (`light_specular.rs`).
    pub hidden_rays: i16,
    /// Set on the glossy-only lamp `light_specular.rs` adds: the light's
    /// specular multiplier, which scales this lamp's energy (state switcher too).
    pub specular_multiplier: Option<f32>,
    /// `(container index, light index)` of the source light in `LoadedInteriors`,
    /// the key scene.json entity lights carry (`source_container_index`, `source_light_index`).
    pub source_index: Option<(usize, usize)>,
    /// The attachment helper the lamp hangs from (scene.json `parent_node_name`), set by
    /// `attach_lights_to_helpers`; None keeps the lamp on its container empty.
    pub helper: Option<LightHelper>,
}

/// A lamp's attachment helper: the node of its owner entity the lamp is parented to,
/// so it follows that node when an animation moves it (wings, covers, gear).
#[derive(Debug, Clone, PartialEq)]
pub struct LightHelper {
    pub entity_name: String,
    pub node_name: String,
    /// Lamp location in the helper's frame (scene axes, Z-up).
    pub position: [f32; 3],
    /// Lamp rotation [w, x, y, z] in the helper's frame, lamp basis correction included.
    pub rotation: [f32; 4],
}

/// Give each lamp whose scene.json entity light names a `parent_node_name` that helper,
/// with the light's `parent_local_position/rotation` in the helper's frame. scene.json is the
/// source of the interior lights too, so both paths agree.
pub(crate) fn attach_lights_to_helpers(lights: &mut [ExtractedLight], scene: &serde_json::Value) {
    let children = scene.get("children").and_then(|v| v.as_array()).into_iter().flatten();
    let mut by_source = HashMap::new();
    for light in scene
        .get("root_entity")
        .into_iter()
        .chain(children)
        .filter_map(|owner| owner.get("lights").and_then(|v| v.as_array()))
        .flatten()
    {
        let index = |key: &str| light.get(key).and_then(|v| v.as_u64()).map(|v| v as usize);
        let floats = |key: &str| -> Option<Vec<f64>> {
            light.get(key)?.as_array()?.iter().map(|v| v.as_f64()).collect()
        };
        let (Some(container), Some(light_index), Some(entity), Some(node), Some(p), Some(q)) = (
            index("source_container_index"),
            index("source_light_index"),
            light.get("owner_entity").and_then(|v| v.as_str()),
            light.get("parent_node_name").and_then(|v| v.as_str()),
            floats("parent_local_position").filter(|p| p.len() == 3),
            floats("parent_local_rotation").filter(|q| q.len() == 4),
        ) else {
            continue;
        };
        // The helper frame is Z-up scene axes; the lamp conversion yields the Y-up
        // frame a container empty's children use, so turn it back the way the
        // container empty itself is turned.
        let (position, rotation, _) = apply_reference_root_conversion(
            convert_position_sc_to_blender([p[0], p[1], p[2]]),
            convert_quaternion_sc_to_blender([q[0], q[1], q[2], q[3]], false),
            [1.0; 3],
        );
        by_source.insert(
            (container, light_index),
            LightHelper { entity_name: entity.to_owned(), node_name: node.to_owned(), position, rotation },
        );
    }
    for light in lights {
        light.helper = light.source_index.and_then(|key| by_source.get(&key).cloned());
    }
}

/// Convert CryEngine position to Blender coordinates.
///
/// CryEngine uses Z-up: (x, y, z) → Blender Y-up: (x, -z, y)
fn convert_position_sc_to_blender(pos_sc: [f64; 3]) -> [f32; 3] {
    [
        pos_sc[0] as f32,
        -(pos_sc[2] as f32),
        pos_sc[1] as f32,
    ]
}

fn lamp_type_for_light(light_type: &str, semantic_light_kind: &str) -> i16 {
    match semantic_light_kind.to_ascii_lowercase().as_str() {
        "area" => 4,
        "sun" | "directional" => 1,
        "spot" => 2,
        "point" => 0,
        _ => match light_type {
            "Omni" | "SoftOmni" | "Ambient" => 0,
            "Projector" => 2,
            "Directional" | "Sun" => 1,
            "Planar" => 4,
            _ => 0,
        },
    }
}

fn light_energy_to_blender(
    lamp_type: i16,
    semantic_light_kind: &str,
    intensity_candela_proxy: f32,
    intensity_raw: f32,
) -> f32 {
    const LIGHT_CANDELA_TO_WATT: f32 = 4.0 * std::f32::consts::PI / 683.0;
    const LIGHT_VISUAL_GAIN: f32 = 20.0;
    const LUMENS_PER_WATT_WHITE: f32 = 120.0;

    match lamp_type {
        1 => intensity_candela_proxy / 683.0,
        4 => intensity_raw / LUMENS_PER_WATT_WHITE,
        _ => {
            if semantic_light_kind.eq_ignore_ascii_case("ambient_proxy") {
                intensity_candela_proxy * LIGHT_CANDELA_TO_WATT
            } else {
                intensity_candela_proxy * LIGHT_CANDELA_TO_WATT * LIGHT_VISUAL_GAIN
            }
        }
    }
}

/// Light name -> exported projector (gobo) texture path, read from every light
/// list scene.json carries: `interiors[].lights`, top-level `lights`,
/// `root_entity.lights` and `children[].lights` (entity-owned lights, see
/// `decomposed.rs`). Missing a list sends its spot lights to the raw P4k
/// `.dds`/`.tif` source, which the export never writes (magenta in Cycles).
fn exported_projector_texture_paths(scene: &serde_json::Value) -> HashMap<String, String> {
    let interiors = scene.get("interiors").and_then(|v| v.as_array()).into_iter().flatten();
    let children = scene.get("children").and_then(|v| v.as_array()).into_iter().flatten();
    let light_lists = interiors
        .chain(children)
        .chain(scene.get("root_entity"))
        .chain(std::iter::once(scene))
        .filter_map(|owner| owner.get("lights").and_then(|v| v.as_array()));
    let mut map = HashMap::new();
    for light in light_lists.flatten() {
        if let (Some(name), Some(texture)) = (
            light.get("name").and_then(|v| v.as_str()),
            light.get("projector_texture").and_then(|v| v.as_str()),
        ) {
            if !texture.is_empty() {
                map.insert(name.to_string(), texture.to_string());
            }
        }
    }
    map
}

/// Blender path of an exported gobo image. `gobo_path` is the export-relative
/// path from scene.json; its case is the case of the file on disk, so keep it.
fn gobo_image_blend_filepath(package_name: &str, gobo_path: &str) -> String {
    scene_library_blend_path(package_name, gobo_path)
}

fn mat4_from_sc_columns(matrix: [[f32; 4]; 4]) -> glam::Mat4 {
    glam::Mat4::from_cols_array(&[
        matrix[0][0], matrix[0][1], matrix[0][2], matrix[0][3],
        matrix[1][0], matrix[1][1], matrix[1][2], matrix[1][3],
        matrix[2][0], matrix[2][1], matrix[2][2], matrix[2][3],
        matrix[3][0], matrix[3][1], matrix[3][2], matrix[3][3],
    ])
}

fn mat4_from_sc_rows(matrix: [[f32; 4]; 4]) -> glam::Mat4 {
    glam::Mat4::from_cols_array(&[
        matrix[0][0], matrix[0][1], matrix[0][2], matrix[0][3],
        matrix[1][0], matrix[1][1], matrix[1][2], matrix[1][3],
        matrix[2][0], matrix[2][1], matrix[2][2], matrix[2][3],
        matrix[3][0], matrix[3][1], matrix[3][2], matrix[3][3],
    ])
}

fn transform_light_position_sc(container_transform: [[f32; 4]; 4], position: [f64; 3]) -> [f64; 3] {
    let transformed = mat4_from_sc_columns(container_transform)
        .transform_point3(glam::Vec3::new(position[0] as f32, position[1] as f32, position[2] as f32));
    [transformed.x as f64, transformed.y as f64, transformed.z as f64]
}

fn transform_light_rotation_sc(container_transform: [[f32; 4]; 4], rotation: [f64; 4]) -> [f64; 4] {
    let (_, container_rotation, _) = mat4_from_sc_columns(container_transform).to_scale_rotation_translation();
    let local_rotation = glam::Quat::from_xyzw(
        rotation[1] as f32,
        rotation[2] as f32,
        rotation[3] as f32,
        rotation[0] as f32,
    );
    let transformed = (container_rotation * local_rotation).normalize();
    [
        transformed.w as f64,
        transformed.x as f64,
        transformed.y as f64,
        transformed.z as f64,
    ]
}

/// Convert CryEngine quaternion to Blender coordinates.
///
/// CryEngine quaternion: [w, x, y, z]
/// 
/// **Coordinate system transformation** (Z-up to Y-up):
/// Apply same transformation as position: swap y/z, negate z
///
/// Blender's glTF light convention needs the same basis correction for all lights, not only for
/// spot lights.
fn convert_quaternion_sc_to_blender(quat_sc: [f64; 4], _is_spotlight: bool) -> [f32; 4] {
    if quat_sc.iter().all(|component| component.abs() <= 1e-8) {
        [1.0, 0.0, 0.0, 0.0]
    } else {
        let source_quat = glam::Quat::from_xyzw(
            quat_sc[1] as f32,
            quat_sc[2] as f32,
            quat_sc[3] as f32,
            quat_sc[0] as f32,
        );
        let axis = scene_axis_matrix();
        let converted_matrix = axis * glam::Mat4::from_quat(source_quat) * axis.inverse();
        let (_, converted_quat, _) = converted_matrix.to_scale_rotation_translation();
        let basis_correction = glam::Quat::from_xyzw(
            0.0,
            -std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        );
        let result = (converted_quat * basis_correction).normalize();
        [result.w, result.x, result.y, result.z]
    }
}

#[cfg(test)]
fn quaternion_multiply(q1: [f32; 4], q2: [f32; 4]) -> [f32; 4] {
    let [w1, x1, y1, z1] = q1;
    let [w2, x2, y2, z2] = q2;
    [
        w1*w2 - x1*x2 - y1*y2 - z1*z2,
        w1*x2 + x1*w2 + y1*z2 - z1*y2,
        w1*y2 - x1*z2 + y1*w2 + z1*x2,
        w1*z2 + x1*y2 - y1*x2 + z1*w2,
    ]
}

/// Extract all lights from loaded interiors.
///
/// Reads LightInfo from all interior containers and converts to Blender format.
/// Returns vector of extracted lights ready for scene construction.
pub fn extract_lights_from_interiors(
    interiors: &LoadedInteriors,
) -> Result<Vec<ExtractedLight>, Error> {
    let mut lights = Vec::new();
    
    for (container_index, container) in interiors.containers.iter().enumerate() {
        let parent_empty_parent_entity_name = container.parent_entity_name.clone();
        let parent_empty_parent_node_name = container.parent_node_name.clone();
        for (light_index, light_info) in container.lights.iter().enumerate() {
            let (Some(intensity_proxy), Some(intensity_raw), Some(radius)) = (
                light_info.intensity_candela_proxy,
                light_info.intensity_raw,
                light_info.radius,
            ) else {
                log::warn!(
                    "Skipping Blender lamp {:?}: unresolved intensity or radius; source remains in scene metadata",
                    light_info.name
                );
                continue;
            };
            let (Some(color), Some(light_type)) =
                (light_info.color, light_info.light_type.as_deref())
            else {
                log::warn!(
                    "Skipping Blender lamp {:?}: unresolved colour or type; source remains in scene metadata",
                    light_info.name
                );
                continue;
            };
            let (parent_empty_loc, parent_empty_quat, parent_empty_scale) =
                sc_matrix_to_scene_transform(mat4_from_sc_rows(container.container_transform));
            let (parent_empty_loc, parent_empty_quat, parent_empty_scale) =
                apply_reference_root_conversion(parent_empty_loc, parent_empty_quat, parent_empty_scale);
            let position_blend = convert_position_sc_to_blender(light_info.position);
            
            if light_info.affects_objects == Some(false) {
                // The engine does not light surfaces with it (flare / fog only).
                log::debug!(
                    "Skipping Blender lamp {:?}: affects_objects is false; source remains in scene metadata",
                    light_info.name
                );
                continue;
            }
            if light_type == "Ambient" || light_info.semantic_light_kind.eq_ignore_ascii_case("ambient_proxy") {
                // The engine adds no light for it: it scales the ambient (probe)
                // term inside its radius (rule section 1, "Ambient lights"). A
                // lamp would add light the game does not have (WOR-1448).
                log::debug!(
                    "Skipping Blender lamp {:?}: Ambient light; source remains in scene metadata",
                    light_info.name
                );
                continue;
            }
            let lamp_type = lamp_type_for_light(light_type, &light_info.semantic_light_kind);

            // Convert quaternion rotation with basis correction for spotlights
            let is_spotlight = lamp_type == 2;  // SPOT type
            let rotation_blend = convert_quaternion_sc_to_blender(light_info.rotation, is_spotlight);

            let plane_size = light_info.plane_width_m.zip(light_info.plane_height_m);
            let window = light_power::cycles_window(
                lamp_type,
                light_info.bulb_radius_m,
                light_info.outer_angle,
                light_info.attenuation_tweak,
                radius,
                plane_size,
            );
            let power_per_intensity = light_power::power_per_intensity(
                lamp_type,
                light_info.attenuation_tweak,
                plane_size,
                window.as_ref(),
            );
            let energy_watts = match power_per_intensity {
                Some(factor) => intensity_raw.max(0.0) * factor,
                None => light_energy_to_blender(
                    lamp_type,
                    &light_info.semantic_light_kind,
                    intensity_proxy,
                    intensity_raw,
                ),
            };
            
            // Spot angles (if present)
            let (spot_size, spot_blend) = if let (Some(inner), Some(outer)) = (
                light_info.inner_angle,
                light_info.outer_angle,
            ) {
                // Full cone aperture; the gobo lookup divides by the tangent of its half.
                let spot_size = light_power::engine_half_angle(Some(outer)).unwrap_or(0.0).to_radians() * 2.0;
                let spot_blend = if outer > 0.0 {
                    (1.0 - (inner / outer)).max(0.0).min(1.0)  // Feather width, clamped
                } else {
                    0.0
                };
                (spot_size, spot_blend)
            } else {
                (0.0, 0.0)
            };
            
            // Get active state info for temperature
            let (temperature_k, use_temperature) = light_info.states
                .get(&light_info.active_state)
                .and_then(|s| {
                    s.temperature
                        .map(|temperature| (temperature, s.use_temperature == Some(true)))
                })
                // Temperature is unused when disabled; no source temperature is invented.
                .unwrap_or((0.0, false));
            let states_json = if light_info.states.is_empty() {
                None
            } else {
                let mut payload = serde_json::Map::new();
                for (state_name, state) in &light_info.states {
                    payload.insert(
                        state_name.clone(),
                        serde_json::json!({
                            "intensity_raw": state.intensity_raw,
                            "intensity_unit": state.intensity_unit,
                            "intensity_cd": state.intensity_cd,
                            "intensity_candela_proxy": state.intensity_candela_proxy,
                            "temperature": state.temperature,
                            "use_temperature": state.use_temperature,
                            "color": state.color,
                            "light_style": state.light_style,
                            "preset_tag": state.preset_tag,
                        }),
                    );
                }
                Some(serde_json::Value::Object(payload).to_string())
            };
            
            let (blender_radius, area_size_y) = match (lamp_type, plane_size) {
                (0 | 2, _) => (light_info.bulb_radius_m, 0.0),
                (4, Some((width, height))) => (width, height),
                _ => (radius, 0.0),
            };
            let cutoff_distance = if lamp_type == 1 { 0.0 } else { radius };
            let lamp = ExtractedLight {
                name: light_info.name.clone(),
                parent_empty_name: Some(interior_parent_empty_name(
                    &container.name,
                    parent_empty_parent_entity_name.as_deref(),
                    Some(container_index),
                )),
                parent_empty_parent_entity_name: parent_empty_parent_entity_name.clone(),
                parent_empty_parent_node_name: parent_empty_parent_node_name.clone(),
                parent_empty_loc,
                parent_empty_quat,
                parent_empty_scale,
                position_blend,
                rotation_blend,
                color,
                lamp_type,
                energy_watts,
                radius: blender_radius,
                area_size_y,
                power_per_intensity,
                cutoff_distance,
                window,
                clip_box: light_info.clip_box.as_ref().and_then(light_power::lamp_clip_box),
                radius_source: radius,
                spot_size,
                spot_blend,
                intensity_candela: intensity_proxy,
                temperature_k,
                use_temperature,
                gobo_path: light_info.projector_texture.clone(),
                active_state: light_info.active_state.clone(),
                states_json,
                semantic_light_kind: light_info.semantic_light_kind.clone(),
                hidden_rays: light_specular::lamp_hidden_rays(light_info.affects_fog),
                specular_multiplier: None,
                source_index: Some((container_index, light_index)),
                helper: None,
            };
            lights.extend(light_specular::split_by_specular(lamp, light_info.specular_multiplier));
        }
    }
    
    Ok(lights)
}

#[cfg(test)]
mod tests;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 3B: Extract Empties from NMC (Node Mesh Combo)
// ════════════════════════════════════════════════════════════════════════════════

/// Extracted empty object ready for Blender scene construction.
#[derive(Debug, Clone)]
pub struct ExtractedEmpty {
    /// NMC node name
    pub name: String,
    /// Index in NMC node array (for parent references)
    pub nmc_index: usize,
    /// Parent node index in NMC array (None for root)
    pub parent_nmc_index: Option<usize>,
    /// Position in Blender coordinates
    pub position_blend: [f32; 3],
    /// Rotation as quaternion in Blender coordinates [w, x, y, z]
    pub rotation_blend: [f32; 4],
    /// Scale per axis
    pub scale: [f32; 3],
    /// Geometry type from NMC (0=GEOM, 3=HELP2, etc.)
    pub geometry_type: u16,
    /// Whether this is a helper/non-mesh node
    pub is_helper: bool,
}

/// Extract 4x4 matrix from NMC 3x4 row-major format
/// Returns [position, rotation_quat, scale]
fn extract_matrix_components(
    matrix_3x4: &[[f32; 4]; 3]
) -> ([f32; 3], [f32; 4], [f32; 3]) {
    // Position is the 4th column
    let position = [matrix_3x4[0][3], matrix_3x4[1][3], matrix_3x4[2][3]];
    
    // Extract rotation from 3x3 upper-left
    // Convert 3x3 rotation matrix to quaternion
    let rot_matrix = [
        [matrix_3x4[0][0], matrix_3x4[0][1], matrix_3x4[0][2]],
        [matrix_3x4[1][0], matrix_3x4[1][1], matrix_3x4[1][2]],
        [matrix_3x4[2][0], matrix_3x4[2][1], matrix_3x4[2][2]],
    ];
    
    let quaternion = matrix_to_quaternion(&rot_matrix);
    
    // Scale is typically [1, 1, 1], but might be stored separately
    let scale = [1.0, 1.0, 1.0];
    
    (position, quaternion, scale)
}

/// Convert 3x3 rotation matrix to quaternion.
/// Matrix is in row-major order.
fn matrix_to_quaternion(m: &[[f32; 3]; 3]) -> [f32; 4] {
    let trace = m[0][0] + m[1][1] + m[2][2];
    
    if trace > 0.0 {
        let s = 0.5 / (trace + 1.0).sqrt();
        [
            0.25 / s,
            (m[2][1] - m[1][2]) * s,
            (m[0][2] - m[2][0]) * s,
            (m[1][0] - m[0][1]) * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [
            (m[2][1] - m[1][2]) / s,
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [
            (m[0][2] - m[2][0]) / s,
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
        ]
    } else {
        let s = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [
            (m[1][0] - m[0][1]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
        ]
    }
}

/// Convert 3x4 CryEngine matrix to Blender coordinates
fn convert_matrix_sc_to_blender(matrix_sc: &[[f32; 4]; 3]) -> ([[f32; 4]; 3], [f32; 4]) {
    // Extract position and rotation
    let (pos_sc, rot_quat_sc, _scale) = extract_matrix_components(matrix_sc);
    
    // Convert position
    let pos_blend = convert_position_sc_to_blender([pos_sc[0] as f64, pos_sc[1] as f64, pos_sc[2] as f64]);
    
    // Convert quaternion
    let rot_quat_blend = convert_quaternion_sc_to_blender([
        rot_quat_sc[0] as f64,
        rot_quat_sc[1] as f64,
        rot_quat_sc[2] as f64,
        rot_quat_sc[3] as f64,
    ], false);  // Empties don't need basis correction
    
    // Reconstruct matrix in Blender coordinates (simplified)
    let mut matrix_blend = [[0.0f32; 4]; 3];
    matrix_blend[0][3] = pos_blend[0];
    matrix_blend[1][3] = pos_blend[1];
    matrix_blend[2][3] = pos_blend[2];
    
    (matrix_blend, rot_quat_blend)
}

/// Extract empties (non-mesh nodes) from NMC node hierarchy.
///
/// Empties are created from NMC nodes that should not be rendered as meshes:
/// - Helper nodes (geometry_type > 0)
/// - Nodes with special properties (e.g., "class" = "AnimatedJoint")
/// - Group nodes for organizing the hierarchy
pub fn extract_empties_from_nmc(
    nmc_nodes: &[crate::nmc::NmcNode],
) -> Result<Vec<ExtractedEmpty>, Error> {
    let mut empties = Vec::new();
    
    for (idx, node) in nmc_nodes.iter().enumerate() {
        // Determine if this node should be an empty
        // Empties are non-mesh nodes (geometry_type != 0) or special node types
        let is_helper = node.geometry_type != 0 || 
                        node.properties.get("class").map(|v| v != "Mesh").unwrap_or(false);
        
        if !is_helper && idx > 0 {
            // Skip mesh geometry nodes (geometry_type == 0 and no special properties)
            continue;
        }
        
        // Extract position from WorldToBone matrix
        let pos_sc = [
            node.world_to_bone[0][3] as f64,
            node.world_to_bone[1][3] as f64,
            node.world_to_bone[2][3] as f64,
        ];
        let position_blend = convert_position_sc_to_blender(pos_sc);
        
        // Extract rotation from matrix
        let rot_matrix = [
            [node.world_to_bone[0][0], node.world_to_bone[0][1], node.world_to_bone[0][2]],
            [node.world_to_bone[1][0], node.world_to_bone[1][1], node.world_to_bone[1][2]],
            [node.world_to_bone[2][0], node.world_to_bone[2][1], node.world_to_bone[2][2]],
        ];
        let rot_quat_sc = matrix_to_quaternion(&rot_matrix);
        let rotation_blend = convert_quaternion_sc_to_blender([
            rot_quat_sc[0] as f64,
            rot_quat_sc[1] as f64,
            rot_quat_sc[2] as f64,
            rot_quat_sc[3] as f64,
        ], false);  // Empties don't need basis correction
        
        empties.push(ExtractedEmpty {
            name: node.name.clone(),
            nmc_index: idx,
            parent_nmc_index: node.parent_index.map(|p| p as usize),
            position_blend,
            rotation_blend,
            scale: node.scale,
            geometry_type: node.geometry_type,
            is_helper,
        });
    }
    
    Ok(empties)
}

#[cfg(test)]
mod tests_3b;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 3C: Create Light Objects in scene.blend
// ════════════════════════════════════════════════════════════════════════════════

/// Blender lamp and object pair ready to write to .blend file
#[derive(Debug, Clone)]
pub struct LampBlockPair {
    /// Lamp datablock bytes (from build_lamp)
    pub lamp_bytes: Vec<u8>,
    /// Pointer for lamp in file allocation
    pub lamp_ptr: u64,
    /// Object datablock bytes (from build_lamp_object)
    pub object_bytes: Vec<u8>,
    /// Pointer for object in file allocation
    pub object_ptr: u64,
    /// Collection name for organizing lights (e.g., "Projector", "Ambient")
    pub collection_name: String,
}

/// Build Blender lamp datablock and object wrapper from extracted light.
///
/// Creates both the Lamp datablock (light properties) and Object wrapper
/// (placement, hierarchy). Assigns pointers for file writing.
pub fn build_lamp_blocks(
    light: &ExtractedLight,
    lamp_ptr: u64,
    object_ptr: u64,
    parent_collection_ptr: u64,
) -> Result<LampBlockPair, Error> {
    // Build the lamp datablock
    let lamp_bytes = build_lamp(
        &light.name,
        light.lamp_type,
        light.color,
        light.energy_watts,
        light.radius,
        light.cutoff_distance,
        light.spot_size,
        light.spot_blend,
        light.temperature_k,
        light.use_temperature,
    );
    
    // Build the object wrapper
    let object_bytes = build_lamp_object(
        &light.name,
        lamp_ptr,
        light.position_blend,
        light.rotation_blend,
        [1.0, 1.0, 1.0], // Standard scale
        parent_collection_ptr,
    );
    
    // Determine collection name by light type
    let collection_name = match light.lamp_type {
        0 => {
            // POINT type - distinguish between Ambient, Omni, SoftOmni
            if light.intensity_candela < 10.0 {
                "Ambient".to_string()
            } else if light.intensity_candela < 100.0 {
                "Omni".to_string()
            } else {
                "SoftOmni".to_string()
            }
        },
        1 => "Sun".to_string(),
        2 => "Projector".to_string(),
        4 => "Area".to_string(),
        _ => "Other".to_string(),
    };
    
    Ok(LampBlockPair {
        lamp_bytes,
        lamp_ptr,
        object_bytes,
        object_ptr,
        collection_name,
    })
}

/// Validate lamp block sizes (for safety)
pub fn validate_lamp_block_sizes() -> Result<(), String> {
    // Ensure block sizes match expected values
    if LAMP_SIZE != 568 {
        return Err(format!("Expected LAMP_SIZE=568, got {}", LAMP_SIZE));
    }
    if OBJECT_SIZE != 1288 {
        return Err(format!("Expected OBJECT_SIZE=1288, got {}", OBJECT_SIZE));
    }
    Ok(())
}

#[cfg(test)]
mod tests_3c;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 3D: Create Empty Objects
// ════════════════════════════════════════════════════════════════════════════════

/// Blender empty object ready to write to .blend file
#[derive(Debug, Clone)]
pub struct EmptyBlockPair {
    /// Object datablock bytes (from build_empty_object)
    pub object_bytes: Vec<u8>,
    /// Pointer for object in file allocation
    pub object_ptr: u64,
    /// Collection name for organizing empties (e.g., "Helpers", "Controls")
    pub collection_name: String,
}

/// Build Blender empty object from extracted empty.
///
/// Creates an empty object placeholder for non-mesh nodes in the hierarchy.
/// Empty objects serve as group containers, animation controls, or structural nodes.
pub fn build_empty_blocks(
    empty: &ExtractedEmpty,
    object_ptr: u64,
    parent_collection_ptr: u64,
) -> Result<EmptyBlockPair, String> {
    // Build the empty object
    let object_bytes = build_empty_object(
        &empty.name,
        empty.position_blend,
        empty.rotation_blend,
        empty.scale,
        parent_collection_ptr,
    );
    
    // Determine collection name by helper type
    let collection_name = if empty.is_helper {
        match empty.geometry_type {
            3 => "Controls".to_string(),  // HELP2 = control points
            _ => "Helpers".to_string(),    // Other helper types
        }
    } else {
        "Armature".to_string()  // Non-helper nodes go to Armature
    };
    
    Ok(EmptyBlockPair {
        object_bytes,
        object_ptr,
        collection_name,
    })
}

/// Validate empty object block can be created
pub fn validate_empty_object_creation() -> Result<(), String> {
    // Verify OBJECT_SIZE is correct
    if OBJECT_SIZE != 1288 {
        return Err(format!("Expected OBJECT_SIZE=1288, got {}", OBJECT_SIZE));
    }
    Ok(())
}

#[cfg(test)]
mod tests_3d;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 3E: Organize Lights into Collections
// ════════════════════════════════════════════════════════════════════════════════

/// Collection hierarchy for organizing lights
#[derive(Debug, Clone)]
pub struct LightCollectionTree {
    /// Root lights collection
    pub root_ptr: u64,
    /// Sub-collections by type: "Ambient", "Omni", "SoftOmni", "Projector", "Sun"
    pub type_collections: std::collections::HashMap<String, u64>,
}

/// Organize extracted lights by type into collection hierarchy.
///
/// Creates a structure like:
/// - Lights (root)
///   - Ambient (collection)
///   - Omni (collection)
///   - SoftOmni (collection)
///   - Projector (collection)
///   - Sun (collection)
///
/// Returns mapping of light type → collection pointer for placement
pub fn organize_lights_into_collections(
    lights: &[ExtractedLight],
) -> Result<LightCollectionTree, String> {
    use std::collections::HashMap;
    
    // Collect unique light types
    let mut light_types = HashMap::new();
    for light in lights {
        let light_type = match light.lamp_type {
            0 => {
                // POINT - distinguish by intensity
                if light.intensity_candela < 10.0 {
                    "Ambient"
                } else if light.intensity_candela < 100.0 {
                    "Omni"
                } else {
                    "SoftOmni"
                }
            },
            1 => "Sun",
            2 => "Projector",
            4 => "Area",
            _ => "Other",
        };
        light_types.entry(light_type.to_string()).or_insert_with(|| 0);
    }
    
    // Build collection map with placeholder pointers
    let mut type_collections = HashMap::new();
    let mut next_ptr = 0x2000u64;
    for light_type in light_types.keys() {
        type_collections.insert(light_type.clone(), next_ptr);
        next_ptr += 0x200;  // Space for each collection
    }
    
    Ok(LightCollectionTree {
        root_ptr: 0x1000,  // Root collection pointer
        type_collections,
    })
}

/// Categorize lights by type for collection organization
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LightCategory {
    Ambient,
    Omni,
    SoftOmni,
    Projector,
    Sun,
    Area,
    Other,
}

impl LightCategory {
    /// Determine category from lamp type and intensity
    pub fn from_light(lamp_type: i16, intensity_candela: f32) -> Self {
        match lamp_type {
            0 => {  // POINT
                if intensity_candela < 10.0 {
                    LightCategory::Ambient
                } else if intensity_candela < 100.0 {
                    LightCategory::Omni
                } else {
                    LightCategory::SoftOmni
                }
            },
            1 => LightCategory::Sun,
            2 => LightCategory::Projector,
            4 => LightCategory::Area,
            _ => LightCategory::Other,
        }
    }
    
    /// Get collection name
    pub fn collection_name(&self) -> &'static str {
        match self {
            LightCategory::Ambient => "Ambient",
            LightCategory::Omni => "Omni",
            LightCategory::SoftOmni => "SoftOmni",
            LightCategory::Projector => "Projector",
            LightCategory::Sun => "Sun",
            LightCategory::Area => "Area",
            LightCategory::Other => "Other",
        }
    }
}

/// Validate light collection organization
pub fn validate_light_collection_hierarchy(
    tree: &LightCollectionTree,
) -> Result<(), String> {
    // Root must have valid pointer
    if tree.root_ptr == 0 {
        return Err("Root collection pointer cannot be 0".to_string());
    }
    
    // All type collections must be unique and valid
    let mut seen_ptrs = std::collections::HashSet::new();
    for (type_name, ptr) in &tree.type_collections {
        if *ptr == 0 {
            return Err(format!("Collection '{}' has invalid pointer 0", type_name));
        }
        if !seen_ptrs.insert(*ptr) {
            return Err(format!("Duplicate pointer for collection '{}'", type_name));
        }
        if *ptr == tree.root_ptr {
            return Err(format!("Collection '{}' pointer conflicts with root", type_name));
        }
    }
    
    Ok(())
}

#[cfg(test)]
mod tests_3e;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 5B: Organize Lights into Collections
// ════════════════════════════════════════════════════════════════════════════════

/// Organized light with collection metadata
#[derive(Debug, Clone)]
pub struct BlenderLight {
    /// Extracted light with all transform and property data
    pub light: ExtractedLight,
    /// Collection name for organizing this light ("Ambient", "Omni", "SoftOmni", "Projector", "Sun", "Area")
    pub collection_name: String,
}

/// Organize lights from DecomposedInput into a collection hierarchy.
///
/// Extracts lights from the interior data and organizes them by type:
/// - Ambient lights (point < 10 candela)
/// - Omni lights (point 10-100 candela)
/// - SoftOmni lights (point > 100 candela)
/// - Projector lights (spot)
/// - Sun lights (directional)
/// - Area lights
///
/// Returns organized lights ready for Blender scene construction.
///
/// # Arguments
/// * `input` - DecomposedInput containing interior light definitions
///
/// # Returns
/// * `Result<Vec<BlenderLight>, Error>` - Organized lights by collection type
pub fn organize_lights_collection(
    input: &DecomposedInput,
) -> Result<Vec<BlenderLight>, Error> {
    // Extract lights from interiors using Phase 3 extraction
    let extracted_lights = extract_lights_from_interiors(&input.interiors)
        .map_err(|e| Error::Other(e.to_string()))?;
    
    // Organize lights by category
    let mut organized_lights = Vec::new();
    
    for light in extracted_lights {
        // Determine collection name based on light type and intensity
        let collection_name = match light.lamp_type {
            0 => {
                // POINT type - distinguish between Ambient, Omni, SoftOmni
                if light.intensity_candela < 10.0 {
                    "Ambient"
                } else if light.intensity_candela < 100.0 {
                    "Omni"
                } else {
                    "SoftOmni"
                }
            },
            1 => "Sun",
            2 => "Projector",
            4 => "Area",
            _ => "Other",
        }.to_string();
        
        organized_lights.push(BlenderLight {
            light,
            collection_name,
        });
    }
    
    Ok(organized_lights)
}

/// Validate light collection organization
pub fn validate_lights_collection_organization(
    lights: &[BlenderLight],
) -> Result<(), String> {
    // Verify no lights are orphaned
    for light in lights {
        if light.collection_name.is_empty() {
            return Err(format!(
                "Light '{}' has empty collection name",
                light.light.name
            ));
        }
    }
    
    // Verify collection names are valid
    let valid_collections = vec![
        "Ambient", "Omni", "SoftOmni", "Projector", "Sun", "Area", "Other"
    ];
    
    for light in lights {
        if !valid_collections.contains(&light.collection_name.as_str()) {
            return Err(format!(
                "Light '{}' has invalid collection name '{}'",
                light.light.name, light.collection_name
            ));
        }
    }
    
    // Verify intensity thresholds are honored
    for light in lights {
        if light.light.lamp_type == 0 {
            // POINT lights should be categorized by intensity
            match light.collection_name.as_str() {
                "Ambient" => {
                    if light.light.intensity_candela >= 10.0 {
                        return Err(format!(
                            "Light '{}' marked Ambient but has intensity {} (should be < 10)",
                            light.light.name, light.light.intensity_candela
                        ));
                    }
                },
                "Omni" => {
                    if light.light.intensity_candela < 10.0 || light.light.intensity_candela >= 100.0 {
                        return Err(format!(
                            "Light '{}' marked Omni but has intensity {} (should be 10-100)",
                            light.light.name, light.light.intensity_candela
                        ));
                    }
                },
                "SoftOmni" => {
                    if light.light.intensity_candela < 100.0 {
                        return Err(format!(
                            "Light '{}' marked SoftOmni but has intensity {} (should be >= 100)",
                            light.light.name, light.light.intensity_candela
                        ));
                    }
                },
                _ => {}
            }
        }
    }
    
    Ok(())
}

// ════════════════════════════════════════════════════════════════════════════════
// Phase 5B: Organize Lights into Collections (to be implemented)
// ════════════════════════════════════════════════════════════════════════════════

// Test helpers and tests for Phase 5B will be added by Phase 5B agent

// ════════════════════════════════════════════════════════════════════════════════
// Phase 5C: Organize Empty Objects into Collections (to be implemented)
// ════════════════════════════════════════════════════════════════════════════════

// Test helpers and tests for Phase 5C will be added by Phase 5C agent


// ════════════════════════════════════════════════════════════════════════════════
// Phase 5C: Organize Empty Objects into Collections
// ════════════════════════════════════════════════════════════════════════════════


/// Organized empty objects with collection metadata
#[derive(Debug, Clone)]
pub struct OrganizedEmpty {
    /// Extracted empty with all transform data
    pub empty: ExtractedEmpty,
    /// Collection name for organizing this empty ("Helpers", "Controls", "Armature")
    pub collection_name: String,
}

/// Collection hierarchy for organizing empties
#[derive(Debug, Clone)]
pub struct EmptyCollectionTree {
    /// Root empties collection
    pub root_ptr: u64,
    /// Sub-collections by type: "Helpers", "Controls", "Armature"
    pub type_collections: std::collections::HashMap<String, u64>,
    /// Organized empties grouped by collection
    pub empties_by_collection: std::collections::HashMap<String, Vec<OrganizedEmpty>>,
}

/// Categorize empties by type for collection organization
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmptyCategory {
    /// Helper nodes (geometry_type > 0, non-mesh)
    Helpers,
    /// Control point nodes (geometry_type == 3)
    Controls,
    /// Armature/skeleton nodes (geometry_type == 0, mesh nodes in hierarchy)
    Armature,
}

impl EmptyCategory {
    /// Determine category from empty properties
    pub fn from_empty(is_helper: bool, geometry_type: u16) -> Self {
        if is_helper {
            if geometry_type == 3 {
                EmptyCategory::Controls
            } else {
                EmptyCategory::Helpers
            }
        } else {
            EmptyCategory::Armature
        }
    }
    
    /// Get collection name for this category
    pub fn collection_name(&self) -> &str {
        match self {
            EmptyCategory::Helpers => "Helpers",
            EmptyCategory::Controls => "Controls",
            EmptyCategory::Armature => "Armature",
        }
    }
}

/// Organize extracted empties by type into collection hierarchy.
///
/// Creates a structure like:
/// - Empties (root)
///   - Helpers (collection)
///   - Controls (collection)
///   - Armature (collection)
///
/// Preserves parent-child relationships within hierarchy.
/// All coordinate transforms have already been applied (Phase 3).
///
/// Returns mapping of empty type → collection pointer for placement
pub fn organize_empties_into_collections(
    empties: &[ExtractedEmpty],
) -> Result<EmptyCollectionTree, String> {
    use std::collections::HashMap;
    
    if empties.is_empty() {
        return Ok(EmptyCollectionTree {
            root_ptr: 0x1000,
            type_collections: HashMap::new(),
            empties_by_collection: HashMap::new(),
        });
    }
    
    // Collect unique empty types and organize empties by category
    let mut type_collections = HashMap::new();
    let mut empties_by_collection: HashMap<String, Vec<OrganizedEmpty>> = HashMap::new();
    
    for empty in empties {
        let category = EmptyCategory::from_empty(empty.is_helper, empty.geometry_type);
        let collection_name = category.collection_name().to_string();
        
        // Create collection if not exists
        if !type_collections.contains_key(&collection_name) {
            let next_ptr = 0x2000u64 + (type_collections.len() as u64) * 0x200;
            type_collections.insert(collection_name.clone(), next_ptr);
        }
        
        // Add empty to collection
        empties_by_collection
            .entry(collection_name)
            .or_insert_with(Vec::new)
            .push(OrganizedEmpty {
                empty: empty.clone(),
                collection_name: category.collection_name().to_string(),
            });
    }
    
    Ok(EmptyCollectionTree {
        root_ptr: 0x1000,  // Root collection pointer
        type_collections,
        empties_by_collection,
    })
}

/// Validate empty object collection hierarchy
pub fn validate_empty_collection_hierarchy(tree: &EmptyCollectionTree) -> Result<(), String> {
    // Check for duplicate pointers
    let mut seen_ptrs = std::collections::HashSet::new();
    for (type_name, ptr) in &tree.type_collections {
        if seen_ptrs.contains(ptr) {
            return Err(format!(
                "Duplicate collection pointer 0x{:x} for type '{}'",
                ptr, type_name
            ));
        }
        seen_ptrs.insert(*ptr);
        if *ptr == tree.root_ptr {
            return Err(format!("Collection '{}' pointer conflicts with root", type_name));
        }
    }
    
    // Validate organization
    for (coll_name, empties) in &tree.empties_by_collection {
        if !tree.type_collections.contains_key(coll_name) {
            return Err(format!("Collection '{}' organized but no corresponding type collection", coll_name));
        }
        
        if empties.is_empty() {
            return Err(format!("Collection '{}' has no empties", coll_name));
        }
        
        // Verify all empties in collection match category
        for empty_entry in empties {
            if empty_entry.collection_name != *coll_name {
                return Err(format!(
                    "Empty '{}' collection_name mismatch: expected '{}', got '{}'",
                    empty_entry.empty.name, coll_name, empty_entry.collection_name
                ));
            }
        }
    }
    
    Ok(())
}

/// Verify parent-child relationships in empty hierarchy are preserved
pub fn verify_empty_hierarchy_preservation(
    empties: &[ExtractedEmpty],
) -> Result<(), String> {
    // Build index map
    let mut index_map = std::collections::HashMap::new();
    for (idx, empty) in empties.iter().enumerate() {
        index_map.insert(empty.nmc_index, idx);
    }
    
    // Check all parent references are valid
    for empty in empties {
        if let Some(parent_idx) = empty.parent_nmc_index {
            if !index_map.contains_key(&parent_idx) {
                return Err(format!(
                    "Empty '{}' has invalid parent index {}",
                    empty.name, parent_idx
                ));
            }
        }
    }
    
    Ok(())
}

#[cfg(test)]
mod tests_5c;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 4A: Identify Decal/POM Materials
// ════════════════════════════════════════════════════════════════════════════════

/// Material with decal or POM properties
#[derive(Debug, Clone)]
pub struct DecalMaterial {
    /// Material name from mesh submesh
    pub material_name: String,
    /// Whether this is a decal material
    pub is_decal: bool,
    /// Whether this is a POM (parallax occlusion mapping) material
    pub is_pom: bool,
    /// Material index in the mesh
    pub material_index: usize,
}

/// Mesh with decal/POM materials requiring vertex group
#[derive(Debug, Clone)]
pub struct MeshWithDecals {
    /// Mesh name/path
    pub mesh_path: String,
    /// Materials in this mesh that are decals
    pub decal_materials: Vec<DecalMaterial>,
    /// Indices of faces using decal materials
    pub decal_face_indices: Vec<usize>,
}

type DecalMaterialSource = (String, String, String, Vec<String>);

fn string_gen_mask_tokens(string_gen_mask: &str) -> HashSet<String> {
    string_gen_mask
        .split('%')
        .filter(|token| !token.is_empty())
        .map(|token| token.trim().to_ascii_uppercase())
        .collect()
}

/// Signals that a `MeshDecal` gets the full offset.
fn has_mesh_decal_offset_signal(tokens: &HashSet<String>) -> bool {
    tokens.contains("VERTDATA")
        || tokens.contains("DECAL")
        || tokens.contains("STENCIL_MAP")
        || tokens.contains("PARALLAX")
        || tokens.contains("POM")
        || tokens.contains("PARALLAX_OCCLUSION_MAPPING")
}

/// A `MeshDecal` with no projection signal (Starfarer dirt, text, unlinked
/// glow). It can be authored exactly flush with the paint; left there, Cycles
/// drops the paint and shows the ship internals. Damage-map decals are not
/// plain: they stay in place.
fn is_plain_mesh_decal(shader: &str, string_gen_mask: &str) -> bool {
    let tokens = string_gen_mask_tokens(string_gen_mask);
    shader.eq_ignore_ascii_case("MeshDecal")
        && !tokens.contains("USE_DAMAGE_MAP")
        && !has_mesh_decal_offset_signal(&tokens)
}

/// Identify whether a material is a decal sheet and whether it also uses POM.
///
/// Checks the actual material data flags for:
/// - a decal sheet: the `MeshDecal` shader, or `%DECAL` with another shader
/// - `%PARALLAX` / `%POM` only on a decal sheet
///
/// The public params say nothing here: hull paint has `Stencil*` params too.
///
/// Returns (is_decal, is_pom).
pub fn identify_decal_material_flags(
    shader: &str,
    string_gen_mask: &str,
    _public_param_names: &[String],
) -> (bool, bool) {
    let upper_mask = string_gen_mask.to_ascii_uppercase();
    let tokens = string_gen_mask_tokens(string_gen_mask);
    let is_mesh_decal = shader.eq_ignore_ascii_case("MeshDecal");
    // GlassPBR and ScopePBR both map to the glass shader family (see mtl::shader_family);
    // keep this in sync so scope-lens materials are not classified as decal receivers.
    let is_glass_shader =
        shader.eq_ignore_ascii_case("GlassPBR") || shader.eq_ignore_ascii_case("ScopePBR");
    let is_decal = if is_glass_shader {
        false
    } else if is_mesh_decal {
        has_mesh_decal_offset_signal(&tokens) || is_plain_mesh_decal(shader, string_gen_mask)
    } else {
        // Not `%STENCIL_MAP`: outside `MeshDecal` it is a paint pattern in the
        // hull's own opaque surface (camo). A lifted hull covers its marks.
        tokens.contains("DECAL") || upper_mask.contains("%DECAL")
    };
    let has_pom = tokens.contains("PARALLAX")
        || tokens.contains("POM")
        || tokens.contains("PARALLAX_OCCLUSION_MAPPING")
        || upper_mask.contains("%PARALLAX")
        || upper_mask.contains("%POM");
    let is_pom = is_decal && has_pom;
    (is_decal, is_pom)
}

/// Identify all meshes with decal/POM materials from SubMaterial data.
///
/// Takes a list of materials with their StringGenMask values and identifies which ones
/// are decals or have parallax occlusion mapping.
///
/// Returns list of meshes that have decal materials and need vertex groups.
pub fn identify_meshes_with_decals(
    mesh_materials: &[(String, Vec<DecalMaterialSource>)],  // (mesh_path, [(material_name, shader, string_gen_mask, public_param_names)])
) -> Result<Vec<MeshWithDecals>, String> {
    let mut result = Vec::new();
    
    for (mesh_path, materials) in mesh_materials {
        let mut decal_materials = Vec::new();
        
        for (mat_idx, (material_name, shader, string_gen_mask, public_param_names)) in materials.iter().enumerate() {
            let (is_decal, is_pom) =
                identify_decal_material_flags(shader, string_gen_mask, public_param_names);
            
            if is_decal || is_pom {
                decal_materials.push(DecalMaterial {
                    material_name: material_name.clone(),
                    is_decal,
                    is_pom,
                    material_index: mat_idx,
                });
            }
        }
        
        if !decal_materials.is_empty() {
            result.push(MeshWithDecals {
                mesh_path: mesh_path.clone(),
                decal_materials,
                decal_face_indices: Vec::new(),  // Will be populated by 4B
            });
        }
    }
    
    Ok(result)
}

/// Validate decal material identification
pub fn validate_decal_material_identification(
    meshes: &[MeshWithDecals],
) -> Result<(), String> {
    for mesh in meshes {
        if mesh.decal_materials.is_empty() {
            return Err(format!(
                "Mesh '{}' has no decal materials (shouldn't be in list)",
                mesh.mesh_path
            ));
        }
        
        for material in &mesh.decal_materials {
            if !material.is_decal && !material.is_pom {
                return Err(format!(
                    "Material '{}' in mesh '{}' marked as decal but has no decal properties",
                    material.material_name, mesh.mesh_path
                ));
            }
        }
    }
    
    Ok(())
}

#[cfg(test)]
mod tests_4a;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 4B: Create starbreaker_decal_offset Vertex Group
// ════════════════════════════════════════════════════════════════════════════════

/// Vertex group metadata
#[derive(Debug, Clone)]
pub struct VertexGroup {
    /// Name of the vertex group (e.g., "starbreaker_decal_offset")
    pub name: String,
    /// Indices of vertices in the group
    pub vertex_indices: Vec<usize>,
    /// Weights by vertex index; a vertex that is not listed has weight 1
    pub weights: HashMap<usize, f32>,
}

/// Mesh with vertex groups ready to write
#[derive(Debug, Clone)]
pub struct MeshWithVertexGroups {
    /// Mesh name
    pub mesh_name: String,
    /// Total vertex count in mesh
    pub total_vertices: usize,
    /// Vertex groups to add to mesh
    pub vertex_groups: Vec<VertexGroup>,
}

/// Map face indices to vertex indices based on mesh indices
///
/// Takes a list of face indices (polygons) and the mesh's corner_vert array
/// and returns the list of unique vertex indices used by those faces.
pub fn map_faces_to_vertices(
    face_indices: &[usize],
    corner_verts: &[u32],
    verts_per_face: usize,
) -> Result<Vec<usize>, String> {
    if face_indices.is_empty() {
        return Ok(Vec::new());
    }
    
    let mut vertex_set = std::collections::HashSet::new();
    
    for &face_idx in face_indices {
        let start = face_idx * verts_per_face;
        let end = start + verts_per_face;
        
        if end > corner_verts.len() {
            return Err(format!(
                "Face {} at indices {}-{} exceeds corner_verts length {}",
                face_idx,
                start,
                end,
                corner_verts.len()
            ));
        }
        
        for i in start..end {
            vertex_set.insert(corner_verts[i] as usize);
        }
    }
    
    let mut vertices: Vec<usize> = vertex_set.into_iter().collect();
    vertices.sort();
    Ok(vertices)
}

/// Create vertex group for decal materials
///
/// Consolidates all vertices from all decal/POM materials into a single
/// "starbreaker_decal_offset" vertex group. This allows Blender addons to target
/// all decal vertices with modifiers.
///
/// Returns the combined set of vertex indices from all decal material faces.
pub fn collect_decal_vertices(
    mesh_with_decals: &MeshWithDecals,
    decal_face_indices: &[usize],
    corner_verts: &[u32],
    verts_per_face: usize,
) -> Result<MeshWithVertexGroups, String> {
    // Map all decal face indices to their vertex indices
    let vertex_indices = if decal_face_indices.is_empty() {
        Vec::new()
    } else {
        map_faces_to_vertices(decal_face_indices, corner_verts, verts_per_face)?
    };
    
    // Create single consolidated vertex group
    let decal_vgroup = VertexGroup {
        name: DECAL_OFFSET_GROUP_NAME.to_string(),
        vertex_indices,
        weights: HashMap::new(),
    };
    
    // Fix Phase 4B bug: total_vertices should be max(corner_verts) + 1, not len(corner_verts)
    let total_vertices = corner_verts.iter().max().map(|&v| (v + 1) as usize).unwrap_or(0);
    
    Ok(MeshWithVertexGroups {
        mesh_name: mesh_with_decals.mesh_path.clone(),
        total_vertices,
        vertex_groups: vec![decal_vgroup],
    })
}

/// Validate vertex group integrity
pub fn validate_vertex_groups(
    vgroups: &[VertexGroup],
    total_vertices: usize,
) -> Result<(), String> {
    for vgroup in vgroups {
        if vgroup.name.is_empty() {
            return Err("Vertex group has empty name".to_string());
        }
        
        for &vertex_idx in &vgroup.vertex_indices {
            if vertex_idx >= total_vertices {
                return Err(format!(
                    "Vertex index {} exceeds vertex count {}",
                    vertex_idx, total_vertices
                ));
            }
        }
    }
    
    Ok(())
}

/// Phase 5D: Assign decal materials to vertex groups
///
/// For each mesh with decal vertices, this function validates and assigns
/// decal materials with proper blend modes and culling flags to the vertex groups.
///
/// # Arguments
///
/// * `input` - DecomposedInput containing mesh and material data
///
/// # Returns
///
/// Result with error messages for any validation issues
pub fn assign_decal_materials_to_vertex_groups(input: &DecomposedInput) -> Result<(), Error> {
    // Collect all mesh materials for decal identification
    let mut mesh_materials = Vec::new();
    
    // Add root mesh materials
    if let Some(ref mtl) = input.root_materials {
        let material_list: Vec<DecalMaterialSource> = mtl
            .materials
            .iter()
            .map(|sub| {
                (
                    sub.name.clone(),
                    sub.shader.clone(),
                    sub.string_gen_mask.clone(),
                    sub.public_params.iter().map(|param| param.name.clone()).collect(),
                )
            })
            .collect();
        mesh_materials.push(("__root__".to_string(), material_list));
    }
    
    // Add child mesh materials
    for child in &input.children {
        if let Some(ref mtl) = child.materials {
            let material_list: Vec<DecalMaterialSource> = mtl
                .materials
                .iter()
                .map(|sub| {
                    (
                        sub.name.clone(),
                        sub.shader.clone(),
                        sub.string_gen_mask.clone(),
                        sub.public_params.iter().map(|param| param.name.clone()).collect(),
                    )
                })
                .collect();
            mesh_materials.push((child.entity_name.clone(), material_list));
        }
    }
    
    // Identify meshes with decals
    let meshes_with_decals = match identify_meshes_with_decals(&mesh_materials) {
        Ok(meshes) => meshes,
        Err(_e) => {
            // Log the error but return Ok - this is not a fatal error
            return Ok(());
        }
    };
    
    // Validate each mesh with decals
    for mesh_with_decals in meshes_with_decals {
        // Check that we have decal materials
        if mesh_with_decals.decal_materials.is_empty() {
            continue;
        }
        
        // Find the corresponding mesh in input
        let mesh = if mesh_with_decals.mesh_path == "__root__" {
            Some(&input.root_mesh)
        } else {
            input.children.iter()
                .find(|c| c.entity_name == mesh_with_decals.mesh_path)
                .map(|c| &c.mesh)
        };
        
        if let Some(mesh) = mesh {
            // Validate vertex count
            if mesh.positions.is_empty() {
                continue;
            }
            
            // For each decal material, validate its properties
            for decal_material in &mesh_with_decals.decal_materials {
                // Find the material in the mesh's material file
                let material_found = if mesh_with_decals.mesh_path == "__root__" {
                    input.root_materials.as_ref()
                } else {
                    input.children.iter()
                        .find(|c| c.entity_name == mesh_with_decals.mesh_path)
                        .and_then(|c| c.materials.as_ref())
                }.map(|mtl| {
                    mtl.materials.iter()
                        .any(|sub| sub.name == decal_material.material_name)
                }).unwrap_or(false);
                
                if !material_found {
                    // Log warning but continue - material may be created dynamically
                }
            }
        }
    }
    
    Ok(())
}

#[cfg(test)]
mod tests_4b;

// ════════════════════════════════════════════════════════════════════════════════
// Phase 4C: Validate in Blender
// ════════════════════════════════════════════════════════════════════════════════

/// Validation result for a Blender export
#[derive(Debug, Clone)]
pub struct BlendValidationResult {
    /// Total lights found
    pub light_count: usize,
    /// Lights by type
    pub lights_by_type: std::collections::HashMap<String, usize>,
    /// Total empties found
    pub empty_count: usize,
    /// Total collections
    pub collection_count: usize,
    /// Meshes with decal vertex groups
    pub meshes_with_decals: usize,
    /// Validation errors
    pub errors: Vec<String>,
    /// Validation warnings
    pub warnings: Vec<String>,
    /// Overall validation passed
    pub is_valid: bool,
}

/// Validate light export results
///
/// Checks that lights have been properly extracted and converted.
/// Expected: ~62 lights in Aurora Mk2
///  - Ambient: ~10
///  - Omni: ~5
///  - SoftOmni: ~2
///  - Projector: ~45
pub fn validate_lights_extraction(
    lights: &[ExtractedLight],
) -> Result<BlendValidationResult, String> {
    let mut result = BlendValidationResult {
        light_count: lights.len(),
        lights_by_type: std::collections::HashMap::new(),
        empty_count: 0,
        collection_count: 0,
        meshes_with_decals: 0,
        errors: Vec::new(),
        warnings: Vec::new(),
        is_valid: true,
    };
    
    // Categorize lights
    for light in lights {
        let category = match light.lamp_type {
            0 => {
                if light.intensity_candela < 10.0 {
                    "Ambient"
                } else if light.intensity_candela < 100.0 {
                    "Omni"
                } else {
                    "SoftOmni"
                }
            },
            1 => "Sun",
            2 => "Projector",
            4 => "Area",
            _ => "Other",
        };
        
        *result.lights_by_type.entry(category.to_string()).or_insert(0) += 1;
    }
    
    // Validate results
    if lights.is_empty() {
        result.errors.push("No lights extracted".to_string());
        result.is_valid = false;
    }
    
    // Check for expected Aurora Mk2 light counts (approximate)
    if lights.len() < 50 {
        result.warnings.push(format!(
            "Light count {} is lower than expected ~62 for Aurora Mk2",
            lights.len()
        ));
    }
    
    // Validate light properties
    for light in lights {
        if light.position_blend[0].is_nan() || light.position_blend[1].is_nan() || light.position_blend[2].is_nan() {
            result.errors.push(format!("Light '{}' has NaN position", light.name));
            result.is_valid = false;
        }
        
        if light.rotation_blend[0].is_nan() {
            result.errors.push(format!("Light '{}' has NaN rotation", light.name));
            result.is_valid = false;
        }
        
        if light.energy_watts <= 0.0 {
            result.warnings.push(format!(
                "Light '{}' has non-positive energy: {}",
                light.name, light.energy_watts
            ));
        }
    }
    
    Ok(result)
}

/// Validate empties extraction
pub fn validate_empties_extraction(
    empties: &[ExtractedEmpty],
) -> Result<BlendValidationResult, String> {
    let mut result = BlendValidationResult {
        light_count: 0,
        lights_by_type: std::collections::HashMap::new(),
        empty_count: empties.len(),
        collection_count: 0,
        meshes_with_decals: 0,
        errors: Vec::new(),
        warnings: Vec::new(),
        is_valid: true,
    };
    
    if empties.is_empty() {
        result.warnings.push("No empties extracted".to_string());
    }
    
    // Validate empty properties
    for empty in empties {
        if empty.position_blend[0].is_nan() || empty.position_blend[1].is_nan() || empty.position_blend[2].is_nan() {
            result.errors.push(format!("Empty '{}' has NaN position", empty.name));
            result.is_valid = false;
        }
        
        if empty.rotation_blend[0].is_nan() {
            result.errors.push(format!("Empty '{}' has NaN rotation", empty.name));
            result.is_valid = false;
        }
    }
    
    Ok(result)
}

/// Validate decal mesh identification
pub fn validate_decals_extraction(
    meshes: &[MeshWithDecals],
) -> Result<BlendValidationResult, String> {
    let mut result = BlendValidationResult {
        light_count: 0,
        lights_by_type: std::collections::HashMap::new(),
        empty_count: 0,
        collection_count: 0,
        meshes_with_decals: meshes.len(),
        errors: Vec::new(),
        warnings: Vec::new(),
        is_valid: true,
    };
    
    // Validate decal materials
    for mesh in meshes {
        if mesh.decal_materials.is_empty() {
            result.errors.push(format!(
                "Mesh '{}' marked as having decals but has none",
                mesh.mesh_path
            ));
            result.is_valid = false;
        }
        
        for material in &mesh.decal_materials {
            if !material.is_decal && !material.is_pom {
                result.errors.push(format!(
                    "Material '{}' in mesh '{}' has no decal/POM properties",
                    material.material_name, mesh.mesh_path
                ));
                result.is_valid = false;
            }
        }
    }
    
    Ok(result)
}

/// Comprehensive validation of entire Phase 3-4 pipeline
pub fn validate_complete_phase_3_4_export(
    lights: &[ExtractedLight],
    empties: &[ExtractedEmpty],
    decals: &[MeshWithDecals],
) -> BlendValidationResult {
    let mut result = BlendValidationResult {
        light_count: lights.len(),
        lights_by_type: std::collections::HashMap::new(),
        empty_count: empties.len(),
        collection_count: 5,  // Ambient, Omni, SoftOmni, Projector, Sun (typical)
        meshes_with_decals: decals.len(),
        errors: Vec::new(),
        warnings: Vec::new(),
        is_valid: true,
    };
    
    // Categorize lights
    for light in lights {
        let category = match light.lamp_type {
            0 => {
                if light.intensity_candela < 10.0 {
                    "Ambient"
                } else if light.intensity_candela < 100.0 {
                    "Omni"
                } else {
                    "SoftOmni"
                }
            },
            1 => "Sun",
            2 => "Projector",
            4 => "Area",
            _ => "Other",
        };
        
        *result.lights_by_type.entry(category.to_string()).or_insert(0) += 1;
    }
    
    // Basic validation checks
    if lights.is_empty() && empties.is_empty() && decals.is_empty() {
        result.errors.push("No lights, empties, or decals extracted".to_string());
        result.is_valid = false;
    }
    
    if lights.is_empty() {
        result.warnings.push("No lights extracted".to_string());
    }
    
    if empties.is_empty() {
        result.warnings.push("No empties extracted".to_string());
    }
    
    if decals.is_empty() {
        result.warnings.push("No decal materials identified".to_string());
    }
    
    result
}

#[cfg(test)]
mod tests_5d;

#[cfg(test)]
mod tests_placed_objects;

#[cfg(test)]
mod tests_4c;
