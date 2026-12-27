use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use include_dir::{Dir, include_dir};

/// Blender addon source tree, embedded into the binary at compile time so the
/// installer is self-contained — no on-disk lookup, no Tauri resources, works
/// identically in `cargo run` and in an NSIS/AppImage bundle on any machine.
static ADDON_FILES: Dir<'_> =
    include_dir!("$CARGO_MANIFEST_DIR/../../blender_addon/starbreaker_addon");

/// Build a `Command` that won't pop a CMD window on Windows.
///
/// The Tauri binary is compiled with `windows_subsystem = "windows"`, so it
/// has no inherited console. Without `CREATE_NO_WINDOW`, every shell-out
/// (`tasklist`, `blender.exe --version`, …) briefly flashes a CMD window —
/// the export view triggers several of these on mount, which is the
/// "horrible experience" the addon-installer UX was trying to avoid.
fn quiet_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = cmd;
        cmd.creation_flags(CREATE_NO_WINDOW);
        return cmd;
    }
    #[cfg(not(target_os = "windows"))]
    cmd
}

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use starbreaker_common::Progress;
use starbreaker_datacore::types::CigGuid;
use starbreaker_p4k::MappedP4k;

use crate::error::AppError;
use crate::state::AppState;

/// Minimum Blender version required to install the StarBreaker addon.
const MIN_BLENDER_MAJOR: u32 = 5;
const MIN_BLENDER_MINOR: u32 = 0;
// Latest Clipper decomposed .blend profile spends ~91% of wall time in the
// exporter and ~9% writing package files to disk.
const EXPORT_FINAL_WRITE_START: f32 = 0.91;

/// Discovery result returned to the frontend.
#[derive(Serialize)]
pub struct DiscoverResult {
    pub path: String,
    pub source: String,
}

/// A directory entry returned to the frontend.
#[derive(Serialize)]
#[serde(tag = "kind")]
pub enum DirEntryDto {
    #[serde(rename = "file")]
    File {
        name: String,
        compressed_size: u64,
        uncompressed_size: u64,
    },
    #[serde(rename = "directory")]
    Directory { name: String },
}

/// A matching file returned by P4k path search.
#[derive(Serialize)]
pub struct P4kSearchResultDto {
    pub path: String,
    pub uncompressed_size: u64,
    /// Unix seconds since epoch, decoded from the ZIP DOS timestamp by
    /// `P4kEntry::last_modified_unix`. 0 means unset / invalid.
    pub modified_unix: i64,
}

/// Response envelope for p4k_search: (possibly truncated) results + true total count.
#[derive(Serialize)]
pub struct P4kSearchResponseDto {
    pub results: Vec<P4kSearchResultDto>,
    pub total: u32,
}

/// Info returned after opening a P4k.
#[derive(Serialize)]
pub struct P4kInfo {
    pub entry_count: usize,
    pub total_bytes: u64,
}

/// Progress event payload.
#[derive(Clone, Serialize)]
pub struct LoadProgress {
    pub fraction: f32,
    pub message: String,
}

/// System theme palette returned to the frontend.
#[derive(Serialize)]
pub struct SystemPalette {
    pub scheme: String,
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub success: String,
    pub warning: String,
    pub danger: String,
}

/// Get the OS system theme (dark/light, accent color, palette).
#[tauri::command]
pub fn get_system_theme() -> SystemPalette {
    let st = system_theme::SystemTheme::new().ok();
    let theme = st.as_ref().map(|s| s.get_theme());
    let scheme = st
        .as_ref()
        .and_then(|s| s.get_scheme().ok())
        .unwrap_or(system_theme::ThemeScheme::Dark);

    if let Some(theme) = theme {
        let p = &theme.palette;
        let hex = |c: &system_theme::ThemeColor| {
            let r = (c.red * 255.0) as u8;
            let g = (c.green * 255.0) as u8;
            let b = (c.blue * 255.0) as u8;
            format!("#{r:02X}{g:02X}{b:02X}")
        };
        SystemPalette {
            scheme: format!("{scheme:?}"),
            background: hex(&p.background),
            foreground: hex(&p.foreground),
            accent: hex(&p.accent),
            success: hex(&p.success),
            warning: hex(&p.warning),
            danger: hex(&p.danger),
        }
    } else {
        // Fallback
        SystemPalette {
            scheme: "Dark".into(),
            background: "#1A1A1A".into(),
            foreground: "#E2E0E4".into(),
            accent: "#B07CFF".into(),
            success: "#5EC77A".into(),
            warning: "#E8B63A".into(),
            danger: "#E85454".into(),
        }
    }
}

/// Discover all Data.p4k installations across channels.
#[tauri::command]
pub fn discover_p4k() -> Vec<DiscoverResult> {
    starbreaker_common::discover::find_all_p4k()
        .into_iter()
        .map(|d| DiscoverResult {
            path: d.path.to_string_lossy().into_owned(),
            source: d.source,
        })
        .collect()
}

/// Open a P4k file and store it in managed state.
/// Also extracts Data\Game2.dcb and caches the bytes.
#[tauri::command]
pub async fn open_p4k(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<P4kInfo, AppError> {
    let path_clone = path.clone();
    let app_clone = app.clone();

    // Run the heavy open on a blocking thread with progress polling
    let (mapped, dcb_bytes, loc_map, record_index) = tokio::task::spawn_blocking(move || {
        let progress = std::sync::Arc::new(Progress::new());

        // Poll progress and emit events to the frontend
        let progress_poll = progress.clone();
        let poll_thread = std::thread::spawn(move || {
            loop {
                let (fraction, message) = progress_poll.get();
                let _ = app_clone.emit("load-progress", LoadProgress { fraction, message });
                if fraction >= 1.0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });

        let mapped = MappedP4k::open_with_progress(&path_clone, Some(&*progress));

        progress.report(1.0, "Done");
        let _ = poll_thread.join();

        // Extract DCB bytes and localization from the P4k
        let p4k = mapped?;
        let dcb_bytes = p4k.read_file("Data\\Game2.dcb")?;
        let loc_data = p4k
            .read_file("Data\\Localization\\english\\global.ini")
            .unwrap_or_default();
        let loc_map = crate::state::parse_localization(&loc_data);
        let record_index = crate::datacore_commands::build_record_index(&dcb_bytes);
        Ok::<_, AppError>((p4k, dcb_bytes, loc_map, record_index))
    })
    .await
    .map_err(|e| AppError::Internal(format!("task join error: {e}")))??;

    let entry_count = mapped.len();
    let total_bytes: u64 = mapped.entries().iter().map(|e| e.uncompressed_size).sum();
    let arc_p4k = Arc::new(mapped);

    *state.p4k.lock() = Some(arc_p4k);
    *state.dcb_bytes.lock() = Some(dcb_bytes);
    *state.localization.lock() = loc_map;
    *state.record_index.lock() = Some(record_index);

    Ok(P4kInfo {
        entry_count,
        total_bytes,
    })
}

/// List only subdirectory names under a path (fast — no file data serialized).
#[tauri::command]
pub fn list_subdirs(state: State<'_, AppState>, path: String) -> Result<Vec<String>, AppError> {
    let guard = state.p4k.lock();
    let p4k = guard
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?;

    Ok(p4k.list_subdirs(&path))
}

/// List directory contents from the loaded P4k.
#[tauri::command]
pub fn list_dir(state: State<'_, AppState>, path: String) -> Result<Vec<DirEntryDto>, AppError> {
    let guard = state.p4k.lock();
    let p4k = guard
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?;

    let entries = p4k.list_dir(&path);
    let dtos = entries
        .into_iter()
        .map(|e| match e {
            starbreaker_p4k::DirEntry::File(f) => DirEntryDto::File {
                name: f.name.rsplit('\\').next().unwrap_or(&f.name).to_string(),
                compressed_size: f.compressed_size,
                uncompressed_size: f.uncompressed_size,
            },
            starbreaker_p4k::DirEntry::Directory(name) => DirEntryDto::Directory { name },
        })
        .collect();

    Ok(dtos)
}

/// Search file paths from the loaded P4k archive.
///
/// Multi-token queries use space-separated AND semantics: each token must
/// appear (case-insensitively) somewhere in the entry path. Returns all
/// matches; the frontend is expected to virtualize rendering.
/// `limit`: optional max number of results to materialize. `None` returns all
/// matches. The `total` field on the response is always the true match count.
#[tauri::command]
pub fn p4k_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<u32>,
) -> Result<P4kSearchResponseDto, AppError> {
    use rayon::prelude::*;

    let guard = state.p4k.lock();
    let p4k = guard
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?;

    let indices = p4k.search(&query);
    let entries = p4k.entries();
    let total = indices.len() as u32;

    // Sort indices by (name.len(), name) so a truncating `limit` keeps the
    // shortest paths (more relevant) rather than an arbitrary slice.
    let mut sorted_indices = indices;
    sorted_indices.par_sort_by(|&a, &b| {
        let na = &entries[a as usize].name;
        let nb = &entries[b as usize].name;
        na.len().cmp(&nb.len()).then_with(|| na.cmp(nb))
    });

    let take = match limit {
        Some(n) => sorted_indices.len().min(n as usize),
        None => sorted_indices.len(),
    };
    let results: Vec<P4kSearchResultDto> = sorted_indices[..take]
        .par_iter()
        .map(|&i| {
            let e = &entries[i as usize];
            P4kSearchResultDto {
                path: e.name.clone(),
                uncompressed_size: e.uncompressed_size,
                modified_unix: e.last_modified_unix(),
            }
        })
        .collect();

    Ok(P4kSearchResponseDto { results, total })
}
      
#[derive(Clone)]
struct BlenderAddonTarget {
    blender_version: String,
    addons_path: PathBuf,
}

/// Result of scanning the system for Blender addon directories.
struct BlenderDiscovery {
    /// Targets with Blender ≥ 5.0, sorted by version descending.
    compatible: Vec<BlenderAddonTarget>,
    /// True when at least one Blender config directory was found but filtered out as < 5.0.
    has_incompatible: bool,
}

fn parse_addon_version_from_init(content: &str) -> Option<String> {
    // Prefer installer-facing VERSION first (e.g. VERSION = "0.2.2+addon.2").
    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("VERSION") {
            continue;
        }
        let mut parts = trimmed.splitn(2, '=');
        let _ = parts.next();
        if let Some(raw) = parts.next() {
            let value = raw.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }

    // Fallback for legacy addon bundles that only expose bl_info["version"].
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.contains("\"version\"") && trimmed.contains('(') && trimmed.contains(')') {
            let open = trimmed.find('(')?;
            let close = trimmed[open + 1..].find(')')? + open + 1;
            let tuple = &trimmed[open + 1..close];
            let parts: Vec<String> = tuple
                .split(',')
                .filter_map(|part| {
                    let digits: String = part.chars().filter(|ch| ch.is_ascii_digit()).collect();
                    if digits.is_empty() {
                        None
                    } else {
                        Some(digits)
                    }
                })
                .collect();
            if !parts.is_empty() {
                return Some(parts.join("."));
            }
        }
    }
    None
}

