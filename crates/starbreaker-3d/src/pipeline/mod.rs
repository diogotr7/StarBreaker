//! Public pipeline module: type definitions, utility helpers, and module re-exports.
//!
//! Declares sub-modules and re-exports their public surfaces. Defines the primary
//! export types (`ExportOptions`, `ExportResult`, `ExportKind`, `ExportFormat`,
//! `MaterialMode`, `DecomposedExport`) and low-level utilities that are called from
//! many sub-modules: `datacore_path_to_p4k`, `socpaks_to_glb`,
//! `dump_nmc_nodes`, `dump_hierarchy`.

use std::collections::HashSet;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;
use starbreaker_dds::ReadSibling;
use starbreaker_p4k::MappedP4k;

use crate::error::Error;
use crate::mtl;
use crate::nmc;
use crate::types::MaterialTextures;

mod textures;

#[cfg(test)]
thread_local! {
    /// Observe bundled texture loads on a dedicated single-thread test pool.
    pub(crate) static BUNDLED_TEXTURE_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
use self::textures::*;
pub(crate) use self::textures::{cached_load, decode_png, encode_png, is_srgb_png, srgb_byte};
pub(crate) use self::textures::{
    PngCache, RoughnessCache, encode_png_rgba, is_normal_map, is_one_channel, load_diffuse_texture, load_red_texture, load_material_textures, load_normal_texture, tag_png_color_encoding, has_png_color_encoding,
    load_roughness_texture, load_roughness_texture_status_result, load_package_texture_dds,
    pack_perceptual_roughness_as_metallic_roughness_png, png_cache_key, take_cached_load_keyed,
};
mod container_frame;
mod interiors;
mod omitted_parts;
pub(crate) use self::interiors::*;
pub use crate::socpak::SocpakHierarchyNode;
pub(crate) mod nmc_bridge;
pub(crate) use self::nmc_bridge::*;
mod child_payload;
mod rtt_stage;
pub(crate) use self::child_payload::*;
mod holo_volume;
mod loadout;
mod root_paint;
mod ship_paints;
pub use self::ship_paints::{paint_display_names, ship_paint_report};
mod port_nodes;
mod deploy_pose;
mod hull_parts;
pub use self::loadout::resolve_loadout_meshes;
pub(crate) use self::loadout::*;
mod default_pose;
pub(crate) mod entity_export;
mod decal_lod_uvs;
pub use self::decal_lod_uvs::{DecalPart, take_lod1_decal_uvs};
pub(crate) mod bone_placement;
mod geometry_variant;
pub(crate) use self::entity_export::*;
mod weapon_assembly;
pub(crate) use self::weapon_assembly::*;

pub(crate) mod palette;
pub use self::palette::*;
mod tint_palette_path;
mod interior_animation;
pub(crate) mod interior_entities;
pub(crate) use self::interior_animation::*;
pub(crate) mod engine_glow;
mod entity_index;
pub use self::entity_index::{add_built_in_loadout_repairs, archive_entity_index, find_archive_mesh};
mod vehicle_xml;
pub use self::vehicle_xml::resolve_archive_loadout;
mod vehicle;
pub use self::vehicle::*;
mod vehicle_lights;
pub use vehicle_lights::VehicleLightPort;
pub(crate) use vehicle_lights::load_owner_light_ports;
mod light_catalogue;
pub use light_catalogue::{EntityLight, LightCatalogue, entity_light_catalogue};
pub(crate) use light_catalogue::collect_entity_lights;
mod model_library;
pub use model_library::{ModelLibrary, export_models};
pub(crate) use model_library::model_materials;
pub(crate) mod animation_sources;
mod clip_catalogue;
pub use clip_catalogue::entity_clip_catalogue;
mod glb_assembly;
pub use self::glb_assembly::{assemble_glb_with_loadout, assemble_glb_with_loadout_with_progress};
pub(crate) mod blend_assembly;
pub(crate) use blend_assembly::mesh_to_blend;
pub(crate) use blend_assembly::decal_paint::DecalAlpha;
pub use self::blend_assembly::write_decomposed_export_blend;

pub fn inspect_socpak_hierarchy(
    p4k: &MappedP4k,
    socpak_path: &str,
) -> Result<crate::socpak::SocpakHierarchyNode, Error> {
    crate::socpak::inspect_interior_tree_from_socpak(p4k, socpak_path)
}

type InteriorMeshAsset = (
    crate::Mesh,
    Option<mtl::MtlFile>,
    Option<nmc::NodeMeshCombo>,
);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PreloadedTextureKey {
    material_source: String,
    palette_hash: u64,
}

/// How materials are represented in the export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MaterialMode {
    /// No material data. Plain white surfaces.
    None,
    /// Tint colors from palette/layers, NoDraw hidden, glass marked as transmissive.
    /// Material names and full MTL properties preserved in glTF extras.
    /// Deterministic — only acts on unambiguous shader signals.
    Colors,
    /// Colors + diffuse/normal/roughness textures for materials with direct texture slots.
    /// Tangents included automatically. Deterministic.
    Textures,
    /// Everything we can extract, correctness not guaranteed.
    /// Includes layer textures, alpha mode inference, decal classification, roughness defaults.
    All,
}

/// Top-level export kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportKind {
    /// Bundled scene export using a single-file artifact such as GLB.
    Bundled,
    /// Decomposed scene export using reusable assets and sidecar metadata.
    Decomposed,
}

/// Output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportFormat {
    /// Standard render export (GLB with materials).
    Glb,
    /// 3D print export (STL, no materials, no decals, glass solid, no interior).
    Stl,
    /// Blender decomposed export (separate .blend files with scene.blend linking).
    Blend,
}

/// Storage container for decomposed source textures. Bundled exports remain PNG.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TextureContainer {
    #[default]
    Png,
    Dds,
}
impl TextureContainer {
    fn is_png(&self) -> bool { *self == Self::Png }
}

