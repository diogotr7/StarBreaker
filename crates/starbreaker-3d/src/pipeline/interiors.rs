//! Interior mesh discovery, loading, and preloading orchestration.
//!
//! Discovers interior CGF geometry from DataCore (`load_interiors`), builds
//! interior containers from socpak payloads (`build_interiors_from_payloads`),
//! preloads unique CGF meshes in parallel (`preload_interior_meshes`) and their
//! associated texture sets (`preload_interior_textures`); `interior_keeps_rig`
//! says which interior assets keep their NMC rig (a decomposed CGA).
//! `InteriorEntries` holds one entry per geometry and material: a baked
//! placement wears the material it names, not its geometry's. Also contains
//! `tint_palette_hash` (hash for texture cache keys) and
//! `expand_loadout_into_placements` (loadout→interior placement expansion).
//! Placements carry their container entity identity and links, and containers
//! their proximity sensors (resolved in `interior_entities.rs`) and lossless
//! authored projector metadata, separate from renderable placements. A container that
//! is drawn in the ship's frame, or a light group in it, does not hang on its bone, and item
//! ports place the lights of a container only when they fit the hull (`container_frame.rs`);
//! lights that miss their hull nodes by one common vector move by it.
//! Public types: `LoadedInteriors`, `InteriorCgfEntry`, `InteriorContainerData`.

use crate::socpak::light_component::LightResolver;
use std::str::FromStr;

use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use crate::mtl;
use crate::types::{InteriorPlacement, MaterialTextures, UiBinding};

use super::*;

pub(crate) struct LoadedInteriors {
    /// Unique CGF entries (deduplicated by path).
    pub unique_cgfs: Vec<InteriorCgfEntry>,
    /// Per-container data (one per container in the loaded socpak tree; a
    /// socpak with child socpak references expands to its root container plus
    /// one entry per recursively-discovered child socpak).
    pub containers: Vec<InteriorContainerData>,
}

impl Default for LoadedInteriors {
    fn default() -> Self {
        Self {
            unique_cgfs: Vec::new(),
            containers: Vec::new(),
        }
    }
}

/// Metadata for one unique interior CGF (no mesh data).
pub(crate) struct InteriorCgfEntry {
    pub animation_controller: Option<crate::animation::AnimationControllerSource>,
    pub cgf_path: String,
    pub material_path: Option<String>,
    /// What covers the materials that take a cover ([`crate::shader_graph::takes_cover`]).
    pub cover: Option<std::sync::Arc<mtl::SubMaterial>>,
    pub name: String,
}

/// One interior container's placement data.
pub(crate) struct InteriorContainerData {
    pub name: String,
    /// Optional child scene instance that owns this interior container.
    pub parent_entity_name: Option<String>,
    /// Optional source node/bone within the parent scene instance.
    pub parent_node_name: Option<String>,
    /// 4×4 column-major transform positioning this container relative to the hull.
    pub container_transform: [[f32; 4]; 4],
    /// Per-object mesh placements. Loadout-attached children resolve their own
    /// palette from the child entity's SGeometryResourceParams so each gadget
    /// tints independently of the parent socpak's tint palette.
    pub placements: Vec<crate::types::InteriorPlacement>,
    pub lights: Vec<crate::types::LightInfo>,
    /// Baked environment probes, container-local (see `socpak::environment_probe`).
    pub environment_probes: Vec<crate::socpak::environment_probe::EnvironmentProbe>,
    /// Fog volumes, container-local, `params` resolved against the class
    /// record (see `socpak::fog_volume`).
    pub fog_volumes: Vec<crate::socpak::fog_volume::FogVolume>,
    /// Room extents in container-local space (see `socpak::room_volume`).
    pub room_volumes: Vec<crate::socpak::room_volume::RoomVolume>,
    /// Lossless source records, never converted into mesh placements.
    pub projectors: Vec<crate::SceneProjector>,
    /// Explicit source refusals; these never discard unrelated geometry.
    pub projector_refusals: Vec<crate::SceneProjectorRefusal>,
    /// Tint palette resolved from the socpak's IncludedObjects tint_palette_paths.
    pub palette: Option<mtl::TintPalette>,
    /// Proximity sensors (walk-up triggers) of this container.
    pub proximity_sensors: Vec<super::interior_entities::ProximitySensor>,
}

/// Discovery pass: parse socpaks to find unique CGF paths and placements.
/// No mesh data is loaded — that happens JIT during GLB packing.
/// Without `opts.include_interior` only exterior containers are returned.
pub(crate) fn load_interiors(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    opts: &ExportOptions,
    light_resolver: &mut LightResolver<'_, '_>,
) -> LoadedInteriors {
    use crate::socpak;

    let containers = socpak::query_object_containers(db, record);
    if containers.is_empty() {
        return LoadedInteriors::default();
    }

    log::info!("Discovering {} interior containers...", containers.len());

    let mut payloads = Vec::new();
    let root_entity_name = db.resolve_string2(record.name_offset).to_string();
    let root_geom_compiled = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
        )
        .ok();
    let root_geometry_path = root_geom_compiled
        .as_ref()
        .and_then(|path| db.query_single::<String>(path, record).ok().flatten())
        .unwrap_or_default();
    let root_nmc = (!root_geometry_path.is_empty())
        .then(|| load_nmc_for_cgf(p4k, &root_geometry_path))
        .flatten();
    let container_instances: Vec<_> = containers
        .iter()
        .filter(|container| socpak_included(opts, &container.file_name))
        .map(|container| {
            let helper_transform =
                resolve_nmc_helper_transform(root_nmc.as_ref(), container.bone_name.as_deref());
            let container_transform = compose_helper_relative_container_transform(
                container.offset_position,
                container.offset_rotation,
                helper_transform,
            );
            let reference_transform = compose_root_container_transform(
                container.offset_position,
                container.offset_rotation,
                helper_transform,
            );
            let parent_entity_name = helper_transform
                .and(container.bone_name.as_ref().filter(|name| !name.is_empty()))
                .map(|_| root_entity_name.clone());
            let parent_node_name = helper_transform
                .and(container.bone_name.as_ref().filter(|name| !name.is_empty()).cloned());
            (
                container,
                container_transform,
                reference_transform,
                parent_entity_name,
                parent_node_name,
                helper_transform,
            )
        })
        .collect();
    let mut root_item_port_reference_candidates: std::collections::HashMap<String, Vec<[[f32; 4]; 4]>> =
        std::collections::HashMap::new();
    for (container, _, reference_transform, _, _, _) in &container_instances {
        root_item_port_reference_candidates
            .entry(container.file_name.to_ascii_lowercase())
            .or_default()
            .push(*reference_transform);
    }
    for (container, container_transform, _, parent_entity_name, parent_node_name, helper_transform) in
        &container_instances
    {
        let reference_candidates = root_item_port_reference_candidates
            .get(&container.file_name.to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let load = |reference_candidates: &[[[f32; 4]; 4]]| {
            socpak::load_interior_tree_from_socpak_filtered_with_progress(
                p4k,
                &container.file_name,
                *container_transform,
                glam::Mat4::IDENTITY.to_cols_array_2d(),
                reference_candidates,
                opts.socpak_path_filter.as_ref(),
                &mut |_| {},
            )
        };
        // The bone of a container that is drawn in the ship's frame. Its content is
        // placed already, so it does not hang on that bone, and its linked item
        // ports (loaded again for this) are in the ship's frame too.
        let mut unused_bone = None;
        // Or the bone at the origin of a hull part, whose container only partly
        // hangs on it, with the hull and the name of that part.
        let mut part_bone = None;
        let tree = load(reference_candidates).and_then(|tree| {
            if let (Some(bone), Some(root), Some(hull)) = (*helper_transform, tree.first(), root_nmc.as_ref())
                && bone.w_axis.truncate().length() > BONE_AT_ORIGIN_EPSILON
                && container_frame::drawn_in_owner_frame(&root.lights, hull, bone)
            {
                let name = container.bone_name.as_deref().unwrap_or_default();
                match container_frame::part_with_origin_at(hull, name) {
                    Some(part) => part_bone = Some((bone, hull, part)),
                    None => unused_bone = Some(bone),
                }
            }
            if unused_bone.is_some() { load(&[mat4_to_array(glam::Mat4::IDENTITY)]) } else { Ok(tree) }
        });
        match tree {
            Ok(mut tree_payloads) => {
                let hangs_on_bone = unused_bone.is_none();
                apply_root_container_parenting(
                    &mut tree_payloads,
                    parent_entity_name.clone().filter(|_| hangs_on_bone),
                    parent_node_name.clone().filter(|_| hangs_on_bone),
                    true,
                );
                let glow_node = |cgf_path: &str, node: &str| {
                    container_frame::node_position(&load_nmc_for_cgf(p4k, cgf_path)?, node)
                };
                if let (Some(bone), Some(root)) = (unused_bone, tree_payloads.first_mut()) {
                    log::info!("'{}' is drawn in the ship's frame, not at its bone", container.file_name);
                    container_frame::seat_linked_brushes(root, bone, glow_node);
                }
                if let (Some((bone, hull, part)), Some(root)) = (part_bone, tree_payloads.first_mut()) {
                    log::info!("only the lights of '{part}' in '{}' hang on its bone", container.file_name);
                    container_frame::seat_groups_of_other_parts(root, hull, part, bone, glow_node);
                }
                // Only the container authored directly on the entity: its item ports are
                // in that entity's frame, and only when they fit its hull nodes. All other
                // lights keep their `.soc` placement.
                if let Some((root, hull)) = tree_payloads.first_mut().zip(root_nmc.as_ref()) {
                    let owner_from_container = root_container_owner_transform(
                        helper_transform.filter(|_| hangs_on_bone),
                        root.container_transform,
                    );
                    if container_frame::ports_place_groups(&root.lights, hull, owner_from_container) {
                        log::info!("the item ports of '{}' place its lights", container.file_name);
                        socpak::light_anchor::anchor_group_lights_to_item_ports(
                            &mut root.lights,
                            owner_from_container,
                        );
                    } else if let Some(miss) =
                        container_frame::common_node_miss(&root.lights, hull, owner_from_container)
                    {
                        log::info!("the lights of '{}' move by {miss} to their hull nodes", container.file_name);
                        socpak::light_anchor::shift_lights(
                            &mut root.lights,
                            owner_from_container.inverse().transform_vector3(miss),
                        );
                    }
                }
                retain_requested_containers(&mut tree_payloads, opts.include_interior);
                payloads.append(&mut tree_payloads);
            }
            Err(e) => log::warn!("failed to load {}: {e}", container.file_name),
        }
    }

    let mut loaded = build_interiors_from_payloads(
        db,
        p4k,
        &payloads,
        opts.include_lights,
        opts.lod_level,
        light_resolver,
    );
    let removed = remove_root_geometry_duplicate_interior_placements(
        &mut loaded,
        &root_entity_name,
        &root_geometry_path,
    );
    if removed > 0 {
        log::info!(
            "Skipped {removed} root-geometry duplicate interior placement(s) for '{}'",
            root_geometry_path
        );
    }
    loaded
}

pub(crate) fn helper_node_name_matches(node_name: &str, helper_name: &str) -> bool {
    let node_name = node_name.to_ascii_lowercase();
    let helper_name = helper_name.to_ascii_lowercase();
    node_name == helper_name || node_name.ends_with(&format!("_{helper_name}"))
}

