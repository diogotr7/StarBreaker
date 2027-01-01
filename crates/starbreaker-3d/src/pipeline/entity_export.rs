//! Entity export entry points and geometry/skeleton loading helpers.
//!
//! `export_entity_payload` and `export_entity_from_paths` are the primary entity
//! export functions; `export_cgf_from_path` handles individual CGF files.
//! Geometry loading helpers: `resolve_geometry_files`, `load_geometry_parts`,
//! `skeleton_source_paths`, `load_skeleton` (the default-pose bake lives in `default_pose`).
//! Mesh helpers: `load_nmc_and_material`, `load_single_mesh`, `rebase_mesh_submeshes_to_bone_space`.
//! A LOD0 mesh takes the texture coordinates of its broken decals from LOD1
//! (`super::decal_lod_uvs`).
//! CDF exports synthesize a skeleton-backed NMC when merged skin attachments
//! reference bone indices that the primary CGF's NMC does not cover.
//! A `CA_BONE` part is placed by its CDF placement attributes
//! (`super::bone_placement`) and rigidly bound to its bone. The node offsets of
//! each later part are baked into it before the merge (`bake_part_nodes`).
//! An attachment the entity lists in `MaterialAttachments` wears the entity's material. The set of a
//! merged mesh knows its parts, for the paints ([`crate::material_slots::paint_parts`]).
//! Public types: `GeometryPart`, `ResolvedGeometry`.

use std::sync::Arc;

use starbreaker_datacore::error::QueryError;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use crate::error::Error;
use crate::material_slots::{is_listed, PartLooks, PartMaterials};
use crate::mtl;
use crate::nmc;
use crate::types::MaterialTextures;

use super::bone_placement::BonePlacement;
use super::decal_lod_uvs::take_lod1_decal_uvs;
use super::default_pose::apply_default_animation_pose_for_skel;
use super::geometry_variant::MaterialAttachments;
use super::{
    ExportFormat, ExportKind, ExportOptions, MaterialMode, PngCache, bone_world_transform,
    datacore_path_to_p4k, load_material_textures, query_item_palette, resolve_material,
    synthesize_nmc_from_bones,
};

/// Bundled result of extracting an entity's mesh data from the P4k archive.
pub(crate) type EntityPayload = (
    crate::Mesh,
    Option<mtl::MtlFile>,
    Option<MaterialTextures>,
    Option<nmc::NodeMeshCombo>,
    Option<mtl::TintPalette>,
    String,
    String,
    Vec<crate::skeleton::Bone>,
    Option<String>,
);

fn ensure_supported_export_kind(opts: &ExportOptions) -> Result<(), Error> {
    match opts.kind {
        ExportKind::Bundled | ExportKind::Decomposed => Ok(()),
    }
}

fn ensure_supported_export_format(opts: &ExportOptions) -> Result<(), Error> {
    match opts.format {
        ExportFormat::Glb | ExportFormat::Blend => Ok(()),
        _ => Err(Error::UnsupportedExportFormat(format!("{:?}", opts.format))),
    }
}

pub(crate) fn ensure_supported_export_options(opts: &ExportOptions) -> Result<(), Error> {
    ensure_supported_export_kind(opts)?;
    ensure_supported_export_format(opts)?;
    if opts.world_socpak.is_some() && (opts.kind != ExportKind::Decomposed || opts.ui_only_files) {
        return Err(Error::UnsupportedExportFormat("skybox world requires a full decomposed package".into()));
    }
    Ok(())
}

/// Export a single entity's mesh, materials, textures, NMC, and palette from DataCore + P4k.
/// Export an entity payload by resolving geometry/material paths from DataCore.
pub(crate) fn export_entity_payload(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    opts: &ExportOptions,
) -> Result<EntityPayload, Error> {
    export_entity_payload_cached(db, p4k, record, opts, &mut PngCache::new())
}

/// DataCore geometry/material paths shared by mesh export and animation rig fallback.
pub(crate) fn entity_geometry_paths(
    db: &Database, record: &Record, opts: &ExportOptions,
) -> Result<(String, String), Error> {
    let record_name = || db.resolve_string2(record.name_offset).to_string();

    let geom_compiled = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
        )
        .map_err(|e| match e {
            QueryError::PropertyNotFound { .. }
            | QueryError::TypeFilterMismatch { .. }
            | QueryError::TypeFilterRequired { .. } => Error::NoGeometryComponent {
                record_name: record_name(),
            },
            other => Error::DataCoreQuery(other),
        })?;
    let mtl_compiled = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
        )
        .map_err(|e| match e {
            QueryError::PropertyNotFound { .. }
            | QueryError::TypeFilterMismatch { .. }
            | QueryError::TypeFilterRequired { .. } => Error::NoGeometryComponent {
                record_name: record_name(),
            },
            other => Error::DataCoreQuery(other),
        })?;

    let geometry_path = db
        .query_single::<String>(&geom_compiled, record)?
        .ok_or_else(|| Error::NoGeometryComponent {
            record_name: record_name(),
        })?;

    let material_path = db
        .query_single::<String>(&mtl_compiled, record)?
        .unwrap_or_default();

    let (geometry_path, material_path) = super::geometry_variant::resolve(
        db, record, opts.geometry_tag.as_deref(), geometry_path, material_path,
    )?;

    Ok((geometry_path, material_path))
}

fn export_entity_payload_cached(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
) -> Result<EntityPayload, Error> {
    let (geometry_path, material_path) = entity_geometry_paths(db, record, opts)?;
    let attachments = super::geometry_variant::material_attachments(db, record, opts.geometry_tag.as_deref());

    let (mesh, mtl_file, textures, nmc, skeleton_bones, primary_path, skeleton_source_path) =
        load_geometry_parts(p4k, &geometry_path, &material_path, &attachments, opts, png_cache, false)?;

    if !opts.material_mode.include_materials() {
        return Ok((
            mesh,
            None,
            None,
            nmc,
            None,
            primary_path,
            material_path,
            skeleton_bones,
            skeleton_source_path,
        ));
    }

    let palette = query_item_palette(db, record, opts.geometry_tag.as_deref());
    Ok((
        mesh,
        mtl_file,
        textures,
        nmc,
        palette,
        primary_path,
        material_path,
        skeleton_bones,
        skeleton_source_path,
    ))
}

