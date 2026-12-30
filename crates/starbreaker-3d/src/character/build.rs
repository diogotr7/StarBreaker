//! `character build`: make a character package in an export root that other
//! programs (the Blender add-on) share, safely and only once.
//!
//! - [`ExportRootLock`]: one lock for each export root (`.starbreaker-export.lock`,
//!   an OS file lock). A second request waits while the first one reads the
//!   records or writes files; the export of an outfit swap runs without it, so
//!   swaps of one root export in parallel (WOR-1918).
//! - [`write_missing`]: writes only the files that are missing (and a material
//!   sidecar whose JSON differs, WOR-2100), each to a
//!   temporary name that is then renamed, so a reader never sees half a file.
//!   Package manifests go last, `scene.json` the very last: a package with a
//!   `scene.json` is complete.
//! - [`BuildRecord`]: the options a package was made with (source `.chf` and
//!   its hash, gender, shader graphs, LOD, texture mip, game build, graph
//!   versions, exporter source identity), stored at
//!   `root_entity.character.build` in `scene.json`. A later request for the
//!   same package with other options is a conflict, not a silent overwrite;
//!   one that differs only in the exporter (graph versions, WOR-2117, or
//!   source identity, [`exporter_source`], WOR-2412), or whose `scene.json`
//!   names a file that is not on disk, exports the package again.
//! - [`PackagePaths`]: the package's `scene.json` and the record file of its
//!   character folder (`Data/Characters/<id>/character_build.json`).
//! - [`build_package`]: the three together, with the export as a closure.
//! - [`build_character`]: a [`CharacterRequest`] (a `.chf` and the armour
//!   it wears, `--wear`) through [`build_package`] with [`build_options`].
//!   It first makes sure the export root has the armour catalogue
//!   ([`super::catalogue::ensure_catalogue`]) and wears only its pieces. A
//!   request with armour for a package that exists exports again and writes
//!   only the missing assets (`swap`): meshes, sidecars, textures and shader
//!   graphs, and the new pieces' tint palettes into the package's
//!   `palettes.json` ([`add_new_palettes`]); the result has the request's
//!   `outfit` block, each piece that is not worn ([`NotWorn`]) and the wear
//!   ports of the dressed character (`BuildOutcome::slots`). It also makes
//!   sure of the item catalogue ([`super::item_catalogue`]), puts the
//!   `--attach` items on their carry ports ([`super::carry_build`]) and
//!   returns the carry ports (`BuildOutcome::ports`). An outfit change
//!   whose assets all exist skips the export pass
//!   ([`super::outfit_change`]: the outfit block only).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use starbreaker_common::export_path;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use crate::pipeline::{DecomposedExport, ExportOptions, ExportedFile, ExportedFileKind};

/// File name of the export root lock.
pub const LOCK_FILE: &str = ".starbreaker-export.lock";

/// An exclusive lock on one export root, released on drop.
pub struct ExportRootLock {
    _file: File,
}

impl ExportRootLock {
    /// Take the lock of `root` (made if missing). Blocks while another
    /// process (or another handle in this process) holds it.
    pub fn acquire(root: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(root)?;
        let path = export_path::file(root, LOCK_FILE, false)?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        file.lock()?;
        Ok(Self { _file: file })
    }
}

/// Where the character came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildSource {
    /// `chf` (a user's file) or `default` (the game's default file of a gender).
    pub kind: String,
    /// The file as given: a path on disk, or the path inside `Data.p4k`.
    pub file: String,
    /// SHA-256 of the file bytes (hex). Identifies the character, not `file`.
    pub sha256: String,
}

impl BuildSource {
    pub fn new(kind: &str, file: &str, bytes: &[u8]) -> Self {
        let sha256 = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        Self { kind: kind.into(), file: file.into(), sha256 }
    }
}