fn interior_container_name_key(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .strip_suffix(".socpak")
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn normalize_geometry_path_key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn remove_root_geometry_duplicate_interior_placements(
    interiors: &mut LoadedInteriors,
    root_entity_name: &str,
    root_geometry_path: &str,
) -> usize {
    let root_key = normalize_geometry_path_key(root_geometry_path);
    if root_key.is_empty() {
        return 0;
    }

    let mut removed = 0usize;
    for container in &mut interiors.containers {
        // Only skip containers attached to a *child* entity, whose placements
        // live in the child's frame. A container parented to the root entity
        // itself — the ship's own interior attached at a hull helper bone such
        // as `hardpoint_interior_oc` (e.g. the RSI Aurora Mk2 cabin) — must
        // still have the root exterior hull stripped: that hull is a baked
        // occluder/visarea shell, never real interior geometry, and is already
        // rendered as the exterior.
        if container
            .parent_entity_name
            .as_deref()
            .is_some_and(|parent| parent != root_entity_name)
        {
            continue;
        }
        container.placements.retain(|placement| {
            let duplicate = interiors
                .unique_cgfs
                .get(placement.mesh_index)
                .is_some_and(|entry| normalize_geometry_path_key(&entry.cgf_path) == root_key);
            if duplicate {
                removed += 1;
            }
            !duplicate
        });
    }

    if removed == 0 {
        return 0;
    }

    let mut used_indices = std::collections::HashSet::<usize>::new();
    for container in &interiors.containers {
        for placement in &container.placements {
            used_indices.insert(placement.mesh_index);
        }
    }

    let mut remap = std::collections::HashMap::<usize, usize>::new();
    let mut compact = Vec::new();
    for (old_index, entry) in interiors.unique_cgfs.iter().enumerate() {
        if used_indices.contains(&old_index) {
            let new_index = compact.len();
            remap.insert(old_index, new_index);
            compact.push(InteriorCgfEntry {
                animation_controller: entry.animation_controller.clone(),
                cgf_path: entry.cgf_path.clone(),
                material_path: entry.material_path.clone(),
                cover: entry.cover.clone(),
                name: entry.name.clone(),
            });
        }
    }

    for container in &mut interiors.containers {
        for placement in &mut container.placements {
            if let Some(new_index) = remap.get(&placement.mesh_index).copied() {
                placement.mesh_index = new_index;
            }
        }
    }
    interiors.unique_cgfs = compact;

    removed
}

/// Owner-entity-from-container transform of a root container instance: the
/// container's final transform under the helper it is parented to, if any.
fn root_container_owner_transform(
    helper_transform: Option<glam::Mat4>,
    container_transform: [[f32; 4]; 4],
) -> glam::Mat4 {
    helper_transform.unwrap_or(glam::Mat4::IDENTITY) * mat4_from_array(&container_transform)
}

/// Largest distance (m) from the origin at which a bone still counts as being
/// there: the noise of the exported hull nodes.
pub(super) const BONE_AT_ORIGIN_EPSILON: f32 = 1.5e-2;

/// Container transform of an objectContainer row, relative to its bone.
///
/// The `Offset` of a row is in the ship's frame, not in the bone's. Scan of
/// every `SVehicleObjectContainerParams` row (WOR-3477, 4,934 rows): on a bone
/// away from the origin the offset restates the bone (3,339 rows), is zero, or
/// is out of date (the Constellation Phoenix and Taurus rows still have the
/// Andromeda's values, but their containers fit their rooms only at the bone).
/// So there the bone is the whole placement. On a bone at the origin, or with
/// no bone, the offset is the placement (the rear lights of the Hull C).
///
/// The offset rotation never applies under a bone: the socpak content is
/// authored in the bone's orientation already (WOR-1652).
fn compose_helper_relative_container_transform(
    offset_position: [f32; 3],
    offset_rotation: [f32; 3],
    helper_transform: Option<glam::Mat4>,
) -> [[f32; 4]; 4] {
    match helper_transform {
        None => crate::socpak::build_container_transform(offset_position, offset_rotation),
        Some(helper) if helper.w_axis.truncate().length() <= BONE_AT_ORIGIN_EPSILON => {
            crate::socpak::build_container_transform(offset_position, [0.0; 3])
        }
        Some(_) => mat4_to_array(glam::Mat4::IDENTITY),
    }
}

/// Frame (owner entity space) in which the linked item ports of a container
/// were authored: the row's offset, or the bone when the row has no offset but
/// its bone is away from the origin.
///
/// It is not always where the container is: an out-of-date offset still names
/// the frame its item ports were saved in. With the bone instead, such a port
/// falls outside the container's editor bounds and is dropped.
fn compose_root_container_transform(
    offset_position: [f32; 3],
    offset_rotation: [f32; 3],
    helper_transform: Option<glam::Mat4>,
) -> [[f32; 4]; 4] {
    let Some(helper) = helper_transform else {
        return crate::socpak::build_container_transform(offset_position, offset_rotation);
    };
    let (_, rotation, bone) = helper.to_scale_rotation_translation();
    let offset = glam::Vec3::from(offset_position);
    let no_offset = offset.length() <= BONE_AT_ORIGIN_EPSILON && bone.length() > BONE_AT_ORIGIN_EPSILON;
    let origin = if no_offset { bone } else { offset };
    mat4_to_array(glam::Mat4::from_rotation_translation(rotation, origin))
}

fn resolve_nmc_helper_transform(
    nmc: Option<&crate::nmc::NodeMeshCombo>,
    helper_name: Option<&str>,
) -> Option<glam::Mat4> {
    let helper_name = helper_name.filter(|name| !name.is_empty())?;
    let nmc = nmc?;
    let helper_index = nmc
        .nodes
        .iter()
        .position(|node| helper_node_name_matches(&node.name, helper_name))?;
    let helper_world = compute_nmc_world_transforms(nmc);
    let helper_world = helper_world[helper_index];
    let (_, rotation, translation) = helper_world.to_scale_rotation_translation();
    log::debug!(
        "resolved root hull helper '{}' from NMC node '{}' at translation {:?} rotation {:?}",
        helper_name,
        nmc.nodes[helper_index].name,
        translation,
        rotation
    );
    Some(helper_world)
}

fn child_interior_parent_target(
    child: &crate::types::ResolvedNode,
    scene_parent_entity_name: &str,
    override_attachment: Option<&str>,
    container_bone_name: Option<&str>,
) -> (Option<String>, Option<String>) {
    let child_creates_nodes = child.has_geometry || child.nmc.is_some();
    let inherited_attachment = override_attachment
        .filter(|name| !name.is_empty())
        .unwrap_or(&child.attachment_name);
    if child_creates_nodes {
        (
            Some(child.entity_name.clone()),
            container_bone_name
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned),
        )
    } else {
        (
            Some(scene_parent_entity_name.to_string()),
            container_bone_name
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| (!inherited_attachment.is_empty()).then(|| inherited_attachment.to_string())),
        )
    }
}

fn normalize_root_light_only_container_transform(
    container_transform: [[f32; 4]; 4],
    has_parent_helper: bool,
    payload: &crate::types::InteriorPayload,
) -> [[f32; 4]; 4] {
    if has_parent_helper && payload.meshes.is_empty() && payload.projectors.is_empty()
        && !payload.lights.is_empty()
    {
        glam::Mat4::IDENTITY.to_cols_array_2d()
    } else {
        container_transform
    }
}

/// Apply the parent container's parenting metadata to a freshly loaded socpak tree.
///
/// The first payload is the container instance authored on the parent entity.
/// The others are recursively-discovered child socpaks, whose transforms
/// [`load_interior_tree_from_socpak_filtered_with_progress`] composed on the
/// root's bone-relative transform. So every payload is in the frame of the same
/// bone and gets the same parent: without it, a child socpak lands at the
/// ship's origin instead of at the bone. Only the root gets the light-only
/// normalisation, which would zero a light-only child's composed transform.
fn apply_root_container_parenting(
    tree_payloads: &mut [crate::types::InteriorPayload],
    parent_entity_name: Option<String>,
    parent_node_name: Option<String>,
    normalize_light_only_root: bool,
) {
    if let Some(root) = tree_payloads.first_mut().filter(|_| normalize_light_only_root) {
        root.container_transform = normalize_root_light_only_container_transform(
            root.container_transform,
            parent_entity_name.is_some(),
            root,
        );
    }
    for payload in tree_payloads {
        payload.parent_entity_name = parent_entity_name.clone();
        payload.parent_node_name = parent_node_name.clone();
    }
}

/// Discovery pass for object containers authored on child loadout entities.
pub(crate) fn load_child_interiors(
    db: &Database,
    p4k: &MappedP4k,
    root_entity_name: &str,
    children: &[crate::types::ResolvedNode],
    root_container_names: &std::collections::HashSet<String>,
    opts: &ExportOptions,
    light_resolver: &mut LightResolver<'_, '_>,
) -> LoadedInteriors {
    use crate::socpak;

    let mut payloads = Vec::new();
    fn collect(
        db: &Database,
        p4k: &MappedP4k,
        child: &crate::types::ResolvedNode,
        scene_parent_entity_name: &str,
        override_attachment: Option<&str>,
        root_container_names: &std::collections::HashSet<String>,
        path_filter: Option<&std::collections::HashSet<String>>,
        include_interior: bool,
        payloads: &mut Vec<crate::types::InteriorPayload>,
    ) {
        let containers = if child.allows_child_object_containers {
            socpak::query_object_containers(db, &child.record)
        } else {
            Vec::new()
        };
        if !containers.is_empty() {
            log::info!(
                "Discovering {} interior containers for child {}...",
                containers.len(),
                child.entity_name
            );
            for container in &containers {
                if path_filter
                    .is_some_and(|filter| !filter.contains(&socpak::normalize_socpak_filter_key(&container.file_name)))
                {
                    continue;
                }
                let container_name = interior_container_name_key(&container.file_name);
                if root_container_names.contains(&container_name) {
                    log::debug!(
                        "skipping duplicate child interior container '{}' on child '{}'",
                        container.file_name,
                        child.entity_name,
                    );
                    continue;
                }
                let helper_transform =
                    resolve_nmc_helper_transform(child.nmc.as_ref(), container.bone_name.as_deref());
                let container_transform = compose_helper_relative_container_transform(
                    container.offset_position,
                    container.offset_rotation,
                    helper_transform,
                );
                let reference_transform = compose_root_container_transform(
                    container.offset_position,
                    container.offset_rotation,
                    helper_transform,
                );
                match socpak::load_interior_tree_from_socpak_filtered_with_progress(
                    p4k,
                    &container.file_name,
                    container_transform,
                    glam::Mat4::IDENTITY.to_cols_array_2d(),
                    std::slice::from_ref(&reference_transform),
                    path_filter,
                    &mut |_| {},
                ) {
                    Ok(mut tree_payloads) => {
                        let (parent_entity_name, parent_node_name) = child_interior_parent_target(
                            child,
                            scene_parent_entity_name,
                            override_attachment,
                            container.bone_name.as_deref(),
                        );
                        apply_root_container_parenting(
                            &mut tree_payloads,
                            parent_entity_name,
                            parent_node_name,
                            false,
                        );
                        retain_requested_containers(&mut tree_payloads, include_interior);
                        payloads.append(&mut tree_payloads);
                    }
                    Err(e) => log::warn!("failed to load {}: {e}", container.file_name),
                }
            }
        }
        for grandchild in &child.children {
            let child_creates_nodes = child.has_geometry || child.nmc.is_some();
            let inherited_attachment = override_attachment
                .filter(|name| !name.is_empty())
                .unwrap_or(&child.attachment_name);
            collect(
                db,
                p4k,
                grandchild,
                if child_creates_nodes {
                    &child.entity_name
                } else {
                    scene_parent_entity_name
                },
                if child_creates_nodes {
                    None
                } else {
                    Some(inherited_attachment)
                },
                root_container_names,
                path_filter,
                include_interior,
                payloads,
            );
        }
    }

    for child in children {
        collect(
            db,
            p4k,
            child,
            root_entity_name,
            None,
            root_container_names,
            opts.socpak_path_filter.as_ref(),
            opts.include_interior,
            &mut payloads,
        );
    }

    build_interiors_from_payloads(
        db,
        p4k,
        &payloads,
        opts.include_lights,
        opts.lod_level,
        light_resolver,
    )
}

