//! Entity discovery and bundled/decomposed export CLI commands.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::loadout::{EntityIndex, LoadoutNode};
use starbreaker_datacore::loadout_repairs::{LoadoutAliasEntry, insert_addition, insert_alias, insert_replacement};
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use crate::common::{ExportOpts, load_dcb_bytes};
use crate::decomposed_output::with_decomposed_export;
use crate::error::{CliError, Result};

fn bundled_extension(format: starbreaker_3d::ExportFormat) -> &'static str {
    match format {
        starbreaker_3d::ExportFormat::Glb => "glb",
        starbreaker_3d::ExportFormat::Stl => "stl",
        starbreaker_3d::ExportFormat::Blend => "blend",
    }
}

fn export_entity_name(name: &str) -> String {
    let trimmed = name.trim_matches('"');
    trimmed
        .rsplit('.')
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

pub(crate) fn sanitize_export_name(name: &str) -> String {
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
        "Export".to_string()
    } else {
        cleaned.to_string()
    }
}

pub(crate) fn should_skip_existing_decomposed_asset(
    file: &starbreaker_3d::ExportedFile,
    skip_existing_assets: bool,
) -> bool {
    skip_existing_assets && file.may_keep_existing_copy()
}

pub(crate) fn should_write_ui_only_decomposed_file(relative_path: &str) -> bool {
    let normalized = relative_path.replace('\\', "/").to_ascii_lowercase();
    normalized.starts_with("data/ui/") || normalized.ends_with("/scene.json")
}

pub(crate) fn collect_existing_decomposed_assets(output_root: &Path, p4k: &MappedP4k) -> Result<starbreaker_3d::ExistingAssetPaths> {
    let data_root = starbreaker_common::export_path::directory(output_root, "Data", false)?;
    let mut existing = starbreaker_3d::ExistingAssetPaths::new();
    if !data_root.exists() {
        return Ok(existing);
    }

    let mut pending = vec![data_root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)
            .map_err(|e| CliError::IoPath { source: e, path: dir.display().to_string() })?
        {
            let entry = entry
                .map_err(|e| CliError::IoPath { source: e, path: dir.display().to_string() })?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })?;
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }

            let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            let filename = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
            if !matches!(extension, "blend" | "png" | "exr") && !filename.ends_with(".materials.json") {
                continue;
            }

            let relative = path
                .strip_prefix(output_root)
                .map_err(|_| {
                    CliError::InvalidInput(format!(
                        "failed to compute relative decomposed asset path for '{}'",
                        path.display(),
                    ))
                })?
                .to_string_lossy()
                .replace('\\', "/");
            if !existing_asset_matches_source_mtime(&path, p4k, &relative)? {
                continue;
            }
            existing.insert(relative.to_ascii_lowercase(), relative);
        }
    }

    Ok(existing)
}

pub(crate) fn existing_asset_matches_source_mtime(path: &Path, p4k: &MappedP4k, relative_path: &str) -> Result<bool> {
    let Some(source_seconds) = source_modified_unix_seconds(p4k, relative_path) else {
        return Ok(false);
    };
    let modified = path
        .metadata()
        .and_then(|metadata| metadata.modified())
        .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })?;
    let Ok(asset_seconds) = modified.duration_since(UNIX_EPOCH) else {
        return Ok(false);
    };
    Ok(asset_seconds.as_secs() == source_seconds)
}

pub(crate) fn apply_source_mtime(path: &Path, p4k: &MappedP4k, relative_path: &str) -> Result<()> {
    let Some(seconds) = source_modified_unix_seconds(p4k, relative_path) else {
        return Ok(());
    };
    let file_time = filetime::FileTime::from_unix_time(seconds as i64, 0);
    filetime::set_file_mtime(path, file_time)
        .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })
}

fn source_modified_unix_seconds(p4k: &MappedP4k, relative_path: &str) -> Option<u64> {
    source_asset_candidates(relative_path)
        .into_iter()
        .find_map(|candidate| p4k.entry_case_insensitive(&candidate).map(|entry| dos_datetime_to_unix_seconds(entry.last_modified)))
}

fn source_asset_candidates(relative_path: &str) -> Vec<String> {
    let path = relative_path.replace('/', "\\");
    if let Some(stem) = path.strip_suffix(".materials.json") {
        return vec![format!("{}.mtl", strip_numeric_suffix(stem, "_tex"))];
    }
    if let Some(stem) = path.strip_suffix(".blend") {
        let source_stem = starbreaker_3d::native_material_layout_source_stem(stem)
            .unwrap_or_else(|| strip_numeric_suffix(stem, "_lod"));
        return [".cgfm", ".cgam", ".skinm", ".cgf", ".cga", ".skin", ".chr"]
            .into_iter()
            .map(|extension| format!("{source_stem}{extension}"))
            .collect();
    }
    if let Some(stem) = path.strip_suffix(".png") {
        let source_stem = strip_numeric_suffix(stem, "_tex");
        return [".dds", ".tif", ".png"]
            .into_iter()
            .map(|extension| format!("{source_stem}{extension}"))
            .collect();
    }
    if let Some(stem) = path.strip_suffix(".exr") {
        return [".dds", ".tif", ".exr"]
            .into_iter()
            .map(|extension| format!("{stem}{extension}"))
            .collect();
    }
    Vec::new()
}

fn strip_numeric_suffix<'a>(value: &'a str, marker: &str) -> &'a str {
    let lower = value.to_ascii_lowercase();
    let Some(pos) = lower.rfind(marker) else {
        return value;
    };
    let suffix = &value[pos + marker.len()..];
    if !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit()) {
        &value[..pos]
    } else {
        value
    }
}