/// Options for controlling the export pipeline. An export stamp holds them, and `export_stamp::request_of` reads
/// them back: a field that an older stamp does not have takes its default, an unknown one is an error.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExportOptions {
    /// Top-level export kind.
    pub kind: ExportKind,
    /// Output format.
    pub format: ExportFormat,
    /// Material detail level.
    pub material_mode: MaterialMode,
    /// Include attached items (weapons, thrusters, landing gear, seats, etc.)
    pub include_attachments: bool,
    /// Include interior rooms from socpak object containers. Exterior containers
    /// (hull glows and lamps, see `socpak::exterior`) are included either way.
    pub include_interior: bool,
    /// Include lights from interior object containers (KHR_lights_punctual).
    pub include_lights: bool,
    /// Include NoDraw submeshes and sidecar entries in decomposed exports.
    pub include_nodraw: bool,
    /// Include shield generators and shield controllers (by item type).
    pub include_shields: bool,
    /// LOD level (0 = highest detail, 1+ = lower).
    pub lod_level: u32,
    /// Texture mip level (0 = full resolution, 2 = 1/4 res, 4 = 1/16 res).
    pub texture_mip: u32,
    /// Pass supported decomposed textures through as DDS; PNG retains upstream behavior.
    #[serde(skip_serializing_if = "TextureContainer::is_png")]
    pub texture_container: TextureContainer,
    /// Decomposed mesh GLBs carry the source's CryPhysics collision geometry (`StatObjPhysics`) as glTF node
    /// `extras.sc_physics` (docs/decomposed-export-contract.md); false keeps upstream output unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_physics: bool,
    /// Worker threads for parallel export phases. 0 = auto/all available cores, 1 = sequential.
    pub threads: usize,
    /// Export animation clips into decomposed scene sidecars.
    pub include_animations: bool,
    /// Apply default-state animation poses (e.g. landing-gear-deployed) to
    /// skeletons that ship a `.chrparams` file. Affects the rest pose written
    /// into the GLB / decomposed skeleton data.
    pub apply_default_animation_pose: bool,
    /// Animation event tags (chrparams `<Animation name="…"/>`) to look up
    /// when `apply_default_animation_pose` is enabled. The first match wins
    /// per skeleton. Default: `landing_gear_extend`.
    pub default_animation_tags: Vec<String>,
    /// Optional subdirectory under `Packages/` for decomposed outputs.
    /// Example: `ship` writes manifests to `Packages/ship/<package>/...` while
    /// still keeping shared assets under `Data/...`.
    pub decomposed_package_subdir: Option<String>,
    /// Attach this Skybox OC's environment to a full decomposed package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_socpak: Option<String>,
    /// Decomposed fast path: emit only UI-generated images and required scene manifests.
    /// Projected texture paths in this mode remain PNG-only.
    pub ui_only_files: bool,
    /// Optional normalized lowercase socpak paths to include during inherited
    /// interior discovery. `None` exports every discovered container.
    #[serde(serialize_with = "crate::export_stamp::serialize_socpak_filter")]
    pub socpak_path_filter: Option<HashSet<String>>,
    pub geometry_tag: Option<String>,
    /// When set, large binary payloads (textures, UI renders, EXRs) are written
    /// to `<root>/<relative path>` as they are produced to bound memory use.
    /// Use a private staging root if publishing an export over existing files.
    /// Consume the staged bytes for paths in `DecomposedExport::streamed_paths`.
    pub stream_output_root: Option<std::path::PathBuf>,
    /// Live export root when payloads stream into a private staging directory.
    /// Shader reuse and export provenance use this path when set.
    #[serde(skip)]
    pub decomposed_output_root: Option<std::path::PathBuf>,
    /// Decomposed exports: translate the compiled shader of each material to
    /// a shader graph (`docs/shader-graph-contract.md`). `false`: no graphs.
    pub shader_graphs: bool,
    /// Decomposed exports with existing asset paths: a material sidecar that
    /// exists is named, not made again (no texture or shader graph work for
    /// it). The caller then makes sure its shader graphs exist. For the
    /// outfit form of a character package (WOR-1984).
    #[serde(skip)]
    pub reuse_existing_sidecars: bool,
    /// Decomposed exports of the models of a planet: the air that their materials have in front of them, and the unit of its scene.
    #[serde(skip)]
    pub object_air: Option<ObjectAir>,
}

/// The air of a planet for the materials of the objects on it (`starbreaker_nodes::Library::put_behind_air`).
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectAir {
    /// Export-root-relative path of the image of `air`, which has no path itself.
    pub image: String,
    /// The same for the map of the low fog of `air`, if it has that.
    pub fog_map: Option<String>,
    pub air: starbreaker_nodes::AirInside<'static>,
    /// Metres in one Blender unit of the scene that places the objects. Their own file is in metres.
    pub meters_per_unit: f64,
    /// The width of a texel of the game's shadow map, in pixels of the picture (`starbreaker_nodes::Library::add_shadow_gap`).
    pub shadow_texel: f64,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            kind: ExportKind::Bundled,
            format: ExportFormat::Glb,
            material_mode: MaterialMode::Textures,
            include_attachments: true,
            include_interior: true,
            include_lights: true,
            include_nodraw: false,
            include_shields: false,
            lod_level: 1,
            texture_mip: 2,
            texture_container: TextureContainer::Png,
            include_physics: false,
            threads: 0,
            include_animations: false,
            apply_default_animation_pose: true,
            default_animation_tags: vec!["landing_gear_extend".to_string()],
            decomposed_package_subdir: None,
            world_socpak: None,
            ui_only_files: false,
            socpak_path_filter: None,
            geometry_tag: None,
            stream_output_root: None,
            decomposed_output_root: None,
            shader_graphs: false,
            reuse_existing_sidecars: false,
            object_air: None,
        }
    }
}

impl MaterialMode {
    pub fn include_materials(&self) -> bool {
        !matches!(self, MaterialMode::None)
    }
    pub fn include_textures(&self) -> bool {
        matches!(self, MaterialMode::Textures | MaterialMode::All)
    }
    pub fn include_tangents(&self) -> bool {
        matches!(self, MaterialMode::Textures | MaterialMode::All)
    }
    pub fn include_normals(&self) -> bool {
        matches!(self, MaterialMode::Textures | MaterialMode::All)
    }
    pub fn experimental(&self) -> bool {
        matches!(self, MaterialMode::All)
    }
}

impl ExportFormat {
    pub fn is_stl(&self) -> bool {
        matches!(self, ExportFormat::Stl)
    }
}

/// Placeholder for a future decomposed export package.
#[derive(Debug, Clone, Default)]
pub struct DecomposedExport {
    pub files: Vec<ExportedFile>,
    /// Relative paths whose bytes were already streamed to disk during the
    /// export (see `ExportOptions::stream_output_root`); their `ExportedFile`
    /// carries empty bytes and the write loop must not rewrite them.
    pub streamed_paths: std::collections::HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportedFileKind {
    PackageManifest,
    MaterialSidecar,
    MeshAsset,
    TextureAsset,
    /// One translated shader graph (`Data/ShaderGraphs/<variant_key>.json`).
    /// Its name is a hash of what it holds, so it is shared like a mesh or a
    /// texture. The graph index (`index.json`) is a manifest.
    ShaderGraph,
    /// The finished materials of one part of a character's outfit
    /// (`Packages/<name>/item_<mesh>_<hash>.blend`). Its name is a hash of its
    /// bytes. It is of its package, so it is no shared asset.
    ItemMaterials,
}

impl ExportedFileKind {
    pub fn is_mesh_or_texture_asset(self) -> bool {
        matches!(self, Self::MeshAsset | Self::TextureAsset)
    }