/// Export an entity payload using pre-resolved geometry/material paths (no DataCore lookup).
/// `material_attachments` names the `.cdf` attachments that wear `material_path`
/// ([`super::geometry_variant::material_attachments`]).
pub(crate) fn export_entity_from_paths(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    material_attachments: &MaterialAttachments,
    opts: &ExportOptions,
) -> Result<EntityPayload, Error> {
    export_entity_from_paths_cached(
        p4k,
        geometry_path,
        material_path,
        material_attachments,
        opts,
        &mut PngCache::new(),
        false,
    )
}

pub(crate) fn export_entity_from_paths_cached(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    material_attachments: &MaterialAttachments,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
) -> Result<EntityPayload, Error> {
    let (mesh, mtl_file, textures, nmc, skeleton_bones, primary_path, skeleton_source_path) =
        load_geometry_parts(
            p4k,
            geometry_path,
            material_path,
            material_attachments,
            opts,
            png_cache,
            use_model_bbox,
        )?;

    if !opts.material_mode.include_materials() {
        return Ok((
            mesh,
            None,
            None,
            nmc,
            None,
            primary_path,
            material_path.to_string(),
            skeleton_bones,
            skeleton_source_path,
        ));
    }

    Ok((
        mesh,
        mtl_file,
        textures,
        nmc,
        None,
        primary_path,
        material_path.to_string(),
        skeleton_bones,
        skeleton_source_path,
    ))
}

/// Shared geometry loading: resolve parts, load skeleton, load + merge meshes.
/// Returns (mesh, mtl, textures, nmc, skeleton_bones, export_path, skeleton_source_path).
fn load_geometry_parts(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    material_attachments: &MaterialAttachments,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
) -> Result<
    (
        crate::types::Mesh,
        Option<mtl::MtlFile>,
        Option<MaterialTextures>,
        Option<nmc::NodeMeshCombo>,
        Vec<crate::skeleton::Bone>,
        String,
        Option<String>,
    ),
    Error,
> {
    let mut resolved = resolve_geometry_files(p4k, geometry_path)?;
    let looks = resolved.part_looks(p4k, material_path, material_attachments);
    resolved.wear_entity_material(material_path, &material_attachments.worn);
    let primary_path = resolved.parts[0].path.clone();
    let skeleton_source_path =
        skeleton_source_paths(resolved.skeleton_path.as_deref(), &primary_path)
            .first()
            .map(|path| (*path).to_string());

    let mut skeleton_bones = load_skeleton(p4k, resolved.skeleton_path.as_deref(), &primary_path);

    if opts.apply_default_animation_pose && !skeleton_bones.is_empty() {
        for path in skeleton_source_paths(resolved.skeleton_path.as_deref(), &primary_path) {
            let updated =
                apply_default_animation_pose_for_skel(p4k, path, &mut skeleton_bones, opts);
            if updated > 0 {
                log::info!("[anim] applied default pose to {updated} bone(s) for skeleton {path}");
                break;
            }
        }
    }

    let effective_material = resolved.parts[0]
        .material_override
        .as_deref()
        .unwrap_or(material_path);
    let (mut mesh, mtl_file, mut textures, mut nmc) = load_mesh_with_binding(
        p4k,
        &primary_path,
        effective_material,
        opts,
        png_cache,
        use_model_bbox,
        &skeleton_bones,
        true,
        |_, _| {},
    )?;

    // Merge additional parts (CA_BONE/CA_SKIN attachments from CDF). Each draws
    // with its own material: the entity's when it lists the attachment, else
    // the attachment's `Material`, else its file's.
    let no_tex_opts = ExportOptions {
        material_mode: MaterialMode::Colors,
        ..opts.clone()
    };
    let mut looks = looks.into_iter();
    let first_looks = looks.next().unwrap_or_default();
    let mut materials = mtl_file.map(|mtl_file| PartMaterials::new(mtl_file, first_looks));
    for (part, looks) in resolved.parts[1..].iter().zip(looks) {
        match load_single_mesh(
            p4k,
            &part.path,
            part.material_override.as_deref().unwrap_or_default(),
            &no_tex_opts,
            png_cache,
            use_model_bbox,
        ) {
            Ok((mut extra_mesh, extra_mtl, _, part_nmc)) => {
                if let Some(part_nmc) = &part_nmc {
                    bake_part_nodes(&mut extra_mesh, &part_nmc.nodes);
                }
                match (materials.as_mut(), extra_mtl) {
                    (Some(materials), Some(extra_mtl)) => materials.add_part(&mut extra_mesh, &extra_mtl, looks),
                    _ => log::warn!("  CDF part '{}': no material set, slots left as authored", part.path),
                }
                if let Some(ref bone_name) = part.bone_name {
                    if let Some(bone) = skeleton_bones
                        .iter()
                        .find(|b| b.name.eq_ignore_ascii_case(bone_name))
                    {
                        transform_mesh_by_bone(&mut extra_mesh, bone, &part.placement);
                    }
                }
                mesh.merge_from(extra_mesh);
            }
            Err(e) => log::warn!("  CDF part '{}' failed: {e}", part.path),
        }
    }

    if let Some(materials) = materials.as_ref().filter(|m| textures.is_some() && m.added_any()) {
        textures = Some(load_material_textures(
            p4k,
            &materials.materials,
            None,
            opts.texture_mip,
            png_cache,
            opts.material_mode.include_normals(),
            opts.material_mode.experimental(),
        ));
    }
    let mtl_file = materials.map(|m| if resolved.parts.len() > 1 { m.finish() } else { m.materials });

    // Only here, after the merge: each part is in model space until all parts
    // move into bone space together (WOR-3412).
    if !nmc_covers_mesh_submesh_nodes(nmc.as_ref(), &mesh) {
        if let Some(skeleton_nmc) = synthesize_nmc_from_bones(&mesh, &skeleton_bones) {
            if rebase_mesh_submeshes_to_bone_space(&mut mesh, &skeleton_bones) {
                nmc = Some(skeleton_nmc);
            }
        }
    }

    // Physics-enabled GLBs need the original CDF to find attachment colliders.
    // Use it for the asset path too, since CDFs can share a primary skin.
    let export_path = if opts.include_physics
        && opts.kind == ExportKind::Decomposed
        && opts.format == ExportFormat::Glb
    {
        geometry_path.to_string()
    } else {
        primary_path
    };

    Ok((
        mesh,
        mtl_file,
        textures,
        nmc,
        skeleton_bones,
        export_path,
        skeleton_source_path,
    ))
}

