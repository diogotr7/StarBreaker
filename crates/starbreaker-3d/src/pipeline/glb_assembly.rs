//! Top-level GLB assembly: `assemble_glb_with_loadout_with_progress`.
//!
//! Orchestrates the full bundled and decomposed export pipeline: resolves the
//! loadout, exports the root entity and landing gear, flattens child attachments,
//! discovers interiors, preloads meshes and textures, then calls the GLB writer
//! (or decomposed writer) with all assembled inputs. Also contains
//! `assemble_glb_with_loadout` (thin wrapper).

use std::collections::HashMap;
use std::time::Instant;

use starbreaker_common::progress::{Progress, report_checked as report_progress};
use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use crate::error::Error;
use crate::mtl;
use crate::nmc::NodeMeshCombo;
use crate::types::MaterialTextures;

use super::blend_assembly::glb_decal_lift;
use super::*;

/// Material loading policy at the assembly entry point. The first mode also
/// controls child texture loading during attachment flattening and landing gear;
/// the second controls the child geometry payloads.
fn assembly_material_modes(opts: &ExportOptions, is_fps_weapon: bool) -> (MaterialMode, MaterialMode) {
    // DDS pass-through must run before any bundled decode/PNG conversion,
    // including the FPS weapon path and all of its attachments.
    let defer_textures = opts.kind == ExportKind::Decomposed
        && (!is_fps_weapon || opts.texture_container == TextureContainer::Dds);
    let payload_material_mode = if defer_textures {
        MaterialMode::Colors
    } else {
        opts.material_mode
    };
    let child_material_mode = if defer_textures {
        MaterialMode::Colors
    } else if is_fps_weapon {
        opts.material_mode
    } else {
        match opts.material_mode {
            _ if opts.kind == ExportKind::Decomposed => MaterialMode::Colors,
            MaterialMode::None => MaterialMode::None,
            _ => MaterialMode::Colors,
        }
    };
    (payload_material_mode, child_material_mode)
}

pub fn assemble_glb_with_loadout(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    tree: &starbreaker_datacore::loadout::LoadoutTree,
    opts: &ExportOptions,
) -> Result<ExportResult, Error> {
    assemble_glb_with_loadout_with_progress(db, p4k, record, tree, opts, None, None, None, None)
}