/// The options a character package was made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRecord {
    pub version: u32,
    pub source: BuildSource,
    /// `Male` or `Female` (from the `.chf`).
    pub gender: String,
    pub shader_graphs: bool,
    pub lod_level: u32,
    pub texture_mip: u32,
    /// The game build of `Data.p4k` (its `build_manifest.id`, or a hash of the archive directory).
    pub archive_build_id: String,
    /// The face choices the package holds (WOR-1671). A record made before
    /// them reads as the default (the file's only), which those packages hold.
    #[serde(default)]
    pub choices: super::choices::ChoiceSet,
    /// The graph versions of the exporter that made the package
    /// ([`crate::shader_graph::graph_versions`], WOR-2117). A record made
    /// before them reads as empty. A package that differs only here is
    /// stale, not another package: [`build_package`] exports it again.
    #[serde(default)]
    pub shader_graph_build: String,
    /// The source identity of the exporter that made the package
    /// ([`exporter_source`], WOR-2412). An exporter fix can change a mesh or a
    /// material and no graph version (WOR-2305, WOR-2311). A record made before
    /// it reads as empty. A package that differs only here or in the graph
    /// versions is stale, not another package: [`build_package`] exports it again.
    #[serde(default)]
    pub exporter_source: String,
}

/// The [`BuildRecord::differences`] field of the graph versions.
const GRAPH_VERSIONS_FIELD: &str = "shader_graph_build";

/// The [`BuildRecord::differences`] field of the exporter's source identity.
const EXPORTER_SOURCE_FIELD: &str = "exporter_source";

/// The source identity of this exporter: the digest of the sources it is
/// built from, as the export stamp of a ship holds it
/// (`export_stamp::SOURCE_SHA256`).
pub fn exporter_source() -> String {
    crate::export_stamp::SOURCE_SHA256.into()
}

/// The [`BuildRecord::differences`] field of the game build.
const ARCHIVE_BUILD_FIELD: &str = "archive_build_id";

/// The fields in which a package of an older exporter or an older game build
/// (WOR-2625) differs from the one this build makes: a package that differs
/// only in them is stale and exported again, not a conflict.
const STALE_FIELDS: [&str; 3] = [GRAPH_VERSIONS_FIELD, EXPORTER_SOURCE_FIELD, ARCHIVE_BUILD_FIELD];

/// Current [`BuildRecord::version`].
pub const BUILD_RECORD_VERSION: u32 = 1;

impl BuildRecord {
    /// The fields in which `self` and `other` make a different package
    /// (empty: the same package). The file name of the source is not one:
    /// the same bytes from another path are the same character.
    pub fn differences(&self, other: &BuildRecord) -> Vec<&'static str> {
        let mut out = Vec::new();
        let mut check = |same: bool, field| {
            if !same {
                out.push(field);
            }
        };
        check(self.version == other.version, "version");
        check(self.source.kind == other.source.kind, "source.kind");
        check(self.source.sha256 == other.source.sha256, "source.sha256");
        check(self.gender == other.gender, "gender");
        check(self.shader_graphs == other.shader_graphs, "shader_graphs");
        check(self.lod_level == other.lod_level, "lod_level");
        check(self.texture_mip == other.texture_mip, "texture_mip");
        check(self.archive_build_id == other.archive_build_id, ARCHIVE_BUILD_FIELD);
        check(self.choices == other.choices, "choices");
        check(self.shader_graph_build == other.shader_graph_build, GRAPH_VERSIONS_FIELD);
        check(self.exporter_source == other.exporter_source, EXPORTER_SOURCE_FIELD);
        out
    }
}

/// The files of one [`write_missing`] call (export-root-relative paths).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct WriteReport {
    pub written: Vec<String>,
    pub kept: Vec<String>,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write each file of `files` that does not exist under `root`: to a
/// temporary name in its directory, then renamed. A file that exists is kept
/// as it is, except a material sidecar whose JSON differs, a graph of another
/// contract, or a mesh with other bytes ([`kept_file_is_current`]). Call it under the [`ExportRootLock`] of `root`.
pub fn write_missing(root: &Path, files: &[ExportedFile]) -> std::io::Result<WriteReport> {
    let mut order: Vec<&ExportedFile> = files.iter().collect();
    // Assets first, manifests after them, scene.json last.
    order.sort_by_key(|f| {
        (f.kind == ExportedFileKind::PackageManifest, f.relative_path.ends_with("/scene.json"))
    });
    let mut report = WriteReport::default();
    for file in order {
        let path = export_path::file(root, &file.relative_path, false)?;
        if path.try_exists()? && kept_file_is_current(&path, file)? {
            report.kept.push(file.relative_path.clone());
            continue;
        }
        write_atomic(root, &file.relative_path, &file.bytes)?;
        report.written.push(file.relative_path.clone());
    }
    Ok(report)
}