fn dos_datetime_to_unix_seconds(value: u32) -> u64 {
    let time = value & 0xffff;
    let date = value >> 16;
    let second = (time & 0x1f) * 2;
    let minute = (time >> 5) & 0x3f;
    let hour = (time >> 11) & 0x1f;
    let day = (date & 0x1f).max(1);
    let month = ((date >> 5) & 0x0f).clamp(1, 12);
    let year = 1980 + ((date >> 9) & 0x7f) as i32;
    (days_from_civil(year, month, day) as u64) * 86_400
        + (hour as u64) * 3_600
        + (minute as u64) * 60
        + second as u64
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = month as i32;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) as i64
}

#[cfg(test)]
mod tests {
    use super::{
        should_skip_existing_decomposed_asset,
        should_write_ui_only_decomposed_file, source_asset_candidates,
    };

    fn exported(relative_path: &str, kind: starbreaker_3d::ExportedFileKind) -> starbreaker_3d::ExportedFile {
        starbreaker_3d::ExportedFile { relative_path: relative_path.into(), bytes: Vec::new(), kind }
    }

    /// An archive with one empty stored entry; only its directory is read.
    fn archive_with_entry(path: &std::path::Path, name: &str) -> starbreaker_p4k::MappedP4k {
        let mut entry = [0u8; 46];
        entry[..4].copy_from_slice(b"PK\x01\x02");
        entry[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        let mut end = [0u8; 22];
        end[..4].copy_from_slice(b"PK\x05\x06");
        end[8] = 1;
        end[10] = 1;
        end[12..16].copy_from_slice(&((entry.len() + name.len()) as u32).to_le_bytes());
        std::fs::write(path, [&entry[..], name.as_bytes(), &end[..]].concat()).unwrap();
        starbreaker_p4k::MappedP4k::open(path).unwrap()
    }

    /// WOR-3245: the exporter names a reused file in `scene.json` as it is on disk.
    #[test]
    fn existing_assets_keep_their_case_on_disk() {
        let temp = tempfile::tempdir().unwrap();
        let p4k = archive_with_entry(&temp.path().join("source.p4k"), "Data\\textures\\lights\\Lamp.dds");
        let on_disk = "Data/Textures/lights/Lamp_TEX4.png";
        let file = temp.path().join(on_disk);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"lamp").unwrap();
        super::apply_source_mtime(&file, &p4k, on_disk).unwrap();

        let existing = super::collect_existing_decomposed_assets(temp.path(), &p4k).unwrap();
        assert_eq!(existing, [(on_disk.to_ascii_lowercase(), on_disk.to_string())].into());
        let read = super::read_reusable_decomposed_asset(temp.path(), &existing, "Data/textures/lights/Lamp_TEX4.png");
        assert_eq!(read.as_deref(), Some(b"lamp".as_slice()));
    }

    /// WOR-2489: a material sidecar holds more than its source `.mtl` (the shader
    /// graph records, the exporter's rules), so an existing
    /// sidecar with the source's time can be stale. It is always written again.
    #[test]
    fn skip_existing_assets_never_keeps_an_existing_material_sidecar() {
        use starbreaker_3d::ExportedFileKind as Kind;
        assert!(should_skip_existing_decomposed_asset(&exported("Data/Objects/a_LOD0.blend", Kind::MeshAsset), true));
        let rebuilt_mesh = exported(
            "Data/Objects/a__m1-1234567890abcdef12345678_LOD0.blend",
            Kind::MeshAsset,
        );
        assert!(!should_skip_existing_decomposed_asset(&rebuilt_mesh, true));
        assert!(should_skip_existing_decomposed_asset(&exported("Data/Textures/a_TEX0.png", Kind::TextureAsset), true));
        assert!(!should_skip_existing_decomposed_asset(
            &exported("Data/Materials/a_TEX0.materials.json", Kind::MaterialSidecar),
            true
        ));
        assert!(!should_skip_existing_decomposed_asset(&exported("Data/Objects/a_LOD0.blend", Kind::MeshAsset), false));
    }

    #[test]
    fn source_asset_candidates_strip_lod_and_tex_suffixes_case_insensitively() {
        assert_eq!(
            source_asset_candidates("Data/Objects/foo__m1-1234567890ABCDEF12345678_LOD2.blend")[0],
            "Data\\Objects\\foo.cgfm"
        );
        assert_eq!(
            source_asset_candidates("Data/Objects/foo__m1-1234567890abcdef12345678_LOD2__child.blend")[0],
            "Data\\Objects\\foo.cgfm"
        );
        assert_eq!(
            source_asset_candidates("data/objects/foo_LOD0.blend")[0],
            "data\\objects\\foo.cgfm"
        );
        assert_eq!(
            source_asset_candidates("data/textures/foo_tex0.png")[0],
            "data\\textures\\foo.dds"
        );
        assert_eq!(
            source_asset_candidates("data/materials/foo_TEX0.materials.json")[0],
            "data\\materials\\foo.mtl"
        );
    }

    #[test]
    fn ui_only_filter_includes_ui_assets_and_scene_sidecars() {
        assert!(should_write_ui_only_decomposed_file(
            "Data/UI/Generated/ship/drak/Clipper/buildingblocks_canvas_i_door_small_drak.png"
        ));
        assert!(should_write_ui_only_decomposed_file(
            "data/ui/generated/ship/drak/clipper/buildingblocks_canvas_i_door_small_drak.png"
        ));
        assert!(should_write_ui_only_decomposed_file(
            "Packages/DRAK Clipper_LOD0_TEX0/scene.json"
        ));
    }

    #[test]
    fn ui_only_filter_excludes_non_ui_assets() {
        assert!(!should_write_ui_only_decomposed_file(
            "Data/Objects/ships/drak/clipper/clipper_lod0.blend"
        ));
        assert!(!should_write_ui_only_decomposed_file(
            "Data/Textures/ships/drak/clipper/albedo.dds"
        ));
    }
}