    pub fn is_reusable_asset(self) -> bool {
        matches!(
            self,
            Self::MeshAsset | Self::MaterialSidecar | Self::TextureAsset | Self::ShaderGraph
        )
    }

    /// A file that an existing copy may stand for when that copy has the time
    /// of its source in Data.p4k (the writers' "skip existing assets"). Not a
    /// material sidecar: it also holds the export's shader graph records and the
    /// exporter's rules, so a sidecar of an older export or one written
    /// without shader graphs has the same time and other content (WOR-2489: its
    /// materials import as missing data). A sidecar is always written again.
    pub fn may_keep_existing_copy(self) -> bool {
        matches!(self, Self::MeshAsset | Self::TextureAsset | Self::ShaderGraph)
    }
}

#[derive(Debug, Clone)]
pub struct ExportedFile {
    pub relative_path: String,
    pub bytes: Vec<u8>,
    pub kind: ExportedFileKind,
}

impl ExportedFile {
    /// A versioned native mesh may have been rebuilt after a library content
    /// check. A matching source timestamp alone cannot substitute the old file.
    pub fn may_keep_existing_copy(&self) -> bool {
        self.kind.may_keep_existing_copy()
            && !(self.kind == ExportedFileKind::MeshAsset
                && self.relative_path
                    .strip_suffix(".blend")
                    .and_then(crate::native_material_layout_source_stem)
                    .is_some())
    }
}

/// Result of exporting an entity record.
pub struct ExportResult {
    /// The top-level export kind used for this result.
    pub kind: ExportKind,
    /// The requested bundled output format when `kind` is `Bundled`.
    pub format: ExportFormat,
    /// The bundled artifact bytes for the current export path.
    ///
    /// This remains named `glb` for compatibility with the existing bundled API.
    pub glb: Vec<u8>,
    /// Placeholder for future decomposed results.
    pub decomposed: Option<DecomposedExport>,
    /// The geometry file path from DataCore (e.g., "objects/ships/aegs/aegs_gladius.skin").
    pub geometry_path: String,
    /// The material file path from DataCore (e.g., "objects/ships/aegs/aegs_gladius.mtl").
    pub material_path: String,
}

impl ExportResult {
    pub fn bundled_bytes(&self) -> Option<&[u8]> {
        if self.kind == ExportKind::Bundled && !self.glb.is_empty() {
            Some(self.glb.as_slice())
        } else {
            None
        }
    }
}

/// Export an entity with its loadout tree as a single GLB.
///
/// This is the main export entry point. Handles loadout children, interiors,
/// invisible port filtering, textures, and lights. Works for any DataCore
/// entity — ships get full loadout assembly, simpler entities just export
/// their root geometry.
// ── Interior loading ────────────────────────────────────────────────────────

/// Interior layout data: unique CGF paths + placement transforms.
/// Mesh data is NOT loaded here — it's loaded JIT during GLB packing.

pub(crate) struct P4kSiblingReader<'a> {
    pub(crate) p4k: &'a MappedP4k,
    pub(crate) base_path: String,
}

impl P4kSiblingReader<'_> {
    fn sibling_entry(&self, suffix: &str) -> Option<&starbreaker_p4k::P4kEntry> {
        self.p4k.entry_case_insensitive(&format!("{}{suffix}", self.base_path))
    }
}

impl ReadSibling for P4kSiblingReader<'_> {
    fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
        self.p4k.read(self.sibling_entry(suffix)?).ok()
    }

    fn sibling_len(&self, suffix: &str) -> Option<usize> {
        let entry = self.sibling_entry(suffix)?;
        if !entry.supports_read() {
            return None;
        }
        usize::try_from(entry.uncompressed_size).ok()
    }
}

pub(crate) use starbreaker_common::archive_path::datacore_path_to_p4k;

/// The archive path of the texture file a material names: the game data
/// holds a `.tif` source as the `.dds` of the same name.
pub fn texture_p4k_path(source: &str) -> String {
    let dds = source.strip_suffix(".tif").map_or_else(|| source.to_owned(), |base| format!("{base}.dds"));
    datacore_path_to_p4k(&dds)
}

///
/// This is for locations (space stations, landing zones) that aren't entities
/// with geometry but are composed entirely of socpak containers.
/// Export socpak containers directly as a GLB (no root entity mesh).
pub fn socpaks_to_glb(
    db: &Database,
    p4k: &MappedP4k,
    socpak_paths: &[String],
    opts: &ExportOptions,
) -> Result<Vec<u8>, Error> {
    use crate::socpak;

    ensure_supported_export_options(opts)?;

    let identity: [[f32; 4]; 4] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];

    let mut payloads = Vec::new();
    for socpak_path in socpak_paths {
        if opts
            .socpak_path_filter
            .as_ref()
            .is_some_and(|filter| !filter.contains(&socpak::normalize_socpak_filter_key(socpak_path)))
        {
            continue;
        }
        match socpak::load_interior_tree_from_socpak_filtered_with_progress(
            p4k,
            socpak_path,
            identity,
            identity,
            std::slice::from_ref(&identity),
            opts.socpak_path_filter.as_ref(),
            &mut |_| {},
        ) {
            Ok(mut tree_payloads) => payloads.append(&mut tree_payloads),
            Err(e) => log::warn!("failed to load {socpak_path}: {e}"),
        }
    }

    let interiors = build_interiors_from_payloads(
        db,
        p4k,
        &payloads,
        opts.include_lights,
        opts.lod_level,
        &mut crate::socpak::light_component::LightResolver::new(db),
    );

    let no_tex_opts = ExportOptions {
        material_mode: MaterialMode::Colors,
        ..opts.clone()
    };
    let mut no_tex: Box<
        dyn FnMut(
            Option<&crate::mtl::MtlFile>,
            Option<&crate::mtl::TintPalette>,
        ) -> Option<MaterialTextures>,
    > = Box::new(|_, _| None);
    let mut interior_png_cache = PngCache::new();
    let mut interior_mesh_loader = |entry: &InteriorCgfEntry| -> Option<(
        crate::Mesh,
        Option<mtl::MtlFile>,
        Option<crate::nmc::NodeMeshCombo>,
    )> {
        match export_cgf_from_path(
            p4k,
            &entry.cgf_path,
            entry.material_path.as_deref(),
            &no_tex_opts,
            &mut interior_png_cache,
            false,
        ) {
            Ok((mesh, mtl, _tex, nmc, _palette, _, _, _bones, _skeleton_source_path)) => {
                let mut mesh = flatten_interior_nodes(mesh, nmc.as_ref(), &entry.cgf_path);
                blend_assembly::glb_decal_lift::lift_interior(&mut mesh, &mtl);
                Some((mesh, mtl, nmc))
            }
            Err(e) => {
                log::warn!("failed to load CGF {}: {e}", entry.cgf_path);
                None
            }
        }
    };

    crate::gltf::write_glb(
        crate::gltf::GlbInput {
            root_mesh: None,
            root_materials: None,
            root_textures: None,
            root_nmc: None,
            root_palette: None,
            skeleton_bones: Vec::new(),
            children: Vec::new(),
            interiors,
            animations: Vec::new(),
        },
        &mut crate::gltf::GlbLoaders {
            load_textures: &mut no_tex,
            load_interior_mesh: &mut interior_mesh_loader,
        },
        &crate::gltf::GlbOptions {
            material_mode: opts.material_mode,
            preserve_textureless_decal_primitives: false,
            preserve_material_slots: false,
            metadata: crate::gltf::GlbMetadata {
                entity_name: None,
                geometry_path: None,
                material_path: None,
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
            fallback_palette: None,
        },
    )
}