/// Without the interior, keep only the containers that sit on the hull.
fn retain_requested_containers(
    payloads: &mut Vec<crate::types::InteriorPayload>,
    include_interior: bool,
) {
    payloads.retain(|payload| include_interior || payload.exterior_evidence.is_exterior());
}

fn socpak_included(opts: &ExportOptions, path: &str) -> bool {
    opts.socpak_path_filter
        .as_ref()
        .map_or(true, |filter| filter.contains(&crate::socpak::normalize_socpak_filter_key(path)))
}

pub(crate) fn merge_interiors(target: &mut LoadedInteriors, source: LoadedInteriors) {
    use std::collections::HashMap;

    let mut index_by_key: HashMap<(String, Option<String>), usize> = target
        .unique_cgfs
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            (
                (entry.cgf_path.to_ascii_lowercase(), entry.material_path.clone()),
                index,
            )
        })
        .collect();

    for mut container in source.containers {
        for placement in &mut container.placements {
            let entry = &source.unique_cgfs[placement.mesh_index];
            let key = (entry.cgf_path.to_ascii_lowercase(), entry.material_path.clone());
            let merged_index = if let Some(index) = index_by_key.get(&key).copied() {
                index
            } else {
                let index = target.unique_cgfs.len();
                target.unique_cgfs.push(InteriorCgfEntry {
                    animation_controller: entry.animation_controller.clone(),
                    cgf_path: entry.cgf_path.clone(),
                    material_path: entry.material_path.clone(),
                    cover: entry.cover.clone(),
                    name: entry.name.clone(),
                });
                index_by_key.insert(key, index);
                index
            };
            placement.mesh_index = merged_index;
        }
        target.containers.push(container);
    }
}

/// Resolve an authored tint-palette record path (e.g.
/// `Libs/Foundry/Records/TintPalettes/brand/microtech/microtech_default`) to its
/// colours. Matches the `TintPaletteTree` record by EXACT short name — the
/// previous `ends_with` match could resolve `default` to any `*_default` record.
/// A `|<child>` suffix selects a `root.children` node and a `<PST>` suffix
/// swizzles the entries (`tint_palette_path`).
pub(crate) fn resolve_tint_palette_path(db: &Database, palette_path: &str) -> Option<mtl::TintPalette> {
    let Some(parsed) = super::tint_palette_path::parse_tint_palette_path(palette_path) else {
        log::warn!("tint palette path {palette_path:?} has an unrecognised suffix");
        return None;
    };
    let short = parsed.record.to_lowercase();
    let source_name = Some(parsed.source_name());
    let tpt_si = db.struct_id("TintPaletteTree")?;
    let record = db.records_of_type(tpt_si).find(|r| {
        let name = db.resolve_string2(r.name_offset).to_lowercase();
        name.rsplit('.').next().unwrap_or(&name) == short
    })?;
    let mut palette = match parsed.child {
        Some(child) => {
            let palette = query_tint_child_from_record(db, record, child, source_name);
            if palette.is_none() {
                log::warn!("tint palette path {palette_path:?}: no child {child:?} in {short}");
            }
            palette?
        }
        None => query_tint_from_record(db, record, source_name)?,
    };
    if let Some(swizzle) = parsed.swizzle {
        super::tint_palette_path::apply_swizzle(&mut palette, swizzle);
    }
    Some(palette)
}

/// Shared interior building: dedup CGFs, resolve GUIDs, collect placements and lights.
/// Used by both `load_interiors` (from DataCore) and `socpaks_to_glb` (from explicit paths).
pub(crate) fn build_interiors_from_payloads(
    db: &Database,
    p4k: &MappedP4k,
    payloads: &[crate::types::InteriorPayload],
    include_lights: bool,
    lod_level: u32,
    light_resolver: &mut LightResolver<'_, '_>,
) -> LoadedInteriors {
    use std::collections::{HashMap, HashSet};

    let guid_geom_compiled = db.compile_rooted::<String>(
        "EntityClassDefinition.Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
    ).ok();
    let guid_mtl_compiled = db.compile_rooted::<String>(
        "EntityClassDefinition.Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
    ).ok();

    let mut entries = InteriorEntries::default();
    let mut container_data = Vec::new();
    // Cache of parent CGF NMC node tables for helper-bone resolution during
    // loadout expansion. Keyed by lowercase CGF path. Value of None means we
    // tried to load it and failed.
    let mut nmc_cache: HashMap<String, Option<crate::nmc::NodeMeshCombo>> = HashMap::new();
    // Built lazily — only entities that resolve via GUID trigger loadout walks.
    let mut entity_index: Option<starbreaker_datacore::loadout::EntityIndex> = None;
    let mut sensor_resolver = super::interior_entities::SensorResolver::new(db);
    let mut fog_defaults = crate::socpak::fog_volume::ClassDefaults::default();

    for payload in payloads {
        log::debug!(
            "  {} → {} meshes, {} lights",
            payload.name,
            payload.meshes.len(),
            payload.lights.len()
        );

        let mut placements = Vec::new();
        let mut proximity_sensors = Vec::new();
        let mut placement_keys: HashSet<(String, [u32; 16])> = HashSet::new();
        // Resolve each distinct per-object tint palette once per payload.
        let mut palette_cache: HashMap<String, Option<mtl::TintPalette>> = HashMap::new();
        let mut class_palette_paths: HashMap<String, Option<String>> = HashMap::new();

        for im in &payload.meshes {
            // A walk-up trigger (e.g. a door's proximity sensor) is known by its
            // class's sensor component; its geometry, if any, is placed as usual.
            if let Some(sensor) = sensor_resolver.sensor(im) {
                proximity_sensors.push(sensor);
            }
            let (cgf_path, mtl_path) = if !im.cgf_path.is_empty() {
                (im.cgf_path.clone(), im.material_path.clone())
            } else if let Some(guid_str) = &im.entity_class_guid {
                match resolve_guid_geometry(
                    db,
                    guid_str,
                    guid_geom_compiled.as_ref(),
                    guid_mtl_compiled.as_ref(),
                ) {
                    Some((geom, mtl)) => (geom, Some(mtl).filter(|s| !s.is_empty())),
                    None => {
                        log::debug!("  GUID {guid_str} → no geometry found");
                        continue;
                    }
                }
            } else if let Some(entity_class_name) = &im.entity_class_name {
                let Some(record) = resolve_named_entity_record(db, entity_class_name) else {
                    log::debug!("  entity class {entity_class_name} → no geometry found");
                    continue;
                };
                if is_automatic_door_portal_entity(db, record) {
                    log::debug!("  entity class {entity_class_name} → skipped automatic door portal helper");
                    continue;
                }
                match resolve_record_geometry(
                    db,
                    record,
                    guid_geom_compiled.as_ref(),
                    guid_mtl_compiled.as_ref(),
                ) {
                    Some((geom, mtl)) => (geom, Some(mtl).filter(|s| !s.is_empty())),
                    None => {
                        log::debug!("  entity class {entity_class_name} → no geometry found");
                        continue;
                    }
                }
            } else {
                continue;
            };
            if is_metadata_only_geometry(p4k, &cgf_path, lod_level) {
                log::debug!("  skipping metadata-only interior helper geometry {cgf_path}");
                continue;
            }
            if super::omitted_parts::is_omitted_part(&cgf_path) {
                log::warn!("left out of {} by name: {cgf_path} (see omitted_parts.rs)", payload.name);
                continue;
            }

            let material_path = mtl_path
                .or_else(|| im.material_path.clone())
                .or_else(|| entries.placed_material(p4k, &cgf_path, im.placed_material_path.as_deref()));
            let file_name = cgf_path.rsplit('/').next().unwrap_or(&cgf_path);
            let name = file_name.strip_suffix(".cgf").unwrap_or(&cgf_path);
            let idx = entries.index(p4k, &cgf_path, name, material_path, || {
                super::interior_entities::mesh_animation_controller(db, im)
            });
            // The same geometry may first appear as a raw IncludedObjects
            // placement (no class): the first placement spawned from a class
            // with a controller supplies it.
            let entry = &mut entries.unique_cgfs[idx];
            if entry.animation_controller.is_none() && im.entity_class_guid.is_some() {
                entry.animation_controller = super::interior_entities::mesh_animation_controller(db, im);
            }

            let placement_key = (
                cgf_path.to_ascii_lowercase(),
                transform_bits_key(&im.transform),
            );
            if !placement_keys.insert(placement_key) {
                continue;
            }
            let ui_bindings = interior_ui_bindings_for_mesh(db, im);
            // The instance's `RenderProxy@Palette`, else its class's own TintPaletteRef.
            let palette_name = im.tint_palette_name.clone().or_else(|| {
                let class_guid = im.entity_class_guid.as_ref()?;
                class_palette_paths
                    .entry(class_guid.to_ascii_lowercase())
                    .or_insert_with(|| super::interior_entities::class_tint_palette_path(db, im))
                    .clone()
            });
            let palette = palette_name.as_ref().and_then(|name| {
                palette_cache
                    .entry(name.clone())
                    .or_insert_with(|| resolve_tint_palette_path(db, name))
                    .clone()
            });
            placements.push(InteriorPlacement {
                mesh_index: idx,
                transform: im.transform,
                palette,
                ui_bindings,
                identity: super::interior_entities::placement_identity(im),
            });

            // Expand entity loadout attachments. Many interior entities
            // (e.g. fire-extinguisher cabinets, kit lockers) carry their
            // visible body in a child loadout entry attached at a named
            // CryNode helper bone on the parent CGF, rather than on their
            // own SGeometryResourceParams. An entity's own inline loadout
            // (e.g. a door's control panels) replaces its class loadout.
            if im.entity_class_guid.is_some() {
                let idx_ref = entity_index
                    .get_or_insert_with(|| starbreaker_datacore::loadout::EntityIndex::new(db));
                let children = super::interior_entities::entity_loadout_nodes(idx_ref, db, im);
                if !children.is_empty() {
                    expand_loadout_into_placements(
                        db,
                        p4k,
                        &children,
                        mat4_from_array(&im.transform),
                        &cgf_path,
                        im.entity.entity_id.as_deref(),
                        &mut nmc_cache,
                        &mut entries,
                        &mut placements,
                    );
                }
            }
        }

        prune_colocated_standard_canvas_overlays(&mut placements);
        inherit_colocated_ui_rotations(&mut placements);

        container_data.push(InteriorContainerData {
            name: payload.name.clone(),
            parent_entity_name: payload.parent_entity_name.clone(),
            parent_node_name: payload.parent_node_name.clone(),
            container_transform: payload.container_transform,
            room_volumes: payload.room_volumes.clone(),
            projectors: payload.projectors.clone(),
            projector_refusals: payload.projector_refusals.clone(),
            placements,
            lights: if include_lights {
                payload
                    .lights
                    .iter()
                    .cloned()
                    .map(|light| light_resolver.resolve(light))
                    .collect()
            } else {
                Vec::new()
            },
            // Probes are light: they follow the same switch.
            environment_probes: if include_lights {
                payload.environment_probes.clone()
            } else {
                Vec::new()
            },
            // Fog is lit volume: it follows the same switch.
            fog_volumes: if include_lights {
                payload.fog_volumes.iter().cloned().map(|mut volume| {
                    volume.resolve(fog_defaults.get(db, volume.entity_class_guid.as_deref()));
                    volume
                }).collect()
            } else {
                Vec::new()
            },
            // Tint palettes are resolved per object placement above (each socpak
            // object indexes its own palette); there is no single container-wide
            // palette. The previous `tint_palette_names.first()` fallback wrongly
            // applied the generic `default` palette (a placeholder carrying a
            // Gemini weapon decal + near-black tints) to the whole interior.
            palette: None,
            proximity_sensors,
        });
    }

    log::info!(
        "  {} unique CGFs, {} containers",
        entries.unique_cgfs.len(),
        container_data.len()
    );

    LoadedInteriors {
        unique_cgfs: entries.unique_cgfs,
        containers: container_data,
    }
}