fn version_sort_key(version: &str) -> Vec<u32> {
    version
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u32>().ok())
        .collect()
}

fn version_meets_minimum(version: &str) -> bool {
    let parts = version_sort_key(version);
    match (parts.first(), parts.get(1)) {
        (Some(&major), Some(&minor)) => {
            major > MIN_BLENDER_MAJOR
                || (major == MIN_BLENDER_MAJOR && minor >= MIN_BLENDER_MINOR)
        }
        (Some(&major), None) => major > MIN_BLENDER_MAJOR,
        _ => false,
    }
}

/// Blender user profile folders use major.minor (e.g. 5.1), even when
/// `blender --version` reports a patch component like 5.1.1.
#[cfg(target_os = "windows")]
fn blender_profile_version_dir(version: &str) -> String {
    let parts = version_sort_key(version);
    match (parts.first(), parts.get(1)) {
        (Some(major), Some(minor)) => format!("{major}.{minor}"),
        (Some(major), None) => format!("{major}.0"),
        _ => version.trim().to_string(),
    }
}

/// Return candidate Blender executable paths for a given addons directory.
/// Walks up the tree looking for a binary, then checks common system locations.
fn find_blender_binary_candidates(addons_path: &Path) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Walk up (up to 6 levels) from addons_path looking for the binary
    let mut dir = addons_path.to_path_buf();
    for _ in 0..6 {
        if !dir.pop() {
            break;
        }
        #[cfg(target_os = "windows")]
        candidates.push(dir.join("blender.exe"));
        #[cfg(not(target_os = "windows"))]
        candidates.push(dir.join("blender"));
    }

    #[cfg(target_os = "linux")]
    {
        candidates.push(PathBuf::from("/usr/bin/blender"));
        candidates.push(PathBuf::from("/usr/local/bin/blender"));
        candidates.push(PathBuf::from("/opt/blender/blender"));
    }

    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Blender.app/Contents/MacOS/Blender",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Blender.app/Contents/MacOS/blender",
        ));
    }

    #[cfg(not(target_os = "windows"))]
    if let Ok(path) = which::which("blender") {
        candidates.push(path);
    }

    #[cfg(target_os = "windows")]
    {
        for root in &[
            r"C:\Program Files\Blender Foundation",
            r"C:\Program Files (x86)\Blender Foundation",
        ] {
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    candidates.push(entry.path().join("blender.exe"));
                }
            }
        }
    }

    candidates.into_iter().filter(|p| p.is_file()).collect()
}

/// Run `blender --version` and parse the version string from stdout.
/// Blender prints: "Blender 5.1.0 (hash abcdef built 2026-04-01 ...)"
fn probe_blender_version(binary: &Path) -> Option<String> {
    let out = quiet_command(binary).arg("--version").output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        let line = line.trim();
        if line.starts_with("Blender ") {
            if let Some(ver) = line.split_whitespace().nth(1) {
                if ver.chars().next().map_or(false, |c| c.is_ascii_digit()) {
                    return Some(ver.to_string());
                }
            }
        }
    }
    None
}

/// Determine the actual Blender version for a given addons directory.
/// Uses the parent directory name when it looks like a dotted version (e.g. "5.1"),
/// otherwise locates the Blender binary and probes it with `--version`.
fn detect_blender_version(addons_path: &Path, dir_name: &str) -> Option<String> {
    let is_dotted_version = !dir_name.is_empty()
        && !dir_name.starts_with('.')
        && !dir_name.ends_with('.')
        && dir_name.contains('.')
        && dir_name
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.');

    if is_dotted_version {
        return Some(dir_name.to_string());
    }

    // Fall back to probing the binary
    for binary in find_blender_binary_candidates(addons_path) {
        if let Some(ver) = probe_blender_version(&binary) {
            return Some(ver);
        }
    }
    None
}

fn discover_blender_addon_targets() -> BlenderDiscovery {
    let mut roots: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "linux")]
    {
        if let Ok(home) = std::env::var("HOME") {
            roots.push(PathBuf::from(home).join(".config/blender"));
        }
        roots.push(PathBuf::from("/usr/share/blender"));
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            roots.push(PathBuf::from(home).join("Library/Application Support/Blender"));
        }
        roots.push(PathBuf::from("/Applications/Blender.app/Contents/Resources"));
    }

    #[cfg(target_os = "windows")]
    {
        // Addon user data always lives under APPDATA, never Program Files.
        // Writing to Program Files requires UAC elevation; Blender itself
        // never installs user addons there.
        if let Ok(appdata) = std::env::var("APPDATA") {
            roots.push(PathBuf::from(appdata).join("Blender Foundation/Blender"));
        }
    }

    let mut compatible: Vec<BlenderAddonTarget> = Vec::new();
    let mut has_incompatible = false;

    for root in roots {
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().to_string();
            let initial_addons_path = path.join("scripts").join("addons");
            // Detect the version before checking whether the addons directory
            // exists.  On a fresh Blender install the user data directory
            // (e.g. %APPDATA%\Blender Foundation\Blender\5.1\scripts\addons)
            // may not exist yet — Blender creates it lazily on first launch.
            // We still want to offer it as an install target so that the
            // installer can create the directory rather than refusing with
            // "requires 5.0+ / upgrade Blender" when a compatible version is
            // installed but the profile directory hasn't been initialised yet.
            // If the addons directory does not exist *and* the version is not
            // compatible, skip silently (no has_incompatible flag — we don't
            // want non-Blender directories to pollute the error state).
            let blender_version =
                detect_blender_version(&initial_addons_path, &dir_name).unwrap_or_else(|| dir_name.clone());
            #[cfg(target_os = "windows")]
            let profile_dir = blender_profile_version_dir(&blender_version);
            #[cfg(not(target_os = "windows"))]
            let profile_dir = dir_name.clone();
            let addons_path = root.join(&profile_dir).join("scripts").join("addons");
            let is_compatible = version_meets_minimum(&blender_version);
            if !addons_path.exists() {
                // Include the target only if we are confident the version
                // is compatible.  Skip entries we cannot confirm at all.
                if is_compatible {
                    compatible.push(BlenderAddonTarget {
                        blender_version,
                        addons_path,
                    });
                }
                // Do NOT set has_incompatible for missing-directory entries;
                // that would trigger the misleading "upgrade Blender" error.
                continue;
            }
            if is_compatible {
                compatible.push(BlenderAddonTarget {
                    blender_version,
                    addons_path,
                });
            } else {
                has_incompatible = true;
            }
        }
    }

    // Windows: also probe Program Files to discover Blender installations whose
    // APPDATA profile directory hasn't been created yet (i.e. Blender was installed
    // but never launched).  We read the version from the binary, then construct the
    // correct APPDATA-based addon path — we never write to Program Files.
    #[cfg(target_os = "windows")]
    {
        let appdata_blender = std::env::var("APPDATA")
            .ok()
            .map(|a| PathBuf::from(a).join("Blender Foundation/Blender"));
        if let Some(appdata_root) = appdata_blender {
            for pf_root in &[
                r"C:\Program Files\Blender Foundation",
                r"C:\Program Files (x86)\Blender Foundation",
            ] {
                let Ok(entries) = fs::read_dir(pf_root) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let pf_path = entry.path();
                    if !pf_path.is_dir() {
                        continue;
                    }
                    let binary = pf_path.join("blender.exe");
                    if !binary.is_file() {
                        continue;
                    }
                    let Some(ver) = probe_blender_version(&binary) else {
                        continue;
                    };
                    if !version_meets_minimum(&ver) {
                        has_incompatible = true;
                        continue;
                    }
                    let profile_dir = blender_profile_version_dir(&ver);
                    let addons_path = appdata_root
                        .join(profile_dir)
                        .join("scripts")
                        .join("addons");
                    if !compatible.iter().any(|t| t.addons_path == addons_path) {
                        compatible.push(BlenderAddonTarget {
                            blender_version: ver,
                            addons_path,
                        });
                    }
                }
            }
        }
    }

    compatible.sort_by(|a, b| {
        let ka = version_sort_key(&a.blender_version);
        let kb = version_sort_key(&b.blender_version);
        kb.cmp(&ka)
    });
    compatible.dedup_by(|a, b| a.addons_path == b.addons_path);
    BlenderDiscovery {
        compatible,
        has_incompatible,
    }
}

/// Build version string used by both the app (`get_app_version`) and the
/// bundled Blender addon (installer stamp / "Update available" detection).
/// Format: `"<cargo_pkg_version>+<commit_sha>"` — e.g. `"0.3.0+abc1234"`.
/// A dirty working tree adds a `-dirty` suffix to the SHA (see `build.rs`).
fn build_version() -> String {
    format!("{}+{}", env!("CARGO_PKG_VERSION"), env!("COMMIT_SHA"))
}

fn installed_addon_version(addons_path: &Path) -> Option<String> {
    let init_path = addons_path.join("starbreaker_addon").join("__init__.py");
    let content = fs::read_to_string(init_path).ok()?;
    parse_addon_version_from_init(&content)
}

fn blender_running() -> bool {
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let target = if cfg!(target_os = "windows") {
        "blender.exe"
    } else {
        "blender"
    };
    sys.processes()
        .values()
        .any(|p| p.name().to_string_lossy().eq_ignore_ascii_case(target))
}

/// One install target as surfaced to the frontend target picker.
#[derive(Serialize)]
pub struct BlenderAddonTargetDto {
    pub blender_version: String,
    pub addons_path: String,
    /// "install" | "installed" | "upgrade"
    pub state: String,
    pub installed_version: Option<String>,
}

#[derive(Serialize)]
pub struct BlenderAddonTargetsDto {
    pub current_version: String,
    pub targets: Vec<BlenderAddonTargetDto>,
    pub blender_running: bool,
    pub incompatible_blender_found: bool,
}