pub fn assemble_glb_with_loadout_with_progress(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    tree: &starbreaker_datacore::loadout::LoadoutTree,
    opts: &ExportOptions,
    progress: Option<&Progress>,
    existing_asset_paths: Option<&crate::decomposed::ExistingAssetPaths>,
    existing_interior_assets: Option<&crate::decomposed::ExistingInteriorAssetMap>,
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
) -> Result<ExportResult, Error> {
    const LOADOUT_STAGE_START: f32 = 0.005;
    const ROOT_EXPORT_STAGE_START: f32 = 0.03;
    const FLATTEN_STAGE_START: f32 = 0.05;
    const ASSEMBLY_STAGE_START: f32 = 0.06;
    const ASSEMBLY_STAGE_END: f32 = 0.91;

    let total_start = Instant::now();

    ensure_supported_export_options(opts)?;

    use crate::types::EntityPayload;

    let assembly_kind = classify_entity_kind(db, record);
    let is_fps_weapon = assembly_kind == EntityAssemblyKind::FpsWeapon;

    report_progress(progress, LOADOUT_STAGE_START, "Resolving loadout")?;
    let phase_start = Instant::now();
    let (payload_material_mode, child_material_mode) =
        assembly_material_modes(opts, is_fps_weapon);
    let payload_opts = ExportOptions {
        material_mode: payload_material_mode,
        ..opts.clone()
    };

    log::info!("[mem-pipeline] resolving loadout meshes...");
    let mut resolved = resolve_loadout_meshes(db, p4k, record, tree, &payload_opts)?;
    let mut light_resolver = crate::socpak::light_component::LightResolver::new(db);
    // Animation discovery uses only the ship's own interiors, before child interiors merge in.
    let root_interiors = (opts.include_animations && !opts.format.is_stl())
        .then(|| load_interiors(db, p4k, record, opts, &mut light_resolver));
    let animation_sources = if opts.include_animations {
        super::animation_sources::discover_animation_sources(
            db,
            p4k,
            record,
            resolved.geometry_path.as_deref(),
            &resolved.children,
            opts,
            root_interiors.as_ref(),
        )
    } else {
        Vec::new()
    };
    log::info!(
        "[mem-pipeline] resolved: {} children",
        resolved.children.len()
    );
    log::info!(
        "[timing] resolve_loadout_meshes: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );

    report_progress(progress, ROOT_EXPORT_STAGE_START, "Exporting root mesh")?;
    let phase_start = Instant::now();
    let localization = load_localization_map(p4k);
    let paint_display_names = build_paint_display_name_map(db, &localization);

    // Export root entity. A bundled file loads the textures of the root later, in its paint.
    let root_opts = if opts.kind == ExportKind::Bundled && opts.material_mode.include_textures() {
        ExportOptions { material_mode: MaterialMode::Colors, ..payload_opts.clone() }
    } else {
        payload_opts.clone()
    };
    let (
        mut root_mesh,
        root_mtl,
        _,
        exported_root_nmc,
        mut root_palette,
        geometry_path,
        material_path,
        mut root_bones,
        root_skeleton_source_path,
    ) = export_entity_payload(db, p4k, record, &root_opts)?;
    let mut root_nmc = select_root_nmc(resolved.nmc, exported_root_nmc);
    if let Some(nmc) = root_nmc.as_mut() {
        super::port_nodes::add_missing_port_nodes(p4k, &geometry_path, &resolved.children, &root_bones, nmc);
        super::hull_parts::add_missing_hull_parts(p4k, &geometry_path, root_mtl.as_ref(), &mut root_mesh, nmc);
    }
    if let Some(skeleton) = root_skeleton_source_path.as_deref() {
        super::deploy_pose::deploy_gun_ports(
            db, p4k, record, skeleton, &tree.root.children, root_nmc.as_mut(), &mut root_bones,
        );
    }
    log::info!(
        "[timing] export_entity_payload: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );

    let root_animation_controller = query_animation_controller_source(db, record);
    if let Some(palette) = root_palette.as_mut() {
        populate_palette_display_name(palette, &paint_display_names);
    }
    let default_root_palette = root_palette.clone();
    log::info!(
        "[mem-pipeline] root exported: {} verts",
        root_mesh.positions.len()
    );

    // Paint the ship and its parts in the equipped paint.
    let phase_start = Instant::now();
    let unpainted = super::ship_paints::without_paint(&resolved.children);
    let painter = super::ship_paints::ShipPainter::new(db, p4k, record, &geometry_path, root_palette, root_mtl);
    let equipped = super::ship_paints::equipped_paint_tag(db, &tree.root.children);
    let hull = painter.wear(
        equipped.as_ref().map(|(item, tag)| (tag.as_str(), item.as_str())),
        &mut resolved.children,
    )?;
    if let (Some((item, tag)), None) = (&equipped, &hull.entry) {
        log::warn!("  paint '{item}': tag '{tag}' not found in SubGeometry or materialVariants");
    }
    let hull_file_is_paint = hull.entry.as_ref().is_some_and(|entry| entry.material_path.is_some());
    let (mut root_palette, mut root_mtl) = (hull.palette, hull.materials);
    if let (Some(mtl), Some(entry)) = (root_mtl.as_mut(), hull.entry) {
        mtl.paint_override = Some(entry);
    }
    // The equipped paint covers the mesh's slots as each paint of the list does. The mesh
    // keeps its slots: another paint on this scene needs them (WOR-4309).
    if let Some(mtl) = root_mtl.as_mut() {
        crate::material_slots::cover_slots(mtl, &root_mesh, painter.materials.as_ref(), || {
            crate::material_slots::load_default_material(p4k)
        })?;
    }
    log::info!(
        "[timing] equipped paint: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );

    if let Some(palette) = root_palette.as_mut() {
        populate_palette_display_name(palette, &paint_display_names);
    }

    // Load landing gear as separate child entities attached to NMC nodes.
    // Landing gear CDF geometry attaches to NMC helper bones (e.g. hardpoint_landing_gear_front).
    // Adding them as EntityPayloads lets the existing scene graph handle positioning.
    // Children skip textures to save memory, but never exceed the user's material mode.
    let child_payload_material_mode = payload_material_mode;
    let child_opts = ExportOptions {
        material_mode: child_material_mode,
        ..payload_opts.clone()
    };
    let mut landing = crate::landing::query_landing(db, record);
    let mut gear_parts = Vec::new();
    if let Some(landing) = landing.as_mut() {
        landing["hull_skeleton_path"] = serde_json::json!(root_skeleton_source_path);
        if let Some(gears) = landing["gears"].as_array_mut() {
            for (index, gear) in gears.iter_mut().enumerate() {
                let Some(path) = gear["authored_geometry_path"].as_str() else { continue };
                if is_hull_gear(p4k, path) {
                    gear["attachment_kind"] = serde_json::json!("hull");
                } else if let Some(bone) = gear["bone"].as_str() {
                    gear_parts.push((index, path.to_owned(), bone.to_owned()));
                }
            }
        }
    }
    let mut child_payloads: Vec<EntityPayload> = Vec::new();
    let mut gears = 0;
    let mut part_payloads = HashMap::new();
    report_progress(progress, FLATTEN_STAGE_START, "Flattening attachments")?;
    let phase_start = Instant::now();
    if opts.include_attachments {
        let mut gear_cache: HashMap<String, LandingGearAsset> = HashMap::new();
        for (gear_index, gear_path, bone_name) in &gear_parts {
            let asset = if let Some(cached) = gear_cache.get(gear_path.as_str()) {
                log::info!("  mesh cache hit for landing gear '{gear_path}'");
                Some(cached.clone())
            } else {
                match export_entity_from_paths(p4k, gear_path, "", &Default::default(), &child_opts) {
                    Ok((
                        gear_mesh,
                        gear_mtl,
                        _,
                        gear_nmc,
                        _,
                        gear_geometry_path,
                        gear_material_path,
                        gear_bones,
                        gear_skeleton_source_path,
                    )) => {
                        let textures = if child_payload_material_mode.include_textures() {
                            gear_mtl.as_ref().map(|materials| {
                                let mut png_cache = PngCache::new();
                                load_material_textures(
                                    p4k,
                                    materials,
                                    root_palette.as_ref(),
                                    opts.texture_mip,
                                    &mut png_cache,
                                    child_payload_material_mode.include_normals(),
                                    child_payload_material_mode.experimental(),
                                )
                            })
                        } else {
                            None
                        };
                        let new_asset = LandingGearAsset {
                            mesh: gear_mesh,
                            materials: gear_mtl,
                            textures,
                            nmc: gear_nmc,
                            geometry_path: gear_geometry_path,
                            material_path: gear_material_path,
                            bones: gear_bones,
                            skeleton_source_path: gear_skeleton_source_path,
                        };
                        gear_cache.insert(gear_path.clone(), new_asset.clone());
                        Some(new_asset)
                    }
                    Err(e) => {
                        log::warn!("  landing gear '{gear_path}' failed: {e}");
                        None
                    }
                }
            };
            if let Some(asset) = asset {
                let verts = asset.mesh.positions.len();
                child_payloads.push(EntityPayload {
                    mesh: asset.mesh,
                    materials: asset.materials,
                    textures: asset.textures,
                    nmc: asset.nmc,
                    palette: root_palette.clone(),
                    geometry_path: asset.geometry_path,
                    material_path: asset.material_path,
                    bones: asset.bones,
                    skeleton_source_path: asset.skeleton_source_path,
                    entity_name: gear_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(gear_path)
                        .to_string(),
                    entity_category: None,
                    attach_def_type: None,
                    thruster_anim_driver: None,
                    landing_gear_index: Some(*gear_index),
                    docking_collar_port: None,
                    parent_node_name: bone_name.clone(),
                    parent_entity_name: resolved.entity_name.clone(),
                    no_rotation: false,
                    offset_position: [0.0; 3],
                    offset_rotation: [0.0; 3],
                    offset_in_owner_frame: false,
                    detach_direction: [0.0; 3],
                    port_flags: String::new(),
                    ui_bindings: Vec::new(),
                });
                log::info!("  landing gear '{gear_path}' → '{bone_name}', {verts} verts");
            }
        }
        log::info!(
            "[gear] {} hardpoints, {} unique CGFs cached",
            gear_parts.len(),
            gear_cache.len(),
        );
        gears = child_payloads.len();
        part_payloads = flatten_resolved_tree(
            &resolved.children,
            &resolved.entity_name,
            None,
            db,
            p4k,
            &child_opts,
            child_payload_material_mode,
            existing_asset_paths,
            &mut child_payloads,
        );
    }
    log::info!(
        "[timing] load_landing_gear + flatten_tree: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );
    let total_child_verts: usize = child_payloads.iter().map(|c| c.mesh.positions.len()).sum();
    log::info!(
        "[mem-pipeline] flattened: {} payloads, {} total verts",
        child_payloads.len(),
        total_child_verts
    );
    let weapon_assembly = if is_fps_weapon {
        let root_assembly_geometry_path =
            resolved.geometry_path.as_deref().unwrap_or(&geometry_path);
        Some(resolve_weapon_assembly(
            p4k,
            &resolved.entity_name,
            root_assembly_geometry_path,
            &geometry_path,
            &material_path,
            &root_mesh,
            root_nmc.as_ref(),
            &root_bones,
            root_skeleton_source_path.as_deref(),
            &mut child_payloads,
        ))
    } else {
        None
    };
    report_progress(progress, ASSEMBLY_STAGE_START, "Discovering interiors")?;

    // Interior discovery (no mesh loading — JIT during GLB packing).
    let phase_start = Instant::now();
    let mut loaded_interiors = if !opts.format.is_stl() {
        root_interiors
            .unwrap_or_else(|| load_interiors(db, p4k, record, opts, &mut light_resolver))
    } else {
        LoadedInteriors::default()
    };
    if !opts.format.is_stl() {
        let root_container_names: std::collections::HashSet<String> = loaded_interiors
            .containers
            .iter()
            .map(|container| container.name.to_ascii_lowercase())
            .collect();
        let child_interiors = load_child_interiors(
            db,
            p4k,
            &resolved.entity_name,
            &resolved.children,
            &root_container_names,
            opts,
            &mut light_resolver,
        );
        merge_interiors(&mut loaded_interiors, child_interiors);
    }
    log::info!(
        "[timing] load_interiors: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );

    log::info!(
        "Assembling: root + {} child meshes + {} interior meshes ({} unique CGFs)",
        child_payloads.len(),
        loaded_interiors
            .containers
            .iter()
            .map(|c| c.placements.len())
            .sum::<usize>(),
        loaded_interiors.unique_cgfs.len()
    );

    let mut preloaded_interior_meshes = if opts.kind == ExportKind::Bundled {
        preload_interior_meshes(&loaded_interiors, p4k, &child_opts)
    } else {
        Vec::new()
    };
    if !preloaded_interior_meshes.is_empty() {
        log::info!(
            "[mem-pipeline] preloaded interior meshes: {}/{}",
            preloaded_interior_meshes
                .iter()
                .filter(|asset| asset.is_some())
                .count(),
            preloaded_interior_meshes.len()
        );
    }
    let preloaded_interior_textures = if opts.kind == ExportKind::Bundled {
        preload_interior_textures(
            &loaded_interiors,
            &preloaded_interior_meshes,
            root_palette.as_ref(),
            p4k,
            opts,
        )
    } else {
        std::collections::HashMap::new()
    };
    if !preloaded_interior_textures.is_empty() {
        log::info!(
            "[mem-pipeline] preloaded interior texture sets: {}",
            preloaded_interior_textures.len()
        );
    }
    report_progress(
        progress,
        ASSEMBLY_STAGE_START,
        if opts.kind == ExportKind::Decomposed {
            "Building structured package"
        } else {
            "Packing GLB"
        },
    )?;
    let preloaded_interior_mesh_indices = preloaded_mesh_indices(&loaded_interiors.unique_cgfs);

    // Texture loading callback: root/child entities fall back to the normal JIT
    // path, while bundled interior meshes can consume preloaded texture sets.
    let mut png_cache = PngCache::new();
    let mut tex_loader: Box<
        dyn FnMut(
            Option<&crate::mtl::MtlFile>,
            Option<&crate::mtl::TintPalette>,
        ) -> Option<MaterialTextures>,
    > = if !opts.material_mode.include_textures() {
        Box::new(|_, _| None)
    } else {
        let mip = opts.texture_mip;
        let include_normals = opts.material_mode.include_normals();
        let experimental_textures = opts.material_mode.experimental();
        Box::new(
            move |mtl: Option<&crate::mtl::MtlFile>, palette: Option<&crate::mtl::TintPalette>| {
                if let Some(material_source) =
                    mtl.and_then(|materials| materials.source_path.as_ref())
                {
                    let cache_key = PreloadedTextureKey {
                        material_source: material_source.to_ascii_lowercase(),
                        palette_hash: tint_palette_hash(palette),
                    };
                    if let Some(textures) = preloaded_interior_textures.get(&cache_key).cloned() {
                        return Some(textures);
                    }
                }

                mtl.map(|m| {
                    load_material_textures(
                        p4k,
                        m,
                        palette,
                        mip,
                        &mut png_cache,
                        include_normals,
                        experimental_textures,
                    )
                })
            },
        )
    };

    let mut interior_png_cache = PngCache::new();
    // Bundled GLB exports preload unique interior CGFs in parallel, then fall
    // back to on-demand loading for any cache misses and for decomposed exports.
    let mut interior_mesh_loader = |entry: &crate::pipeline::InteriorCgfEntry| -> Option<(
        crate::Mesh,
        Option<mtl::MtlFile>,
        Option<crate::nmc::NodeMeshCombo>,
    )> {
        let mut asset = preloaded_interior_mesh_indices
            .get(&preloaded_mesh_key(entry))
            .and_then(|&index| preloaded_interior_meshes.get_mut(index)?.take())
            .or_else(|| load_interior_mesh_asset(p4k, entry, &child_opts, &mut interior_png_cache))?;
        glb_decal_lift::lift_interior(&mut asset.0, &asset.1);
        Some(asset)
    };

    if opts.kind == ExportKind::Decomposed {
        let mut available_palettes =
            query_related_tint_palettes(db, record, default_root_palette.as_ref());
        for palette in &mut available_palettes {
            populate_palette_display_name(palette, &paint_display_names);
        }
        let phase_start = Instant::now();
        let scene = super::ship_paints::PaintedScene {
            parts: &resolved.children,
            unpainted: &unpainted,
            payloads: part_payloads,
            gears,
            equipped: equipped.as_ref().map(|(_, tag)| tag.as_str()),
            hull_file_is_paint,
        };
        let mut paint_variants = painter.paint_list(&scene, &child_opts, &paint_display_names)?;
        super::ship_paints::cover_mesh_slots(&mut paint_variants, &root_mesh, painter.materials.as_ref(), &child_payloads, p4k)?;
        log::info!("[timing] paint list: {:.2}s", phase_start.elapsed().as_secs_f32());
        let decomposed_progress =
            progress.map(|progress| progress.sub(ASSEMBLY_STAGE_START, ASSEMBLY_STAGE_END));

        // WP-P3: the vehicle's physics-grid volume, beside the colliders in the mesh assets.
        let physics_grid = if opts.include_physics {
            crate::physics_grid::query_physics_grid(db, p4k, record)?
        } else {
            None
        };
        if let Some(gears) = landing.as_mut().and_then(|value| value["gears"].as_array_mut()) {
            for child in &child_payloads {
                if let Some(index) = child.landing_gear_index {
                    gears[index]["geometry_path"] = serde_json::json!(child.geometry_path);
                    gears[index]["skeleton_path"] = serde_json::json!(child.skeleton_source_path);
                }
            }
        }
        let decomposed_input = crate::decomposed::DecomposedInput {
            entity_name: resolved.entity_name.clone(),
            geometry_path: geometry_path.clone(),
            material_path: material_path.clone(),
            assembly_kind: weapon_assembly.as_ref().map(|_| "fps_weapon".to_string()),
            weapon_assembly: weapon_assembly
                .as_ref()
                .map(|assembly| assembly.manifest.clone()),
            weapon_assembly_diagnostics: weapon_assembly
                .as_ref()
                .map(|assembly| assembly.diagnostics.clone()),
            root_mesh,
            root_materials: root_mtl,
            root_nmc,
            root_palette: root_palette.clone(),
            available_palettes,
            root_bones,
            animation_sources,
            root_animation_controller,
            children: child_payloads,
            interiors: loaded_interiors,
            paint_variants,
            animations: Vec::new(),
            physics_grid,
            landing,
            vehicle_length: crate::pipeline::vehicle::query_vehicle_length(db, record),
            character: None,
        };

        let phase_start = Instant::now();
        let decomposed = crate::pipeline::write_decomposed_export_blend(
            db,
            p4k,
            decomposed_input,
            opts,
            decomposed_progress.as_ref(),
            existing_asset_paths,
            existing_interior_assets,
            existing_asset_loader,
        )?;
        log::info!(
            "[timing] write_decomposed_export: {:.2}s",
            phase_start.elapsed().as_secs_f32()
        );

        report_progress(progress, ASSEMBLY_STAGE_END, "Writing structured package")?;

        return Ok(ExportResult {
            kind: opts.kind,
            format: opts.format,
            glb: Vec::new(),
            decomposed: Some(decomposed),
            geometry_path,
            material_path,
        });
    }

    let glb_progress =
        progress.map(|progress| progress.sub(ASSEMBLY_STAGE_START, ASSEMBLY_STAGE_END));
    let phase_start = Instant::now();
    let lift = glb_decal_lift::GlbDecalLift::new(crate::pipeline::vehicle::query_vehicle_length(db, record));
    lift.lift_entity(p4k, &mut root_mesh, &root_mtl, root_nmc.as_ref(), &material_path, &geometry_path);
    lift.lift_children(p4k, &mut child_payloads);
    log::info!("[timing] lift decals: {:.2}s", phase_start.elapsed().as_secs_f32());
    // From the materials and the palette of the equipped paint.
    let root_tex = root_mtl.as_ref().filter(|_| opts.material_mode.include_textures()).map(|materials| {
        load_material_textures(
            p4k,
            materials,
            root_palette.as_ref(),
            opts.texture_mip,
            &mut PngCache::new(),
            opts.material_mode.include_normals(),
            opts.material_mode.experimental(),
        )
    });
    let glb = crate::gltf::write_glb_with_progress(
        crate::gltf::GlbInput {
            root_mesh: Some(root_mesh),
            root_materials: root_mtl,
            root_textures: root_tex,
            root_nmc,
            root_palette: root_palette.clone(),
            skeleton_bones: root_bones,
            children: child_payloads,
            interiors: loaded_interiors,
            animations: Vec::new(),
        },
        &mut crate::gltf::GlbLoaders {
            load_textures: &mut tex_loader,
            load_interior_mesh: &mut interior_mesh_loader,
        },
        &crate::gltf::GlbOptions {
            material_mode: opts.material_mode,
            preserve_textureless_decal_primitives: false,
            preserve_material_slots: false,
            metadata: crate::gltf::GlbMetadata {
                entity_name: Some(resolved.entity_name.clone()),
                geometry_path: Some(geometry_path.clone()),
                material_path: Some(material_path.clone()),
                export_options: crate::gltf::ExportOptionsMetadata {
                    kind: format!("{:?}", opts.kind),
                    material_mode: format!("{:?}", opts.material_mode),
                    format: format!("{:?}", opts.format),
                    lod_level: opts.lod_level,
                    texture_mip: opts.texture_mip,
                    include_attachments: opts.include_attachments,
                    include_interior: opts.include_interior,
                },
            },
            fallback_palette: root_palette,
        },
        glb_progress.as_ref(),
    )?;
    log::info!(
        "[timing] write_glb_with_progress: {:.2}s",
        phase_start.elapsed().as_secs_f32()
    );

    report_progress(progress, ASSEMBLY_STAGE_END, "Writing bundled file")?;

    log::info!(
        "[timing] TOTAL export time: {:.2}s",
        total_start.elapsed().as_secs_f32()
    );

    Ok(ExportResult {
        kind: opts.kind,
        format: opts.format,
        glb,
        decomposed: None,
        geometry_path,
        material_path,
    })
}

/// A preloaded mesh carries its material, so its key names both, and the cover: one geometry can
/// have an entry per material.
fn preloaded_mesh_key(entry: &InteriorCgfEntry) -> String {
    crate::decomposed::interior_asset_lookup_key(&entry.cgf_path, entry.material_path.as_deref(), entry.cover.as_deref())
}

fn preloaded_mesh_indices(entries: &[InteriorCgfEntry]) -> HashMap<String, usize> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (preloaded_mesh_key(entry), index))
        .collect()
}

fn select_root_nmc(
    loadout_nmc: Option<NodeMeshCombo>,
    exported_nmc: Option<NodeMeshCombo>,
) -> Option<NodeMeshCombo> {
    if exported_nmc
        .as_ref()
        .is_some_and(|nmc| !nmc.nodes.is_empty())
    {
        exported_nmc
    } else {
        loadout_nmc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmc::{NmcNode, NodeMeshCombo};

    #[test]
    fn assembly_entry_defers_dds_weapon_and_child_textures() {
        for material_mode in [MaterialMode::Textures, MaterialMode::All] {
            let opts = ExportOptions {
                kind: ExportKind::Decomposed,
                texture_container: TextureContainer::Dds,
                material_mode,
                ..Default::default()
            };
            let (root_and_child_textures, child_payloads) = assembly_material_modes(&opts, true);
            assert_eq!(root_and_child_textures, MaterialMode::Colors);
            assert_eq!(child_payloads, MaterialMode::Colors);
        }
    }

    #[test]
    fn assembly_entry_preserves_png_and_bundled_weapon_modes() {
        for kind in [ExportKind::Decomposed, ExportKind::Bundled] {
            for material_mode in [
                MaterialMode::None,
                MaterialMode::Colors,
                MaterialMode::Textures,
                MaterialMode::All,
            ] {
                let opts = ExportOptions {
                    kind,
                    material_mode,
                    ..Default::default()
                };
                assert_eq!(
                    assembly_material_modes(&opts, true),
                    (material_mode, material_mode)
                );
                if kind == ExportKind::Bundled {
                    let opts = ExportOptions {
                        texture_container: TextureContainer::Dds,
                        ..opts
                    };
                    assert_eq!(
                        assembly_material_modes(&opts, true),
                        (material_mode, material_mode)
                    );
                }
            }
        }
    }

    #[test]
    fn exported_root_nmc_takes_priority_over_loadout_probe_nmc() {
        let selected = select_root_nmc(Some(nmc("loadout_root")), Some(nmc("exported_root")))
            .expect("expected an NMC");

        assert_eq!(selected.nodes[0].name, "exported_root");
    }

    #[test]
    fn preloaded_meshes_of_one_geometry_stay_apart_by_material() {
        let entries = [None, Some("idris"), Some("javelin")].map(|material| InteriorCgfEntry {
            animation_controller: None,
            cgf_path: "objects/test/wall.cgf".to_string(),
            material_path: material.map(Into::into),
            cover: None,
            name: "wall".to_string(),
        });
        let indices = preloaded_mesh_indices(&entries);
        for (index, entry) in entries.iter().enumerate() {
            assert_eq!(indices.get(&preloaded_mesh_key(entry)), Some(&index));
        }
    }

    fn nmc(root_name: &str) -> NodeMeshCombo {
        NodeMeshCombo {
            nodes: vec![NmcNode {
                name: root_name.to_string(),
                parent_index: None,
                world_to_bone: [[0.0; 4]; 3],
                bone_to_world: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                scale: [1.0; 3],
                geometry_type: 0,
                properties: std::collections::HashMap::new(),
            }],
            material_indices: vec![],
        }
    }
}