/// Load skeleton bones from a .chr path. Returns empty vec if path is None or load fails.
pub(crate) fn skeleton_source_paths<'a>(
    skel_path: Option<&'a str>,
    geometry_path: &'a str,
) -> Vec<&'a str> {
    let mut paths = Vec::new();
    if let Some(path) = skel_path.filter(|path| !path.is_empty()) {
        paths.push(path);
    }
    if !geometry_path.is_empty()
        && !paths
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(geometry_path))
    {
        paths.push(geometry_path);
    }
    paths
}

/// Load skeleton bones from an explicit `.chr` path, falling back to the primary geometry.
/// Direct `.skin` assets can carry inline CompiledBones chunks without a companion skeleton.
pub(crate) fn load_skeleton(
    p4k: &MappedP4k,
    skel_path: Option<&str>,
    geometry_path: &str,
) -> Vec<crate::skeleton::Bone> {
    for path in skeleton_source_paths(skel_path, geometry_path) {
        let p4k_path = datacore_path_to_p4k(path);
        if let Some(bones) = p4k
            .entry_case_insensitive(&p4k_path)
            .and_then(|entry| p4k.read(entry).ok())
            .and_then(|data| crate::skeleton::parse_skeleton(&data))
        {
            return bones;
        }
    }
    Vec::new()
}

/// Move each submesh of a merged part from its own node's space into the part's
/// model space. The merged mesh keeps only the first part's node table, so
/// nothing places the nodes of a later part after the merge (WOR-3492).
fn bake_part_nodes(mesh: &mut crate::Mesh, nodes: &[nmc::NmcNode]) {
    let world = crate::nmc_world_matrices(nodes);
    let node_matrix = |submesh: &crate::types::SubMesh| {
        let world = world.get(submesh.node_parent_index as usize)?.as_ref()?;
        Some(glam::Mat4::from_cols_array(&crate::gltf::mat3x4_to_gltf(world)))
    };
    if mesh.submeshes.iter().any(|s| node_matrix(s).is_some_and(|m| m != glam::Mat4::IDENTITY)) {
        *mesh = transform_submeshes(mesh, |s| node_matrix(s).unwrap_or(glam::Mat4::IDENTITY));
    }
}

/// `mesh` with each submesh moved by its own `matrix`. Submeshes no longer
/// share vertices.
fn transform_submeshes(mesh: &crate::Mesh, matrix: impl Fn(&crate::types::SubMesh) -> glam::Mat4) -> crate::Mesh {
    let mut parts = mesh.submeshes.iter().enumerate().map(|(index, submesh)| {
        let (mut part, _) = mesh.subset(&[index]);
        part.transform(glam::Affine3A::from_mat4(matrix(submesh)));
        part
    });
    let mut rebuilt = parts.next().unwrap_or_else(crate::Mesh::empty);
    parts.for_each(|part| rebuilt.merge_from(part));
    rebuilt
}

/// Move a CA_BONE attachment to its default-pose placement on its bone
/// ([`BonePlacement::world`]) and bind it rigidly to that bone.
fn transform_mesh_by_bone(mesh: &mut crate::Mesh, bone: &crate::skeleton::Bone, placement: &BonePlacement) {
    let world = placement.world(bone_world_transform(bone));
    mesh.transform(glam::Affine3A::from_mat4(world));
    mesh.skin = Some(crate::mesh_rig::Skin::rigid(&bone.name, mesh.positions.len()));
}

pub(crate) fn rebase_mesh_submeshes_to_bone_space(
    mesh: &mut crate::Mesh,
    bones: &[crate::skeleton::Bone],
) -> bool {
    if mesh.submeshes.is_empty() || bones.is_empty() {
        return false;
    }
    // Every submesh must name a bone and reference only real vertices.
    let valid = mesh.submeshes.iter().all(|submesh| {
        let start = (submesh.first_index as usize).min(mesh.indices.len());
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        (submesh.node_parent_index as usize) < bones.len()
            && mesh.indices[start..end].iter().all(|&i| (i as usize) < mesh.positions.len())
    });
    if !valid {
        return false;
    }

    let mut rebuilt = transform_submeshes(mesh, |submesh| {
        bone_world_transform(&bones[submesh.node_parent_index as usize]).inverse()
    });
    // Bone-space parts share no frame, so the model bbox is the bounds of the
    // rebased positions (as before); the dequantization bbox is unchanged.
    if let (Some(min), Some(max)) = (
        rebuilt.positions.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])]),
        rebuilt.positions.iter().copied().reduce(|a, b| [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]),
    ) {
        rebuilt.model_min = min;
        rebuilt.model_max = max;
    }
    rebuilt.scaling_min = mesh.scaling_min;
    rebuilt.scaling_max = mesh.scaling_max;
    *mesh = rebuilt;
    true
}

/// Resolve a `.cdf` (CharacterDefinition) geometry path to the actual mesh path.
///
/// CDF files are CryXmlB documents that define a skeleton + skin attachments:
/// ```xml
/// <CharacterDefinition>
///   <Model File="path/to/skeleton.chr" />
///   <AttachmentList>
///     <Attachment Type="CA_SKIN" Binding="path/to/mesh.skin" ... />
///     <Attachment Type="CA_BONE" Binding="path/to/part.cgf" ... />
///   </AttachmentList>
/// </CharacterDefinition>
/// ```
///
/// Returns the `Binding` path of the first `CA_SKIN` attachment (the primary mesh).
/// Falls back to the first attachment with any `Binding` if no `CA_SKIN` is found.
/// A single geometry file to load, with optional bone attachment info.
pub(crate) struct GeometryPart {
    pub(crate) path: String,
    /// `AName` of the CDF attachment. None for a model or a plain geometry file.
    pub(crate) attachment_name: Option<String>,
    /// Bone name from CDF attachment (for CA_BONE placement). None for CA_SKIN.
    pub(crate) bone_name: Option<String>,
    /// Material override from CDF attachment. Takes priority over the DataCore material.
    pub(crate) material_override: Option<String>,
    /// The CDF attachment's default placement (used with `bone_name`).
    pub(crate) placement: BonePlacement,
}