/// The interior entries of one export: one per geometry and material file, so
/// two placements of one geometry can wear different materials (WOR-3561).
#[derive(Default)]
pub(crate) struct InteriorEntries {
    pub unique_cgfs: Vec<InteriorCgfEntry>,
    by_geometry_and_material: std::collections::HashMap<(String, Option<String>), usize>,
    /// The material file each geometry names itself, when the archive has it.
    own_materials: std::collections::HashMap<String, Option<String>>,
}

impl InteriorEntries {
    /// The entry of `cgf_path` drawn with `material_path`, or with the geometry's
    /// own material when that is `None` or not in the archive.
    fn index(
        &mut self,
        p4k: &MappedP4k,
        cgf_path: &str,
        name: &str,
        material_path: Option<String>,
        animation_controller: impl FnOnce() -> Option<crate::animation::AnimationControllerSource>,
    ) -> usize {
        let drawn = material_path
            .as_deref()
            .and_then(|path| existing_material(p4k, path))
            .or_else(|| self.own_material(p4k, cgf_path));
        self.index_for(cgf_path, name, drawn, material_path, animation_controller)
    }

    fn index_for(
        &mut self,
        cgf_path: &str,
        name: &str,
        drawn_material: Option<String>,
        material_path: Option<String>,
        animation_controller: impl FnOnce() -> Option<crate::animation::AnimationControllerSource>,
    ) -> usize {
        let unique_cgfs = &mut self.unique_cgfs;
        *self
            .by_geometry_and_material
            .entry((cgf_path.to_string(), drawn_material))
            .or_insert_with(|| {
                unique_cgfs.push(InteriorCgfEntry {
                    animation_controller: animation_controller(),
                    cgf_path: cgf_path.to_string(),
                    material_path,
                    cover: None,
                    name: name.to_string(),
                });
                unique_cgfs.len() - 1
            })
    }

    /// The material a baked placement names, when it replaces the geometry's own.
    fn placed_material(&mut self, p4k: &MappedP4k, cgf_path: &str, placed: Option<&str>) -> Option<String> {
        let placed = placed?;
        let own = self.own_material(p4k, cgf_path);
        choose_placed_material(own.as_deref(), placed, |path| existing_material(p4k, path))
    }

    fn own_material(&mut self, p4k: &MappedP4k, cgf_path: &str) -> Option<String> {
        self.own_materials
            .entry(cgf_path.to_string())
            .or_insert_with(|| {
                let p4k_geom_path = datacore_path_to_p4k(cgf_path);
                let name = mtl::extract_mtl_name(&crate::socpak::read_geometry_file(p4k, &p4k_geom_path)?)?;
                existing_material(p4k, &resolve_mtl_p4k_path(&name, &p4k_geom_path))
            })
            .clone()
    }
}

/// Lower-case archive path of the material file `path` names, when it is there.
fn existing_material(p4k: &MappedP4k, path: &str) -> Option<String> {
    let mut file = datacore_path_to_p4k(path).to_ascii_lowercase();
    if !file.ends_with(".mtl") {
        file.push_str(".mtl");
    }
    p4k.entry_case_insensitive(&file).map(|_| file)
}

/// A `.soc` stores the material the engine resolved for each baked placement, so
/// it wins over the one in the geometry. `None` keeps the geometry's own: the
/// placement names the same file, or one the archive does not have (`Default` is
/// the engine's stand-in for a material it could not load).
fn choose_placed_material(
    own: Option<&str>,
    placed: &str,
    existing: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let file = existing(placed)?;
    (own != Some(file.as_str())).then(|| placed.to_string())
}

fn is_metadata_only_geometry(p4k: &MappedP4k, cgf_path: &str, lod_level: u32) -> bool {
    let p4k_geom_path = datacore_path_to_p4k(cgf_path);
    p4k.entry_case_insensitive(&p4k_geom_path).is_some()
        && p4k
            .entry_case_insensitive(&resolve_companion_path(p4k, &p4k_geom_path, lod_level))
            .is_none()
}

fn interior_ui_bindings_for_mesh(
    db: &Database,
    mesh: &crate::types::InteriorMesh,
) -> Vec<UiBinding> {
    // A transit-peripheral screen (elevator call console / in-lift display)
    // authors its canvas inline on its `.soc` `EntityComponentUIBuildingBlocks`,
    // overriding the entity class default. When present, that per-instance
    // canvas is authoritative — the inline-geometry entity carries neither an
    // `entity_class_name` nor an `entity_class_guid`, so the class-record path
    // below would otherwise yield nothing and the screen would render blank.
    if let Some(canvas_guid) = mesh.ui_canvas_guid.as_deref()
        && let Some(mut binding) =
            super::child_payload::ui_binding_for_building_blocks_canvas(db, canvas_guid)
    {
        binding.source_entity_name = mesh
            .cgf_path
            .rsplit(['/', '\\'])
            .next()
            .and_then(|file| file.strip_suffix(".cgf"))
            .unwrap_or_default()
            .to_string();
        // The floor this transit screen serves (nearest SCTransitDestination,
        // resolved at socpak parse) — pins `transitdisplay.panelLocation` so
        // the console's floor-name heading renders (e.g. "SUB DECK").
        binding.transit_location_loc_key = mesh.ui_location_loc_key.clone();
        return vec![binding];
    }

    let source = mesh
        .entity_class_name
        .as_ref()
        .and_then(|entity_class_name| {
            resolve_named_entity_record(db, entity_class_name)
                .map(|record| (record, entity_class_name.clone()))
        })
        .or_else(|| {
            let guid_str = mesh.entity_class_guid.as_ref()?;
            let guid = starbreaker_common::CigGuid::from_str(guid_str).ok()?;
            let record = db.record_by_id(&guid)?;
            let source_entity_name = db
                .resolve_string2(record.name_offset)
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_string();
            Some((record, source_entity_name))
        });

    let Some((record, source_entity_name)) = source else {
        return Vec::new();
    };
    let Some(mut binding) = super::child_payload::ui_binding_for_record(db, record) else {
        return Vec::new();
    };
    binding.source_entity_name = source_entity_name;
    vec![binding]
}

fn ui_binding_for_loadout_node(
    db: &Database,
    child: &starbreaker_datacore::loadout::LoadoutNode,
) -> Vec<UiBinding> {
    let Some(mut binding) = super::child_payload::ui_binding_for_record(db, &child.record) else {
        return Vec::new();
    };
    binding.source_entity_name = child.entity_name.clone();
    binding.helper_name = child.helper_bone_name.clone();
    vec![binding]
}

/// Resolve an EntityClassGUID to its geometry + material paths via DataCore.
pub(crate) fn resolve_guid_geometry(
    db: &Database,
    guid_str: &str,
    geom_compiled: Option<&starbreaker_datacore::query::compile::CompiledPath>,
    mtl_compiled: Option<&starbreaker_datacore::query::compile::CompiledPath>,
) -> Option<(String, String)> {
    use starbreaker_common::CigGuid;

    let guid = CigGuid::from_str(guid_str).ok()?;
    let record = db.record_by_id(&guid)?;
    let record_name = db.resolve_string2(record.name_offset);
    let struct_name = db.struct_name(record.struct_id());

    let geom_path = match geom_compiled
        .and_then(|compiled| db.query_single::<String>(compiled, record).ok().flatten())
        .or_else(|| {
            // Fallback: try compiling path for this specific struct type
            let compiled = db
                .compile_path::<String>(
                    record.struct_id(),
                    "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
                )
                .ok()?;
            db.query_single::<String>(&compiled, record).ok().flatten()
        }) {
        Some(p) => p,
        None => {
            log::debug!(
                "  GUID {guid_str} → {struct_name}.{record_name} has no geometry component"
            );
            return None;
        }
    };

    if geom_path.is_empty() {
        log::debug!("  GUID {guid_str} → {struct_name}.{record_name} has empty geometry path");
        return None;
    }

    let mtl_path = mtl_compiled
        .and_then(|compiled| db.query_single::<String>(compiled, record).ok().flatten())
        .or_else(|| {
            let compiled = db
                .compile_path::<String>(
                    record.struct_id(),
                    "Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
                )
                .ok()?;
            db.query_single::<String>(&compiled, record).ok().flatten()
        })
        .unwrap_or_default();

    log::debug!("  GUID {guid_str} → {geom_path}");
    Some((geom_path, mtl_path))
}

fn transform_bits_key(transform: &[[f32; 4]; 4]) -> [u32; 16] {
    let mut key = [0u32; 16];
    let mut index = 0;
    for column in transform {
        for value in column {
            key[index] = value.to_bits();
            index += 1;
        }
    }
    key
}

fn inherit_colocated_ui_rotations(placements: &mut [InteriorPlacement]) {
    for i in 0..placements.len() {
        if !placement_has_ui_binding(&placements[i]) || !is_identity_rotation(placements[i].transform) {
            continue;
        }

        let position = placement_position(placements[i].transform);
        let mut candidate_rotation: Option<[[f32; 4]; 4]> = None;
        let mut ambiguous = false;

        for (j, candidate) in placements.iter().enumerate() {
            if i == j
                || !placement_has_ui_binding(candidate)
                || !same_position(position, placement_position(candidate.transform))
                || is_identity_rotation(candidate.transform)
            {
                continue;
            }

            if let Some(existing) = candidate_rotation {
                if !same_rotation(existing, candidate.transform) {
                    ambiguous = true;
                    break;
                }
            } else {
                candidate_rotation = Some(candidate.transform);
            }
        }

        if ambiguous {
            continue;
        }
        if let Some(rotation) = candidate_rotation {
            placements[i].transform[0][0] = rotation[0][0];
            placements[i].transform[0][1] = rotation[0][1];
            placements[i].transform[0][2] = rotation[0][2];
            placements[i].transform[1][0] = rotation[1][0];
            placements[i].transform[1][1] = rotation[1][1];
            placements[i].transform[1][2] = rotation[1][2];
            placements[i].transform[2][0] = rotation[2][0];
            placements[i].transform[2][1] = rotation[2][1];
            placements[i].transform[2][2] = rotation[2][2];
        }
    }
}

fn prune_colocated_standard_canvas_overlays(placements: &mut Vec<InteriorPlacement>) {
    let mut remove = vec![false; placements.len()];

    for i in 0..placements.len() {
        if !placement_has_ui_binding(&placements[i]) {
            continue;
        }
        let Some(canvas) = placement_canvas_name(&placements[i]) else {
            continue;
        };
        if !is_standard_canvas_name(canvas) {
            continue;
        }

        let position = placement_position(placements[i].transform);
        // Only prune a `_standard` canvas when it is shadowed by a co-located
        // NON-standard (specialised/content) canvas. Requiring the peer to be
        // non-standard prevents two co-located `_standard` canvases from each
        // marking the other for removal — which would delete BOTH and silently
        // drop the screen geometry.
        let has_specialised_peer = placements.iter().enumerate().any(|(j, candidate)| {
            i != j
                && placement_has_ui_binding(candidate)
                && same_position(position, placement_position(candidate.transform))
                && !placement_canvas_name(candidate).is_some_and(is_standard_canvas_name)
        });
        if has_specialised_peer {
            remove[i] = true;
        }
    }

    if remove.iter().any(|flag| *flag) {
        let mut index = 0usize;
        placements.retain(|_| {
            let keep = !remove[index];
            index += 1;
            keep
        });
    }
}