fn collect_existing_interior_assets(output_root: &Path) -> Result<HashMap<String, (String, Option<String>)>> {
    let packages_root = starbreaker_common::export_path::directory(output_root, "Packages", false)?;
    let mut existing = HashMap::new();
    if !packages_root.exists() {
        return Ok(existing);
    }

    let mut pending = vec![packages_root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)
            .map_err(|e| CliError::IoPath { source: e, path: dir.display().to_string() })?
        {
            let entry = entry
                .map_err(|e| CliError::IoPath { source: e, path: dir.display().to_string() })?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })?;
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() || path.file_name().and_then(|name| name.to_str()) != Some("scene.json") {
                continue;
            }
            let bytes = std::fs::read(&path)
                .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })?;
            collect_scene_interior_assets(&mut existing, &bytes);
        }
    }

    Ok(existing)
}

fn collect_scene_interior_assets(
    existing: &mut HashMap<String, (String, Option<String>)>,
    scene_bytes: &[u8],
) {
    let Ok(scene) = serde_json::from_slice::<serde_json::Value>(scene_bytes) else {
        return;
    };
    let Some(interiors) = scene.get("interiors").and_then(|value| value.as_array()) else {
        return;
    };
    for placement in interiors
        .iter()
        .filter_map(|interior| interior.get("placements").and_then(|value| value.as_array()))
        .flatten()
    {
        let Some(cgf_path) = placement.get("cgf_path").and_then(|value| value.as_str()) else {
            continue;
        };
        let material_path = placement.get("material_path").and_then(|value| value.as_str());
        let Some(mesh_asset) = placement.get("mesh_asset").and_then(|value| value.as_str()) else {
            continue;
        };
        let material_sidecar = placement
            .get("material_sidecar")
            .and_then(|value| value.as_str())
            .map(ToOwned::to_owned);
        let key = interior_asset_lookup_key(cgf_path, material_path);
        existing.entry(key).or_insert_with(|| (mesh_asset.to_string(), material_sidecar));
    }
}

fn interior_asset_lookup_key(cgf_path: &str, material_path: Option<&str>) -> String {
    format!(
        "{}|{}",
        cgf_path.to_ascii_lowercase(),
        material_path.unwrap_or("").to_ascii_lowercase()
    )
}

pub(crate) fn read_reusable_decomposed_asset(
    output_root: &Path,
    reusable_asset_paths: &starbreaker_3d::ExistingAssetPaths,
    relative_path: &str,
) -> Option<Vec<u8>> {
    let key = relative_path.replace('\\', "/").to_ascii_lowercase();
    let on_disk = reusable_asset_paths.get(&key)?;
    let path = starbreaker_common::export_path::file(output_root, on_disk, false).ok()?;
    std::fs::read(path).ok()
}

#[derive(Subcommand)]
pub enum EntityCommand {
    /// Export entity to a bundled file
    Export {
        /// Entity name (substring, case-insensitive)
        name: String,
        /// Output bundled file path
        output: Option<PathBuf>,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        /// Write hierarchy JSON instead of GLB
        #[arg(long)]
        dump_hierarchy: bool,
        /// Attach a Skybox OC from the archive to the decomposed package.
        #[arg(long, conflicts_with = "dump_hierarchy")]
        world: Option<String>,
        /// JSON mapping for missing loadout classes and for items on hull ports, scoped to one archive build and entity.
        /// Its entries win over the built-in ones.
        #[arg(long, value_name = "JSON")]
        loadout_aliases: Option<PathBuf>,
        #[command(flatten)]
        opts: ExportOpts,
    },
    /// Export the entity of a package again, with the options in its export stamp, over the old package.
    /// Prints one JSON result (docs/decomposed-export-contract.md, "Entity export again").
    ExportAgain {
        /// Decomposed export root directory
        root: PathBuf,
        /// The package's `scene.json`, relative to the root: `Packages/<package>/scene.json`
        scene: String,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
    /// Print entity loadout tree
    Loadout {
        /// Entity name (substring, case-insensitive)
        name: String,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
    /// Validate an existing decomposed entity export directory
    Validate {
        /// Decomposed export root directory
        output: PathBuf,
    },
}

impl EntityCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Export {
                name,
                output,
                p4k,
                dump_hierarchy,
                world,
                loadout_aliases,
                opts,
            } => export(name, output, p4k, dump_hierarchy, opts, world, loadout_aliases.as_deref()),
            Self::ExportAgain { root, scene, p4k } => crate::entity_export_again::run(&root, &scene, p4k.as_deref()),
            Self::Loadout { name, p4k } => loadout(name, p4k),
            Self::Validate { output } => validate(output),
        }
    }
}

fn validate(output: PathBuf) -> Result<()> {
    let report = starbreaker_3d::validate_decomposed_export(&output)?;
    println!("Valid:              {}", report.is_valid);
    println!("Meshes:             {}", report.mesh_count);
    println!("Lights:             {}", report.light_count);
    println!("Empties:            {}", report.empty_count);
    println!("Materials:          {}", report.material_count);
    println!("Vertex groups:      {}", report.vertex_group_count);
    println!("Warnings:           {}", report.warnings.len());
    println!("Errors:             {}", report.errors.len());

    if !report.metadata.is_empty() {
        println!();
        println!("Metadata:");
        let mut metadata: Vec<_> = report.metadata.iter().collect();
        metadata.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        for (key, value) in metadata {
            println!("  {key}: {value}");
        }
    }

    if !report.warnings.is_empty() {
        println!();
        println!("Warnings:");
        for warning in &report.warnings {
            println!("  {warning}");
        }
    }

    if !report.errors.is_empty() {
        println!();
        println!("Errors:");
        for error in &report.errors {
            println!("  {error}");
        }
        return Err(CliError::InvalidInput(format!(
            "decomposed export validation failed: {} error(s)",
            report.errors.len()
        )));
    }

    Ok(())
}