/// Result of resolving a geometry path — all mesh parts plus optional skeleton.
pub(crate) struct ResolvedGeometry {
    pub(crate) parts: Vec<GeometryPart>,
    /// The CDF `<Model File>` (a `.chr` skeleton, or a `.cga`/`.cgf` whose nodes are the bones). None for direct .skin/.cgf.
    pub(crate) skeleton_path: Option<String>,
}

impl ResolvedGeometry {
    /// Give the attachments named in the comma-separated `attachments` the
    /// entity's `material` instead of the one the CDF authors.
    fn wear_entity_material(&mut self, material: &str, attachments: &str) {
        if material.is_empty() {
            return;
        }
        for part in &mut self.parts {
            let Some(name) = part.attachment_name.as_deref() else { continue };
            if is_listed(attachments, name) {
                part.material_override = Some(material.to_owned());
            }
        }
    }

    /// How each part gets its material in the paints of the entity. Read it before
    /// [`Self::wear_entity_material`], which replaces the materials that the CDF authors.
    fn part_looks(&self, p4k: &MappedP4k, material: &str, attachments: &MaterialAttachments) -> Vec<PartLooks> {
        let looks = |(index, part): (usize, &GeometryPart)| {
            let is_in = |list: &str| part.attachment_name.as_deref().is_some_and(|name| is_listed(list, name));
            let listed: Vec<bool> = attachments.paints.iter().map(|list| is_in(list)).collect();
            let bare = index == 0 && part.material_override.is_none();
            let loses_own = !bare && !material.is_empty() && is_in(&attachments.worn) && listed.contains(&false);
            let authored = part.material_override.as_deref().unwrap_or_default();
            let own = loses_own.then(|| load_nmc_and_material(p4k, &part.path, authored).1).flatten();
            PartLooks { name: part.attachment_name.clone(), bare, listed, own: own.map(Arc::new) }
        };
        self.parts.iter().enumerate().map(looks).collect()
    }
}

/// Resolve a geometry path into the list of actual mesh files to load.
///
/// - `.skin`/`.cgf` etc -> single part
/// - `.cdf` -> parse CharacterDefinition: its `.cga`/`.cgf` model (if it is one), then every Attachment binding
pub(crate) fn resolve_geometry_files(
    p4k: &MappedP4k,
    geometry_path: &str,
) -> Result<ResolvedGeometry, Error> {
    if !geometry_path.to_lowercase().ends_with(".cdf") {
        return Ok(ResolvedGeometry {
            parts: vec![GeometryPart {
                path: geometry_path.to_string(),
                attachment_name: None,
                bone_name: None,
                material_override: None,
                placement: BonePlacement::default(),
            }],
            skeleton_path: None,
        });
    }

    let p4k_path = datacore_path_to_p4k(geometry_path);
    let entry = p4k
        .entry_case_insensitive(&p4k_path)
        .ok_or_else(|| Error::FileNotFoundInP4k {
            path: p4k_path.clone(),
        })?;
    let data = p4k.read(entry).map_err(Error::P4k)?;
    parse_character_definition(geometry_path, &data)
}

/// The parts of a CryXmlB character definition (`.cdf`): a `.cga`/`.cgf` `<Model File>` first (it has a mesh; a `.chr` has
/// none), then every `<Attachment>` `Binding`, with the `BoneName` a
/// `CA_BONE` attachment is bound to, and the `<Model File>` skeleton. `geometry_path` names it in errors.
pub(crate) fn parse_character_definition(
    geometry_path: &str,
    data: &[u8],
) -> Result<ResolvedGeometry, Error> {
    let xml = starbreaker_cryxml::from_bytes(data)
        .map_err(|e| Error::Other(format!("Failed to parse CDF {geometry_path}: {e}")))?;

    let root = xml.root();
    let mut parts = Vec::new();
    let mut skeleton_path = None;

    for child in xml.node_children(root) {
        if xml.node_tag(child) == "Model" {
            let attrs: std::collections::HashMap<&str, &str> = xml.node_attributes(child).collect();
            if let Some(&file) = attrs.get("File") {
                if !file.is_empty() {
                    skeleton_path = Some(file.to_string());
                    // The engine loads a `.chr` model as a skeleton only, but a
                    // `.cga`/`.cgf` model as an object with its own mesh (an
                    // FPS LMG): that mesh is the primary part.
                    if is_mesh_model(file) {
                        parts.insert(0, GeometryPart { path: file.to_string(), attachment_name: None, bone_name: None, material_override: None, placement: BonePlacement::default() });
                    }
                }
            }
        }
        if xml.node_tag(child) == "AttachmentList" {
            for attachment in xml.node_children(child) {
                if xml.node_tag(attachment) != "Attachment" {
                    continue;
                }
                let attrs: std::collections::HashMap<&str, &str> =
                    xml.node_attributes(attachment).collect();
                if let Some(&binding) = attrs.get("Binding") {
                    if !binding.is_empty() {
                        // Use BoneName (CA_BONE rigid attachment) for bone transform.
                        // CA_SKIN attachments don't have BoneName — they share
                        // the skeleton's coordinate space and merge at origin.
                        parts.push(GeometryPart {
                            path: binding.to_string(),
                            attachment_name: attrs.get("AName").map(|s| s.to_string()),
                            bone_name: attrs.get("BoneName").map(|s| s.to_string()),
                            material_override: attrs
                                .get("Material")
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string()),
                            placement: BonePlacement::from_attributes(&attrs, geometry_path)?,
                        });
                    }
                }
            }
        }
    }

    if parts.is_empty() {
        return Err(Error::Other(format!(
            "CDF {geometry_path} has no attachments"
        )));
    }

    Ok(ResolvedGeometry {
        parts,
        skeleton_path,
    })
}