/// False if `file` is a material sidecar and the one at `path` has other
/// JSON. A sidecar names the graph files of the exporter that wrote it; the
/// graph file names change with the translator, and the add-on refuses a graph
/// of another contract. So a sidecar of an older exporter in a shared `Data/`
/// folder made the materials of each later package missing data (WOR-2100).
/// A shader graph file is current if it is of this exporter's contract: its
/// name holds the translator version, not the contract version (WOR-2117).
/// A mesh is current if it has the same bytes ([`has_same_bytes`]), and so is
/// the materials file of an item: its name is a hash of them, so other bytes
/// are a damaged file. Other files are always current (true): their
/// content does not name files of the exporter's version. JSON, not bytes:
/// the key order of a sidecar is not the same in each export.
fn kept_file_is_current(path: &Path, file: &ExportedFile) -> std::io::Result<bool> {
    if file.kind == ExportedFileKind::ShaderGraph {
        return Ok(super::outfit_change::graph_is_current(path));
    }
    if matches!(file.kind, ExportedFileKind::MeshAsset | ExportedFileKind::ItemMaterials) {
        return has_same_bytes(path, file);
    }
    if file.kind != ExportedFileKind::MaterialSidecar {
        return Ok(true);
    }
    let new: serde_json::Value = serde_json::from_slice(&file.bytes).map_err(std::io::Error::other)?;
    let old = serde_json::from_slice::<serde_json::Value>(&fs::read(path)?).ok();
    Ok(old.as_ref() == Some(&new))
}

/// True when the file at `path` has the same bytes as `file`. A mesh of an
/// older exporter lacked an attribute a later graph reads (WOR-2277) or had
/// other geometry (the duplicate left hand WOR-2305 drops, WOR-2368); each
/// such change differs in the bytes, and the `.blend` writer is deterministic,
/// so the same exporter keeps the mesh it wrote.
fn has_same_bytes(path: &Path, file: &ExportedFile) -> std::io::Result<bool> {
    Ok(fs::read(path)? == file.bytes)
}

/// A swap's new tint palettes: the records of the export's `palettes.json`
/// (beside `scene`) whose `id` the package's file lacks are added to it; the
/// records that are there stay as they are. The worn pieces name them by
/// `palette_id` (`outfit_assets::link_assets`). Returns the file when it was
/// written.
fn add_new_palettes(root: &Path, scene: &str, files: &[ExportedFile]) -> Result<Option<String>, BuildError> {
    let Some(dir) = scene.strip_suffix("scene.json") else { return Ok(None) };
    let relative = format!("{dir}palettes.json");
    let Some(new) = files.iter().find(|f| f.relative_path == relative) else { return Ok(None) };
    let parse = |bytes: &[u8]| -> Result<serde_json::Value, BuildError> {
        serde_json::from_slice(bytes).map_err(|e| BuildError::new("export_failed", format!("{relative}: {e}")))
    };
    let new = parse(&new.bytes)?;
    let path = root.join(&relative);
    let mut manifest = match read_json(&path)? {
        Some(value) => value,
        None => new.clone(),
    };
    let Some(list) = manifest["palettes"].as_array_mut() else {
        return Err(BuildError::new("export_failed", format!("{relative} has no palettes list")));
    };
    let mut changed = !path.exists();
    for record in new["palettes"].as_array().into_iter().flatten() {
        if !list.iter().any(|known| known["id"] == record["id"]) {
            list.push(record.clone());
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let bytes = serde_json::to_vec_pretty(&manifest).expect("serialize palettes.json");
    write_atomic(root, &relative, &bytes).map_err(|e| BuildError::new("io", format!("{}: {e}", path.display())))?;
    Ok(Some(relative))
}

/// Write the file `relative` of the export root `root` to a temporary name in its folder, then rename it.
pub(crate) fn write_atomic(root: &Path, relative: &str, bytes: &[u8]) -> std::io::Result<()> {
    let path = export_path::file(root, relative, true)?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut out = File::create(&temp)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Why a [`build_package`] call failed. `code` is stable for programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildError {
    pub code: &'static str,
    pub message: String,
}

impl BuildError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// What one [`build_package`] call did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildOutcome {
    /// Export-root-relative path of the package's `scene.json`.
    pub scene: String,
    /// True when this call made the package (false: it existed already).
    pub created: bool,
    /// The options of the package (the stored record, equal to the request's).
    pub record: BuildRecord,
    pub files: WriteReport,
    /// `root_entity.character.outfit` of this call's export (the outfit of
    /// the request); `None` when the call exported nothing.
    pub outfit: Option<serde_json::Value>,
    /// The `--wear` pieces that are not worn, with the cause.
    pub not_worn: Vec<NotWorn>,
    /// Each wear port of the dressed character, filled or empty
    /// ([`super::wear::Placement::slots`]).
    pub slots: Vec<super::wear::WearSlot>,
    /// Each carry port of the dressed character ([`super::carry`]).
    pub ports: Vec<super::carry::CarryPort>,
    /// The rows each worn rigid item gives back when it comes off
    /// ([`super::carry::ports_given_back`]).
    pub ports_given_back: Vec<super::carry::GivenBack>,
    /// The `--attach` items on their ports.
    pub attached: Vec<super::carry_build::Attached>,
    /// The `--attach` requests that are not met, with the cause.
    pub not_attached: Vec<super::carry_build::NotAttached>,
}

/// A requested piece that is not worn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotWorn {
    pub class: String,
    pub cause: String,
}

/// Where a character package keeps its two build records
/// (export-root-relative paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagePaths {
    /// The package's `scene.json` (the record is `root_entity.character.build`).
    pub scene: String,
    /// A record file in the character's own mesh folder. Packages whose names
    /// sanitize to one folder (other texture mip, other letter case) share
    /// that folder's meshes, so they must be the same character.
    pub character_record: String,
}