/// Export explicit socpak roots as a decomposed native Blender package.
///
/// Socpaks do not have a ship/entity root mesh, so the package uses an empty
/// generated root asset and carries the real visual content through `interiors`.
pub fn socpaks_to_decomposed_blend(
    db: &Database,
    p4k: &MappedP4k,
    socpak_paths: &[String],
    export_name: &str,
    opts: &ExportOptions,
) -> Result<DecomposedExport, Error> {
    let mut ignore_progress = |_progress: SocpakExportProgress| {};
    socpaks_to_decomposed_blend_with_progress(
        db,
        p4k,
        socpak_paths,
        export_name,
        opts,
        &mut ignore_progress,
    )
}

#[derive(Debug, Clone)]
pub struct SocpakExportProgress {
    pub socpak_path: String,
    pub depth: usize,
    pub containers_loaded: usize,
    pub child_count: usize,
    pub mesh_count: usize,
    pub light_count: usize,
    pub stage: String,
}

/// Export explicit socpak roots as a decomposed native Blender package, reporting
/// cheap progress from the recursive socpak tree walk.
pub fn socpaks_to_decomposed_blend_with_progress<F>(
    db: &Database,
    p4k: &MappedP4k,
    socpak_paths: &[String],
    export_name: &str,
    opts: &ExportOptions,
    progress: &mut F,
) -> Result<DecomposedExport, Error>
where
    F: FnMut(SocpakExportProgress),
{
    socpaks_to_decomposed_blend_reusing_assets(
        db, p4k, socpak_paths, export_name, opts, None, None, progress,
    )
}

/// Export a socpak package with the same native-library reuse checks as an entity export.
#[allow(clippy::too_many_arguments)]
pub fn socpaks_to_decomposed_blend_reusing_assets<F>(
    db: &Database,
    p4k: &MappedP4k,
    socpak_paths: &[String],
    export_name: &str,
    opts: &ExportOptions,
    existing_asset_paths: Option<&crate::decomposed::ExistingAssetPaths>,
    existing_asset_loader: Option<&(dyn Fn(&str) -> Option<Vec<u8>> + Sync)>,
    progress: &mut F,
) -> Result<DecomposedExport, Error>
where
    F: FnMut(SocpakExportProgress),
{
    use crate::socpak;

    check_socpak_decomposed_options(opts)?;

    let mut options = opts.clone();
    let skybox_only = if let [path] = socpak_paths {
        crate::skybox::is_skybox(p4k, path)?
    } else {
        false
    };
    let interior_paths = if skybox_only {
        options.world_socpak = Some(socpak_paths[0].clone());
        &[][..]
    } else {
        socpak_paths
    };
    let opts = &options;
    ensure_supported_export_options(opts)?;

    let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
    let mut payloads = Vec::new();
    for socpak_path in interior_paths {
        if opts
            .socpak_path_filter
            .as_ref()
            .is_some_and(|filter| !filter.contains(&socpak::normalize_socpak_filter_key(socpak_path)))
        {
            continue;
        }
        match socpak::load_interior_tree_from_socpak_filtered_with_progress(
            p4k,
            socpak_path,
            identity,
            identity,
            std::slice::from_ref(&identity),
            opts.socpak_path_filter.as_ref(),
            &mut |tree_progress| {
                progress(SocpakExportProgress {
                    socpak_path: tree_progress.socpak_path,
                    depth: tree_progress.depth,
                    containers_loaded: tree_progress.containers_loaded,
                    child_count: tree_progress.child_count,
                    mesh_count: tree_progress.mesh_count,
                    light_count: tree_progress.light_count,
                    stage: tree_progress.stage,
                });
            },
        ) {
            Ok(mut tree_payloads) => payloads.append(&mut tree_payloads),
            Err(e) => log::warn!("failed to load {socpak_path}: {e}"),
        }
    }

    let mut interiors = build_interiors_from_payloads(
        db,
        p4k,
        &payloads,
        opts.include_lights,
        opts.lod_level,
        &mut crate::socpak::light_component::LightResolver::new(db),
    );
    // Animated interior entities (`.cga` doors/elevators with a sibling
    // `.chrparams`) become decomposed children so their skeletal `.caf` clips are
    // extracted by the existing animation pipeline; this also removes them from
    // the static interior placements to avoid duplicate geometry.
    let anim_children_start = std::time::Instant::now();
    let children = if opts.include_animations {
        extract_animated_interior_children(db, p4k, &mut interiors, opts)
    } else {
        Vec::new()
    };
    log::info!(
        "[timing][socpak] animated_interior_children ({} children): {:.2}s",
        children.len(),
        anim_children_start.elapsed().as_secs_f32()
    );
    let input = placements_input(export_name, children, interiors);

    write_decomposed_export_blend(
        db, p4k, input, opts, None, existing_asset_paths, None, existing_asset_loader,
    )
}