/// A `.cdf` `<Model File>` that holds geometry (`.cga`/`.cgf`), not only a skeleton (`.chr`).
fn is_mesh_model(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    lower.ends_with(".cga") || lower.ends_with(".cgf")
}

/// Load a single mesh file from the P4k, with LOD resolution and material/NMC/texture loading.
/// Resolve the companion file path (.cgam/.skinm) for a geometry path, with LOD fallback.
pub(crate) fn resolve_companion_path(
    p4k: &MappedP4k,
    p4k_geom_path: &str,
    lod_level: u32,
) -> String {
    if lod_level > 0 {
        let lod_geom = if let Some(dot) = p4k_geom_path.rfind('.') {
            format!(
                "{}_lod{}{}",
                &p4k_geom_path[..dot],
                lod_level,
                &p4k_geom_path[dot..]
            )
        } else {
            format!("{}_lod{}", p4k_geom_path, lod_level)
        };
        let lod_companion = format!("{lod_geom}m");
        if p4k.entry_case_insensitive(&lod_companion).is_some() {
            lod_companion
        } else {
            format!("{p4k_geom_path}m")
        }
    } else {
        format!("{p4k_geom_path}m")
    }
}

/// The file with the nodes and the material name of a geometry file: the file itself. That of a simpler level of a model
/// (`<model>_lod<n>.cgf`) has a mesh and nothing else, so there it is the file of the model.
pub(super) fn read_metadata(p4k: &MappedP4k, p4k_geom_path: &str) -> Option<Vec<u8>> {
    let own = crate::socpak::read_geometry_file(p4k, p4k_geom_path);
    if own.as_deref().is_some_and(|bytes| nmc::parse_nmc_full(bytes).is_none() && mtl::extract_mtl_name(bytes).is_none())
        && let Some(model) = model_of_level(p4k_geom_path)
        && let Some(bytes) = crate::socpak::read_geometry_file(p4k, &model)
    {
        return Some(bytes);
    }
    own
}

/// `a/b_lod2.cgf` -> `a/b.cgf`. `None`: the name is not that of a level.
fn model_of_level(path: &str) -> Option<String> {
    let (stem, extension) = path.rsplit_once('.')?;
    let at = stem.to_ascii_lowercase().rfind("_lod")?;
    let level = &stem[at + 4..];
    (!level.is_empty() && level.bytes().all(|byte| byte.is_ascii_digit())).then(|| format!("{}.{extension}", &stem[..at]))
}

/// Load NMC and material from the metadata file (.cga/.cgf/.skin).
/// Never fails — returns None for each if the file is missing.
pub(crate) fn load_nmc_and_material(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
) -> (Option<nmc::NodeMeshCombo>, Option<mtl::MtlFile>) {
    let p4k_geom_path = datacore_path_to_p4k(geometry_path);
    let metadata_bytes = read_metadata(p4k, &p4k_geom_path);

    let mtl_file = resolve_material(
        p4k,
        material_path,
        &p4k_geom_path,
        metadata_bytes.as_deref(),
    );

    let nmc =
        metadata_bytes
            .as_deref()
            .and_then(nmc::parse_nmc_full)
            .map(|(nodes, mat_indices)| nmc::NodeMeshCombo {
                nodes,
                material_indices: mat_indices,
            });

    (nmc, mtl_file)
}

/// Load one geometry file's mesh, materials, textures and node hierarchy.
/// Broken decal texture coordinates of LOD0 come from LOD1
/// ([`super::decal_lod_uvs`]).
/// Coincident copies of opaque surfaces are dropped once the materials are
/// resolved, and faces covered in part are cut ([`crate::mesh_dedup`]).
pub(crate) fn load_single_mesh(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
) -> Result<
    (
        crate::Mesh,
        Option<mtl::MtlFile>,
        Option<MaterialTextures>,
        Option<nmc::NodeMeshCombo>,
    ),
    Error,
> {
    load_mesh_with_binding(p4k, geometry_path, material_path, opts, png_cache, use_model_bbox, &[], true, |_, _| {})
}

/// [`load_single_mesh`], with `before_drop` called on the mesh and the
/// stream file's bytes (`.skinm` / `.cgfm`) before the coincident-copy drop
/// shifts the submesh index ranges, while they still match the file's
/// submesh descriptors (the character clothing zones). The mesh keeps the
/// file's vertices, one for one: no face is cut.
pub(crate) fn load_single_mesh_with(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
    before_drop: impl FnOnce(&mut crate::Mesh, &[u8]),
) -> Result<
    (
        crate::Mesh,
        Option<mtl::MtlFile>,
        Option<MaterialTextures>,
        Option<nmc::NodeMeshCombo>,
    ),
    Error,
> {
    load_mesh_with_binding(
        p4k, geometry_path, material_path, opts, png_cache, use_model_bbox, &[], false, before_drop,
    )
}

#[allow(clippy::too_many_arguments)]
fn load_mesh_with_binding(
    p4k: &MappedP4k,
    geometry_path: &str,
    material_path: &str,
    opts: &ExportOptions,
    png_cache: &mut PngCache,
    use_model_bbox: bool,
    skeleton: &[crate::skeleton::Bone],
    cut_covered: bool,
    before_drop: impl FnOnce(&mut crate::Mesh, &[u8]),
) -> Result<
    (
        crate::Mesh,
        Option<mtl::MtlFile>,
        Option<MaterialTextures>,
        Option<nmc::NodeMeshCombo>,
    ),
    Error,