impl PackagePaths {
    /// The paths of package `package` exported with `opts`.
    pub fn of(package: &str, opts: &ExportOptions) -> Self {
        Self {
            scene: crate::decomposed::package_scene_path(package, opts),
            character_record: format!("Data/{}/character_build.json", super::package::character_dir(package)),
        }
    }
}

/// The [`BuildRecord`] stored in an existing `scene.json`: `Ok(None)` when
/// there is no `scene.json`, an error when it exists without a record.
pub fn existing_record(scene_path: &Path) -> Result<Option<BuildRecord>, BuildError> {
    let Some(scene) = read_json(scene_path)? else { return Ok(None) };
    let record = &scene["root_entity"]["character"]["build"];
    if record.is_null() {
        return Err(BuildError::new(
            "package_conflict",
            format!("{} exists and was not made by `character build`; use another --package name", scene_path.display()),
        ));
    }
    parse_record(scene_path, record.clone()).map(Some)
}

fn read_json(path: &Path) -> Result<Option<serde_json::Value>, BuildError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(BuildError::new("io", format!("{}: {e}", path.display()))),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| BuildError::new("package_conflict", format!("{}: not JSON: {e}", path.display())))
}

fn parse_record(path: &Path, value: serde_json::Value) -> Result<BuildRecord, BuildError> {
    serde_json::from_value(value)
        .map_err(|e| BuildError::new("package_conflict", format!("{}: build record: {e}", path.display())))
}

/// True when a file the package's `scene` names is not on disk (or is a graph
/// of another contract): deleted meshes, sidecars, graphs or textures
/// (WOR-2117). Reused as it is, such a package imports without them.
fn package_is_incomplete(root: &Path, scene: &str) -> Result<bool, BuildError> {
    let Some(value) = read_json(&root.join(scene))? else { return Ok(false) };
    let missing = super::outfit_change::missing_asset(root, &value);
    if let Some(path) = &missing {
        log::info!("{scene}: {path} is not in the export root: the package is exported again");
    }
    Ok(missing.is_some())
}

fn conflict(what: &str, diff: &[&str]) -> BuildError {
    BuildError::new(
        "package_conflict",
        format!("{what} was made with other options ({}); use another --package name", diff.join(", ")),
    )
}