fn build_targets_dto(discovery: BlenderDiscovery, current_version: String) -> BlenderAddonTargetsDto {
    let running = blender_running();
    let targets = discovery
        .compatible
        .into_iter()
        .map(|t| {
            let installed = installed_addon_version(&t.addons_path);
            let state = match installed.as_deref() {
                None => "install",
                Some(v) if v == current_version => "installed",
                Some(_) => "upgrade",
            }
            .to_string();
            BlenderAddonTargetDto {
                blender_version: t.blender_version,
                addons_path: t.addons_path.to_string_lossy().to_string(),
                state,
                installed_version: installed,
            }
        })
        .collect();
    BlenderAddonTargetsDto {
        current_version,
        targets,
        blender_running: running,
        incompatible_blender_found: discovery.has_incompatible,
    }
}

/// Return every compatible Blender installation discovered on the system, with
/// per-target install state. Used by the target-selector UI so the user can
/// choose which Blender to install the addon into.
#[tauri::command]
pub fn list_blender_addon_targets() -> Result<BlenderAddonTargetsDto, AppError> {
    let discovery = discover_blender_addon_targets();
    Ok(build_targets_dto(discovery, build_version()))
}

/// Remove the StarBreaker addon directory from the given Blender addons path.
/// Idempotent: succeeds even if the addon directory doesn't exist.
#[tauri::command]
pub fn uninstall_blender_addon(target_path: String) -> Result<BlenderAddonTargetsDto, AppError> {
    let addons_path = PathBuf::from(target_path);
    let destination = addons_path.join("starbreaker_addon");
    if destination.exists() {
        let _ = fs::remove_dir_all(destination.join("__pycache__"));
        fs::remove_dir_all(&destination)?;
    }
    let discovery = discover_blender_addon_targets();
    Ok(build_targets_dto(discovery, build_version()))
}

/// Install the embedded add-on into `target_path`, with the link file that
/// gives its character builder the app's `starbreaker` program and open
/// `Data.p4k` (`crate::addon_link`).
#[tauri::command]
pub fn install_blender_addon(app: AppHandle, state: State<'_, AppState>, target_path: String) -> Result<BlenderAddonTargetsDto, AppError> {
    let addons_path = PathBuf::from(target_path);
    fs::create_dir_all(&addons_path)?;
    let destination = addons_path.join("starbreaker_addon");
    if destination.exists() {
        let _ = fs::remove_dir_all(destination.join("__pycache__"));
        fs::remove_dir_all(&destination)?;
    }
    fs::create_dir_all(&destination)?;
    ADDON_FILES.extract(&destination).map_err(|e| {
        AppError::Internal(format!("failed to extract embedded addon: {e}"))
    })?;

    // Stamp the installed __init__.py with the build-time version so that
    // subsequent target-state checks correctly report "up to date" after a
    // fresh install rather than always showing "update available".
    let init_path = destination.join("__init__.py");
    if let Ok(content) = fs::read_to_string(&init_path) {
        let stamp = build_version();
        let patched = content
            .lines()
            .map(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with("VERSION") && trimmed.contains('=') {
                    format!("VERSION = \"{stamp}\"")
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let patched = if content.ends_with('\n') {
            patched + "\n"
        } else {
            patched
        };
        let _ = fs::write(&init_path, patched);
    }
    let program = match std::env::current_exe().ok().and_then(|exe| crate::addon_link::bundled_program(&exe)) {
        Some(program) => {
            use tauri::Manager;
            let stable_dir = app.path().app_local_data_dir().map_err(|e| AppError::Internal(format!("no app data folder: {e}")))?;
            // Tauri's own AppImage test: the `APPIMAGE` variable its runtime sets.
            let appimage = std::env::var_os("APPIMAGE").is_some();
            Some(crate::addon_link::stable_program(&program, appimage, &stable_dir.join("bin"))?)
        }
        None => None,
    };
    let p4k = state.p4k.lock().as_ref().map(|p| p.path().to_path_buf());
    let linked = crate::addon_link::write_link(&destination, program.as_deref(), p4k.as_deref())?;
    log::info!("[addon] link file: {linked:?}");

    let discovery = discover_blender_addon_targets();
    Ok(build_targets_dto(discovery, build_version()))
}

/// Attempt to reload the StarBreaker addon in the running Blender instance via its
/// built-in TCP server (port 6264). Falls back gracefully if the server is not running.
#[tauri::command]
pub fn reload_blender_addon() -> Result<String, AppError> {
    if !blender_running() {
        return Ok(
            "Blender is not running. The addon will load automatically on next start.".to_string(),
        );
    }

    // Blender's built-in Python server listens on 127.0.0.1:6264 when enabled.
    // The protocol is: send the Python source followed by a newline, then read the response.
    let snippet = "\
import importlib, sys, bpy; \
mod = sys.modules.get('starbreaker_addon'); \
bpy.ops.preferences.addon_disable(module='starbreaker_addon') if mod else None; \
[sys.modules.pop(k, None) for k in list(sys.modules) if k.startswith('starbreaker_addon')]; \
bpy.ops.preferences.addon_enable(module='starbreaker_addon')\
";

    match TcpStream::connect_timeout(
        &"127.0.0.1:6264".parse().unwrap(),
        Duration::from_millis(500),
    ) {
        Ok(mut stream) => {
            let payload = format!("{snippet}\n");
            match stream.write_all(payload.as_bytes()) {
                Ok(_) => Ok("Reload command sent to Blender.".to_string()),
                Err(e) => Ok(format!(
                    "Connected to Blender but failed to send reload: {e}. Restart Blender manually."
                )),
            }
        }
        Err(_) => Ok(
            "Restart Blender to complete the upgrade (Blender's Python server is not enabled)."
                .to_string(),
        ),
    }
}

// ── DataCore / Export DTOs ──────────────────────────────────────────

#[derive(Clone, Serialize)]
pub struct EntityDto {
    pub name: String,
    pub id: String,
    /// Localized display name (e.g., "S-38 Pistol"). None if no translation found.
    pub display_name: Option<String>,
    /// True if not a player-available variant (inclusionMode != "ReadyToInclude").
    /// Covers AI, template, unmanned, and other non-player variants.
    pub is_npc_or_internal: bool,
    pub armor_type: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct CategoryDto {
    pub name: String,
    pub entities: Vec<EntityDto>,
}

/// Scan EntityClassDefinition records from the cached DCB and return categorized entities.
#[tauri::command]
pub async fn scan_categories(state: State<'_, AppState>) -> Result<Vec<CategoryDto>, AppError> {
    let dcb_bytes = {
        let guard = state.dcb_bytes.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("DataCore not loaded".into()))?
            .clone()
    };
    let loc = {
        let guard = state.localization.lock();
        guard.clone()
    };

    tokio::task::spawn_blocking(move || {
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb_bytes)?;

        use starbreaker_datacore::QueryResultExt;
        use starbreaker_datacore::query::value::Value;

        // Pre-compile query paths using rooted syntax (StructName.path).
        // .optional() turns TypeFilterMismatch into None (component not in schema),
        // but propagates real errors (typo in path, wrong leaf type, etc.).
        let loc_compiled = db.compile_rooted::<Value>(
            "EntityClassDefinition.Components[SAttachableComponentParams].AttachDef.Localization.Name",
        ).optional()?;

        let inclusion_compiled = db.compile_rooted::<Value>(
            "EntityClassDefinition.StaticEntityClassData[EAEntityDataParams].inclusionMode",
        ).optional()?;

        let armor_compiled = db.compile_rooted::<String>(
            "EntityClassDefinition.Components[SAttachableComponentParams].AttachDef.Type",
        ).optional()?;

        let mut ships = Vec::new();
        let mut ground_vehicles = Vec::new();
        let mut weapons = Vec::new();
        let mut other = Vec::new();

        for record in db.records_by_type_name("EntityClassDefinition") {
            if !db.is_main_record(record) {
                continue;
            }

            let name = db.resolve_string2(record.name_offset).to_string();
            let file_path = db.resolve_string(record.file_name_offset);
            let file_path_lower = file_path.to_lowercase();

            // Look up localized display name from DataCore's localization key.
            // The record stores e.g. "@item_Namebehr_pistol_ballistic_01" — strip
            // the "@" prefix and look up in the INI map.
            let display_name = loc_compiled.as_ref()
                .and_then(|c| db.query_single::<Value>(c, record).ok().flatten())
                .and_then(|v| match v {
                    Value::String(s) | Value::Locale(s) => Some(s.to_string()),
                    other => {
                        eprintln!("WARNING: Localization.Name for {name}: expected String/Locale, got {other:?}");
                        None
                    }
                })
                .filter(|s| !s.is_empty() && s != "@LOC_UNINITIALIZED" && s != "@LOC_EMPTY")
                .and_then(|key| {
                    let stripped = key.strip_prefix('@').unwrap_or(&key);
                    loc.get(&stripped.to_lowercase()).cloned()
                });

            // Non-player variants have inclusionMode != "ReadyToInclude".
            // inclusionMode is a DataCore enum — query as Value.
            // Entities without the component return None (not NPC).
            let is_npc_or_internal = inclusion_compiled.as_ref()
                .and_then(|c| db.query_single::<Value>(c, record).ok().flatten())
                .is_some_and(|v| match v {
                    Value::Enum(s) => s != "ReadyToInclude",
                    _ => false,
                });

            let info = EntityDto {
                name,
                id: format!("{}", record.id),
                display_name,
                is_npc_or_internal,
                armor_type: armor_compiled.as_ref()
                    .map(|query| db.query_single::<String>(query, record))
                    .transpose()?
                    .flatten()
                    .and_then(|kind| kind.strip_prefix("Char_Armor_")
                        .filter(|part| !part.is_empty())
                        .map(|part| part.replace('_', " "))),
            };

            if file_path_lower.contains("entities/spaceships") {
                ships.push(info);
            } else if file_path_lower.contains("entities/groundvehicles") {
                ground_vehicles.push(info);
            } else if file_path_lower.contains("weapon") {
                weapons.push(info);
            } else {
                other.push(info);
            }
        }

        // Sort by display name when available, fall back to DataCore name
        let sort_key = |e: &EntityDto| {
            e.display_name.clone().unwrap_or_else(|| e.name.clone())
        };
        ships.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
        ground_vehicles.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
        weapons.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
        other.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));

        Ok::<_, AppError>(vec![
            CategoryDto {
                name: "Ships".to_string(),
                entities: ships,
            },
            CategoryDto {
                name: "Ground Vehicles".to_string(),
                entities: ground_vehicles,
            },
            CategoryDto {
                name: "Weapons".to_string(),
                entities: weapons,
            },
            CategoryDto {
                name: "Other".to_string(),
                entities: other,
            },
        ])
    })
    .await
    .map_err(|e| AppError::Internal(format!("task join error: {e}")))?
}