/// The input of a package with no root mesh: its content is the `children` and the `interiors`.
fn placements_input(name: &str, children: Vec<crate::types::EntityPayload>, interiors: LoadedInteriors) -> crate::decomposed::DecomposedInput {
    crate::decomposed::DecomposedInput {
        entity_name: name.to_string(),
        geometry_path: String::new(),
        material_path: String::new(),
        assembly_kind: None,
        weapon_assembly: None,
        weapon_assembly_diagnostics: None,
        root_mesh: empty_socpak_scene_root_mesh(),
        root_materials: None,
        root_nmc: None,
        root_palette: None,
        available_palettes: Vec::new(),
        root_bones: Vec::new(),
        animation_sources: crate::animation::rig_sources::rig_sources(None, children.iter().filter_map(|child| {
            child.skeleton_source_path.as_ref().map(|path| (child.entity_name.clone(), path.clone()))
        })),
        root_animation_controller: None,
        children,
        interiors,
        paint_variants: Vec::new(),
        animations: Vec::new(),
        physics_grid: None,
        landing: None,
        vehicle_length: None,
        character: None,
    }
}

/// Socpak packages are decomposed exports; the mesh format is the caller's (`Blend` native assets, or `Glb` mesh
/// assets through the shared decomposed exporter, as for entities).
pub(crate) fn check_socpak_decomposed_options(opts: &ExportOptions) -> Result<(), Error> {
    if opts.kind != ExportKind::Decomposed {
        return Err(Error::UnsupportedExportFormat("socpak package export requires kind=Decomposed".to_string()));
    }
    Ok(())
}

fn empty_socpak_scene_root_mesh() -> crate::types::Mesh {
    crate::types::Mesh::empty()
}

/// Write NMC node properties for a geometry path into the JSON output.
fn dump_nmc_nodes(out: &mut String, key: &str, p4k: &MappedP4k, geom: &str, mtl: &str) {
    use std::fmt::Write;
    if geom.is_empty() {
        return;
    }
    let (nmc, _) = load_nmc_and_material(p4k, geom, mtl);
    if let Some(ref nmc) = nmc {
        let _ = write!(out, "  \"{key}\": [\n");
        for node in &nmc.nodes {
            let _ = write!(
                out,
                "    {{\"node\": {:?}, \"type\": {}",
                node.name, node.geometry_type
            );
            // Include bone_to_world for non-identity transforms (helpers, attachment points)
            let b = &node.bone_to_world;
            let is_identity = (b[0][0] - 1.0).abs() < 0.001
                && (b[1][1] - 1.0).abs() < 0.001
                && (b[2][2] - 1.0).abs() < 0.001
                && b[0][3].abs() < 0.001
                && b[1][3].abs() < 0.001
                && b[2][3].abs() < 0.001
                && b[0][1].abs() < 0.001
                && b[0][2].abs() < 0.001
                && b[1][0].abs() < 0.001
                && b[1][2].abs() < 0.001
                && b[2][0].abs() < 0.001
                && b[2][1].abs() < 0.001;
            if !is_identity {
                let _ = write!(
                    out,
                    ", \"bone_to_world\": [[{:.4},{:.4},{:.4},{:.4}],[{:.4},{:.4},{:.4},{:.4}],[{:.4},{:.4},{:.4},{:.4}]]",
                    b[0][0],
                    b[0][1],
                    b[0][2],
                    b[0][3],
                    b[1][0],
                    b[1][1],
                    b[1][2],
                    b[1][3],
                    b[2][0],
                    b[2][1],
                    b[2][2],
                    b[2][3]
                );
            }
            if !node.properties.is_empty() {
                let _ = write!(out, ", \"props\": {{");
                for (i, (k, v)) in node.properties.iter().enumerate() {
                    if i > 0 {
                        let _ = write!(out, ", ");
                    }
                    let _ = write!(out, "{:?}: {:?}", k, v);
                }
                let _ = write!(out, "}}");
            }
            let _ = write!(out, "}},\n");
        }
        let _ = write!(out, "  ],\n");
    }
}