/// Make the package at `paths` under `root`, as `record` describes, if it is
/// not there yet.
///
/// Under the export root lock: an existing package with the same record and
/// all its files on disk is the result, with no export and no file written
/// (else it is exported again, [`package_is_incomplete`]), unless `swap` (the
/// request names an outfit): then `export` runs without the lock (other
/// swaps of the root export meanwhile), the lock is taken again, the record
/// is checked again and only the missing reusable assets (`Data/` meshes,
/// materials, textures), the materials files of the items and the new rows of
/// `palettes.json` are written; never the package's other manifests. One with another record is a
/// `package_conflict`, and so is a character folder that another character
/// made or that has no record. Else `export` runs, `record` is stored in its
/// `scene.json` and in the character folder, and the files that are missing
/// are written: the character folder's record first, `scene.json` last.
/// `export` is told whether it is the export of an outfit change (`true`:
/// only the outfit block and the reusable assets of its result are used).
pub fn build_package(
    root: &Path,
    paths: &PackagePaths,
    record: &BuildRecord,
    swap: bool,
    export: impl FnOnce(bool) -> Result<DecomposedExport, BuildError>,
) -> Result<BuildOutcome, BuildError> {
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let scene = paths.scene.as_str();
    let lock = ExportRootLock::acquire(root).map_err(io)?;
    // A package of another exporter (other graph versions, WOR-2117, or
    // another source, WOR-2412), of another game build (WOR-2625), or one
    // whose files are not all on disk, is
    // exported again, its manifests and records written over. Not the fast
    // outfit export: it reuses the meshes and sidecars on disk.
    let existing = existing_record(&root.join(scene))?;
    let stale = match &existing {
        Some(existing) => {
            let diff = existing.differences(record);
            let versions = !diff.is_empty() && diff.iter().all(|field| STALE_FIELDS.contains(field));
            if !diff.is_empty() && !versions {
                return Err(conflict(scene, &diff));
            }
            versions || package_is_incomplete(root, scene)?
        }
        None => false,
    };
    if let Some(existing) = existing.filter(|_| !stale) {
        let mut outcome = BuildOutcome {
            scene: scene.into(),
            created: false,
            record: existing,
            files: WriteReport::default(),
            outfit: None,
            not_worn: Vec::new(),
            slots: Vec::new(),
            ports: Vec::new(),
            ports_given_back: Vec::new(),
            attached: Vec::new(),
            not_attached: Vec::new(),
        };
        if swap {
            // The export reads only the game data: other swaps of this root
            // export at the same time (WOR-1918). The lock is taken again to
            // check the record and write the missing assets.
            drop(lock);
            let export = checked_export(export(true)?)?;
            outcome.outfit = Some(scene_outfit(&export, scene)?);
            let (assets, manifests): (Vec<_>, Vec<_>) =
                export.files.into_iter().partition(|f| f.kind.is_reusable_asset() || f.kind == ExportedFileKind::ItemMaterials);
            let _lock = ExportRootLock::acquire(root).map_err(io)?;
            let now = existing_record(&root.join(scene))?
                .ok_or_else(|| BuildError::new("package_conflict", format!("{scene} was removed during the export")))?;
            let diff = now.differences(record);
            if !diff.is_empty() {
                return Err(conflict(scene, &diff));
            }
            outcome.files = write_missing(root, &assets).map_err(io)?;
            // Under the lock: two swaps at the same time both keep their rows.
            outcome.files.written.extend(add_new_palettes(root, scene, &manifests)?);
        }
        return Ok(outcome);
    }
    let character_path = root.join(&paths.character_record);
    match read_json(&character_path)? {
        Some(value) => {
            // Another package of this folder: the meshes only, not the texture
            // mip or the exporter.
            let diff: Vec<_> = parse_record(&character_path, value)?
                .differences(record)
                .into_iter()
                .filter(|field| *field != "texture_mip" && !STALE_FIELDS.contains(field))
                .collect();
            if !diff.is_empty() {
                return Err(conflict(&paths.character_record, &diff));
            }
        }
        None => {
            // A folder with no record holds meshes of unknown origin (an
            // older `chf` export); the missing-only rule would keep them.
            let folder = Path::new(&paths.character_record)
                .parent()
                .expect("the character record is in a folder");
            if root.join(folder).exists() {
                return Err(BuildError::new(
                    "package_conflict",
                    format!(
                        "{} exists and was not made by `character build`; use another --package name",
                        folder.display()
                    ),
                ));
            }
        }
    }
    let mut export = checked_export(export(false)?)?;
    let outfit = scene_outfit(&export, scene)?;
    let manifest = export
        .files
        .iter_mut()
        .find(|f| f.relative_path == scene)
        .ok_or_else(|| BuildError::new("export_failed", format!("the export has no {scene}")))?;
    let mut value: serde_json::Value = serde_json::from_slice(&manifest.bytes)
        .map_err(|e| BuildError::new("export_failed", format!("{scene}: {e}")))?;
    let character = &mut value["root_entity"]["character"];
    if !character.is_object() {
        return Err(BuildError::new("export_failed", format!("{scene} has no root_entity.character")));
    }
    let record_json = serde_json::to_value(record).expect("serialize build record");
    character["build"] = record_json.clone();
    manifest.bytes = serde_json::to_vec_pretty(&value).expect("serialize scene.json");
    // The character folder's record first: it claims the folder, so a build
    // that stops before scene.json is finished by the next one.
    let character_record = ExportedFile {
        relative_path: paths.character_record.clone(),
        bytes: serde_json::to_vec_pretty(&record_json).expect("serialize build record"),
        kind: ExportedFileKind::PackageManifest,
    };
    let files = if stale {
        // The old manifests and records go: assets first, scene.json last.
        let (manifests, assets): (Vec<_>, Vec<_>) =
            export.files.into_iter().partition(|f| f.kind == ExportedFileKind::PackageManifest);
        let mut files = write_missing(root, &assets).map_err(io)?;
        let mut manifests: Vec<&ExportedFile> = std::iter::once(&character_record).chain(&manifests).collect();
        manifests.sort_by_key(|f| f.relative_path.ends_with("/scene.json"));
        for file in manifests {
            write_atomic(root, &file.relative_path, &file.bytes).map_err(io)?;
            files.written.push(file.relative_path.clone());
        }
        files
    } else {
        let mut files = write_missing(root, std::slice::from_ref(&character_record)).map_err(io)?;
        let rest = write_missing(root, &export.files).map_err(io)?;
        files.written.extend(rest.written);
        files.kept.extend(rest.kept);
        files
    };
    Ok(BuildOutcome { scene: scene.into(), created: true, record: record.clone(), files, outfit: Some(outfit), not_worn: Vec::new(), slots: Vec::new(), ports: Vec::new(), ports_given_back: Vec::new(), attached: Vec::new(), not_attached: Vec::new() })
}