// ── Export commands ──────────────────────────────────────────────────

#[derive(Clone, Serialize)]
pub struct ExportProgress {
    pub current: usize,
    pub total: usize,
    pub fraction: f32,
    pub entity_name: String,
    pub entity_id: String,
    pub stage: String,
    pub error: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct ExportDone {
    pub success: usize,
    pub errors: usize,
    pub succeeded_ids: Vec<String>,
}

fn bundled_extension(format: starbreaker_3d::ExportFormat) -> &'static str {
    match format {
        starbreaker_3d::ExportFormat::Glb => "glb",
        starbreaker_3d::ExportFormat::Stl => "stl",
        starbreaker_3d::ExportFormat::Blend => "blend",
    }
}

fn prepare_decomposed_output_root(output_root: &Path, package_name: &str) -> Result<(), AppError> {
    if output_root.exists() {
        if output_root.is_file() {
            return Err(AppError::Internal(format!(
                "decomposed output root '{}' already exists as a file",
                output_root.display(),
            )));
        }
    }

    let packages_root = output_root.join("Packages");
    let package_root = packages_root.join(package_name);
    std::fs::create_dir_all(&package_root)?;
    Ok(())
}

fn decomposed_package_directory_name(
    files: &[starbreaker_3d::ExportedFile],
    fallback_name: &str,
) -> String {
    for file in files {
        let Some(rest) = file.relative_path.strip_prefix("Packages/") else {
            continue;
        };
        let Some((package_name, _)) = rest.split_once('/') else {
            continue;
        };
        if !package_name.is_empty() {
            return package_name.to_string();
        }
    }
    fallback_name.to_string()
}

#[derive(Debug, serde::Deserialize)]
pub struct ExportRequest {
    #[serde(default)]
    pub geometry_tag: Option<String>,
    pub record_ids: Vec<String>,
    pub names: Vec<String>,
    pub output_dir: String,
    pub lod: u32,
    pub mip: u32,
    pub export_kind: String,
    /// "none", "colors", "textures", "all"
    pub material_mode: String,
    pub include_attachments: bool,
    pub include_interior: bool,
    pub include_lights: bool,
    pub threads: usize,
    pub overwrite_existing_assets: bool,
    pub include_nodraw: bool,
    pub include_animations: bool,
    #[serde(default)]
    pub include_object_type_directory: bool,
}