/// Dump the full geometry hierarchy (loadout + interiors) as a JSON string.
/// Includes NMC per-node properties for each geometry file.
pub fn dump_hierarchy(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    tree: &starbreaker_datacore::loadout::LoadoutTree,
) -> String {
    use std::fmt::Write;

    let mut out = String::from("{\n");

    // Root entity
    let geom_compiled = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
        )
        .ok();
    let root_geom = geom_compiled
        .and_then(|c| db.query_single::<String>(&c, record).ok().flatten())
        .unwrap_or_default();
    let mtl_compiled = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
        )
        .ok();
    let root_mtl = mtl_compiled
        .and_then(|c| db.query_single::<String>(&c, record).ok().flatten())
        .unwrap_or_default();
    let _ = write!(
        out,
        "  \"root\": {{\n    \"entity\": {:?},\n    \"geometry\": {:?}\n  }},\n",
        tree.root.entity_name, root_geom
    );

    // NMC nodes for root geometry
    dump_nmc_nodes(&mut out, "root_nmc", p4k, &root_geom, &root_mtl);

    // Load invisible port flags from vehicle XML.
    let invisible_ports = load_invisible_ports(db, p4k, record);

    // Loadout children
    let _ = write!(out, "  \"loadout\": [\n");
    fn dump_loadout_nodes(
        out: &mut String,
        p4k: &MappedP4k,
        nodes: &[starbreaker_datacore::loadout::LoadoutNode],
        parent: &str,
        depth: usize,
        invisible_ports: &std::collections::HashSet<String>,
    ) {
        let indent = "    ".repeat(depth + 1);
        for node in nodes {
            let geom = node.geometry_path.as_deref().unwrap_or("");
            let is_invisible = invisible_ports.contains(&node.item_port_name);
            let _ = write!(out, "{indent}{{\n");
            let _ = write!(out, "{indent}  \"entity\": {:?},\n", node.entity_name);
            let _ = write!(out, "{indent}  \"port\": {:?},\n", node.item_port_name);
            let _ = write!(out, "{indent}  \"parent\": {:?},\n", parent);
            if is_invisible {
                let _ = write!(out, "{indent}  \"invisible\": true,\n");
            }
            let _ = write!(out, "{indent}  \"geometry\": {:?}", geom);
            // Include NMC properties for this node's geometry
            if !geom.is_empty() {
                let mat = node.material_path.as_deref().unwrap_or("");
                let (nmc, _) = load_nmc_and_material(p4k, geom, mat);
                if let Some(ref nmc) = nmc {
                    let nodes_with_props: Vec<_> = nmc
                        .nodes
                        .iter()
                        .filter(|n| !n.properties.is_empty())
                        .collect();
                    if !nodes_with_props.is_empty() {
                        let _ = write!(out, ",\n{indent}  \"nmc_properties\": [\n");
                        for n in &nodes_with_props {
                            let _ =
                                write!(out, "{indent}    {{\"node\": {:?}, \"props\": {{", n.name);
                            for (i, (k, v)) in n.properties.iter().enumerate() {
                                if i > 0 {
                                    let _ = write!(out, ", ");
                                }
                                let _ = write!(out, "{:?}: {:?}", k, v);
                            }
                            let _ = write!(out, "}}}},\n");
                        }
                        let _ = write!(out, "{indent}  ]");
                    }
                }
            }
            if !node.children.is_empty() {
                let _ = write!(out, ",\n{indent}  \"children\": [\n");
                dump_loadout_nodes(
                    out,
                    p4k,
                    &node.children,
                    &node.entity_name,
                    depth + 2,
                    invisible_ports,
                );
                let _ = write!(out, "{indent}  ]\n");
            } else {
                let _ = write!(out, "\n");
            }
            let _ = write!(out, "{indent}}},\n");
        }
    }
    dump_loadout_nodes(
        &mut out,
        p4k,
        &tree.root.children,
        &tree.root.entity_name,
        0,
        &invisible_ports,
    );
    let _ = write!(out, "  ],\n");

    // Interior containers
    let interiors = load_interiors(
        db,
        p4k,
        record,
        &ExportOptions::default(),
        &mut crate::socpak::light_component::LightResolver::new(db),
    );
    let _ = write!(out, "  \"interiors\": [\n");
    for container in &interiors.containers {
        let _ = write!(
            out,
            "    {{\n      \"container\": {:?},\n      \"meshes\": [\n",
            container.name
        );
        for placement in &container.placements {
            let entry = &interiors.unique_cgfs[placement.mesh_index];
            let tx = placement.transform[3][0];
            let ty = placement.transform[3][1];
            let tz = placement.transform[3][2];
            // Extract scale from rotation columns
            let sx = (placement.transform[0][0] * placement.transform[0][0]
                + placement.transform[0][1] * placement.transform[0][1]
                + placement.transform[0][2] * placement.transform[0][2])
                .sqrt();
            let sy = (placement.transform[1][0] * placement.transform[1][0]
                + placement.transform[1][1] * placement.transform[1][1]
                + placement.transform[1][2] * placement.transform[1][2])
                .sqrt();
            let sz = (placement.transform[2][0] * placement.transform[2][0]
                + placement.transform[2][1] * placement.transform[2][1]
                + placement.transform[2][2] * placement.transform[2][2])
                .sqrt();
            let _ = write!(
                out,
                "        {{\"cgf\": {:?}, \"pos\": [{tx:.2}, {ty:.2}, {tz:.2}], \"scale\": [{sx:.3}, {sy:.3}, {sz:.3}]",
                entry.cgf_path
            );
            if let Some(ref mtl) = entry.material_path {
                let _ = write!(out, ", \"material\": {:?}", mtl);
            }
            let _ = write!(out, "}},\n");
        }
        let _ = write!(
            out,
            "      ],\n      \"lights\": {}\n    }},\n",
            container.lights.len()
        );
    }
    let _ = write!(out, "  ]\n}}\n");

    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn socpak_packages_accept_glb_and_blend_but_not_bundled() {
        let decomposed = |format| ExportOptions { kind: ExportKind::Decomposed, format, ..Default::default() };
        assert!(super::check_socpak_decomposed_options(&decomposed(ExportFormat::Glb)).is_ok());
        assert!(super::check_socpak_decomposed_options(&decomposed(ExportFormat::Blend)).is_ok());
        let bundled = ExportOptions { kind: ExportKind::Bundled, format: ExportFormat::Glb, ..Default::default() };
        assert!(super::check_socpak_decomposed_options(&bundled).is_err());
    }

    use super::*;

    use starbreaker_datacore::types::{CigGuid, StringId, StringId2};

    fn sample_export_result(kind: ExportKind, glb: Vec<u8>) -> ExportResult {
        ExportResult {
            kind,
            format: ExportFormat::Glb,
            glb,
            decomposed: None,
            geometry_path: "objects/test.skin".to_string(),
            material_path: "objects/test.mtl".to_string(),
        }
    }

    fn dummy_record() -> starbreaker_datacore::types::Record {
        starbreaker_datacore::types::Record {
            name_offset: StringId2(-1),
            file_name_offset: StringId(0),
            tag_offset: StringId2(-1),
            struct_index: 0,
            id: CigGuid::EMPTY,
            instance_index: 0,
            struct_size: 0,
        }
    }

    pub(super) fn resolved_node(
        entity_name: &str,
        attachment_name: &str,
        has_geometry: bool,
        with_nmc: bool,
        children: Vec<crate::types::ResolvedNode>,
    ) -> crate::types::ResolvedNode {
        crate::types::ResolvedNode {
            entity_name: entity_name.to_string(),
            attachment_name: attachment_name.to_string(),
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            geometry_tag: None,
            root_palette: None,
            unpainted: None,
            nmc: with_nmc.then_some(crate::nmc::NodeMeshCombo {
                nodes: Vec::new(),
                material_indices: Vec::new(),
            }),
            bones: Vec::new(),
            has_geometry,
            record: dummy_record(),
            geometry_path: has_geometry.then(|| format!("Data/Objects/{entity_name}.skin")),
            material_path: has_geometry.then(|| format!("Data/Objects/{entity_name}.mtl")),
            allows_child_object_containers: true,
            children,
        }
    }

    #[test]
    fn child_payload_cache_separates_parent_selected_variants() {
        let door = resolved_node("door", "hardpoint_door", true, false, Vec::new());
        let mut painted = door.clone_payload_source();
        painted.geometry_tag = Some("ORIG_125a".into());
        assert_ne!(build_child_payload_cache_key(&door), build_child_payload_cache_key(&painted));
        let mut root_painted = door.clone_payload_source();
        root_painted.root_palette = Some(Default::default());
        assert_ne!(build_child_payload_cache_key(&door), build_child_payload_cache_key(&root_painted));
        // The tag survives the clone that defers mesh loading.
        assert_eq!(painted.clone_payload_source().geometry_tag.as_deref(), Some("ORIG_125a"));
    }

    fn sample_mesh(node_parent_indices: &[u16]) -> crate::types::Mesh {
        let submeshes = node_parent_indices
            .iter()
            .enumerate()
            .map(|(index, node_parent_index)| crate::types::SubMesh { zone: None,
                material_name: None,
                material_id: index as u32,
                source_material_id: None,
                first_index: (index as u32) * 3,
                num_indices: 3,
                first_vertex: (index as u32) * 3,
                num_vertices: 3,
                node_parent_index: *node_parent_index,
            })
            .collect();

        crate::types::Mesh {
            positions: vec![[0.0, 0.0, 0.0]; node_parent_indices.len() * 3],
            indices: (0..(node_parent_indices.len() as u32 * 3)).collect(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes,
            model_min: [0.0; 3],
            model_max: [0.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [0.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    fn sample_bone(
        name: &str,
        parent_index: Option<u16>,
        local_position: [f32; 3],
        world_position: [f32; 3],
    ) -> crate::skeleton::Bone {
        crate::skeleton::Bone {
            name: name.to_string(),
            parent_index,
            object_node_index: None,
            local_position,
            local_rotation: [1.0, 0.0, 0.0, 0.0],
            world_position,
            world_rotation: [1.0, 0.0, 0.0, 0.0],
            bind_world_position: world_position,
            bind_world_rotation: [1.0, 0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn export_options_default_to_bundled_kind() {
        assert_eq!(ExportOptions::default().kind, ExportKind::Bundled);
    }

    #[test]
    fn synthetic_skin_nmc_uses_root_relative_bone_transforms() {
        let mesh = sample_mesh(&[0, 1]);
        let bones = vec![
            sample_bone("root", None, [2.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
            sample_bone("foot", Some(0), [1.5, 2.5, 0.0], [5.0, 4.0, 0.0]),
        ];

        let nmc =
            synthesize_nmc_from_bones(&mesh, &bones).expect("expected a synthetic node hierarchy");

        assert_eq!(nmc.nodes.len(), 2);
        assert_eq!(nmc.nodes[0].name, "root");
        assert_eq!(nmc.nodes[1].name, "foot");
        assert_eq!(nmc.nodes[1].parent_index, Some(0));
        assert_eq!(nmc.nodes[0].bone_to_world[0][3], 0.0);
        assert_eq!(nmc.nodes[0].bone_to_world[1][3], 0.0);
        assert_eq!(nmc.nodes[0].bone_to_world[2][3], 0.0);
        assert_eq!(nmc.nodes[1].bone_to_world[0][3], 1.5);
        assert_eq!(nmc.nodes[1].bone_to_world[1][3], 2.5);
        assert_eq!(nmc.nodes[1].bone_to_world[2][3], 0.0);
    }

    #[test]
    fn synthetic_skin_rebases_rigid_submesh_vertices_to_bone_space() {
        let mut mesh = crate::types::Mesh {
            positions: vec![
                [2.0, 0.0, 0.0],
                [3.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [5.0, 4.0, 0.0],
                [6.0, 4.0, 0.0],
                [5.0, 5.0, 0.0],
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes: vec![
                crate::types::SubMesh { zone: None,
                    material_name: None,
                    material_id: 0,
                    source_material_id: None,
                    first_index: 0,
                    num_indices: 3,
                    first_vertex: 0,
                    num_vertices: 3,
                    node_parent_index: 0,
                },
                crate::types::SubMesh { zone: None,
                    material_name: None,
                    material_id: 1,
                    source_material_id: None,
                    first_index: 3,
                    num_indices: 3,
                    first_vertex: 3,
                    num_vertices: 3,
                    node_parent_index: 1,
                },
            ],
            model_min: [2.0, 0.0, 0.0],
            model_max: [6.0, 5.0, 0.0],
            scaling_min: [2.0, 0.0, 0.0],
            scaling_max: [6.0, 5.0, 0.0],
            skin: None,
            morph_targets: Vec::new(),
        };
        let bones = vec![
            sample_bone("root", None, [2.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
            sample_bone("foot", Some(0), [3.0, 4.0, 0.0], [5.0, 4.0, 0.0]),
        ];

        assert!(rebase_mesh_submeshes_to_bone_space(&mut mesh, &bones));
        assert_eq!(mesh.positions[0], [0.0, 0.0, 0.0]);
        assert_eq!(mesh.positions[1], [1.0, 0.0, 0.0]);
        assert_eq!(mesh.positions[2], [0.0, 1.0, 0.0]);
        assert_eq!(mesh.positions[3], [0.0, 0.0, 0.0]);
        assert_eq!(mesh.positions[4], [1.0, 0.0, 0.0]);
        assert_eq!(mesh.positions[5], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn synthetic_skin_nmc_skips_single_node_meshes() {
        let mesh = sample_mesh(&[0, 0]);
        let bones = vec![sample_bone("root", None, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])];

        assert!(synthesize_nmc_from_bones(&mesh, &bones).is_none());
    }

    #[test]
    fn synthetic_skin_nmc_keeps_a_single_non_root_attachment() {
        let mesh = sample_mesh(&[1, 1]);
        let bones = vec![
            sample_bone("root", None, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            sample_bone("foot", Some(0), [1.5, 2.5, 0.0], [1.5, 2.5, 0.0]),
        ];

        let nmc = synthesize_nmc_from_bones(&mesh, &bones)
            .expect("a mesh on one non-root bone needs its node");

        assert_eq!(nmc.nodes.len(), 2);
        assert_eq!(nmc.nodes[1].name, "foot");
        assert_eq!(nmc.nodes[1].parent_index, Some(0));
    }

    #[test]
    fn bundled_bytes_are_only_available_for_bundled_results() {
        let bundled = sample_export_result(ExportKind::Bundled, vec![1, 2, 3]);
        assert_eq!(bundled.bundled_bytes(), Some(&[1, 2, 3][..]));

        let decomposed = sample_export_result(ExportKind::Decomposed, vec![1, 2, 3]);
        assert_eq!(decomposed.bundled_bytes(), None);

        let empty = sample_export_result(ExportKind::Bundled, Vec::new());
        assert_eq!(empty.bundled_bytes(), None);
    }

    #[test]
    fn collect_child_payload_specs_preserves_reparenting_and_helper_nodes() {
        let proxy = resolved_node(
            "proxy",
            "hardpoint_proxy",
            false,
            false,
            vec![resolved_node(
                "weapon",
                "hardpoint_weapon",
                true,
                false,
                Vec::new(),
            )],
        );
        let rack = resolved_node(
            "rack",
            "hardpoint_rack",
            false,
            true,
            vec![resolved_node(
                "missile",
                "hardpoint_missile",
                true,
                false,
                Vec::new(),
            )],
        );

        let mut specs = Vec::new();
        collect_child_payload_specs(&[proxy, rack], "root_ship", None, &mut specs);

        assert_eq!(specs.len(), 4);
        assert_eq!(specs[0].child.entity_name, "proxy");
        assert_eq!(specs[0].parent_entity_name, "root_ship");
        assert_eq!(specs[0].parent_node_name, "hardpoint_proxy");

        assert_eq!(specs[1].child.entity_name, "weapon");
        assert_eq!(specs[1].parent_entity_name, "root_ship");
        assert_eq!(specs[1].parent_node_name, "hardpoint_proxy");

        assert_eq!(specs[2].child.entity_name, "rack");
        assert_eq!(specs[2].parent_entity_name, "root_ship");
        assert_eq!(specs[2].parent_node_name, "hardpoint_rack");

        assert_eq!(specs[3].child.entity_name, "missile");
        assert_eq!(specs[3].parent_entity_name, "rack");
        assert_eq!(specs[3].parent_node_name, "hardpoint_missile");
    }

    #[test]
    fn collect_child_payload_specs_hides_everything_below_an_invisible_port() {
        let mut slot = resolved_node(
            "slot",
            "$slot_01",
            false,
            false,
            vec![resolved_node("fuse", "$slot_02", true, false, Vec::new())],
        );
        slot.port_flags = "uneditable".into();
        let mut relay = resolved_node("relay", "hardpoint_relay", true, false, vec![slot]);
        relay.port_flags = "invisible uneditable".into();
        let seat = resolved_node(
            "seat",
            "hardpoint_seat",
            true,
            false,
            vec![resolved_node("screen", "hardpoint_screen", true, false, Vec::new())],
        );

        let mut specs = Vec::new();
        collect_child_payload_specs(&[relay, seat], "root_ship", None, &mut specs);

        let flags: Vec<_> = specs
            .iter()
            .map(|spec| (spec.child.entity_name.as_str(), spec.child.port_flags.as_str()))
            .collect();
        assert_eq!(
            flags,
            [
                ("relay", "invisible uneditable"),
                ("slot", "uneditable invisible"),
                ("fuse", "invisible"),
                ("seat", ""),
                ("screen", ""),
            ]
        );
    }

    #[test]
    fn tint_palette_family_keys_include_short_name_and_family_suffix() {
        let keys = tint_palette_family_keys("EntityClassDefinition.rsi_aurora_mk2");

        assert_eq!(
            keys,
            vec!["aurora_mk2".to_string(), "rsi_aurora_mk2".to_string()]
        );
    }

    #[test]
    fn tint_palette_family_matching_accepts_family_variants_only() {
        let keys = tint_palette_family_keys("rsi_aurora_mk2");

        assert!(tint_palette_matches_family("rsi_aurora_mk2", &keys));
        assert!(tint_palette_matches_family(
            "aurora_mk2_pink_green_purple",
            &keys
        ));
        assert!(!tint_palette_matches_family(
            "rsi_interior_aurora_mk2_base",
            &keys
        ));
        assert!(!tint_palette_matches_family(
            "misc_freelancer_black_red",
            &keys
        ));
    }

    #[test]
    fn export_kind_dispatch_accepts_decomposed_backend() {
        let opts = ExportOptions {
            kind: ExportKind::Decomposed,
            ..ExportOptions::default()
        };

        ensure_supported_export_options(&opts).expect("decomposed export kind should be accepted");
    }

    #[test]
    fn export_format_dispatch_rejects_stl_until_backend_exists() {
        let opts = ExportOptions {
            format: ExportFormat::Stl,
            ..ExportOptions::default()
        };

        let err = ensure_supported_export_options(&opts)
            .expect_err("stl export format should be rejected");
        assert!(matches!(err, Error::UnsupportedExportFormat(format) if format == "Stl"));
    }

    #[test]
    fn resolve_mtl_p4k_path_full_path() {
        assert_eq!(
            resolve_mtl_p4k_path(
                "Objects/buildingsets/human/foo/bar",
                "Data\\Objects\\buildingsets\\human\\foo\\bar.cgf"
            ),
            "Data\\Objects\\buildingsets\\human\\foo\\bar.mtl"
        );
    }

    #[test]
    fn resolve_mtl_p4k_path_short_name() {
        assert_eq!(
            resolve_mtl_p4k_path("teapot", "Data\\objects\\default\\teapot.cgf"),
            "Data\\objects\\default\\teapot.mtl"
        );
    }

    #[test]
    fn test_datacore_path_to_p4k_simple() {
        assert_eq!(
            datacore_path_to_p4k("objects/ships/aegs/aegs_gladius.skin"),
            "Data\\objects\\ships\\aegs\\aegs_gladius.skin"
        );
    }

    #[test]
    fn test_datacore_path_to_p4k_no_slashes() {
        assert_eq!(datacore_path_to_p4k("file.skin"), "Data\\file.skin");
    }

    #[test]
    fn an_engine_asset_path_is_under_the_engine_folder() {
        // holovolume.mtl names engineassets/textures/perlinnoise2d.dds; the
        // game data has it only as Engine\EngineAssets\Textures\perlinNoise2d.dds.
        assert_eq!(
            datacore_path_to_p4k("engineassets/textures/perlinnoise2d.dds"),
            "Engine\\engineassets\\textures\\perlinnoise2d.dds"
        );
        assert_eq!(
            datacore_path_to_p4k("Data/EngineAssets/Textures/perlinnoise2d.dds"),
            "Engine\\EngineAssets\\Textures\\perlinnoise2d.dds"
        );
        assert_eq!(
            datacore_path_to_p4k("Data/Engine/EngineAssets/Textures/perlinnoise2d.dds"),
            "Engine\\EngineAssets\\Textures\\perlinnoise2d.dds"
        );
        assert_eq!(
            datacore_path_to_p4k("Engine/EngineAssets/Textures/perlinnoise2d.dds"),
            "Engine\\EngineAssets\\Textures\\perlinnoise2d.dds"
        );
        // A folder whose name only starts with the same letters is game data.
        assert_eq!(datacore_path_to_p4k("EngineAssetsOld/a.dds"), "Data\\EngineAssetsOld\\a.dds");
        assert_eq!(datacore_path_to_p4k("Objects/engineassets/a.dds"), "Data\\Objects\\engineassets\\a.dds");
    }

    #[test]
    fn test_datacore_path_to_p4k_deep() {
        assert_eq!(
            datacore_path_to_p4k("a/b/c/d/e.cgf"),
            "Data\\a\\b\\c\\d\\e.cgf"
        );
    }

    #[test]
    fn skeleton_source_paths_include_direct_skin_geometry() {
        assert_eq!(
            skeleton_source_paths(None, "Data/Objects/Ships/Test/gear.skin"),
            vec!["Data/Objects/Ships/Test/gear.skin"]
        );
    }

    #[test]
    fn skeleton_source_paths_prefer_explicit_skeleton_before_geometry() {
        assert_eq!(
            skeleton_source_paths(
                Some("Data/Objects/Ships/Test/gear.chr"),
                "Data/Objects/Ships/Test/gear.skin"
            ),
            vec![
                "Data/Objects/Ships/Test/gear.chr",
                "Data/Objects/Ships/Test/gear.skin",
            ]
        );
    }
}