> {
    let p4k_geom_path = datacore_path_to_p4k(geometry_path);
    let companion_path = resolve_companion_path(p4k, &p4k_geom_path, opts.lod_level);

    let mesh_bytes = crate::socpak::read_geometry_file(p4k, &companion_path).ok_or_else(|| {
        Error::FileNotFoundInP4k {
            path: companion_path.clone(),
        }
    })?;

    let (nmc, mut mtl_file) = load_nmc_and_material(p4k, geometry_path, material_path);
    // The metadata file (.skin / .cgf) holds the bone table naming the skin's joints.
    let metadata_bytes = read_metadata(p4k, &p4k_geom_path);
    // Synthetic nodes follow the destination .chr, while the split indices
    // initially follow the source skin. Authored NMC geometry keeps its own nodes.
    let target_nodes = (nmc.is_none() && !skeleton.is_empty())
        .then(|| skeleton.iter().map(|bone| bone.name.as_str()).collect::<Vec<_>>());
    let mut mesh = crate::parse_skin_pair_with_node_binding(
        &mesh_bytes, metadata_bytes.as_deref(), use_model_bbox, target_nodes.as_deref(),
    ).map_err(|error| match error {
        Error::Other(message) => Error::Other(format!("{geometry_path}: {message}")),
        other => other,
    })?;
    if material_path_is_incompatible_with_mesh(&mesh, mtl_file.as_ref()) {
        if let Some(fallback_mtl) = resolve_material(p4k, "", &p4k_geom_path, metadata_bytes.as_deref()) {
            if !material_path_is_incompatible_with_mesh(&mesh, Some(&fallback_mtl)) {
                log::debug!(
                    "material override '{}' does not cover mesh material ids for {}; using geometry metadata material {}",
                    material_path,
                    geometry_path,
                    fallback_mtl.source_path.as_deref().unwrap_or("<unknown>")
                );
                mtl_file = Some(fallback_mtl);
            }
        }
    }
    if opts.lod_level == 0 {
        let lod1_path = resolve_companion_path(p4k, &p4k_geom_path, 1);
        let load_lod1 = || {
            // Without a LOD1 file the path is that of LOD0.
            let bytes = (lod1_path != companion_path).then(|| crate::socpak::read_geometry_file(p4k, &lod1_path))??;
            crate::parse_skin_pair_with_node_binding(&bytes, metadata_bytes.as_deref(), use_model_bbox, target_nodes.as_deref())
                .inspect_err(|error| log::warn!("{lod1_path}: {error}; the LOD0 decals keep their coordinates"))
                .ok()
        };
        let decals = take_lod1_decal_uvs(&mut mesh, mtl_file.as_ref(), load_lod1);
        if !decals.is_empty() {
            log::info!("{geometry_path}: broken LOD0 decals take the LOD1 texture coordinates (node, slot): {decals:?}");
        }
    }
    // Every submesh draws with the material the engine resolves for its slot.
    if let Some(mtl) = mtl_file.as_mut() {
        crate::material_slots::resolve_material_slots(&mut mesh, mtl, || {
            crate::material_slots::load_default_material(p4k)
        })?;
        crate::picture_box::draw_pictures_on_box(&mut mesh, mtl);
    }
    before_drop(&mut mesh, &mesh_bytes);
    // First: the steps below take the normals as the side a face looks to.
    let inward = crate::inward_normals::turn_inward_part_normals(&mut mesh);
    if inward > 0 {
        log::debug!("{geometry_path}: turned the normals of {inward} faces on parts whose normals look in");
    }
    // Before the drop: a turned face counts as a cover of the faces under it.
    let reversed = crate::reversed_faces::turn_reversed_solid_faces(&mut mesh, mtl_file.as_ref());
    if reversed > 0 {
        log::debug!("{geometry_path}: turned the corner order of {reversed} reversed solid faces");
    }
    let drop = if cut_covered {
        crate::mesh_dedup::cut_opaque_covered_triangles
    } else {
        crate::mesh_dedup::drop_opaque_coincident_triangles
    };
    let dropped = drop(&mut mesh, mtl_file.as_ref());
    if dropped > 0 {
        log::debug!("{geometry_path}: dropped or cut {dropped} covered triangles on opaque materials");
    }
    let turned = crate::decal_normals::turn_backward_decal_normals(&mut mesh, mtl_file.as_ref());
    if turned > 0 {
        log::debug!("{geometry_path}: turned the normals of {turned} backward decal faces");
    }

    let textures = if !opts.material_mode.include_textures() {
        None
    } else {
        mtl_file.as_ref().map(|mtl| {
            load_material_textures(
                p4k,
                mtl,
                None,
                opts.texture_mip,
                png_cache,
                opts.material_mode.include_normals(),
                opts.material_mode.experimental(),
            )
        })
    };

    Ok((mesh, mtl_file, textures, nmc))
}

fn material_path_is_incompatible_with_mesh(
    mesh: &crate::Mesh,
    mtl_file: Option<&mtl::MtlFile>,
) -> bool {
    let Some(mtl_file) = mtl_file else {
        return false;
    };
    // A single material (no `<SubMaterials>`) serves every slot, as in the
    // engine (`crate::material_slots`): it always covers the mesh.
    if !mtl_file.material_set.sub_materials {
        return false;
    }
    !mesh_material_ids_fit_material_count(mesh, mtl_file.materials.len() as u32)
}

fn mesh_material_ids_fit_material_count(mesh: &crate::Mesh, material_count: u32) -> bool {
    mesh.submeshes
        .iter()
        .all(|submesh| submesh.material_id < material_count)
}

fn nmc_covers_mesh_submesh_nodes(nmc: Option<&nmc::NodeMeshCombo>, mesh: &crate::Mesh) -> bool {
    let Some(nmc) = nmc.filter(|nmc| !nmc.nodes.is_empty()) else {
        return false;
    };
    mesh.submeshes
        .iter()
        .all(|submesh| (submesh.node_parent_index as usize) < nmc.nodes.len())
}