/// `export`, refused when it streamed files: those are on disk already,
/// past the missing-only rule. Each material sidecar of it is stamped with
/// this exporter's source identity (`outfit_change::stamp_sidecar`,
/// WOR-2417), so [`write_missing`] writes a sidecar of another exporter again.
fn checked_export(mut export: DecomposedExport) -> Result<DecomposedExport, BuildError> {
    if !export.streamed_paths.is_empty() {
        return Err(BuildError::new("export_failed", "the export streamed files; build exports must not stream"));
    }
    for file in export.files.iter_mut().filter(|f| f.kind == ExportedFileKind::MaterialSidecar) {
        file.bytes = super::outfit_change::stamp_sidecar(&file.bytes)
            .map_err(|e| BuildError::new(e.code, format!("{}: {}", file.relative_path, e.message)))?;
    }
    Ok(export)
}

/// `root_entity.character.outfit` of the export's `scene` (`null` when the
/// export has none: a synthetic export of the tests).
fn scene_outfit(export: &DecomposedExport, scene: &str) -> Result<serde_json::Value, BuildError> {
    let manifest = export
        .files
        .iter()
        .find(|f| f.relative_path == scene)
        .ok_or_else(|| BuildError::new("export_failed", format!("the export has no {scene}")))?;
    let value: serde_json::Value = serde_json::from_slice(&manifest.bytes)
        .map_err(|e| BuildError::new("export_failed", format!("{scene}: {e}")))?;
    Ok(value["root_entity"]["character"]["outfit"].clone())
}

/// The game build of `p4k`, as the build record and the catalogue keep it.
pub fn archive_build_id(p4k: &MappedP4k) -> Result<String, BuildError> {
    crate::export_stamp::archive_build_id(p4k).map_err(|e| BuildError::new("game_data", format!("game build: {e}")))
}

/// A package name that names one package directory and one character
/// folder without surprises (the exporter drops what follows a `.`).
pub fn check_package_name(name: &str) -> std::result::Result<(), BuildError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(BuildError::new(
            "invalid_input",
            format!("package name {name:?}: use ASCII letters, digits, `_` and `-` only"),
        ));
    }
    Ok(())
}