fn find_candidates<'a>(db: &'a Database, search: &str) -> Result<Vec<&'a Record>> {
    let search = search.to_lowercase();
    let entity_si = db
        .struct_id("EntityClassDefinition")
        .ok_or_else(|| CliError::NotFound("EntityClassDefinition struct not found in DCB".into()))?;
    let mut candidates: Vec<_> = db
        .records_of_type(entity_si)
        .filter(|r| {
            db.resolve_string2(r.name_offset)
                .to_lowercase()
                .contains(&search)
        })
        .collect();
    candidates.sort_by_key(|r| db.resolve_string2(r.name_offset).len());
    Ok(candidates)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadoutAliases {
    archive_build_id: String,
    entity: String,
    #[serde(default)]
    aliases: Vec<LoadoutAliasEntry>,
    #[serde(default)]
    additions: Vec<LoadoutAdditionEntry>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadoutAdditionEntry {
    port: String,
    class: String,
    /// Why the item belongs on the port: the game data does not say it.
    evidence: String,
    /// Take the port also when the loadout fills it.
    #[serde(default)]
    replace: bool,
}

/// Entity index for an export: the entries of the override file at `path`, then
/// the built-in loadout repairs.
fn export_entity_index<'a>(
    db: &'a Database<'a>,
    p4k: &MappedP4k,
    record: &Record,
    path: Option<&Path>,
) -> Result<EntityIndex<'a>> {
    let entity = db.resolve_string2(record.name_offset);
    let Some(path) = path else {
        return Ok(starbreaker_3d::archive_entity_index(db, p4k));
    };
    let mut index = EntityIndex::new(db);
    let bytes = std::fs::read(path)
        .map_err(|source| CliError::IoPath { source, path: path.display().to_string() })?;
    let mapping: LoadoutAliases = serde_json::from_slice(&bytes)?;
    let build = starbreaker_3d::archive_directory_build_id(p4k);
    if mapping.entity != entity || mapping.archive_build_id != build {
        return Err(CliError::InvalidInput(format!(
            "loadout aliases in '{}' must match entity {entity} and archive build {build}",
            path.display()
        )));
    }
    for entry in mapping.aliases {
        let inserted = insert_alias(&mut index, &entry, &|path| starbreaker_3d::find_archive_mesh(p4k, path))
            .map_err(CliError::InvalidInput)?;
        if !inserted {
            return Err(CliError::InvalidInput(format!(
                "loadout alias '{}' duplicates an alias or an authored class",
                entry.missing_class
            )));
        }
    }
    for entry in mapping.additions {
        if entry.port.trim().is_empty() || entry.evidence.trim().is_empty() {
            return Err(CliError::InvalidInput("a loadout addition needs a port and its evidence".into()));
        }
        let inserted = if entry.replace {
            insert_replacement(&mut index, record, &entry.port, &entry.class)
        } else {
            insert_addition(&mut index, record, &entry.port, &entry.class, [0.0; 3])
        }
        .map_err(CliError::InvalidInput)?;
        if !inserted {
            return Err(CliError::InvalidInput(format!(
                "loadout addition on '{}' repeats the port",
                entry.port
            )));
        }
        log::info!("loadout addition: {} -> {} (inferred: {})", entry.port, entry.class, entry.evidence);
    }
    starbreaker_3d::add_built_in_loadout_repairs(&mut index, p4k);
    Ok(index)
}

fn export(
    name: String,
    output: Option<PathBuf>,
    p4k_path: Option<PathBuf>,
    dump_hierarchy: bool,
    opts: ExportOpts,
    world: Option<String>,
    loadout_aliases: Option<&Path>,
) -> Result<()> {
    if world.is_some() && (!opts.kind.eq_ignore_ascii_case("decomposed") || opts.ui_only_files) {
        return Err(CliError::InvalidInput("--world requires a full decomposed export".into()));
    }
    if opts.kind.eq_ignore_ascii_case("decomposed")
        && (!dump_hierarchy || opts.format == crate::common::DecomposedFormat::Blend || world.is_some())
    {
        return export_decomposed(name, output, p4k_path, opts, world, loadout_aliases);
    }

    crate::log_mem_stats("start");
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path.as_deref(), None)?;
    crate::log_mem_stats("after p4k+dcb load");
    let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for entity export".into()))?;
    let db = Database::from_bytes(&dcb_bytes)?;
    crate::log_mem_stats("after db parse");

    let candidates = find_candidates(&db, &name)?;
    if candidates.is_empty() {
        return Err(CliError::NotFound(format!("no EntityClassDefinition records matching '{name}'")));
    }

    let record = candidates[0];
    let rname = db.resolve_string2(record.name_offset);
    let export_name = sanitize_export_name(&export_entity_name(rname));
    if candidates.len() > 1 {
        eprintln!("Found {} candidates, using shortest match: {rname}", candidates.len());
    }

    let idx = export_entity_index(&db, &p4k, record, loadout_aliases)?;
    let export_opts = starbreaker_3d::ExportOptions::from(&opts);
    let output = output.unwrap_or_else(|| {
        match export_opts.kind {
            starbreaker_3d::ExportKind::Bundled => {
                PathBuf::from(format!("{export_name}.{}", bundled_extension(export_opts.format)))
            }
            starbreaker_3d::ExportKind::Decomposed => PathBuf::from(name.clone()),
        }
    });
    crate::log_mem_stats("before loadout resolve");
    let tree = starbreaker_3d::resolve_archive_loadout(&db, &p4k, &idx, record);
    crate::log_mem_stats("after loadout resolve");

    eprintln!("\nLoadout tree for {}:", tree.root.entity_name);
    for child in &tree.root.children {
        let g = if child.geometry_path.is_some() { "G" } else { "." };
        eprintln!("  {g} {} -> {}", child.item_port_name, child.entity_name);
    }

    if dump_hierarchy {
        let json = starbreaker_3d::dump_hierarchy(&db, &p4k, record, &tree);
        let json_path = output.with_extension("json");
        std::fs::write(&json_path, &json)
            .map_err(|e| CliError::IoPath { source: e, path: json_path.display().to_string() })?;
        eprintln!("Hierarchy written to {}", json_path.display());
        return Ok(());
    }

    crate::log_mem_stats("before export");
    let result = starbreaker_3d::assemble_glb_with_loadout_with_progress(
        &db, &p4k, record, &tree, &export_opts, None, None, None, None,
    )?;
    crate::log_mem_stats("after export");
    eprintln!("Geometry: {}", result.geometry_path);
    eprintln!("Material: {}", result.material_path);
    match result.kind {
        starbreaker_3d::ExportKind::Bundled => {
            let bundled_bytes = result.bundled_bytes().ok_or_else(|| {
                CliError::InvalidInput(format!(
                    "entity export returned non-bundled output for {:?}",
                    result.kind,
                ))
            })?;
            eprintln!("Bundled export size: {} bytes", bundled_bytes.len());
            std::fs::write(&output, bundled_bytes)
                .map_err(|e| CliError::IoPath { source: e, path: output.display().to_string() })?;
        }
        starbreaker_3d::ExportKind::Decomposed => {
            return Err(CliError::InvalidInput(
                "decomposed exports require the package writer".into(),
            ));
        }
    }
    crate::log_mem_stats("after write");
    eprintln!("Written to {}", output.display());
    Ok(())
}