#[derive(Clone, Serialize)]
pub struct SocpakDto {
    pub path: String,
    /// Top-level group derived from the container's path (see
    /// `socpak_category`). Lets the export view present collapsible sections.
    pub category: String,
    /// Second-tier label within the category (manufacturer, city, set kind…).
    pub subcategory: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct SocpakHierarchyRequest {
    pub socpak_paths: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct SocpakHierarchyNodeDto {
    pub path: String,
    pub name: String,
    pub entity_name: Option<String>,
    pub class_name: Option<String>,
    pub depth: usize,
    pub mesh_count: usize,
    pub light_count: usize,
    pub children: Vec<SocpakHierarchyNodeDto>,
}

#[derive(Debug, serde::Deserialize)]
pub struct SocpakExportRequest {
    pub socpak_paths: Vec<String>,
    pub output_dir: String,
    pub lod: u32,
    pub mip: u32,
    /// "none", "colors", "textures", "all"
    pub material_mode: String,
    pub include_lights: bool,
    pub overwrite_existing_assets: bool,
    pub include_nodraw: bool,
    #[serde(default)]
    pub socpak_path_filter: Option<Vec<String>>,
}

#[derive(Clone, Serialize)]
pub struct SocpakExportDone {
    pub file_count: usize,
    pub package_names: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct SocpakExportProgress {
    pub current: usize,
    pub total: usize,
    pub fraction: f32,
    pub socpak_path: String,
    pub package_name: String,
    pub stage: String,
    pub files_written: usize,
    pub files_total: usize,
    pub error: Option<String>,
}

#[derive(Clone)]
struct ExportProgressSlot {
    entity_name: String,
    entity_id: String,
    progress: Arc<Progress<'static>>,
    done: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
enum DecomposedWriteOutcome {
    Written,
    SkippedExisting,
}

fn snapshot_export_progress(slots: &[ExportProgressSlot]) -> ExportProgress {
    if slots.is_empty() {
        return ExportProgress {
            current: 0,
            total: 0,
            fraction: 1.0,
            entity_name: String::new(),
            entity_id: String::new(),
            stage: String::new(),
            error: None,
        };
    }

    let mut completed = 0usize;
    let mut fraction_sum = 0.0f32;
    let mut active_name = String::new();
    let mut active_id = String::new();
    let mut active_stage = String::new();
    let mut active_fraction = -1.0f32;
    let mut fallback_name = String::new();
    let mut fallback_id = String::new();
    let mut fallback_stage = String::new();
    let mut fallback_fraction = -1.0f32;

    for slot in slots {
        let (fraction, stage) = slot.progress.get();
        if slot.done.load(Ordering::Relaxed) {
            completed += 1;
            fraction_sum += 1.0;
        } else {
            // Keep running entities slightly below 100% so the aggregate only
            // reaches 100% after every export slot is marked complete.
            fraction_sum += fraction.min(0.9999);
        }

        let has_activity = fraction > 0.0 || !stage.is_empty();
        if has_activity && fraction >= fallback_fraction {
            fallback_fraction = fraction;
            fallback_name = slot.entity_name.clone();
            fallback_id = slot.entity_id.clone();
            fallback_stage = stage.clone();
        }

        if fraction < 1.0 && has_activity && fraction >= active_fraction {
            active_fraction = fraction;
            active_name = slot.entity_name.clone();
            active_id = slot.entity_id.clone();
            active_stage = stage;
        }
    }

    if active_name.is_empty() {
        active_name = fallback_name;
        active_id = fallback_id;
        active_stage = fallback_stage;
    }

    ExportProgress {
        current: completed,
        total: slots.len(),
        fraction: (fraction_sum / slots.len() as f32).clamp(0.0, 1.0),
        entity_name: active_name,
        entity_id: active_id,
        stage: active_stage,
        error: None,
    }
}

async fn emit_export_progress_until_done(
    app: AppHandle,
    slots: Vec<ExportProgressSlot>,
    done: Arc<AtomicBool>,
) {
    loop {
        let _ = app.emit("export-progress", snapshot_export_progress(&slots));
        if done.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn should_skip_existing_decomposed_asset(
    file: &starbreaker_3d::ExportedFile,
    overwrite_existing_assets: bool,
) -> bool {
    !overwrite_existing_assets && file.may_keep_existing_copy()
}

fn write_decomposed_file(
    file: &starbreaker_3d::ExportedFile,
    file_path: &Path,
    overwrite_existing_assets: bool,
    export_session_asset_paths: Option<&Mutex<starbreaker_3d::ExistingAssetPaths>>,
    p4k: &MappedP4k,
) -> Result<DecomposedWriteOutcome, AppError> {
    let reusable_key = file
        .kind
        .is_reusable_asset()
        .then(|| file.relative_path.replace('\\', "/").to_ascii_lowercase());
    if let (Some(session_assets), Some(key)) = (export_session_asset_paths, reusable_key.as_deref()) {
        let mut session_assets = session_assets.lock().unwrap();
        // Another package wrote it under another case: this package's manifest names its own, so write that too.
        if session_assets.get(key) == Some(&file.relative_path) {
            return Ok(DecomposedWriteOutcome::SkippedExisting);
        }
        if file_path.exists() {
            if !file_path.is_file() {
                return Err(AppError::Internal(format!(
                    "decomposed output path '{}' already exists as a directory",
                    file_path.display(),
                )));
            }
            if should_skip_existing_decomposed_asset(file, overwrite_existing_assets)
                && existing_asset_matches_source_mtime(file_path, p4k, &file.relative_path)?
            {
                session_assets.insert(key.to_string(), file.relative_path.clone());
                return Ok(DecomposedWriteOutcome::SkippedExisting);
            }
        }
        std::fs::write(file_path, &file.bytes)?;
        apply_source_mtime(file_path, p4k, &file.relative_path)?;
        session_assets.insert(key.to_string(), file.relative_path.clone());
        return Ok(DecomposedWriteOutcome::Written);
    }

    if file_path.exists() {
        if !file_path.is_file() {
            return Err(AppError::Internal(format!(
                "decomposed output path '{}' already exists as a directory",
                file_path.display(),
            )));
        }
        if should_skip_existing_decomposed_asset(file, overwrite_existing_assets)
            && existing_asset_matches_source_mtime(file_path, p4k, &file.relative_path)?
        {
            return Ok(DecomposedWriteOutcome::SkippedExisting);
        }
    }
    std::fs::write(file_path, &file.bytes)?;
    apply_source_mtime(file_path, p4k, &file.relative_path)?;
    Ok(DecomposedWriteOutcome::Written)
}

fn collect_existing_decomposed_assets(output_root: &Path, p4k: &MappedP4k) -> Result<starbreaker_3d::ExistingAssetPaths, AppError> {
    let data_root = output_root.join("Data");
    let mut existing = starbreaker_3d::ExistingAssetPaths::new();
    if !data_root.exists() {
        return Ok(existing);
    }

    let mut pending = vec![data_root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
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
                    AppError::Internal(format!(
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

fn existing_asset_matches_source_mtime(path: &Path, p4k: &MappedP4k, relative_path: &str) -> Result<bool, AppError> {
    let Some(source_seconds) = source_modified_unix_seconds(p4k, relative_path) else {
        return Ok(false);
    };
    let modified = path.metadata()?.modified()?;
    let Ok(asset_seconds) = modified.duration_since(UNIX_EPOCH) else {
        return Ok(false);
    };
    Ok(asset_seconds.as_secs() == source_seconds)
}

fn apply_source_mtime(path: &Path, p4k: &MappedP4k, relative_path: &str) -> Result<(), AppError> {
    let Some(seconds) = source_modified_unix_seconds(p4k, relative_path) else {
        return Ok(());
    };
    let file_time = filetime::FileTime::from_unix_time(seconds as i64, 0);
    filetime::set_file_mtime(path, file_time)?;
    Ok(())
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

fn collect_existing_interior_assets(output_root: &Path) -> Result<HashMap<String, (String, Option<String>)>, AppError> {
    let packages_root = output_root.join("Packages");
    let mut existing = HashMap::new();
    if !packages_root.exists() {
        return Ok(existing);
    }

    let mut pending = vec![packages_root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() || path.file_name().and_then(|name| name.to_str()) != Some("scene.json") {
                continue;
            }
            let bytes = std::fs::read(&path)?;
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

fn read_reusable_decomposed_asset(
    output_root: &Path,
    reusable_asset_paths: &starbreaker_3d::ExistingAssetPaths,
    relative_path: &str,
) -> Option<Vec<u8>> {
    let key = relative_path.replace('\\', "/").to_ascii_lowercase();
    let on_disk = reusable_asset_paths.get(&key)?;
    let path = starbreaker_common::export_path::file(output_root, on_disk, false).ok()?;
    std::fs::read(path).ok()
}

struct SocpakProgressDetails<'a> {
    current_index: usize,
    total: usize,
    package_fraction: f32,
    socpak_path: &'a str,
    package_name: &'a str,
    stage: &'a str,
    files_written: usize,
    files_total: usize,
    error: Option<String>,
}

fn emit_socpak_progress(app: &AppHandle, details: SocpakProgressDetails<'_>) {
    let total = details.total.max(1);
    let fraction = ((details.current_index as f32 + details.package_fraction) / total as f32)
        .clamp(0.0, 1.0);
    let current = details.current_index.min(total);
    let _ = app.emit(
        "socpak-export-progress",
        SocpakExportProgress {
            current,
            total,
            fraction,
            socpak_path: details.socpak_path.to_string(),
            package_name: details.package_name.to_string(),
            stage: details.stage.to_string(),
            files_written: details.files_written,
            files_total: details.files_total,
            error: details.error,
        },
    );
}

#[tauri::command]
pub async fn scan_socpaks(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Vec<SocpakDto>, AppError> {
    let query = query.unwrap_or_default().to_ascii_lowercase();
    let p4k = state.p4k.lock();
    let p4k = p4k
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?;
    let mut matches = p4k
        .entries()
        .iter()
        .filter_map(|entry| {
            let path = entry.name.clone();
            let normalized = path.to_ascii_lowercase();
            if !normalized.ends_with(".socpak") {
                return None;
            }
            if !query.is_empty() && !normalized.contains(&query) {
                return None;
            }
            let classified = crate::socpak_category::categorize_socpak(&path);
            Some(SocpakDto {
                path,
                category: classified.category.to_string(),
                subcategory: classified.subcategory,
            })
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(matches)
}

#[tauri::command]
pub async fn inspect_socpak_hierarchy(
    state: State<'_, AppState>,
    request: SocpakHierarchyRequest,
) -> Result<Vec<SocpakHierarchyNodeDto>, AppError> {
    if request.socpak_paths.is_empty() {
        return Ok(Vec::new());
    }
    let p4k = {
        let guard = state.p4k.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?
            .clone()
    };
    tokio::task::spawn_blocking(move || -> Result<Vec<SocpakHierarchyNodeDto>, AppError> {
        let mut nodes = Vec::new();
        for socpak_path in request.socpak_paths {
            match starbreaker_3d::inspect_socpak_hierarchy(&p4k, &socpak_path) {
                Ok(node) => nodes.push(socpak_hierarchy_node_dto(node)),
                Err(error) => log::warn!("failed to inspect {socpak_path}: {error}"),
            }
        }
        Ok(nodes)
    })
    .await
    .map_err(|error| AppError::Internal(format!("socpak hierarchy inspection failed: {error}")))?
}

fn socpak_hierarchy_node_dto(node: starbreaker_3d::SocpakHierarchyNode) -> SocpakHierarchyNodeDto {
    SocpakHierarchyNodeDto {
        path: node.path,
        name: node.name,
        entity_name: node.entity_name,
        class_name: node.class_name,
        depth: node.depth,
        mesh_count: node.mesh_count,
        light_count: node.light_count,
        children: node.children.into_iter().map(socpak_hierarchy_node_dto).collect(),
    }
}

fn normalize_socpak_path_filter(paths: &Vec<String>) -> HashSet<String> {
    paths
        .iter()
        .map(|path| {
            let normalized = path.replace('/', "\\");
            if normalized.to_ascii_lowercase().starts_with("data\\") {
                normalized.to_ascii_lowercase()
            } else {
                format!("data\\{}", normalized.to_ascii_lowercase())
            }
        })
        .collect()
}

/// The export options every app export shares (entity and socpak). WOR-2508:
/// shader graphs are always on, so no app export writes a material sidecar
/// without graph records over a shared one that has them.
fn app_export_options() -> starbreaker_3d::ExportOptions {
    starbreaker_3d::ExportOptions {
        include_shields: false,
        default_animation_tags: vec!["landing_gear_extend".to_string()],
        decomposed_package_subdir: None,
        world_socpak: None,
        ui_only_files: false,
        socpak_path_filter: None,
        geometry_tag: None,
        texture_container: starbreaker_3d::TextureContainer::Png,
        include_physics: false,
        stream_output_root: None,
        decomposed_output_root: None,
        shader_graphs: true,
        reuse_existing_sidecars: false,
        ..Default::default()
    }
}

/// The options of a socpak (room) export: the CLI's `socpak export` ones. WOR-4099: the
/// animations are the doors and elevators, which become children of the package.
fn socpak_export_options(request: &SocpakExportRequest) -> starbreaker_3d::ExportOptions {
    let material_mode = match request.material_mode.to_lowercase().as_str() {
        "none" => starbreaker_3d::MaterialMode::None,
        "colors" => starbreaker_3d::MaterialMode::Colors,
        "all" => starbreaker_3d::MaterialMode::All,
        _ => starbreaker_3d::MaterialMode::Textures,
    };
    starbreaker_3d::ExportOptions {
        kind: starbreaker_3d::ExportKind::Decomposed,
        format: starbreaker_3d::ExportFormat::Blend,
        material_mode,
        include_attachments: true,
        include_interior: true,
        include_lights: request.include_lights,
        include_nodraw: request.include_nodraw,
        texture_mip: request.mip,
        lod_level: request.lod,
        threads: 0,
        include_animations: true,
        apply_default_animation_pose: false,
        socpak_path_filter: request.socpak_path_filter.as_ref().map(normalize_socpak_path_filter),
        ..app_export_options()
    }
}

#[tauri::command]
pub async fn export_socpaks(
    app: AppHandle,
    state: State<'_, AppState>,
    request: SocpakExportRequest,
) -> Result<SocpakExportDone, AppError> {
    if request.socpak_paths.is_empty() {
        return Err(AppError::Internal("Select at least one socpak to export".into()));
    }

    let p4k = {
        let guard = state.p4k.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?
            .clone()
    };
    let dcb_bytes = {
        let guard = state.dcb_bytes.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("DataCore not loaded".into()))?
            .clone()
    };

    tokio::task::spawn_blocking(move || -> Result<SocpakExportDone, AppError> {
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb_bytes)?;
        let opts = socpak_export_options(&request);
        let output_root = PathBuf::from(&request.output_dir);
        let mut existing = (!request.overwrite_existing_assets)
            .then(|| collect_existing_decomposed_assets(&output_root, &p4k))
            .transpose()?;
        let mut file_count = 0usize;
        let mut package_names = Vec::new();
        let total = request.socpak_paths.len();

        for (index, socpak_path) in request.socpak_paths.iter().enumerate() {
            let export_name = socpak_export_name(socpak_path);
            let package_result = (|| -> Result<(usize, String), AppError> {
                emit_socpak_progress(
                    &app,
                    SocpakProgressDetails {
                        current_index: index,
                        total,
                        package_fraction: 0.02,
                        socpak_path,
                        package_name: &export_name,
                        stage: "Resolving recursive container tree",
                        files_written: 0,
                        files_total: 0,
                        error: None,
                    },
                );
                let mut max_tree_fraction = 0.02f32;
                let load_existing = |path: &str| {
                    read_reusable_decomposed_asset(&output_root, existing.as_ref()?, path)
                };
                let decomposed = starbreaker_3d::socpaks_to_decomposed_blend_reusing_assets(
                    &db,
                    &p4k,
                    std::slice::from_ref(socpak_path),
                    &export_name,
                    &opts,
                    existing.as_ref(),
                    Some(&load_existing),
                    &mut |tree_progress| {
                        let tree_fraction =
                            (0.04 + (tree_progress.containers_loaded as f32 * 0.025)).min(0.74);
                        max_tree_fraction = max_tree_fraction.max(tree_fraction);
                        let indent = if tree_progress.depth == 0 {
                            String::new()
                        } else {
                            format!("depth {} - ", tree_progress.depth)
                        };
                        let stage = if tree_progress.child_count > 0 {
                            format!(
                                "{}{}: {} child container(s), {} mesh refs, {} lights",
                                indent,
                                tree_progress.stage,
                                tree_progress.child_count,
                                tree_progress.mesh_count,
                                tree_progress.light_count
                            )
                        } else if tree_progress.mesh_count > 0 || tree_progress.light_count > 0 {
                            format!(
                                "{}{}: {} mesh refs, {} lights",
                                indent,
                                tree_progress.stage,
                                tree_progress.mesh_count,
                                tree_progress.light_count
                            )
                        } else {
                            format!("{}{}", indent, tree_progress.stage)
                        };
                        emit_socpak_progress(
                            &app,
                            SocpakProgressDetails {
                                current_index: index,
                                total,
                                package_fraction: max_tree_fraction,
                                socpak_path: &tree_progress.socpak_path,
                                package_name: &export_name,
                                stage: &stage,
                                files_written: tree_progress.containers_loaded,
                                files_total: 0,
                                error: None,
                            },
                        );
                    },
                )?;
                let package_name = decomposed_package_directory_name(&decomposed.files, &export_name);
                let files_total = decomposed.files.len().max(1);
                emit_socpak_progress(
                    &app,
                    SocpakProgressDetails {
                        current_index: index,
                        total,
                        package_fraction: 0.86,
                        socpak_path,
                        package_name: &package_name,
                        stage: "Prepared Blender package files",
                        files_written: 0,
                        files_total,
                        error: None,
                    },
                );
                prepare_decomposed_output_root(&output_root, &package_name)?;
                for (file_index, file) in decomposed.files.iter().enumerate() {
                    let file_path = output_root.join(&file.relative_path);
                    if let Some(parent) = file_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let outcome = write_decomposed_file(
                        file,
                        &file_path,
                        request.overwrite_existing_assets,
                        None,
                        &p4k,
                    )?;
                    if file.kind.is_reusable_asset() {
                        if let Some(existing) = existing.as_mut() {
                            existing.insert(file.relative_path.to_ascii_lowercase(), file.relative_path.clone());
                        }
                    }
                    let written = file_index + 1;
                    let write_fraction = written as f32 / files_total as f32;
                    let stage = match outcome {
                        DecomposedWriteOutcome::Written => "Writing package files",
                        DecomposedWriteOutcome::SkippedExisting => "Skipping existing reusable assets",
                    };
                    emit_socpak_progress(
                        &app,
                        SocpakProgressDetails {
                            current_index: index,
                            total,
                            package_fraction: 0.86 + 0.13 * write_fraction,
                            socpak_path,
                            package_name: &package_name,
                            stage,
                            files_written: written,
                            files_total,
                            error: None,
                        },
                    );
                }
                let files_len = decomposed.files.len();
                let done_package_name = package_name.clone();
                emit_socpak_progress(
                    &app,
                    SocpakProgressDetails {
                        current_index: index + 1,
                        total,
                        package_fraction: 0.0,
                        socpak_path,
                        package_name: &done_package_name,
                        stage: "Done",
                        files_written: files_total,
                        files_total,
                        error: None,
                    },
                );
                Ok((files_len, done_package_name))
            })();

            match package_result {
                Ok((files_len, package_name)) => {
                    file_count += files_len;
                    package_names.push(package_name);
                }
                Err(error) => {
                    emit_socpak_progress(
                        &app,
                        SocpakProgressDetails {
                            current_index: index,
                            total,
                            package_fraction: 0.0,
                            socpak_path,
                            package_name: &export_name,
                            stage: "Failed",
                            files_written: 0,
                            files_total: 0,
                            error: Some(error.to_string()),
                        },
                    );
                    return Err(error);
                }
            }
        }

        Ok(SocpakExportDone {
            file_count,
            package_names,
        })
    })
    .await
    .map_err(|error| AppError::Internal(format!("socpak export task failed: {error}")))?
}

/// Start exporting selected entities to bundled files.
#[tauri::command]
pub async fn start_export(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ExportRequest,
) -> Result<(), AppError> {
    // Reset cancel flag
    state.export_cancel.store(false, Ordering::SeqCst);

    // Clone data out of state
    let p4k = {
        let guard = state.p4k.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("P4k not loaded".into()))?
            .clone()
    };
    let dcb_bytes = {
        let guard = state.dcb_bytes.lock();
        guard
            .as_ref()
            .ok_or_else(|| AppError::Internal("DataCore not loaded".into()))?
            .clone()
    };
    let cancel = state.export_cancel.clone();

    // Parse record IDs upfront
    let record_ids: Vec<CigGuid> = request
        .record_ids
        .iter()
        .map(|s| s.parse::<CigGuid>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let id_strings: Vec<String> = record_ids.iter().map(|id| id.to_string()).collect();
    let export_names: Vec<String> = request
        .names
        .iter()
        .map(|name| sanitize_export_name(&export_entity_name(name)))
        .collect();
    let progress_slots: Vec<ExportProgressSlot> = export_names
        .iter()
        .zip(id_strings.iter())
        .map(|(entity_name, entity_id)| ExportProgressSlot {
            entity_name: entity_name.clone(),
            entity_id: entity_id.clone(),
            progress: Arc::new(Progress::new()),
            done: Arc::new(AtomicBool::new(false)),
        })
        .collect();
    let progress_done = Arc::new(AtomicBool::new(false));

    tauri::async_runtime::spawn(emit_export_progress_until_done(
        app.clone(),
        progress_slots.clone(),
        progress_done.clone(),
    ));

    let material_mode = match request.material_mode.to_lowercase().as_str() {
        "none" => starbreaker_3d::MaterialMode::None,
        "colors" => starbreaker_3d::MaterialMode::Colors,
        "all" => starbreaker_3d::MaterialMode::All,
        _ => starbreaker_3d::MaterialMode::Textures,
    };
    let kind = match request.export_kind.to_lowercase().as_str() {
        "decomposed" => starbreaker_3d::ExportKind::Decomposed,
        _ => starbreaker_3d::ExportKind::Bundled,
    };
    let format = match kind {
        starbreaker_3d::ExportKind::Decomposed => starbreaker_3d::ExportFormat::Blend,
        starbreaker_3d::ExportKind::Bundled => starbreaker_3d::ExportFormat::Glb,
    };
    let existing_asset_paths = if kind == starbreaker_3d::ExportKind::Decomposed
        && !request.overwrite_existing_assets
    {
        Arc::new(collect_existing_decomposed_assets(Path::new(&request.output_dir), &p4k)?)
    } else {
        Arc::new(HashMap::new())
    };
    let existing_interior_assets = if kind == starbreaker_3d::ExportKind::Decomposed
        && !request.overwrite_existing_assets
    {
        Arc::new(collect_existing_interior_assets(Path::new(&request.output_dir))?)
    } else {
        Arc::new(HashMap::new())
    };
    let export_session_asset_paths = Arc::new(Mutex::new(HashMap::new()));
    let opts = starbreaker_3d::ExportOptions {
        kind,
        format,
        material_mode,
        include_attachments: request.include_attachments,
        include_interior: request.include_interior,
        include_lights: request.include_lights,
        include_nodraw: request.include_nodraw,
        texture_mip: request.mip,
        lod_level: request.lod,
        threads: request.threads,
        include_animations: request.include_animations,
        apply_default_animation_pose: !request.include_animations,
        geometry_tag: request.geometry_tag.clone(),
        ..app_export_options()
    };

    log::info!(
        "[export] material_mode={:?} format={:?} include_interior={} include_attachments={} include_lights={} include_nodraw={} lod={} mip={}",
        opts.material_mode,
        opts.format,
        opts.include_interior,
        opts.include_attachments,
        opts.include_lights,
        opts.include_nodraw,
        opts.lod_level,
        opts.texture_mip
    );

    let output_dir = request.output_dir;
    let requested_threads = request.threads;
    let overwrite_existing_assets = request.overwrite_existing_assets;
    let include_object_type_directory = request.include_object_type_directory;

    tokio::task::spawn_blocking(move || {
        let db = match starbreaker_datacore::database::Database::from_bytes(&dcb_bytes) {
            Ok(db) => db,
            Err(_) => {
                progress_done.store(true, Ordering::Relaxed);
                let _ = app.emit(
                    "export-done",
                    ExportDone {
                        success: 0,
                        errors: record_ids.len(),
                        succeeded_ids: Vec::new(),
                    },
                );
                return;
            }
        };

        let total = record_ids.len();
        let success = AtomicUsize::new(0);
        let errors = AtomicUsize::new(0);
        let succeeded_ids: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

        // 0 = auto (use available cores minus one spare core), otherwise use
        // the requested count from the UI slider.
        let requested_or_auto_threads = if requested_threads > 0 {
            requested_threads
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .saturating_sub(1)
                .max(1)
        };
        let num_threads = requested_or_auto_threads.min(total.max(1));
        let pool = match rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads)
            .build()
        {
            Ok(pool) => pool,
            Err(e) => {
                progress_done.store(true, Ordering::Relaxed);
                let _ = app.emit(
                    "export-done",
                    ExportDone {
                        success: 0,
                        errors: total,
                        succeeded_ids: Vec::new(),
                    },
                );
                eprintln!("failed to build thread pool: {e}");
                return;
            }
        };

        pool.install(|| {
            use rayon::prelude::*;
            record_ids
                .par_iter()
                .zip(export_names.par_iter())
                .zip(id_strings.par_iter())
                .zip(progress_slots.par_iter())
                .for_each(|(((record_id, export_name), id_str), progress_slot)| {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }

                    progress_slot.progress.report(0.01, "Resolving loadout");

                    let filename = format!(
                        "{}.{}",
                        sanitize_filename(export_name),
                        bundled_extension(opts.format),
                    );
                    let object_type_dir = if include_object_type_directory {
                        output_object_type_directory_for_record(&db, record_id)
                    } else {
                        None
                    };
                    let output_path = match opts.kind {
                        starbreaker_3d::ExportKind::Bundled => {
                            let base_output_dir = object_type_dir
                                .map(|dir| std::path::PathBuf::from(&output_dir).join(dir))
                                .unwrap_or_else(|| std::path::PathBuf::from(&output_dir));
                            base_output_dir.join(&filename)
                        }
                        starbreaker_3d::ExportKind::Decomposed => std::path::PathBuf::from(&output_dir),
                    };

                    match export_single(
                        &db,
                        &p4k,
                        record_id,
                        &output_path,
                        &opts,
                        export_name,
                        overwrite_existing_assets,
                        object_type_dir,
                        Some(progress_slot.progress.as_ref()),
                        existing_asset_paths.as_ref(),
                        existing_interior_assets.as_ref(),
                        export_session_asset_paths.as_ref(),
                    ) {
                        Ok(()) => {
                            progress_slot.done.store(true, Ordering::Relaxed);
                            success.fetch_add(1, Ordering::Relaxed);
                            succeeded_ids.lock().unwrap().push(id_str.clone());
                        }
                        Err(e) => {
                            progress_slot.progress.report(1.0, "Failed");
                            progress_slot.done.store(true, Ordering::Relaxed);
                            let mut snapshot = snapshot_export_progress(&progress_slots);
                            snapshot.entity_name = export_name.clone();
                            snapshot.entity_id = id_str.clone();
                            snapshot.stage = "Failed".to_string();
                            snapshot.error = Some(format!("{export_name}: {e}"));
                            let _ = app.emit(
                                "export-progress",
                                snapshot,
                            );
                            errors.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
        }); // pool.install

        progress_done.store(true, Ordering::Relaxed);

        let _ = app.emit(
            "export-done",
            ExportDone {
                success: success.load(Ordering::Relaxed),
                errors: errors.load(Ordering::Relaxed),
                succeeded_ids: succeeded_ids.into_inner().unwrap(),
            },
        );
    });

    Ok(())
}

/// Cancel an in-progress export.
#[tauri::command]
pub fn cancel_export(state: State<'_, AppState>) {
    state.export_cancel.store(true, Ordering::SeqCst);
}

/// Export a single entity to a bundled file.
fn export_single(
    db: &starbreaker_datacore::database::Database,
    p4k: &MappedP4k,
    record_id: &CigGuid,
    output_path: &Path,
    opts: &starbreaker_3d::ExportOptions,
    export_name: &str,
    overwrite_existing_assets: bool,
    object_type_dir: Option<&str>,
    progress: Option<&Progress>,
    existing_asset_paths: &starbreaker_3d::ExistingAssetPaths,
    existing_interior_assets: &HashMap<String, (String, Option<String>)>,
    export_session_asset_paths: &Mutex<starbreaker_3d::ExistingAssetPaths>,
) -> Result<(), AppError> {
    let record = db
        .record_by_id(record_id)
        .ok_or_else(|| AppError::Internal("record not found".into()))?;
    let idx = starbreaker_3d::archive_entity_index(db, p4k);
    let tree = starbreaker_3d::resolve_archive_loadout(db, p4k, &idx, record);
    let use_reusable_assets =
        opts.kind == starbreaker_3d::ExportKind::Decomposed && !overwrite_existing_assets;
    let reusable_asset_paths = if use_reusable_assets {
        let mut paths = existing_asset_paths.clone();
        paths.extend(export_session_asset_paths.lock().unwrap().clone());
        paths
    } else {
        HashMap::new()
    };
    let existing_asset_loader = |relative_path: &str| {
        read_reusable_decomposed_asset(output_path, &reusable_asset_paths, relative_path)
    };
    let result = starbreaker_3d::assemble_glb_with_loadout_with_progress(
        db,
        p4k,
        record,
        &tree,
        &starbreaker_3d::ExportOptions {
            decomposed_package_subdir: if opts.kind == starbreaker_3d::ExportKind::Decomposed {
                let parts: Vec<String> = object_type_dir.into_iter().map(ToOwned::to_owned)
                    .chain(opts.geometry_tag.as_deref().map(sanitize_export_name)).collect();
                if parts.is_empty() { None } else { Some(parts.join("/")) }
            } else {
                None
            },
            ..opts.clone()
        },
        progress,
        if use_reusable_assets {
            Some(&reusable_asset_paths)
        } else {
            None
        },
        Some(existing_interior_assets),
        if use_reusable_assets {
            Some(&existing_asset_loader)
        } else {
            None
        },
    )?;
    match result.kind {
        starbreaker_3d::ExportKind::Bundled => {
            let bundled_bytes = result.bundled_bytes().ok_or_else(|| {
                AppError::Internal(format!(
                    "export returned non-bundled output for {:?}",
                    result.kind,
                ))
            })?;
            if let Some(progress) = progress {
                progress.report(EXPORT_FINAL_WRITE_START, "Writing bundled file");
            }
            std::fs::write(output_path, bundled_bytes)?;
            if let Some(progress) = progress {
                progress.report(1.0, "Done");
            }
        }
        starbreaker_3d::ExportKind::Decomposed => {
            let decomposed = result.decomposed.as_ref().ok_or_else(|| {
                AppError::Internal("export returned no decomposed files".into())
            })?;
            let package_name = decomposed_package_directory_name(&decomposed.files, export_name);
            prepare_decomposed_output_root(output_path, &package_name)?;
            let total_files = decomposed.files.len().max(1);
            for (index, file) in decomposed.files.iter().enumerate() {
                let file_path = output_path.join(&file.relative_path);
                if let Some(parent) = file_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let outcome = write_decomposed_file(
                    file,
                    &file_path,
                    overwrite_existing_assets,
                    Some(export_session_asset_paths),
                    p4k,
                )?;
                if let Some(progress) = progress {
                    let fraction = (index + 1) as f32 / total_files as f32;
                    let stage = match outcome {
                        DecomposedWriteOutcome::Written => "Writing package files",
                        DecomposedWriteOutcome::SkippedExisting => "Skipping existing assets",
                    };
                    progress.report(
                        EXPORT_FINAL_WRITE_START + (1.0 - EXPORT_FINAL_WRITE_START) * fraction,
                        stage,
                    );
                }
            }
            if let Some(progress) = progress {
                progress.report(1.0, "Done");
            }
        }
    }
    Ok(())
}

fn export_entity_name(name: &str) -> String {
    let trimmed = name.trim_matches('"');
    trimmed
        .rsplit('.')
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

fn output_object_type_directory_for_record(
    db: &starbreaker_datacore::database::Database,
    record_id: &CigGuid,
) -> Option<&'static str> {
    let record = db.record_by_id(record_id)?;
    let file_path = db.resolve_string(record.file_name_offset).to_ascii_lowercase();
    if file_path.contains("entities/spaceships") {
        Some("ship")
    } else if file_path.contains("entities/groundvehicles") {
        Some("vehicle")
    } else if file_path.contains("weapon") {
        Some("weapon")
    } else {
        Some("other")
    }
}

fn socpak_export_name(path: &str) -> String {
    let file_name = path
        .rsplit(&['/', '\\'])
        .next()
        .unwrap_or(path);
    let stem = file_name.strip_suffix(".socpak").unwrap_or(file_name);
    sanitize_export_name(stem)
}

fn sanitize_export_name(name: &str) -> String {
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

/// Sanitize a filename by replacing invalid characters with underscores.
fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect()
}

#[cfg(test)]
#[path = "export_compare_tests.rs"]
mod export_compare_tests;

#[cfg(test)]
mod tests {
    use super::{
        app_export_options, decomposed_package_directory_name, export_entity_name,
        prepare_decomposed_output_root, sanitize_export_name, should_skip_existing_decomposed_asset,
        snapshot_export_progress, socpak_export_options, source_asset_candidates, ExportProgressSlot,
        SocpakExportRequest,
    };
    use starbreaker_common::Progress;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn every_app_export_writes_shader_graph_records() {
        // WOR-2508: a graphless sidecar would replace a shared one with records.
        assert!(app_export_options().shader_graphs);
    }

    #[test]
    fn a_socpak_export_has_animations() {
        // WOR-4099: without them the doors and elevators of a room are static meshes.
        let request = SocpakExportRequest {
            socpak_paths: Vec::new(),
            output_dir: String::new(),
            lod: 0,
            mip: 0,
            material_mode: "all".into(),
            include_lights: true,
            overwrite_existing_assets: true,
            include_nodraw: false,
            socpak_path_filter: None,
        };
        assert!(socpak_export_options(&request).include_animations);
    }

    #[test]
    fn export_entity_name_strips_record_prefix_and_quotes() {
        assert_eq!(export_entity_name("EntityClassDefinition.ARGO_MOLE\""), "ARGO_MOLE");
        assert_eq!(export_entity_name("ARGO_MOLE"), "ARGO_MOLE");
    }

    #[test]
    fn sanitize_export_name_preserves_alphanumerics_and_spaces() {
        assert_eq!(sanitize_export_name("Argo Mole Teach's Special"), "Argo Mole Teachs Special");
        assert_eq!(sanitize_export_name("ARGO_MOLE"), "ARGO MOLE");
    }

    #[test]
    fn decomposed_package_directory_name_preserves_exporter_suffixes() {
        let files = vec![
            starbreaker_3d::ExportedFile {
                relative_path: "Packages/ARGO MOLE_LOD0_TEX0/scene.json".into(),
                bytes: Vec::new(),
                kind: starbreaker_3d::ExportedFileKind::PackageManifest,
            },
            starbreaker_3d::ExportedFile {
                relative_path: "Data/Objects/Test/root.glb".into(),
                bytes: Vec::new(),
                kind: starbreaker_3d::ExportedFileKind::MeshAsset,
            },
        ];

        assert_eq!(
            decomposed_package_directory_name(&files, "Argo Mole"),
            "ARGO MOLE_LOD0_TEX0"
        );
    }

    #[test]
    fn decomposed_package_directory_name_falls_back_when_packages_path_is_absent() {
        let files = vec![starbreaker_3d::ExportedFile {
            relative_path: "Data/Objects/Test/root.glb".into(),
            bytes: Vec::new(),
            kind: starbreaker_3d::ExportedFileKind::MeshAsset,
        }];

        assert_eq!(
            decomposed_package_directory_name(&files, "Argo Mole"),
            "Argo Mole"
        );
    }

    #[test]
    fn prepare_decomposed_output_root_preserves_existing_packages() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("starbreaker_app_prepare_package_test_{unique}"));
        let target_package = root.join("Packages").join("ship").join("DRAK Buccaneer_LOD0_TEX0");
        let sibling_package = root.join("Packages").join("ship").join("DRAK Ironclad_LOD0_TEX0");
        std::fs::create_dir_all(&target_package).unwrap();
        std::fs::create_dir_all(&sibling_package).unwrap();
        std::fs::write(target_package.join("scene.json"), b"old").unwrap();
        std::fs::write(sibling_package.join("scene.json"), b"sibling").unwrap();

        prepare_decomposed_output_root(
            &root,
            "ship/DRAK Buccaneer_LOD0_TEX0",
        )
        .unwrap();

        assert_eq!(std::fs::read(target_package.join("scene.json")).unwrap(), b"old");
        assert_eq!(std::fs::read(sibling_package.join("scene.json")).unwrap(), b"sibling");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn export_progress_stays_below_complete_until_slot_done() {
        let progress = Arc::new(Progress::new());
        progress.report(1.0, "Done");
        let done = Arc::new(AtomicBool::new(false));
        let slots = vec![ExportProgressSlot {
            entity_name: "DRAK Clipper".into(),
            entity_id: "clipper-id".into(),
            progress: progress.clone(),
            done: done.clone(),
        }];

        let running = snapshot_export_progress(&slots);
        assert_eq!(running.current, 0);
        assert_eq!(running.total, 1);
        assert!(running.fraction < 1.0);
        assert_eq!(running.stage, "Done");

        done.store(true, Ordering::Relaxed);

        let completed = snapshot_export_progress(&slots);
        assert_eq!(completed.current, 1);
        assert_eq!(completed.total, 1);
        assert_eq!(completed.fraction, 1.0);
    }

    #[test]
    fn skip_existing_assets_applies_to_source_determined_shared_assets() {
        let mesh = starbreaker_3d::ExportedFile {
            relative_path: "Data/Objects/Test/root.glb".into(),
            bytes: Vec::new(),
            kind: starbreaker_3d::ExportedFileKind::MeshAsset,
        };
        let texture = starbreaker_3d::ExportedFile {
            relative_path: "Data/Objects/Test/root.png".into(),
            bytes: Vec::new(),
            kind: starbreaker_3d::ExportedFileKind::TextureAsset,
        };
        let material = starbreaker_3d::ExportedFile {
            relative_path: "Data/Objects/Test/root.materials.json".into(),
            bytes: Vec::new(),
            kind: starbreaker_3d::ExportedFileKind::MaterialSidecar,
        };

        assert!(should_skip_existing_decomposed_asset(&mesh, false));
        let rebuilt_mesh = starbreaker_3d::ExportedFile {
            relative_path: "Data/Objects/a__m1-1234567890abcdef12345678_LOD0.blend".into(),
            bytes: Vec::new(),
            kind: starbreaker_3d::ExportedFileKind::MeshAsset,
        };
        assert!(!should_skip_existing_decomposed_asset(&rebuilt_mesh, false));
        assert!(should_skip_existing_decomposed_asset(&texture, false));
        // WOR-2489: a sidecar holds more than its source `.mtl` (shader graph
        // records, the exporter's rules): an existing one can be stale.
        assert!(!should_skip_existing_decomposed_asset(&material, false));
        assert!(!should_skip_existing_decomposed_asset(&mesh, true));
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
}

/// Generate a GLB preview for a geometry file in the P4K.
/// Accepts .skin, .skinm, .cgf, .cgfm, .cga, .chr paths.
/// Companion files (.skinm/.cgfm) are resolved to their primary (.skin/.cgf).
#[tauri::command]
pub fn preview_geometry(
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<Vec<u8>, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    // Resolve companion: .skinm -> .skin, .cgfm -> .cgf, .cgam -> .cga
    let primary = if path.ends_with('m') && (path.ends_with(".skinm") || path.ends_with(".cgfm") || path.ends_with(".cgam")) {
        path[..path.len() - 1].to_string()
    } else {
        path.clone()
    };

    // Read companion file (vertex data) — fall back to primary if no companion exists
    let companion = format!("{primary}m");
    let data = p4k
        .read_file(&companion)
        .or_else(|_| p4k.read_file(&primary))?;

    // Read primary file for NMC transforms (scene graph hierarchy).
    // The NMC chunk lives in the .cgf/.skin/.cga, not the companion .cgfm/.skinm/.cgam.
    let metadata = p4k.read_file(&primary).ok();

    let glb = starbreaker_3d::skin_to_glb(&data, metadata.as_deref())?;
    Ok(glb)
}

/// Decode a CryXMLB file from the P4K and return it as formatted XML text.
#[tauri::command]
pub fn preview_xml(state: tauri::State<'_, AppState>, path: String) -> Result<String, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    let data = p4k.read_file(&path)?;

    // Try CryXMLB decode first, fall back to raw UTF-8
    if starbreaker_cryxml::is_cryxmlb(&data) {
        let cryxml = starbreaker_cryxml::from_bytes(&data)?;
        Ok(format!("{cryxml}"))
    } else {
        Ok(String::from_utf8_lossy(&data).into_owned())
    }
}

/// Read a raw file from the P4K. Used for images (PNG, TGA, etc.) that
/// don't need server-side decoding.
#[tauri::command]
pub fn read_p4k_file(state: tauri::State<'_, AppState>, path: String) -> Result<Vec<u8>, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();
    Ok(p4k.read_file(&path)?)
}

/// Progress event for folder extraction.
#[derive(Clone, Serialize)]
pub struct FolderExtractProgress {
    pub current: usize,
    pub total: usize,
    pub name: String,
}

/// Extract all files under a P4k folder path to disk.
#[tauri::command]
pub async fn extract_p4k_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    path_prefix: String,
    output_dir: String,
    filter: Option<String>,
) -> Result<usize, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    tokio::task::spawn_blocking(move || {
        let prefix = if path_prefix.ends_with('\\') {
            path_prefix.clone()
        } else {
            format!("{path_prefix}\\")
        };

        // Parse extension filters (comma-separated, e.g. "mtl,xml")
        let extensions: Vec<String> = filter
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(|s| {
                let s = s.trim().to_lowercase();
                if s.starts_with('.') {
                    s
                } else {
                    format!(".{s}")
                }
            })
            .filter(|s| s.len() > 1)
            .collect();

        let entries: Vec<_> = p4k
            .entries()
            .iter()
            .filter(|e| {
                if !e.name.starts_with(&prefix) || e.uncompressed_size == 0 {
                    return false;
                }
                if extensions.is_empty() {
                    return true;
                }
                let name_lower = e.name.to_lowercase();
                extensions
                    .iter()
                    .any(|ext| name_lower.ends_with(ext.as_str()))
            })
            .collect();

        let count = entries.len();
        let out = std::path::Path::new(&output_dir);

        for (i, entry) in entries.iter().enumerate() {
            if i % 50 == 0 || i + 1 == count {
                let short_name = entry
                    .name
                    .rsplit('\\')
                    .next()
                    .unwrap_or(&entry.name)
                    .to_string();
                let _ = app.emit(
                    "folder-extract-progress",
                    FolderExtractProgress {
                        current: i + 1,
                        total: count,
                        name: short_name,
                    },
                );
            }
            let rel = entry.name.replace('\\', "/");
            let dest = out.join(&rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let data = p4k.read(entry)?;
            std::fs::write(&dest, &data)?;
        }

        Ok::<_, AppError>(count)
    })
    .await
    .map_err(|e| AppError::Internal(format!("task join error: {e}")))?
}

/// Extract a list of P4k files to disk, preserving the full P4k path under
/// the chosen output directory. Used by "Extract all matches" — the frontend
/// supplies the (possibly filtered, possibly sorted) result paths it wants
/// extracted. Emits the same `folder-extract-progress` events as
/// `extract_p4k_folder`. Returns the number of files actually written
/// (entries that no longer exist or are empty are silently skipped).
#[tauri::command]
pub async fn extract_p4k_paths(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
    output_dir: String,
) -> Result<usize, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    tokio::task::spawn_blocking(move || {
        let out = std::path::Path::new(&output_dir);
        let total = paths.len();
        let mut written = 0usize;

        for (i, path) in paths.iter().enumerate() {
            let entry = match p4k.entry(path) {
                Some(e) => e,
                None => continue,
            };
            if entry.uncompressed_size == 0 {
                continue;
            }

            if i % 50 == 0 || i + 1 == total {
                let short_name = entry
                    .name
                    .rsplit('\\')
                    .next()
                    .unwrap_or(&entry.name)
                    .to_string();
                let _ = app.emit(
                    "folder-extract-progress",
                    FolderExtractProgress {
                        current: i + 1,
                        total,
                        name: short_name,
                    },
                );
            }

            let rel = entry.name.replace('\\', "/");
            let dest = out.join(&rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let data = p4k.read(entry)?;
            std::fs::write(&dest, &data)?;
            written += 1;
        }

        Ok::<_, AppError>(written)
    })
    .await
    .map_err(|e| AppError::Internal(format!("task join error: {e}")))?
}

/// Metadata returned alongside a DDS preview so the frontend can show mip controls.
#[derive(serde::Serialize)]
pub struct DdsPreviewResult {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mip_level: usize,
    pub mip_count: usize,
}

/// P4K-backed sibling reader for split DDS mip files.
struct P4kSiblingReader {
    p4k: std::sync::Arc<starbreaker_p4k::MappedP4k>,
    base_path: String,
}

impl starbreaker_dds::ReadSibling for P4kSiblingReader {
    fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
        let path = format!("{}{suffix}", self.base_path);
        self.p4k.read_file(&path).ok()
    }
}

/// Decode a DDS texture from the P4K (merging split mip siblings) and return
/// a specific mip level as PNG bytes along with metadata for mip selection.
#[tauri::command]
pub fn preview_dds(
    state: tauri::State<'_, AppState>,
    path: String,
    mip: Option<usize>,
) -> Result<DdsPreviewResult, AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    let data = p4k.read_file(&path)?;
    let sibling_reader = P4kSiblingReader {
        p4k: p4k.clone(),
        base_path: path.clone(),
    };
    let dds = starbreaker_dds::DdsFile::from_split(&data, &sibling_reader)?;

    if dds.mip_count() == 0 {
        return Err(AppError::Internal("DDS has no mip data".into()));
    }

    let mip_level = mip.unwrap_or(0).min(dds.mip_count() - 1);
    let (width, height) = dds.dimensions(mip_level);
    let rgba = dds.decode_rgba(mip_level)?;

    let mut png_buf = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_buf);
    image::ImageEncoder::write_image(
        encoder,
        &rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| AppError::Internal(e.to_string()))?;

    Ok(DdsPreviewResult {
        png: png_buf,
        width,
        height,
        mip_level,
        mip_count: dds.mip_count(),
    })
}

/// Save a DDS texture from the P4K as a PNG file to disk.
#[tauri::command]
pub fn export_dds_png(
    state: tauri::State<'_, AppState>,
    path: String,
    output_path: String,
    mip: Option<usize>,
) -> Result<(), AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    let data = p4k.read_file(&path)?;
    let sibling_reader = P4kSiblingReader {
        p4k: p4k.clone(),
        base_path: path.clone(),
    };
    let dds = starbreaker_dds::DdsFile::from_split(&data, &sibling_reader)?;

    if dds.mip_count() == 0 {
        return Err(AppError::Internal("DDS has no mip data".into()));
    }

    let mip_level = mip.unwrap_or(0).min(dds.mip_count() - 1);
    let (width, height) = dds.dimensions(mip_level);
    let rgba = dds.decode_rgba(mip_level)?;

    let out = std::path::Path::new(&output_path);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let file = std::fs::File::create(out)?;
    let encoder = image::codecs::png::PngEncoder::new(file);
    image::ImageEncoder::write_image(
        encoder,
        &rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| AppError::Internal(e.to_string()))?;

    Ok(())
}

/// Extract a single file from the P4K to disk.
#[tauri::command]
pub fn extract_p4k_file(
    state: tauri::State<'_, AppState>,
    path: String,
    output_path: String,
) -> Result<(), AppError> {
    let p4k = state
        .p4k
        .lock()
        .as_ref()
        .ok_or_else(|| AppError::Internal("P4K not loaded".into()))?
        .clone();

    let data = p4k.read_file(&path)?;
    let out = std::path::Path::new(&output_path);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out, &data)?;

    Ok(())
}

#[derive(serde::Serialize)]
pub struct AppVersion {
    pub version: String,
}

/// Get app version information including commit SHA as semver build metadata.
#[tauri::command]
pub fn get_app_version() -> AppVersion {
    AppVersion {
        version: build_version(),
    }
}