fn placement_has_ui_binding(placement: &InteriorPlacement) -> bool {
    !placement.ui_bindings.is_empty()
}

fn placement_canvas_name(placement: &InteriorPlacement) -> Option<&str> {
    placement
        .ui_bindings
        .first()
        .and_then(|binding| binding.canvas_record_name.as_deref())
}

fn is_standard_canvas_name(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("_standard")
}

fn placement_position(transform: [[f32; 4]; 4]) -> [f32; 3] {
    [transform[3][0], transform[3][1], transform[3][2]]
}

fn same_position(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).abs() <= 1e-3 && (a[1] - b[1]).abs() <= 1e-3 && (a[2] - b[2]).abs() <= 1e-3
}

fn is_identity_rotation(transform: [[f32; 4]; 4]) -> bool {
    same_rotation(
        transform,
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    )
}

fn same_rotation(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> bool {
    (a[0][0] - b[0][0]).abs() <= 1e-4
        && (a[0][1] - b[0][1]).abs() <= 1e-4
        && (a[0][2] - b[0][2]).abs() <= 1e-4
        && (a[1][0] - b[1][0]).abs() <= 1e-4
        && (a[1][1] - b[1][1]).abs() <= 1e-4
        && (a[1][2] - b[1][2]).abs() <= 1e-4
        && (a[2][0] - b[2][0]).abs() <= 1e-4
        && (a[2][1] - b[2][1]).abs() <= 1e-4
        && (a[2][2] - b[2][2]).abs() <= 1e-4
}

fn entity_class_name_matches_record_short_name(entity_class_name: &str, record_short_name: &str) -> bool {
    let entity_class_name = entity_class_name.to_ascii_lowercase();
    let record_short_name = record_short_name.to_ascii_lowercase();
    entity_class_name == record_short_name
        || entity_class_name.starts_with(&(record_short_name + "_"))
}

pub(crate) fn resolve_named_entity_record<'db>(
    db: &'db Database,
    entity_class_name: &str,
) -> Option<&'db Record> {
    let normalized = entity_class_name.to_ascii_lowercase();
    let entity_si = db.struct_id("EntityClassDefinition")?;

    let mut exact_match = None;
    let mut prefix_match: Option<(&starbreaker_datacore::types::Record, String)> = None;

    for record in db.records_of_type(entity_si) {
        let record_name = db.resolve_string2(record.name_offset);
        let short_name = record_name.rsplit('.').next().unwrap_or(record_name);
        let short_lower = short_name.to_ascii_lowercase();

        if short_lower == normalized {
            exact_match = Some(record);
            break;
        }

        if entity_class_name_matches_record_short_name(entity_class_name, short_name) {
            let replace = prefix_match
                .as_ref()
                .map(|(_, current)| short_lower.len() > current.len())
                .unwrap_or(true);
            if replace {
                prefix_match = Some((record, short_lower));
            }
        }
    }

    exact_match.or_else(|| prefix_match.map(|(record, _)| record))
}

fn resolve_record_geometry(
    db: &Database,
    record: &Record,
    geom_compiled: Option<&starbreaker_datacore::query::compile::CompiledPath>,
    mtl_compiled: Option<&starbreaker_datacore::query::compile::CompiledPath>,
) -> Option<(String, String)> {
    let geom_path = match geom_compiled
        .and_then(|compiled| db.query_single::<String>(compiled, record).ok().flatten())
        .or_else(|| {
            let compiled = db
                .compile_path::<String>(
                    record.struct_id(),
                    "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
                )
                .ok()?;
            db.query_single::<String>(&compiled, record).ok().flatten()
        }) {
        Some(path) if !path.is_empty() => path,
        _ => return None,
    };

    let mtl_path = mtl_compiled
        .and_then(|compiled| db.query_single::<String>(compiled, record).ok().flatten())
        .or_else(|| {
            let compiled = db
                .compile_path::<String>(
                    record.struct_id(),
                    "Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
                )
                .ok()?;
            db.query_single::<String>(&compiled, record).ok().flatten()
        })
        .unwrap_or_default();

    Some((geom_path, mtl_path))
}

fn is_automatic_door_portal_entity(db: &Database, record: &Record) -> bool {
    let Ok(compiled) = db.compile_path::<Value>(
        record.struct_id(),
        "Components[SCItemDoorParams].PortalMode",
    ) else {
        return false;
    };
    let Ok(values) = db.query::<Value>(&compiled, record) else {
        return false;
    };
    values.iter().any(|value| {
        matches!(
            value,
            Value::Object {
                type_name: "SCItemDoorPortalModeAutomaticParams",
                ..
            }
        )
    })
}

/// Walk a loadout subtree, emitting additional `(cgf_idx, transform)` placements
/// for each child entity that has a resolvable geometry path.
///
/// The transform for each child is composed as
/// `parent_world × helper_local_on_parent_cgf × port_offset`.
/// If the parent NMC is missing or the helper bone is not found, the child is
/// still placed using the parent's world transform plus any port offset, so
/// missing geometry is never silently dropped.
pub(crate) fn expand_loadout_into_placements(
    db: &Database,
    p4k: &MappedP4k,
    children: &[starbreaker_datacore::loadout::LoadoutNode],
    parent_world: glam::Mat4,
    parent_cgf_path: &str,
    loadout_owner_entity_id: Option<&str>,
    nmc_cache: &mut std::collections::HashMap<String, Option<crate::nmc::NodeMeshCombo>>,
    entries: &mut InteriorEntries,
    placements: &mut Vec<InteriorPlacement>,
) {
    if children.is_empty() {
        return;
    }
    // Look up parent NMC once for all children at this level.
    let parent_key = parent_cgf_path.to_ascii_lowercase();
    if !nmc_cache.contains_key(&parent_key) {
        let nmc = load_nmc_for_cgf(p4k, parent_cgf_path);
        nmc_cache.insert(parent_key.clone(), nmc);
    }
    // Clone the NMC out of the cache so we can release the borrow before
    // recursing (children resolve a different parent NMC).
    let parent_nmc: Option<crate::nmc::NodeMeshCombo> =
        nmc_cache.get(&parent_key).and_then(|v| v.clone());

    for child in children {
        let Some(child_geom) = child.geometry_path.as_deref() else {
            // No geometry on this node — but its grandchildren may still have
            // some (e.g. an empty container item that holds tools). Recurse
            // using the parent's transform and CGF as the attachment frame.
            if !child.children.is_empty() {
                expand_loadout_into_placements(
                    db,
                    p4k,
                    &child.children,
                    parent_world,
                    parent_cgf_path,
                    loadout_owner_entity_id,
                    nmc_cache,
                    entries,
                    placements,
                );
            }
            continue;
        };

        let helper_xform = compose_helper_transform(
            parent_nmc.as_ref(),
            child.helper_bone_name.as_deref(),
            child.offset_position,
            child.offset_rotation,
        );
        let child_world = parent_world * helper_xform;

        // Each loadout child resolves its own tint palette from the child
        // entity's SGeometryResourceParams (falling back to a name-matched
        // TintPaletteTree record). Gadgets like fire-extinguisher cabinets
        // need their own red/black palette regardless of the parent socpak's
        // palette.
        let child_palette = query_item_palette(db, &child.record, child.geometry_tag.as_deref());

        let file_name = child_geom.rsplit('/').next().unwrap_or(child_geom);
        let name = file_name.rsplit_once('.').map_or(child_geom, |(stem, _)| stem);
        let idx = entries.index(p4k, child_geom, name, child.material_path.clone(), || {
            query_animation_controller_source(db, &child.record)
                .filter(|source| !source.animation_database.is_empty())
        });
        placements.push(InteriorPlacement {
            mesh_index: idx,
            transform: mat4_to_array(child_world),
            palette: child_palette,
            ui_bindings: ui_binding_for_loadout_node(db, child),
            identity: crate::types::PlacementIdentity {
                entity_class_guid: Some(child.record.id.to_string()),
                loadout_owner_entity_id: loadout_owner_entity_id.map(str::to_string),
                item_port_name: Some(child.item_port_name.clone()).filter(|port| !port.is_empty()),
                ..Default::default()
            },
        });

        if !child.children.is_empty() {
            expand_loadout_into_placements(
                db,
                p4k,
                &child.children,
                child_world,
                child_geom,
                loadout_owner_entity_id,
                nmc_cache,
                entries,
                placements,
            );
        }
    }
}

/// Load a .cgf/.cgfm mesh from P4k by interior path.
/// When `use_model_bbox` is true, dequantizes positions using the model bounding
/// box instead of the scaling bbox (needed for interior CGF placement).
pub(crate) fn export_cgf_from_path(
    p4k: &MappedP4k,
    cgf_path: &str,
    material_path: Option<&str>,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
) -> Result<EntityPayload, Error> {
    // Strip "data/" prefix if present (CryXMLB paths sometimes include it)
    let clean_path = cgf_path.replace('\\', "/");
    let geometry_path = clean_path
        .strip_prefix("data/")
        .or_else(|| clean_path.strip_prefix("Data/"))
        .unwrap_or(&clean_path);
    let mtl_path = material_path.unwrap_or("");
    export_entity_from_paths_cached(p4k, geometry_path, mtl_path, &Default::default(), opts, png_cache, use_model_bbox)
}

/// CGA is the authored animated-geometry category: its NMC nodes are the parts
/// its clips move (an `SCItemDoor` leaf is the node a `door_open` clip turns).
/// A decomposed export keeps that rig for an interior placement, in GLB and in
/// native Blend, so a clip finds its nodes by name; a CGF is flattened.
pub(crate) fn interior_keeps_rig(opts: &ExportOptions, cgf_path: &str) -> bool {
    opts.kind == ExportKind::Decomposed && cgf_path.to_ascii_lowercase().ends_with(".cga")
}

pub(crate) fn load_interior_mesh_asset(
    p4k: &MappedP4k,
    entry: &InteriorCgfEntry,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
) -> Option<InteriorMeshAsset> {
    match export_cgf_from_path(
        p4k,
        &entry.cgf_path,
        entry.material_path.as_deref(),
        opts,
        png_cache,
        false,
    ) {
        Ok((mesh, mut mtl, _tex, nmc, _palette, _, _, _bones, _skeleton_source_path)) => {
            if let (Some(mtl), Some(cover)) = (&mut mtl, &entry.cover) {
                for material in mtl.materials.iter_mut().filter(|material| crate::shader_graph::takes_cover(material)) {
                    material.cover = Some(cover.clone());
                }
            }
            // A decomposed asset writes the NMC rig of a CGA, so baking it here
            // would apply those transforms twice.
            let mesh = if interior_keeps_rig(opts, &entry.cgf_path) {
                mesh
            } else {
                flatten_interior_nodes(mesh, nmc.as_ref(), &entry.cgf_path)
            };
            Some((mesh, mtl, nmc))
        }
        Err(e) => {
            log::warn!("failed to load CGF {}: {e}", entry.cgf_path);
            None
        }
    }
}