/// Export an entity's package and shared assets through one publication transaction.
fn export_decomposed(
    name: String,
    output: Option<PathBuf>,
    p4k_path: Option<PathBuf>,
    opts: ExportOpts,
    world: Option<String>,
    loadout_aliases: Option<&Path>,
) -> Result<()> {
    crate::log_mem_stats("start");
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path.as_deref(), None)?;
    crate::log_mem_stats("after p4k+dcb load");
    let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for decomposed entity export".into()))?;
    let db = Database::from_bytes(&dcb_bytes)?;
    crate::log_mem_stats("after db parse");

    let candidates = find_candidates(&db, &name)?;
    if candidates.is_empty() {
        return Err(CliError::NotFound(format!("no EntityClassDefinition records matching '{name}'")));
    }
    let record = candidates[0];
    let rname = db.resolve_string2(record.name_offset);
    if candidates.len() > 1 {
        eprintln!("Found {} candidates, using shortest match: {rname}", candidates.len());
    }

    let idx = export_entity_index(&db, &p4k, record, loadout_aliases)?;
    let mut export_opts = starbreaker_3d::ExportOptions::from(&opts);
    export_opts.kind = starbreaker_3d::ExportKind::Decomposed;
    export_opts.world_socpak = world;

    let output_dir = output.unwrap_or_else(|| PathBuf::from(&name));
    write_decomposed(&db, &p4k, record, &idx, &output_dir, &opts, export_opts, None)?;
    eprintln!("Written to {}", output_dir.display());
    Ok(())
}

/// Export `record` with `export_opts` into `output_dir`; the paths written, relative to it. Of `opts` it reads only
/// how to write: `skip_existing_assets` and `ui_only_files`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_decomposed(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    idx: &EntityIndex,
    output_dir: &Path,
    opts: &ExportOpts,
    mut export_opts: starbreaker_3d::ExportOptions,
    progress: Option<&starbreaker_common::progress::Progress>,
) -> Result<Vec<String>> {
    let tree = starbreaker_3d::resolve_archive_loadout(db, p4k, idx, record);
    let scene_path = starbreaker_3d::package_scene_path(&tree.root.entity_name, &export_opts);
    let written = with_decomposed_export(output_dir, &scene_path, opts, p4k, |root, stream_root| {
        let existing_asset_paths = if opts.skip_existing_assets {
            Some(collect_existing_decomposed_assets(root, p4k)?)
        } else {
            None
        };
        let existing_interior_assets = if opts.skip_existing_assets {
            Some(collect_existing_interior_assets(root)?)
        } else {
            None
        };
        let existing_asset_loader = |relative_path: &str| {
            existing_asset_paths.as_ref().and_then(|paths| {
                read_reusable_decomposed_asset(root, paths, relative_path)
            })
        };
        export_opts.stream_output_root = Some(stream_root.to_path_buf());
        export_opts.decomposed_output_root = Some(output_dir.to_path_buf());
        let result = starbreaker_3d::assemble_glb_with_loadout_with_progress(
            db,
            p4k,
            record,
            &tree,
            &export_opts,
            progress,
            existing_asset_paths.as_ref(),
            existing_interior_assets.as_ref(),
            Some(&existing_asset_loader),
        )?;
        crate::log_mem_stats("after export");
        let mut export = result.decomposed.ok_or_else(|| {
            CliError::InvalidInput("entity export returned no decomposed files".into())
        })?;
        if opts.ui_only_files {
            export.files.retain(|file| should_write_ui_only_decomposed_file(&file.relative_path));
        }
        Ok(export)
    })?;
    crate::log_mem_stats("after write");
    Ok(written)
}