/// One `character build` request: a character and the armour it wears.
pub struct CharacterRequest<'a> {
    /// Package (root instance) name.
    pub package: &'a str,
    /// `chf` or `default` (see [`BuildSource::kind`]).
    pub source_kind: &'a str,
    /// The `.chf` as given (path on disk, or path inside `Data.p4k`).
    pub source_file: &'a str,
    pub chf_bytes: &'a [u8],
    pub texture_mip: u32,
    /// Armour pieces to wear: class names of the catalogue
    /// ([`super::catalogue`]). Empty: the character's own items only.
    pub wear: &'a [String],
    /// `wear` is the whole outfit: an existing package is exported again in
    /// it (also when `wear` is empty: all armour taken off), so the result has
    /// its `outfit` block.
    pub outfit: bool,
    /// Items to carry on the outfit's carry ports ([`super::carry_build`]).
    pub attach: &'a [super::carry_build::AttachRequest],
    /// The face choices the package holds ([`super::choices_package`]).
    pub choices: super::choices::ChoiceSet,
    /// Answer only from the game data loaded and the files on disk: when the
    /// request needs an export (a new package, or an outfit change whose
    /// assets are not all on disk), fail with `needs_export` and write no
    /// package file. An outfit change that it answers writes the files of a
    /// swap that are not in `Data/`: the materials files of the items, and new
    /// rows of `palettes.json`. `character serve` sets it (WOR-2002).
    pub fast_only: bool,
}

/// The export options of every `character build`: a Blender package at
/// LOD0 (the only level the head shape data has) with shader graphs, so the
/// face controls of later steps find each material translated.
pub fn build_options(texture_mip: u32) -> ExportOptions {
    ExportOptions {
        kind: crate::pipeline::ExportKind::Decomposed,
        format: crate::pipeline::ExportFormat::Blend,
        lod_level: 0,
        texture_mip,
        shader_graphs: true,
        ..ExportOptions::default()
    }
}