#[cfg(test)]
#[path = "merged_parts_tests.rs"]
pub(crate) mod merged_parts_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmc::{NmcNode, NodeMeshCombo};
    use crate::types::SubMesh;

    #[test]
    fn the_name_of_a_level_says_its_model() {
        let of = |path: &str| model_of_level(path);
        assert_eq!([of(r"a_lod1\b_lod2.cgf"), of("a/B_LOD12.cga")], [Some(r"a_lod1\b.cgf".into()), Some("a/B.cga".into())]);
        assert_eq!([of("a_lod1/b.cgf"), of("a/b_lod.cgf"), of("a/b_lod1x.cgf"), of("a/b")], [None, None, None, None]);
    }

    /// The only model that a planet places and whose mesh hangs on a moved node (727 models, WOR-4924).
    #[test]
    fn live_a_level_hangs_on_the_nodes_of_its_model() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let [full, level] = ["", "_lod1"].map(|level| {
            let (nodes, materials) = load_nmc_and_material(p4k, &format!("Objects/planets/flora/grass/moss_01/moss_01_a{level}.cgf"), "");
            (nodes.unwrap().nodes.iter().map(|node| (node.name.clone(), node.bone_to_world)).collect::<Vec<_>>(), materials.unwrap().source_path)
        });
        assert_eq!(full, level);
        assert!(full.0.iter().any(|(_, place)| place[0][3] != 0.0 || place[1][3] != 0.0 || place[2][3] != 0.0 || place[0][0] != 1.0), "{full:?}");
    }

    /// WOR-1914: a `.cdf` whose `<Model File>` is a `.cga` (the LMG) has its
    /// mesh in that file: it is the first part, before the `CA_BONE`
    /// attachments that hang on its nodes. A `.chr` model is a skeleton only.
    #[test]
    fn a_cga_model_is_the_first_mesh_part_and_a_chr_model_is_not_a_part() {
        use crate::character::cdf::tests::encode_cdf;
        let cga = encode_cdf("objects/w/lmg.cga", &[("ammo", "objects/w/bullet.cgf", "", "0")]);
        let parsed = parse_character_definition("w.cdf", &cga).unwrap();
        let paths: Vec<&str> = parsed.parts.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["objects/w/lmg.cga", "objects/w/bullet.cgf"]);
        assert_eq!(parsed.parts[0].bone_name, None);
        assert_eq!(parsed.skeleton_path.as_deref(), Some("objects/w/lmg.cga"), "its nodes place the attachments");

        let chr = encode_cdf("objects/w/rifle.chr", &[("body", "objects/w/rifle.skin", "", "0")]);
        let parsed = parse_character_definition("r.cdf", &chr).unwrap();
        let paths: Vec<&str> = parsed.parts.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["objects/w/rifle.skin"]);
        assert_eq!(parsed.skeleton_path.as_deref(), Some("objects/w/rifle.chr"));
    }

    /// WOR-2724: a `CA_BONE` attachment's default placement comes from its
    /// CDF `Rotation`/`Position` (model space) and `RelRotation`/`RelPosition`
    /// (bone space); each component is read only when present.
    #[test]
    fn a_cdf_bone_attachment_reads_its_default_placement() {
        let cdf = crate::test_xml::encode(
            r#"<CharacterDefinition><Model File="s.chr"/><AttachmentList>
            <Attachment Type="CA_BONE" AName="a" Binding="a.cgf" Rotation="0.99999994,0,0,0" RelPosition="0,0,0" BoneName="b"/>
            <Attachment Type="CA_BONE" AName="c" Binding="c.cgf" Position="1,2,3" RelRotation="0,0,0,1" BoneName="b"/>
            </AttachmentList></CharacterDefinition>"#,
        );
        let parsed = parse_character_definition("p.cdf", &cdf).unwrap();
        let a = &parsed.parts[0].placement;
        assert_eq!(a.rotation, Some(glam::Quat::from_xyzw(0.0, 0.0, 0.0, 0.99999994)));
        assert_eq!((a.position, a.rel_rotation, a.rel_position), (None, None, Some(glam::Vec3::ZERO)));
        let c = &parsed.parts[1].placement;
        assert_eq!(c.position, Some(glam::Vec3::new(1.0, 2.0, 3.0)));
        assert_eq!(c.rel_rotation, Some(glam::Quat::from_xyzw(0.0, 0.0, 1.0, 0.0)), "w,x,y,z order");
        assert_eq!((c.rotation, c.rel_position), (None, None));
    }

    /// WOR-2724: the ATLS IKTI emblems carry an identity model-space
    /// `Rotation` and a zero `RelPosition`: in the default pose they sit at
    /// the bone's position in the model's orientation, not turned by the bone
    /// (which floated them off the suit). Still rigidly bound to the bone.
    #[test]
    fn a_model_space_rotation_is_not_turned_by_the_bone() {
        let mut mesh = tangent_triangle();
        let placement = BonePlacement {
            rotation: Some(glam::Quat::IDENTITY),
            rel_position: Some(glam::Vec3::ZERO),
            ..Default::default()
        };
        transform_mesh_by_bone(&mut mesh, &rotated_bone("knee"), &placement);
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(close(mesh.positions[1], [11.0, 0.0, 0.0]), "{:?}", mesh.positions[1]);
        let skin = mesh.skin.expect("rigid skin to the bone");
        assert_eq!(skin.joint_names, vec!["knee".to_string()]);
    }

    /// A model-space `Position` without `RelPosition` is where the part sits;
    /// a `RelRotation` turns it in the bone's frame.
    #[test]
    fn model_space_position_and_bone_space_rotation_compose() {
        let mut mesh = tangent_triangle();
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let placement = BonePlacement {
            position: Some(glam::Vec3::new(0.0, 5.0, 0.0)),
            rel_rotation: Some(glam::Quat::from_xyzw(0.0, 0.0, h, h)),
            ..Default::default()
        };
        transform_mesh_by_bone(&mut mesh, &rotated_bone("hand"), &placement);
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        // bone 90 deg about Z then 90 more: +X maps to -X.
        assert!(close(mesh.positions[1], [-1.0, 5.0, 0.0]), "{:?}", mesh.positions[1]);
    }

    fn rotated_bone(name: &str) -> crate::skeleton::Bone {
        // 90 degrees about +Z, at (10, 0, 0); quaternion stored [w, x, y, z]
        let h = std::f32::consts::FRAC_1_SQRT_2;
        crate::skeleton::Bone {
            name: name.to_string(),
            parent_index: None,
            object_node_index: None,
            local_position: [10.0, 0.0, 0.0],
            local_rotation: [h, 0.0, 0.0, h],
            world_position: [10.0, 0.0, 0.0],
            world_rotation: [h, 0.0, 0.0, h],
            bind_world_position: [10.0, 0.0, 0.0],
            bind_world_rotation: [h, 0.0, 0.0, h],
        }
    }

    fn tangent_triangle() -> crate::Mesh {
        let mut mesh = crate::Mesh::empty();
        mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.indices = vec![0, 1, 2];
        mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 3]);
        mesh.tangents = Some(vec![[1.0, 0.0, 0.0, -1.0]; 3]);
        mesh.colors = Some(vec![[1, 2, 3, 4]; 3]);
        mesh.submeshes = vec![SubMesh { zone: None,
            material_name: None,
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 0,
        }];
        mesh.model_max = [1.0, 1.0, 0.0];
        mesh
    }

    /// A CA_BONE part follows its bone: every spatial stream (tangents too)
    /// is moved into the bone's frame and the part is rigidly skinned to it.
    #[test]
    fn transform_mesh_by_bone_moves_tangents_and_binds_the_bone() {
        let mut mesh = tangent_triangle();
        transform_mesh_by_bone(&mut mesh, &rotated_bone("hand"), &BonePlacement::default());
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(close(mesh.positions[1], [10.0, 1.0, 0.0]), "{:?}", mesh.positions[1]);
        let t = mesh.tangents.as_ref().unwrap()[0];
        assert!(close([t[0], t[1], t[2]], [0.0, 1.0, 0.0]) && t[3] == -1.0, "{t:?}");
        let skin = mesh.skin.expect("rigid skin to the bone");
        assert_eq!(skin.joint_names, vec!["hand".to_string()]);
        assert!(skin.weights.iter().all(|w| w[0] == 1.0));
    }

    /// Rebasing into bone space rotates tangents with normals and keeps every
    /// other per-vertex stream.
    #[test]
    fn rebase_into_bone_space_moves_tangents_and_keeps_streams() {
        let mut mesh = tangent_triangle();
        assert!(rebase_mesh_submeshes_to_bone_space(&mut mesh, &[rotated_bone("root")]));
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        let t = mesh.tangents.as_ref().unwrap()[0];
        assert!(close([t[0], t[1], t[2]], [0.0, -1.0, 0.0]), "inverse rotation: {t:?}");
        assert_eq!(mesh.colors, Some(vec![[1, 2, 3, 4]; 3]));
        assert!(close(mesh.positions[0], [0.0, 10.0, 0.0]), "{:?}", mesh.positions[0]);
    }

    #[test]
    fn mesh_material_ids_detect_material_override_that_cannot_cover_mesh() {
        let mesh = slots_0_and_2_mesh();
        assert!(mesh_material_ids_fit_material_count(&mesh, 3));
        assert!(!mesh_material_ids_fit_material_count(&mesh, 2));
    }

    /// WOR-2125: a DataCore material override that is a single material (no
    /// `<SubMaterials>`) serves every slot of the mesh (`material_slots`), so
    /// the export keeps it instead of falling back to the mesh's own `.mtl`
    /// (the Gladius retro thrusters' `fx_transparent_material.mtl`).
    #[test]
    fn single_material_override_covers_every_mesh_slot() {
        let mesh = slots_0_and_2_mesh();
        let single = mtl::parse_mtl(&crate::test_xml::encode(r#"<Material Shader="Illum"/>"#)).unwrap();
        assert!(!material_path_is_incompatible_with_mesh(&mesh, Some(&single)));
        let multi = mtl::parse_mtl(&crate::test_xml::encode(
            r#"<Material MtlFlags="256"><SubMaterials><Material Shader="Illum"/></SubMaterials></Material>"#,
        ))
        .unwrap();
        assert!(material_path_is_incompatible_with_mesh(&mesh, Some(&multi)));
    }

    fn slots_0_and_2_mesh() -> crate::Mesh {
        crate::Mesh {
            positions: Vec::new(),
            indices: Vec::new(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes: vec![
                SubMesh { zone: None,
                    material_name: None,
                    material_id: 0,
                    source_material_id: None,
                    first_index: 0,
                    num_indices: 3,
                    first_vertex: 0,
                    num_vertices: 3,
                    node_parent_index: 0,
                },
                SubMesh { zone: None,
                    material_name: None,
                    material_id: 2,
                    source_material_id: None,
                    first_index: 3,
                    num_indices: 3,
                    first_vertex: 3,
                    num_vertices: 3,
                    node_parent_index: 0,
                },
            ],
            model_min: [0.0; 3],
            model_max: [0.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [0.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    #[test]
    fn nmc_coverage_detects_merged_skin_submeshes_outside_primary_cgf_nodes() {
        let mesh = crate::Mesh {
            positions: Vec::new(),
            indices: Vec::new(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes: vec![
                SubMesh { zone: None,
                    material_name: None,
                    material_id: 0,
                    source_material_id: None,
                    first_index: 0,
                    num_indices: 3,
                    first_vertex: 0,
                    num_vertices: 3,
                    node_parent_index: 0,
                },
                SubMesh { zone: None,
                    material_name: None,
                    material_id: 1,
                    source_material_id: None,
                    first_index: 3,
                    num_indices: 3,
                    first_vertex: 3,
                    num_vertices: 3,
                    node_parent_index: 2,
                },
            ],
            model_min: [0.0; 3],
            model_max: [0.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [0.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        };
        let primary_cgf_nmc = NodeMeshCombo {
            nodes: vec![nmc_node("body", None)],
            material_indices: Vec::new(),
        };

        assert!(!nmc_covers_mesh_submesh_nodes(
            Some(&primary_cgf_nmc),
            &mesh
        ));
    }

    fn nmc_node(name: &str, parent_index: Option<u16>) -> NmcNode {
        NmcNode {
            name: name.to_string(),
            parent_index,
            world_to_bone: [[0.0; 4]; 3],
            bone_to_world: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            scale: [1.0; 3],
            geometry_type: 0,
            properties: std::collections::HashMap::new(),
        }
    }
}