#[allow(dead_code)]
fn assemble_master_blend_from_scene_json(
    export_root: &Path,
    scene_json_path: &Path,
    output_blend_path: &Path,
    package_name: &str,
) -> Result<()> {
    const SCRIPT: &str = r#"
import json
import math
import sys
from pathlib import Path

import bpy
import mathutils


def sc_matrix_to_blender(sc_matrix):
    if sc_matrix is None:
        return mathutils.Matrix.Identity(4)
    m = mathutils.Matrix(sc_matrix).transposed()
    conv = mathutils.Matrix(((1.0, 0.0, 0.0, 0.0), (0.0, 0.0, -1.0, 0.0), (0.0, 1.0, 0.0, 0.0), (0.0, 0.0, 0.0, 1.0)))
    return conv @ m @ conv.inverted()


def canonical_name(name):
    if len(name) > 4 and name[-4] == "." and name[-3:].isdigit():
        return name[:-4]
    return name


def clear_scene():
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    for datablocks in (bpy.data.meshes, bpy.data.materials, bpy.data.cameras, bpy.data.lights):
        for block in list(datablocks):
            if block.users == 0:
                datablocks.remove(block)


def ensure_collection(name):
    collection = bpy.data.collections.get(name)
    if collection is None:
        collection = bpy.data.collections.new(name)
        bpy.context.scene.collection.children.link(collection)
    return collection


def cleanup_orphans():
    for datablocks in (
        bpy.data.meshes,
        bpy.data.materials,
        bpy.data.images,
        bpy.data.cameras,
        bpy.data.lights,
    ):
        for block in list(datablocks):
            if block.users == 0:
                datablocks.remove(block)


def unique_library_name(prefix, raw_name, used_names):
    base = f"{prefix}__{canonical_name(raw_name)}"
    candidate = base
    suffix = 1
    while candidate in used_names:
        suffix += 1
        candidate = f"{base}_{suffix}"
    used_names.add(candidate)
    return candidate


def build_material_vertex_groups(obj):
    if obj.type != "MESH" or obj.data is None:
        return
    if len(obj.vertex_groups) > 0:
        for group in list(obj.vertex_groups):
            obj.vertex_groups.remove(group)

    vertices_by_group = {}
    for poly in obj.data.polygons:
        slot_index = poly.material_index
        if slot_index < 0 or slot_index >= len(obj.material_slots):
            continue
        slot = obj.material_slots[slot_index]
        material_name = ""
        if slot.material is not None:
            material_name = canonical_name(slot.material.name)
        if not material_name:
            material_name = canonical_name(slot.name) or f"material_{slot_index}"
        bucket = vertices_by_group.setdefault(material_name, set())
        for vertex_index in poly.vertices:
            bucket.add(int(vertex_index))

    for group_name, vertex_indices in vertices_by_group.items():
        if not vertex_indices:
            continue
        group = obj.vertex_groups.new(name=group_name)
        group.add(sorted(vertex_indices), 1.0, "REPLACE")


def import_gltf_template(full_path):
    before = {obj.as_pointer() for obj in bpy.data.objects}
    result = bpy.ops.import_scene.gltf(
        filepath=str(full_path),
        import_pack_images=False,
        merge_vertices=False,
        import_select_created_objects=False,
    )
    if "FINISHED" not in result:
        return []
    return [obj for obj in bpy.data.objects if obj.as_pointer() not in before]


def write_mesh_libraries(full_path, imported):
    full_path.parent.mkdir(parents=True, exist_ok=True)

    used_object_names = set()
    used_mesh_names = set()
    prefix = full_path.stem
    mesh_libraries = {}
    for obj in imported:
        obj.name = unique_library_name(prefix, obj.name, used_object_names)
        if obj.type != "MESH" or obj.data is None:
            continue
        mesh = obj.data
        if mesh.as_pointer() not in mesh_libraries:
            mesh.name = unique_library_name(prefix, mesh.name, used_mesh_names)
            mesh_library_path = full_path.with_name(f"{mesh.name}.blend")
            bpy.data.libraries.write(str(mesh_library_path), {mesh}, path_remap="RELATIVE_ALL")
            mesh_libraries[mesh.as_pointer()] = {
                "mesh_name": mesh.name,
                "mesh_library_path": str(mesh_library_path),
            }
    return mesh_libraries


def template_sidecar_path(full_path):
    return full_path.with_suffix(".blend.template.json")


def build_and_write_asset_template(full_path):
    imported = import_gltf_template(full_path)
    if not imported:
        return None

    imported_ptrs = {obj.as_pointer() for obj in imported}
    source_names = {obj.as_pointer(): canonical_name(obj.name) for obj in imported}
    mesh_libraries = write_mesh_libraries(full_path, imported)

    nodes = []
    root_names = []
    for obj in imported:
        source_name = source_names[obj.as_pointer()]
        parent_name = None
        if obj.parent is not None and obj.parent.as_pointer() in imported_ptrs:
            parent_name = source_names[obj.parent.as_pointer()]
        if parent_name is None:
            root_names.append(source_name)
        mesh_info = mesh_libraries.get(obj.data.as_pointer()) if obj.type == "MESH" and obj.data is not None else None
        nodes.append(
            {
                "source_name": source_name,
                "parent_source_name": parent_name,
                "matrix_local": [list(row) for row in obj.matrix_basis.copy()],
                "mesh_name": mesh_info["mesh_name"] if mesh_info is not None else None,
                "mesh_library_path": mesh_info["mesh_library_path"] if mesh_info is not None else None,
                "object_type": obj.type,
            }
        )

    template = {
        "nodes": nodes,
        "root_names": root_names,
    }
    sidecar_path = template_sidecar_path(full_path)
    with sidecar_path.open("w", encoding="utf-8") as handle:
        json.dump(template, handle)

    for obj in reversed(imported):
        bpy.data.objects.remove(obj, do_unlink=True)
    cleanup_orphans()
    return template


def load_asset_template(full_path, asset_cache):
    cached = asset_cache.get(str(full_path))
    if cached is not None:
        return cached

    sidecar_path = template_sidecar_path(full_path)
    if not sidecar_path.is_file():
        return None
    with sidecar_path.open("r", encoding="utf-8") as handle:
        template = json.load(handle)
    asset_cache[str(full_path)] = template
    return template


def ensure_linked_mesh(mesh_library_path, mesh_name, linked_mesh_cache):
    cache_key = (mesh_library_path, mesh_name)
    cached = linked_mesh_cache.get(cache_key)
    if cached is not None:
        return cached

    with bpy.data.libraries.load(mesh_library_path, link=True) as (data_from, data_to):
        data_to.meshes = [mesh_name] if mesh_name in data_from.meshes else []

    mesh = data_to.meshes[0] if data_to.meshes else None
    if mesh is not None:
        linked_mesh_cache[cache_key] = mesh
    return mesh


def instantiate_template(template, collection, instance_name, linked_mesh_cache):
    instances = {}
    created = []

    for node in template["nodes"]:
        object_name = node["source_name"]
        if node["parent_source_name"] is None:
            object_name = instance_name
        linked_data = None
        if node.get("mesh_name") and node.get("mesh_library_path"):
            linked_data = ensure_linked_mesh(node["mesh_library_path"], node["mesh_name"], linked_mesh_cache)
        obj = bpy.data.objects.new(object_name, linked_data)
        collection.objects.link(obj)
        instances[node["source_name"]] = obj
        created.append((obj, node))

    for obj, node in created:
        parent_name = node["parent_source_name"]
        obj.parent = None
        if parent_name is not None:
            obj.parent = instances[parent_name]
            obj.matrix_parent_inverse = mathutils.Matrix.Identity(4)
        obj.matrix_basis = mathutils.Matrix(node["matrix_local"])
        build_material_vertex_groups(obj)

    roots = [instances[name] for name in template["root_names"] if name in instances]
    if len(roots) == 1:
        anchor = roots[0]
    else:
        anchor = bpy.data.objects.new(instance_name, None)
        collection.objects.link(anchor)
        for root in roots:
            world = root.matrix_world.copy()
            root.parent = anchor
            root.matrix_world = world

    node_index = {}
    for source_name, obj in instances.items():
        node_index[source_name] = obj
        node_index[source_name.strip().lower()] = obj
    return anchor, node_index


def import_mesh_asset(export_root, rel_path, collection, asset_cache, linked_mesh_cache, instance_name):
    if not rel_path:
        return None, {}
    full_path = (export_root / rel_path).resolve()
    if not full_path.is_file():
        return None, {}

    template = load_asset_template(full_path, asset_cache)
    if template is None:
        return None, {}
    return instantiate_template(template, collection, instance_name, linked_mesh_cache)


def iter_scene_mesh_assets(scene):
    seen = set()

    def add_asset(rel_path):
        if rel_path and rel_path not in seen:
            seen.add(rel_path)
            return rel_path
        return None

    root_asset = add_asset((scene.get("root_entity") or {}).get("mesh_asset"))
    if root_asset:
        yield root_asset
    for child in scene.get("children", []):
        rel_path = add_asset(child.get("mesh_asset"))
        if rel_path:
            yield rel_path
    for interior in scene.get("interiors", []):
        for placement in interior.get("placements", []):
            rel_path = add_asset(placement.get("mesh_asset"))
            if rel_path:
                yield rel_path


def build_libraries(scene, export_root):
    clear_scene()
    for rel_path in iter_scene_mesh_assets(scene):
        full_path = (export_root / rel_path).resolve()
        if full_path.is_file():
            build_and_write_asset_template(full_path)
    clear_scene()


def apply_local_transform(anchor, parent, local_transform_sc):
    local = sc_matrix_to_blender(local_transform_sc)
    if parent is not None:
        anchor.parent = parent
        anchor.matrix_parent_inverse = mathutils.Matrix.Identity(4)
        anchor.matrix_basis = local
    else:
        anchor.matrix_world = local


def find_parent_node(index_by_entity, parent_entity_name, parent_node_name):
    if not parent_entity_name or not parent_node_name:
        return None
    candidates = index_by_entity.get(parent_entity_name, [])
    for node_index in reversed(candidates):
        node = node_index.get(parent_node_name)
        if node is not None:
            return node
        node = node_index.get(parent_node_name.strip().lower())
        if node is not None:
            return node
    return None


def instantiate_record(record, export_root, collection, parent_default, parent_node, index_by_entity):
    entity_name = record.get("entity_name") or "SceneInstance"
    anchor, nodes = import_mesh_asset(
        export_root,
        record.get("mesh_asset"),
        collection,
        ASSET_CACHE,
        LINKED_MESH_CACHE,
        entity_name,
    )
    if anchor is None:
        anchor = bpy.data.objects.new(entity_name, None)
        collection.objects.link(anchor)
        nodes = {}

    anchor.name = entity_name
    apply_local_transform(anchor, parent_node if parent_node is not None else parent_default, record.get("local_transform_sc"))
    index_by_entity.setdefault(entity_name, []).append(nodes)
    return anchor, nodes


def sc_pos_to_blender(pos):
    """Convert a CryEngine world-space position vector to Blender space."""
    x, y, z = pos
    return mathutils.Vector((x, -z, y))


BLENDER_LIGHT_TYPE = {
    "point": "POINT",
    "spot": "SPOT",
    "sun": "SUN",
    "area": "AREA",
}


def add_interior_lights(interior, interior_anchor, package_collection):
    for light_data in interior.get("lights", []):
        name = light_data.get("name", "light")
        semantic_kind = (light_data.get("semantic_light_kind") or "point").lower()
        blender_type = BLENDER_LIGHT_TYPE.get(semantic_kind, "POINT")
        color = light_data.get("color") or [1.0, 1.0, 1.0]
        intensity = float(light_data.get("intensity") or 1.0)
        radius_m = float(light_data.get("radius_m") or 1.0)
        position = light_data.get("position") or [0.0, 0.0, 0.0]
        outer_angle = light_data.get("outer_angle")
        inner_angle = light_data.get("inner_angle")

        light = bpy.data.lights.new(name=name, type=blender_type)
        light.color = color[:3]
        light.energy = intensity
        if blender_type == "POINT":
            light.shadow_soft_size = radius_m
        elif blender_type == "SPOT":
            if outer_angle is not None:
                light.spot_size = math.radians(float(outer_angle))
            if inner_angle is not None and outer_angle and outer_angle > 0:
                light.spot_blend = 1.0 - (float(inner_angle) / float(outer_angle))

        obj = bpy.data.objects.new(name, light)
        package_collection.objects.link(obj)
        # Position lights in world space (SC positions are absolute, not relative to container).
        # Leave unparented so the -90 X correction on package_root does not double-rotate them.
        obj.location = sc_pos_to_blender(position)


def assemble_scene(scene, export_root, output_blend, package_name):
    clear_scene()
    package_collection = ensure_collection(f"StarBreaker {package_name}")
    package_root = bpy.data.objects.new(f"StarBreaker {package_name}", None)
    package_collection.objects.link(package_root)
    # CryEngine is Z-up; correct to Blender Y-up by rotating the root empty -90° on X.
    package_root.rotation_euler = (math.radians(-90), 0.0, 0.0)

    index_by_entity = {}
    global ASSET_CACHE, LINKED_MESH_CACHE
    ASSET_CACHE = {}
    LINKED_MESH_CACHE = {}

    root_record = scene.get("root_entity") or {}
    root_anchor, root_nodes = instantiate_record(
        root_record,
        export_root,
        package_collection,
        package_root,
        None,
        index_by_entity,
    )

    for child in scene.get("children", []):
        parent_node = find_parent_node(
            index_by_entity,
            child.get("parent_entity_name"),
            child.get("parent_node_name"),
        )
        instantiate_record(
            child,
            export_root,
            package_collection,
            root_anchor,
            parent_node,
            index_by_entity,
        )

    for interior in scene.get("interiors", []):
        interior_anchor = bpy.data.objects.new("InteriorContainer", None)
        package_collection.objects.link(interior_anchor)
        apply_local_transform(interior_anchor, root_anchor, interior.get("container_transform"))
        add_interior_lights(interior, interior_anchor, package_collection)
        for placement in interior.get("placements", []):
            mesh_asset = placement.get("mesh_asset")
            instance_name = Path(mesh_asset).stem if mesh_asset else "InteriorInstance"
            anchor, _nodes = import_mesh_asset(
                export_root,
                mesh_asset,
                package_collection,
                ASSET_CACHE,
                LINKED_MESH_CACHE,
                instance_name,
            )
            if anchor is None:
                continue
            anchor.parent = interior_anchor
            placement_transform = placement.get("transform")
            if placement_transform is not None:
                anchor.matrix_parent_inverse = mathutils.Matrix.Identity(4)
                anchor.matrix_basis = sc_matrix_to_blender(placement_transform)

    bpy.ops.wm.save_as_mainfile(filepath=str(output_blend), copy=True)


def main():
    argv = sys.argv
    if "--" not in argv:
        raise RuntimeError("missing -- separator")
    args = argv[argv.index("--") + 1 :]
    if len(args) != 5:
        raise RuntimeError(f"expected 5 args, got {len(args)}")

    mode = args[0]
    scene_json_path = Path(args[1])
    export_root = Path(args[2])
    output_blend = Path(args[3])
    package_name = args[4]

    with scene_json_path.open("r", encoding="utf-8") as handle:
        scene = json.load(handle)

    if mode == "libraries":
        build_libraries(scene, export_root)
        return
    if mode == "scene":
        assemble_scene(scene, export_root, output_blend, package_name)
        return
    raise RuntimeError(f"unknown mode: {mode}")


if __name__ == "__main__":
    main()
"#;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| CliError::InvalidInput(format!("system time error: {e}")))?
        .as_millis();
    let script_path = std::env::temp_dir().join(format!("starbreaker_blend_assembly_{ts}.py"));
    std::fs::write(&script_path, SCRIPT)
        .map_err(|e| CliError::IoPath { source: e, path: script_path.display().to_string() })?;

    if let Some(parent) = output_blend_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CliError::IoPath { source: e, path: parent.display().to_string() })?;
    }

    for mode in ["libraries", "scene"] {
        let output = Command::new("blender")
            .arg("--background")
            .arg("--factory-startup")
            .arg("--python")
            .arg(&script_path)
            .arg("--")
            .arg(mode)
            .arg(scene_json_path)
            .arg(export_root)
            .arg(output_blend_path)
            .arg(package_name)
            .output()
            .map_err(|e| CliError::InvalidInput(format!("failed to run blender for scene assembly ({mode}): {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = format!(
                "blender scene assembly failed in {mode} mode (status {:?})\nstdout:\n{}\nstderr:\n{}",
                output.status.code(),
                stdout,
                stderr
            );
            let _ = std::fs::remove_file(&script_path);
            return Err(CliError::InvalidInput(message));
        }
    }

    let _ = std::fs::remove_file(&script_path);

    Ok(())
}

fn loadout(name: String, p4k_path: Option<PathBuf>) -> Result<()> {
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path.as_deref(), None)?;
    let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for entity loadout".into()))?;
    let db = Database::from_bytes(&dcb_bytes)?;

    let candidates = find_candidates(&db, &name)?;
    if candidates.is_empty() {
        return Err(CliError::NotFound(format!("no EntityClassDefinition records matching '{name}'")));
    }

    let idx = starbreaker_3d::archive_entity_index(&db, &p4k);
    for record in &candidates {
        let tree = starbreaker_3d::resolve_archive_loadout(&db, &p4k, &idx, record);
        print_loadout_node(&tree.root, 0);
    }
    Ok(())
}

fn print_loadout_node(node: &LoadoutNode, depth: usize) {
    let indent = "  ".repeat(depth);
    let geom = node.geometry_path.as_deref().unwrap_or("-");
    println!(
        "{indent}{} [{}] geom={geom}",
        node.entity_name, node.item_port_name
    );
    for child in &node.children {
        print_loadout_node(child, depth + 1);
    }
}