pub(crate) fn preload_interior_meshes(
    interiors: &LoadedInteriors,
    p4k: &MappedP4k,
    opts: &ExportOptions,
) -> Vec<Option<InteriorMeshAsset>> {
    use rayon::prelude::*;

    interiors
        .unique_cgfs
        .par_iter()
        .map(|entry| {
            let mut png_cache = PngCache::new();
            load_interior_mesh_asset(p4k, entry, opts, &mut png_cache)
        })
        .collect()
}

/// Covers all of a palette that a texture takes its look from.
pub(crate) fn tint_palette_hash(palette: Option<&mtl::TintPalette>) -> u64 {
    use std::hash::{Hash, Hasher};

    let Some(palette) = palette else {
        return 0;
    };

    let mut hasher = std::hash::DefaultHasher::new();
    for color in [palette.primary, palette.secondary, palette.tertiary, palette.glass] {
        color[0].to_bits().hash(&mut hasher);
        color[1].to_bits().hash(&mut hasher);
        color[2].to_bits().hash(&mut hasher);
    }
    palette.decal_texture.hash(&mut hasher);
    for color in [palette.decal_color_r, palette.decal_color_g, palette.decal_color_b] {
        color.map(|color| color.map(f32::to_bits)).hash(&mut hasher);
    }
    hasher.finish()
}

pub(crate) fn collect_interior_palettes(
    interiors: &LoadedInteriors,
    fallback_palette: Option<&mtl::TintPalette>,
) -> Vec<(u64, Option<mtl::TintPalette>)> {
    let mut seen = std::collections::HashSet::new();
    let mut palettes = Vec::new();

    for container in &interiors.containers {
        let palette = container.palette.as_ref().or(fallback_palette).cloned();
        let palette_hash = tint_palette_hash(palette.as_ref());
        if seen.insert(palette_hash) {
            palettes.push((palette_hash, palette));
        }

        // Per-placement palette overrides (e.g. loadout-attached gadgets that
        // carry their own tint palette via SGeometryResourceParams).
        for placement in &container.placements {
            if let Some(pal) = &placement.palette {
                let h = tint_palette_hash(Some(pal));
                if seen.insert(h) {
                    palettes.push((h, Some(pal.clone())));
                }
            }
        }
    }

    palettes
}