/// Make the character package of `request` in the export root `root`, if
/// it is not there yet ([`build_package`]).
pub fn build_character(
    p4k: &MappedP4k,
    db: &Database,
    root: &Path,
    request: &CharacterRequest<'_>,
) -> Result<BuildOutcome, BuildError> {
    let bad_chf = |e: String| BuildError::new("invalid_input", format!("{}: {e}", request.source_file));
    let chf = starbreaker_chf::ChfFile::from_chf(request.chf_bytes)
        .map_err(|e| bad_chf(e.to_string()))?
        .parse()
        .map_err(|e| bad_chf(e.to_string()))?;
    let opts = build_options(request.texture_mip);
    let record = BuildRecord {
        version: BUILD_RECORD_VERSION,
        source: BuildSource::new(request.source_kind, request.source_file, request.chf_bytes),
        gender: super::gender_tag(chf.dna.gender_hash).into(),
        shader_graphs: opts.shader_graphs,
        lod_level: opts.lod_level,
        texture_mip: opts.texture_mip,
        archive_build_id: archive_build_id(p4k)?,
        choices: request.choices.clone(),
        shader_graph_build: crate::shader_graph::graph_versions(),
        exporter_source: exporter_source(),
    };
    let (catalogue, catalogue_files) = super::catalogue::ensure_catalogue(p4k, db, root, &record.archive_build_id)?;
    let mut not_worn: Vec<NotWorn> = request
        .wear
        .iter()
        .filter(|class| !catalogue.contains(class))
        .map(|class| NotWorn { class: class.clone(), cause: "not an armour piece or garment of the catalogue".into() })
        .collect();
    let wear: Vec<String> = request.wear.iter().filter(|class| catalogue.contains(class)).cloned().collect();
    // Placed also with nothing to wear: the slots are the body's ports then.
    let placed = super::wear::dress_entries(db, &chf, &[], &wear).map_err(|e| BuildError::new("game_data", e.to_string()))?;
    // `dress_entries` reports `<class>: <cause>`.
    not_worn.extend(placed.unplaced.iter().map(|text| {
        let (class, cause) = text.split_once(": ").unwrap_or((text.as_str(), ""));
        NotWorn { class: class.into(), cause: cause.into() }
    }));
    let localization = super::catalogue::localization(p4k);
    let (_, item_files) =
        super::item_catalogue::ensure_item_catalogue(db, &localization, &catalogue, root, &record.archive_build_id)?;
    let hiders = super::hidden::hiders(db, &placed.entries);
    let mut entries = placed.entries;
    let is_slot = catalogue.slot_test();
    let cx = super::carry_build::CarryContext { p4k, db, chf: &chf, localization: &localization, is_slot: &is_slot };
    let carried = super::carry_build::place_carried(&cx, &mut entries, request.attach)
        .map_err(|e| BuildError::new("game_data", e.to_string()))?;
    // Nothing worn or carried: the character's own items (an empty loadout), as before.
    let loadout = if wear.is_empty() && carried.attached.is_empty() { Vec::new() } else { entries };
    let swap = request.outfit || !request.wear.is_empty() || !request.attach.is_empty();
    let paths = PackagePaths::of(request.package, &opts);
    // The meshes of the placed pieces, as the catalogue names them.
    let needed: Vec<String> = wear
        .iter()
        .filter(|class| !not_worn.iter().any(|n| n.class.eq_ignore_ascii_case(class)))
        .filter_map(|class| catalogue.pieces.iter().find(|p| p.class.eq_ignore_ascii_case(class)))
        .filter_map(|piece| piece.mesh_assets.get(&record.gender).cloned())
        .collect();
    let failed = |e: super::CharacterError| BuildError::new("export_failed", e.to_string());
    let mut outcome = build_package(root, &paths, &record, swap, |outfit_change| {
        // An outfit change whose assets all exist needs the outfit block
        // only (WOR-1984).
        if outfit_change {
            let fast = super::outfit_change::fast_export(root, &paths.scene, &needed, |existing| {
                super::package::export_character_outfit(
                    p4k, db, request.chf_bytes, request.package, &opts, &loadout, &request.choices, root, existing,
                )
                .map_err(failed)
            })?;
            if let Some(export) = fast {
                return Ok(export);
            }
        }
        if request.fast_only {
            return Err(BuildError::new("needs_export", "the request needs an export (`character build`)"));
        }
        super::package::export_character_package_with(
            p4k,
            db,
            request.chf_bytes,
            request.package,
            &opts,
            &super::clips::CharacterAnimation::default(),
            &loadout,
            &request.choices,
        )
        .map_err(failed)
    })?;
    // A placed piece that the outfit does not hold failed to load (the log
    // has the cause).
    if let Some(outfit) = &outcome.outfit {
        let worn = worn_classes(outfit);
        for class in &wear {
            let placed = !not_worn.iter().any(|n| n.class.eq_ignore_ascii_case(class));
            if placed && !worn.iter().any(|w| w.eq_ignore_ascii_case(class)) {
                let hidden = placed_path(&loadout, class).and_then(|path| super::hidden::hider_of(&path, &hiders));
                let cause = match hidden {
                    Some(hider) => format!("its port is hidden by {hider}"),
                    None => "the piece did not load (see the log)".into(),
                };
                not_worn.push(NotWorn { class: class.clone(), cause });
            }
        }
    }
    let carried = match &outcome.outfit {
        Some(outfit) => carried.held_by(outfit),
        None => carried,
    };
    outcome.not_worn = not_worn;
    outcome.slots = placed.slots;
    for slot in &mut outcome.slots {
        slot.display_name = super::catalogue::localized(&slot.display_key, &localization);
        slot.hidden_by = super::hidden::hider_of(&slot.port_path, &hiders).map(str::to_owned);
    }
    outcome.ports = carried.ports;
    outcome.ports_given_back = carried.given_back;
    outcome.attached = carried.attached;
    outcome.not_attached = carried.not_attached;
    for files in [catalogue_files, item_files] {
        outcome.files.written.extend(files.written);
        outcome.files.kept.extend(files.kept);
    }
    Ok(outcome)
}

/// The port path of the first entry of `entries` (any depth) that wears `class` (any case).
fn placed_path(entries: &[super::loadout::LoadoutEntry], class: &str) -> Option<Vec<String>> {
    entries.iter().find_map(|e| {
        if e.item.eq_ignore_ascii_case(class) {
            return Some(vec![e.port.clone()]);
        }
        placed_path(&e.children, class).map(|rest| [vec![e.port.clone()], rest].concat())
    })
}

/// The classes of the pieces and rigid items of an `outfit` block.
pub fn worn_classes(outfit: &serde_json::Value) -> Vec<String> {
    ["pieces", "rigid"]
        .iter()
        .filter_map(|key| outfit[key].as_array())
        .flatten()
        .filter_map(|p| p["class"].as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
#[path = "build_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "build_exporter_tests.rs"]
mod exporter_tests;