pub(crate) fn preload_interior_textures(
    interiors: &LoadedInteriors,
    preloaded_meshes: &[Option<InteriorMeshAsset>],
    fallback_palette: Option<&mtl::TintPalette>,
    p4k: &MappedP4k,
    opts: &ExportOptions,
) -> std::collections::HashMap<PreloadedTextureKey, MaterialTextures> {
    use rayon::prelude::*;

    if !opts.material_mode.include_textures() {
        return std::collections::HashMap::new();
    }

    let palettes = collect_interior_palettes(interiors, fallback_palette);
    if palettes.is_empty() {
        return std::collections::HashMap::new();
    }

    let mut unique_materials = std::collections::HashMap::<String, mtl::MtlFile>::new();
    for asset in preloaded_meshes {
        let Some((_, Some(materials), _)) = asset else {
            continue;
        };
        let Some(source_path) = materials.source_path.as_ref() else {
            continue;
        };
        unique_materials
            .entry(source_path.to_ascii_lowercase())
            .or_insert_with(|| materials.clone());
    }

    if unique_materials.is_empty() {
        return std::collections::HashMap::new();
    }

    let jobs: Vec<(String, mtl::MtlFile, u64, Option<mtl::TintPalette>)> = unique_materials
        .into_iter()
        .flat_map(|(material_source, materials)| {
            palettes.iter().map(move |(palette_hash, palette)| {
                (
                    material_source.clone(),
                    materials.clone(),
                    *palette_hash,
                    palette.clone(),
                )
            })
        })
        .collect();

    jobs
        .into_par_iter()
        .map(|(material_source, materials, palette_hash, palette)| {
            let mut png_cache = PngCache::new();
            let textures = load_material_textures(
                p4k,
                &materials,
                palette.as_ref(),
                opts.texture_mip,
                &mut png_cache,
                opts.material_mode.include_normals(),
                opts.material_mode.experimental(),
            );
            (
                PreloadedTextureKey {
                    material_source,
                    palette_hash,
                },
                textures,
            )
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::{
        apply_root_container_parenting, build_interiors_from_payloads, child_interior_parent_target,
        choose_placed_material, InteriorEntries,
        compose_helper_relative_container_transform,
        inherit_colocated_ui_rotations,
        prune_colocated_standard_canvas_overlays,
        normalize_root_light_only_container_transform,
        compose_root_container_transform, entity_class_name_matches_record_short_name,
        helper_node_name_matches,
        remove_root_geometry_duplicate_interior_placements, resolve_nmc_helper_transform,
        retain_requested_containers,
        transform_bits_key, InteriorCgfEntry, InteriorContainerData, LoadedInteriors,
    };
    use crate::pipeline::nmc_bridge::mat4_from_array;
    use crate::types::{InteriorPlacement, UiBinding};

    #[test]
    fn palettes_with_other_decals_do_not_share_textures() {
        use super::{mtl::TintPalette, tint_palette_hash};
        let palettes = [
            TintPalette::default(),
            TintPalette { decal_texture: Some("Test/rings.tif".into()), ..Default::default() },
            TintPalette { decal_color_r: Some([0.2; 3]), ..Default::default() },
            TintPalette { decal_color_g: Some([0.2; 3]), ..Default::default() },
        ];
        let hashes = palettes.iter().map(|p| tint_palette_hash(Some(p))).collect::<std::collections::HashSet<_>>();
        assert_eq!(hashes.len(), palettes.len());
    }

    #[test]
    fn placed_material_wins_when_the_archive_has_it() {
        let own = "data\\objects\\ships\\test\\idris.mtl";
        let placed = "objects/ships/test/javelin";
        let archive = |path: &str| {
            ["idris", "javelin"]
                .iter()
                .find(|name| path.to_ascii_lowercase() == format!("objects/ships/test/{name}"))
                .map(|name| format!("data\\objects\\ships\\test\\{name}.mtl"))
        };
        assert_eq!(choose_placed_material(Some(own), placed, archive).as_deref(), Some(placed));
        assert_eq!(choose_placed_material(None, placed, archive).as_deref(), Some(placed));
        // The geometry already names this file: no override to write.
        assert_eq!(choose_placed_material(Some(own), "Objects/ships/test/Idris", archive), None);
        // `Default` is not a file: the export must not name it.
        assert_eq!(choose_placed_material(Some(own), "Default", archive), None);
        assert_eq!(choose_placed_material(None, "Default", archive), None);
    }

    #[test]
    fn one_geometry_gets_one_entry_per_material() {
        let mut entries = InteriorEntries::default();
        let mut index = |drawn: &str, named: Option<&str>| {
            entries.index_for("objects/test/wall.cgf", "wall", Some(drawn.into()), named.map(Into::into), || None)
        };
        let own = index("data\\idris.mtl", None);
        let placed = index("data\\javelin.mtl", Some("javelin"));
        assert_ne!(own, placed);
        assert_eq!(index("data\\javelin.mtl", Some("Javelin")), placed);
        assert_eq!(index("data\\idris.mtl", Some("idris")), own);
        assert_eq!(entries.unique_cgfs.len(), 2);
        assert_eq!(entries.unique_cgfs[placed].material_path.as_deref(), Some("javelin"));
        assert_eq!(entries.unique_cgfs[placed].name, "wall");
    }

    /// Real-P4K regression: the transit-peripheral inline canvas override must
    /// flow through to an emitted `physical` UI binding. The Carrack in-lift
    /// screen resolves `OLD_TransitUIPanelInterior_ANVL` (`4a8bbd52-…`), NOT the
    /// generic class default. Skips when `SC_DATA_P4K` is unavailable.
    #[test]
    fn transit_peripheral_inline_canvas_emits_ui_binding() {
        let Ok(p4k_path) = std::env::var("SC_DATA_P4K") else {
            eprintln!("SC_DATA_P4K not set; skipping transit binding test");
            return;
        };
        let Ok(p4k) = starbreaker_p4k::MappedP4k::open(std::path::Path::new(&p4k_path)) else {
            eprintln!("SC_DATA_P4K set but Data.p4k could not be opened; skipping");
            return;
        };
        let dcb = p4k
            .read_file("Data\\Game2.dcb")
            .or_else(|_| p4k.read_file("Data\\Game.dcb"))
            .expect("Game.dcb should be readable");
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb)
            .expect("Game.dcb should parse");
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let payload = crate::socpak::load_interior_from_socpak(
            &p4k,
            "Data\\ObjectContainers\\Ships\\ANVL\\Carrack\\elevators.socpak",
            identity,
            identity,
            &[],
        )
        .expect("elevators.socpak should load");
        let interiors = build_interiors_from_payloads(
            &db,
            &p4k,
            &[payload],
            false,
            0,
            &mut crate::socpak::light_component::LightResolver::new(&db),
        );
        let binding = interiors
            .containers
            .iter()
            .flat_map(|c| &c.placements)
            .flat_map(|p| &p.ui_bindings)
            .find(|b| b.canvas_guid.as_deref() == Some("4a8bbd52-234f-4888-87fe-e157ec147ee5"))
            .expect("a placement should emit the inline transit-panel canvas binding");
        assert_eq!(binding.binding_kind, "physical");
        assert!(
            binding
                .canvas_record_name
                .as_deref()
                .is_some_and(|name| name.ends_with("OLD_TransitUIPanelInterior_ANVL")),
            "binding should resolve the ANVL interior panel record name, got {:?}",
            binding.canvas_record_name
        );
    }

    fn test_ui_binding() -> UiBinding {
        UiBinding {
            binding_kind: String::new(),
            source_entity_name: String::new(),
            helper_name: None,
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
        }
    }

    #[test]
    fn helper_node_name_matches_prefixed_helper_suffix() {
        assert!(helper_node_name_matches(
            "body_260_helper_crew_quarter_d",
            "helper_crew_quarter_d"
        ));
        assert!(helper_node_name_matches("helper_crew_quarter_d", "helper_crew_quarter_d"));
        assert!(!helper_node_name_matches(
            "body_260_helper_crew_quarter_c",
            "helper_crew_quarter_d"
        ));
    }

    #[test]
    fn container_on_a_bone_away_from_the_origin_sits_at_the_bone() {
        // The Phoenix and the Taurus: the row still has the offset of the
        // Andromeda, but their bone is somewhere else.
        let helper = glam::Mat4::from_rotation_translation(
            glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            glam::Vec3::new(0.0, -28.8, 3.4),
        );
        let offset = [0.0, -21.3, 3.4];
        let local = compose_helper_relative_container_transform(offset, [0.0; 3], Some(helper));
        assert!(mat4_from_array(&local).abs_diff_eq(glam::Mat4::IDENTITY, 1e-5), "{local:?}");
        // Its linked item ports were saved in the frame of the offset.
        let ports = mat4_from_array(&compose_root_container_transform(offset, [0.0; 3], Some(helper)));
        assert!(ports.w_axis.truncate().abs_diff_eq(offset.into(), 1e-5), "{ports:?}");
        // A row with no offset has only the bone.
        let ports = mat4_from_array(&compose_root_container_transform([0.0; 3], [0.0; 3], Some(helper)));
        assert!(ports.abs_diff_eq(helper, 1e-5), "{ports:?}");
    }

    #[test]
    fn compose_root_container_transform_skips_near_duplicate_helper_transform() {
        let helper = glam::Mat4::from_translation(glam::Vec3::new(
            -0.012000000104308128,
            -8.607000350952148,
            -3.332000732421875,
        ));

        let transform = compose_root_container_transform(
            [-0.0015102500328794122, -8.607000350952148, -3.3320000171661377],
            [0.0, 0.0, 0.0],
            Some(helper),
        );
        let transform = mat4_from_array(&transform);
        let expected = mat4_from_array(&crate::socpak::build_container_transform(
            [-0.0015102500328794122, -8.607000350952148, -3.3320000171661377],
            [0.0, 0.0, 0.0],
        ));

        let actual = transform.to_cols_array();
        let expected = expected.to_cols_array();
        for (actual, expected) in actual.iter().zip(expected.iter()) {
            assert!((actual - expected).abs() < 1e-5);
        }
    }

    /// A helper-bound container takes its orientation from the helper; an
    /// offset rotation that matches neither the helper nor identity (an
    /// `Ang3(180,180,0)` on an unrotated helper) must not flip the content.
    #[test]
    fn helper_bound_container_ignores_offset_rotation_that_disagrees_with_helper() {
        let helper = glam::Mat4::from_translation(glam::Vec3::new(0.0, 0.0, 2.0));
        let relative = mat4_from_array(&compose_helper_relative_container_transform(
            [0.0, 0.0, 0.0],
            [180.0, 180.0, 0.0],
            Some(helper),
        ));
        let (_, rotation, translation) = relative.to_scale_rotation_translation();
        assert!(rotation.angle_between(glam::Quat::IDENTITY) < 1e-4, "{rotation:?}");
        assert!(translation.abs_diff_eq(glam::Vec3::ZERO, 1e-5));

        let root = mat4_from_array(&compose_root_container_transform(
            [0.0, 0.0, 0.0],
            [180.0, 180.0, 0.0],
            Some(helper),
        ));
        assert!(root.abs_diff_eq(helper, 1e-5), "{root:?}");
    }

    #[test]
    fn compose_helper_relative_container_transform_returns_identity_for_duplicate_helper() {
        let helper = glam::Mat4::from_translation(glam::Vec3::new(
            -0.012000000104308128,
            -8.607000350952148,
            -3.332000732421875,
        ));
        let transform = compose_helper_relative_container_transform(
            [-0.0015102500328794122, -8.607000350952148, -3.3320000171661377],
            [0.0, 0.0, 0.0],
            Some(helper),
        );
        let transform = mat4_from_array(&transform);
        let (scale, rotation, translation) = transform.to_scale_rotation_translation();
        assert!(scale.abs_diff_eq(glam::Vec3::ONE, 1e-5));
        assert!(rotation.angle_between(glam::Quat::IDENTITY) < 1e-5);
        assert!(translation.abs_diff_eq(glam::Vec3::ZERO, 1e-5));
    }

    #[test]
    fn container_on_a_bone_at_the_origin_keeps_its_offset() {
        // The rear lights of the Hull C and the hangar parts of the Bengal.
        let transform = compose_helper_relative_container_transform(
            [0.0, -35.0, 0.0],
            [0.0; 3],
            Some(glam::Mat4::IDENTITY),
        );
        let expected = glam::Mat4::from_translation(glam::Vec3::new(0.0, -35.0, 0.0));
        assert!(mat4_from_array(&transform).abs_diff_eq(expected, 1e-5), "{transform:?}");
    }

    #[test]
    fn resolve_nmc_helper_transform_reads_helper_node_transform() {
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let rotation = glam::Quat::from_rotation_z(std::f32::consts::PI);
        let transform = glam::Mat4::from_rotation_translation(rotation, glam::Vec3::new(4.0, 5.0, 6.0));
        let transformed = transform.to_cols_array_2d();
        let nmc = crate::nmc::NodeMeshCombo {
            nodes: vec![crate::nmc::NmcNode {
                name: "helper_crew_quarter_d".to_string(),
                parent_index: None,
                world_to_bone: identity,
                bone_to_world: [
                    [transformed[0][0], transformed[1][0], transformed[2][0], transformed[3][0]],
                    [transformed[0][1], transformed[1][1], transformed[2][1], transformed[3][1]],
                    [transformed[0][2], transformed[1][2], transformed[2][2], transformed[3][2]],
                ],
                scale: [1.0, 1.0, 1.0],
                geometry_type: 2,
                properties: std::collections::HashMap::new(),
            }],
            material_indices: Vec::new(),
        };
        let helper_transform =
            resolve_nmc_helper_transform(Some(&nmc), Some("helper_crew_quarter_d")).unwrap();
        let (scale, resolved_rotation, translation) =
            helper_transform.to_scale_rotation_translation();
        assert!(scale.abs_diff_eq(glam::Vec3::ONE, 1e-5));
        assert!(translation.abs_diff_eq(glam::Vec3::new(4.0, 5.0, 6.0), 1e-5));
        assert!(resolved_rotation.angle_between(rotation) < 1e-5);
    }

    #[test]
    fn entity_class_name_matches_record_short_name_allows_suffix_specialization() {
        assert!(entity_class_name_matches_record_short_name(
            "Door_RN_RoomConnector_Breachable_OpenReverse_Crew_Quarters",
            "Door_RN_RoomConnector_Breachable_OpenReverse"
        ));
        assert!(entity_class_name_matches_record_short_name(
            "ControlPanel_Screen_DoorControl_Physical_Cutter_OpenNoneNone",
            "ControlPanel_Screen_DoorControl_Physical_Cutter_OpenNoneNone"
        ));
        assert!(!entity_class_name_matches_record_short_name(
            "Door_RN_NoRoomConnector_Component",
            "Door_RN_RoomConnector_Breachable_OpenReverse"
        ));
    }

    #[test]
    fn transform_bits_key_matches_identical_transforms() {
        let transform = glam::Mat4::from_translation(glam::Vec3::new(1.0, 2.0, 3.0)).to_cols_array_2d();
        assert_eq!(transform_bits_key(&transform), transform_bits_key(&transform));
    }

    #[test]
    fn inherit_colocated_ui_rotations_copies_non_identity_basis() {
        let position = glam::Vec3::new(1.0, 2.0, 3.0);
        let source_rotation = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let source_transform = glam::Mat4::from_rotation_translation(source_rotation, position).to_cols_array_2d();
        let target_transform = glam::Mat4::from_translation(position).to_cols_array_2d();
        let mut placements = vec![
            InteriorPlacement {
                mesh_index: 0,
                transform: source_transform,
                palette: None,
                ui_bindings: vec![test_ui_binding()],
                identity: Default::default(),
            },
            InteriorPlacement {
                mesh_index: 1,
                transform: target_transform,
                palette: None,
                ui_bindings: vec![test_ui_binding()],
                identity: Default::default(),
            },
        ];

        inherit_colocated_ui_rotations(&mut placements);

        assert!(super::same_rotation(
            placements[0].transform,
            placements[1].transform,
        ));
    }

    #[test]
    fn prune_colocated_standard_canvas_overlays_prefers_specialized_canvas() {
        let transform = glam::Mat4::from_translation(glam::Vec3::new(1.0, 2.0, 3.0)).to_cols_array_2d();
        let mut standard = test_ui_binding();
        standard.canvas_record_name = Some("BuildingBlocks_Canvas.I_Door_Standard".to_string());
        let mut specialized = test_ui_binding();
        specialized.canvas_record_name = Some("BuildingBlocks_Canvas.I_Door_Small_DRAK".to_string());
        let mut placements = vec![
            InteriorPlacement {
                mesh_index: 0,
                transform,
                palette: None,
                ui_bindings: vec![standard],
                identity: Default::default(),
            },
            InteriorPlacement {
                mesh_index: 1,
                transform,
                palette: None,
                ui_bindings: vec![specialized],
                identity: Default::default(),
            },
        ];

        prune_colocated_standard_canvas_overlays(&mut placements);

        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].mesh_index, 1);
    }

    #[test]
    fn prune_colocated_standard_canvas_overlays_keeps_both_when_only_standards_colocate() {
        // Two co-located `_standard` canvases must NOT annihilate each other:
        // pruning a standard requires a co-located NON-standard (specialised)
        // peer. Regression for the mutual-removal bug that dropped both.
        let transform = glam::Mat4::from_translation(glam::Vec3::new(1.0, 2.0, 3.0)).to_cols_array_2d();
        let mut standard_a = test_ui_binding();
        standard_a.canvas_record_name = Some("BuildingBlocks_Canvas.I_Door_Standard".to_string());
        let mut standard_b = test_ui_binding();
        standard_b.canvas_record_name = Some("BuildingBlocks_Canvas.I_Screen_Standard".to_string());
        let mut placements = vec![
            InteriorPlacement {
                mesh_index: 0,
                transform,
                palette: None,
                ui_bindings: vec![standard_a],
                identity: Default::default(),
            },
            InteriorPlacement {
                mesh_index: 1,
                transform,
                palette: None,
                ui_bindings: vec![standard_b],
                identity: Default::default(),
            },
        ];

        prune_colocated_standard_canvas_overlays(&mut placements);

        assert_eq!(placements.len(), 2);
    }

    #[test]
    fn root_geometry_duplicate_filter_removes_root_and_root_helper_matches() {
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let root_entity_name = "EntityClassDefinition.Test_Ship";
        let root_placement = |mesh_index| InteriorPlacement {
            mesh_index,
            transform: identity,
            palette: None,
            ui_bindings: Vec::new(),
            identity: Default::default(),
        };
        let mut interiors = LoadedInteriors {
            unique_cgfs: vec![
                InteriorCgfEntry {
                    animation_controller: None,
                    cgf_path: "Data/Objects/Ships/Test/root.cga".to_string(),
                    material_path: None,
                    cover: None,
                    name: "root".to_string(),
                },
                InteriorCgfEntry {
                    animation_controller: None,
                    cgf_path: "Data/Objects/Ships/Test/door.cga".to_string(),
                    material_path: None,
                    cover: None,
                    name: "door".to_string(),
                },
            ],
            containers: vec![
                // Root-level container with no parent: root-hull dup removed.
                InteriorContainerData {
                    name: "root_container".to_string(),
                    parent_entity_name: None,
                    parent_node_name: None,
                    container_transform: identity,
                    room_volumes: Vec::new(),
                    environment_probes: Vec::new(),
                    fog_volumes: Vec::new(),
                    projectors: Vec::new(),
                    projector_refusals: Vec::new(),
                    placements: vec![root_placement(0), root_placement(1)],
                    lights: Vec::new(),
                    palette: None,
                    proximity_sensors: Vec::new(),
                },
                // The root entity's own interior attached at a hull helper bone
                // (the RSI Aurora Mk2 `hardpoint_interior_oc` cabin case):
                // root-hull dup must STILL be removed.
                InteriorContainerData {
                    name: "root_helper_container".to_string(),
                    parent_entity_name: Some(root_entity_name.to_string()),
                    parent_node_name: Some("hardpoint_interior_oc".to_string()),
                    container_transform: identity,
                    room_volumes: Vec::new(),
                    environment_probes: Vec::new(),
                    fog_volumes: Vec::new(),
                    projectors: Vec::new(),
                    projector_refusals: Vec::new(),
                    placements: vec![root_placement(0), root_placement(1)],
                    lights: Vec::new(),
                    palette: None,
                    proximity_sensors: Vec::new(),
                },
                // A genuine child-entity container: its placements are in the
                // child's frame and must be left untouched.
                InteriorContainerData {
                    name: "child_container".to_string(),
                    parent_entity_name: Some("Test_Child_Module".to_string()),
                    parent_node_name: Some("helper".to_string()),
                    container_transform: identity,
                    room_volumes: Vec::new(),
                    environment_probes: Vec::new(),
                    fog_volumes: Vec::new(),
                    projectors: Vec::new(),
                    projector_refusals: Vec::new(),
                    placements: vec![root_placement(0)],
                    lights: Vec::new(),
                    palette: None,
                    proximity_sensors: Vec::new(),
                },
            ],
        };

        let removed = remove_root_geometry_duplicate_interior_placements(
            &mut interiors,
            root_entity_name,
            "Data/Objects/Ships/Test/root.cga",
        );

        // Both the no-parent root container and the root-helper container drop
        // their root.cga placement; the genuine child container keeps its own.
        assert_eq!(removed, 2);
        assert_eq!(interiors.containers[0].placements.len(), 1);
        assert_eq!(interiors.containers[1].placements.len(), 1);
        assert_eq!(interiors.containers[2].placements.len(), 1);
    }

    #[test]
    fn geometryless_child_interiors_use_inherited_scene_anchor() {
        let child = crate::types::ResolvedNode {
            entity_name: "MISC_Hull_C_Int_Rear".to_string(),
            attachment_name: "hardpoint_body_int_rear".to_string(),
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            geometry_tag: None,
            root_palette: None,
            unpainted: None,
            nmc: None,
            bones: Vec::new(),
            has_geometry: false,
            record: starbreaker_datacore::types::Record {
                name_offset: starbreaker_datacore::types::StringId2(-1),
                file_name_offset: starbreaker_datacore::types::StringId(0),
                tag_offset: starbreaker_datacore::types::StringId2(-1),
                struct_index: 0,
                id: starbreaker_common::CigGuid::EMPTY,
                instance_index: 0,
                struct_size: 0,
            },
            geometry_path: None,
            material_path: None,
            allows_child_object_containers: true,
            children: Vec::new(),
        };

        let (parent_entity_name, parent_node_name) = child_interior_parent_target(
            &child,
            "EntityClassDefinition.MISC_Hull_C",
            None,
            None,
        );

        assert_eq!(
            parent_entity_name,
            Some("EntityClassDefinition.MISC_Hull_C".to_string())
        );
        assert_eq!(
            parent_node_name,
            Some("hardpoint_body_int_rear".to_string())
        );
    }

    #[test]
    fn geometry_child_interiors_keep_child_entity_anchor() {
        let child = crate::types::ResolvedNode {
            entity_name: "MISC_Hull_C_CentralWalkway".to_string(),
            attachment_name: "hardpoint_CentralWalkway".to_string(),
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            geometry_tag: None,
            root_palette: None,
            unpainted: None,
            nmc: None,
            bones: Vec::new(),
            has_geometry: true,
            record: starbreaker_datacore::types::Record {
                name_offset: starbreaker_datacore::types::StringId2(-1),
                file_name_offset: starbreaker_datacore::types::StringId(0),
                tag_offset: starbreaker_datacore::types::StringId2(-1),
                struct_index: 0,
                id: starbreaker_common::CigGuid::EMPTY,
                instance_index: 0,
                struct_size: 0,
            },
            geometry_path: Some("Objects/Spaceships/Ships/MISC/Hull_C/Interior_Rooms/Walkway_Rigged/Hull_C_Int_CentralWalkway.cdf".to_string()),
            material_path: None,
            allows_child_object_containers: true,
            children: Vec::new(),
        };

        let (parent_entity_name, parent_node_name) = child_interior_parent_target(
            &child,
            "EntityClassDefinition.MISC_Hull_C",
            None,
            None,
        );

        assert_eq!(
            parent_entity_name,
            Some("MISC_Hull_C_CentralWalkway".to_string())
        );
        assert_eq!(parent_node_name, None);
    }

    #[test]
    fn helper_parented_light_only_root_container_zeros_local_transform() {
        let payload = crate::types::InteriorPayload {
            name: "ext_lights_rear".to_string(),
            exterior_evidence: Default::default(),
            parent_entity_name: None,
            parent_node_name: None,
            meshes: Vec::new(),
            room_volumes: Vec::new(),
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            lights: vec![crate::types::LightInfo {
                source_component: None,
                // Synthetic fixture dimensions and flags.
                bulb_radius_m: 0.25,
                plane_width_m: None,
                plane_height_m: None,
                shadow_casting: Some(false),
                max_shadow_cast_distance_m: None,
                affects_this_area_only: Some(false),
                affects_objects: None,
                affects_fog: None,
                affect_gi: Some(false),
                affect_gi_mode: None,
                attenuation_tweak: 1.0,
                plane_softness: None,
                fade_min_distance_m: None,
                fade_max_distance_m: None,
                fade_min_fade_m: None,
                fade_max_fade_m: None,
                importance: None,
                importance_name: None,
                glow_multiplier: Some(1.0),
                link_ignores_color: None,
                specular_multiplier: None,
                style_animation_speed: None,
                style_animation_phase: None,
                style_random_animation_phase: None,
                intensity_candela_proxy_model: crate::types::light_proxy_model(),
                attachment: None,
                light_style: Some(0),
                name: "Light".to_string(),
                position: [0.0, 0.0, 0.0],
                transform_basis: "cryengine_z_up".to_string(),
                rotation: [1.0, 0.0, 0.0, 0.0],
                direction_sc: [1.0, 0.0, 0.0],
                color: Some([1.0, 1.0, 1.0]),
                light_type: Some("Omni".to_string()),
                semantic_light_kind: "point".to_string(),
                intensity_raw: Some(1.0),
                intensity_unit: "cryengine_authored_intensity".to_string(),
                intensity_candela_proxy: Some(1.0),
                intensity: Some(1.0),
                radius: Some(1.0),
                radius_m: Some(1.0),
                inner_angle: None,
                outer_angle: None,
                projector_texture: None,
                active_state: String::new(),
                states: std::collections::BTreeMap::new(),
                geom_link_brush_key: None,
                geom_link: None,
                clip_box: None,
            }],
            container_transform: crate::socpak::build_container_transform([0.0, -35.0, 0.0], [0.0, 0.0, 0.0]),
            tint_palette_names: Vec::new(),
        };

        let transform = normalize_root_light_only_container_transform(
            payload.container_transform,
            true,
            &payload,
        );
        let transform = mat4_from_array(&transform);
        let (scale, rotation, translation) = transform.to_scale_rotation_translation();
        assert!(scale.abs_diff_eq(glam::Vec3::ONE, 1e-5));
        assert!(rotation.angle_between(glam::Quat::IDENTITY) < 1e-5);
        assert!(translation.abs_diff_eq(glam::Vec3::ZERO, 1e-5));
    }

    #[test]
    fn without_the_interior_only_exterior_containers_stay() {
        let names = |include_interior: bool| {
            let mut hull = light_only_payload("a", [0.0; 3]);
            hull.exterior_evidence.crew_switched_lights = true;
            let mut payloads = vec![hull, light_only_payload("b", [0.0; 3])];
            retain_requested_containers(&mut payloads, include_interior);
            payloads.into_iter().map(|p| p.name).collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["a"]);
        assert_eq!(names(true), ["a", "b"]);
    }

    pub(in crate::pipeline) fn light_only_payload(name: &str, pos: [f32; 3]) -> crate::types::InteriorPayload {
        crate::types::InteriorPayload {
            name: name.to_string(),
            exterior_evidence: Default::default(),
            parent_entity_name: None,
            parent_node_name: None,
            meshes: Vec::new(),
            room_volumes: Vec::new(),
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            lights: vec![crate::types::LightInfo {
                source_component: None,
                // Synthetic fixture dimensions and flags.
                bulb_radius_m: 0.25,
                plane_width_m: None,
                plane_height_m: None,
                shadow_casting: Some(false),
                max_shadow_cast_distance_m: None,
                affects_this_area_only: Some(false),
                affects_objects: None,
                affects_fog: None,
                affect_gi: Some(false),
                affect_gi_mode: None,
                attenuation_tweak: 1.0,
                plane_softness: None,
                fade_min_distance_m: None,
                fade_max_distance_m: None,
                fade_min_fade_m: None,
                fade_max_fade_m: None,
                importance: None,
                importance_name: None,
                glow_multiplier: Some(1.0),
                link_ignores_color: None,
                specular_multiplier: None,
                style_animation_speed: None,
                style_animation_phase: None,
                style_random_animation_phase: None,
                intensity_candela_proxy_model: crate::types::light_proxy_model(),
                attachment: None,
                light_style: Some(0),
                name: "Light".to_string(),
                position: [0.0, 0.0, 0.0],
                transform_basis: "cryengine_z_up".to_string(),
                rotation: [1.0, 0.0, 0.0, 0.0],
                direction_sc: [1.0, 0.0, 0.0],
                color: Some([1.0, 1.0, 1.0]),
                light_type: Some("Omni".to_string()),
                semantic_light_kind: "point".to_string(),
                intensity_raw: Some(1.0),
                intensity_unit: "cryengine_authored_intensity".to_string(),
                intensity_candela_proxy: Some(1.0),
                intensity: Some(1.0),
                radius: Some(1.0),
                radius_m: Some(1.0),
                inner_angle: None,
                outer_angle: None,
                projector_texture: None,
                active_state: String::new(),
                states: std::collections::BTreeMap::new(),
                geom_link_brush_key: None,
                geom_link: None,
                clip_box: None,
            }],
            container_transform: crate::socpak::build_container_transform(pos, [0.0, 0.0, 0.0]),
            tint_palette_names: Vec::new(),
        }
    }

    #[test]
    fn projector_container_is_not_a_light_only_container() {
        let mut payload = light_only_payload("synthetic", [12., 23., 34.]);
        payload.projectors.push(crate::SceneProjector {
             source_to_container_transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
             ..crate::SceneProjector::new("synthetic.soc".into(), 71, crate::IncludedObjects::from_bytes(
                &crate::included_objects::projector_tests::chunk(
                    &crate::included_objects::projector_tests::record(), 136
                )
            ).unwrap().projectors.remove(0), None)
        });
        assert_eq!(normalize_root_light_only_container_transform(
            payload.container_transform, true, &payload
        ), payload.container_transform);
    }

    #[test]
    fn child_socpak_payloads_share_the_parent_of_their_root_container() {
        // payload[0] is the root container instance authored on a parent helper
        // bone; payload[1] is a recursively-discovered child socpak. The tree
        // loader composed its transform on the root's bone-relative one.
        let root = light_only_payload("root", [0.0, -35.0, 0.0]);
        let child = light_only_payload("child", [12.0, 3.0, -7.0]);
        let mut tree = vec![root, child];

        apply_root_container_parenting(
            &mut tree,
            Some("EntityClassDefinition.Ship".to_string()),
            Some("bone".to_string()),
            true,
        );

        // Root inherits the parent metadata; being light-only under a helper it is
        // normalised to identity.
        assert_eq!(
            tree[0].parent_entity_name.as_deref(),
            Some("EntityClassDefinition.Ship")
        );
        assert_eq!(tree[0].parent_node_name.as_deref(), Some("bone"));
        assert!(mat4_from_array(&tree[0].container_transform)
            .abs_diff_eq(glam::Mat4::IDENTITY, 1e-5));

        // The child socpak keeps its own composed transform (it is not normalised
        // to identity), in the frame of the same bone.
        assert_eq!(
            tree[1].parent_entity_name.as_deref(),
            Some("EntityClassDefinition.Ship")
        );
        assert_eq!(tree[1].parent_node_name.as_deref(), Some("bone"));
        let expected_child = mat4_from_array(&crate::socpak::build_container_transform(
            [12.0, 3.0, -7.0],
            [0.0, 0.0, 0.0],
        ));
        assert!(mat4_from_array(&tree[1].container_transform).abs_diff_eq(expected_child, 1e-5));
    }
}
