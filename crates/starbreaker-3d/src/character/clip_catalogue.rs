//! The clip catalogue of the character builder (WOR-2076): every body clip
//! the engine lists for the player skeleton of one sex, for the add-on's
//! pose and animation menus. `character clips` writes it into the export root
//! ([`clip_catalogue_file`], contract `docs/decomposed-export-contract.md`,
//! "Character clips").
//!
//! - [`ClipCatalogue::load`]: the player actor's skeleton
//!   ([`super::body::actor_skeleton_path`]) and its `.chrparams` (the sibling
//!   file with the same stem, as the engine finds it). Its `<AnimationList>`
//!   is the list: [`clip_sources`] expands the `$TracksDatabase` patterns
//!   (`.dba` files) and the wildcard rules (loose `.caf` files) over the
//!   archive ([`crate::chrparams::wildcard_match`]); each `.dba` gives its
//!   clips from its metadata alone ([`crate::animation::parse_dba_clip_infos`]),
//!   each `.caf` its `IvoAnimInfo` header ([`crate::animation::caf_anim_info`]).
//! - [`dba_entries`] / [`caf_entry`] / [`merge_entries`]: the id, name,
//!   group, frame and flag rules, on decoded headers.
//! - [`ensure_clip_catalogue`]: the file of an export root, made when it is
//!   missing or of another game build or version.

use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use super::Gender;
use super::build::{BuildError, ExportRootLock, WriteReport, write_atomic};
use crate::animation::{AnimInfo, DbaClipInfo, caf_anim_info, parse_dba_clip_infos};
use crate::chrparams::{ChrParams, wildcard_match};

/// Version of the clip catalogue form.
pub const CLIP_CATALOGUE_VERSION: u32 = 1;

/// File name of the clip catalogue of `gender` in the export root.
pub fn clip_catalogue_file(gender: Gender) -> String {
    format!("character_clips_{}.json", gender.tag().to_lowercase())
}

/// One clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipEntry {
    /// The clip path, lower case: as the `.dba` metadata names it, or the
    /// loose `.caf`'s engine path (`animations/.../x.caf`).
    pub id: String,
    /// File stem of `id`.
    pub name: String,
    /// Stem of the source `.dba`, or the folder of a loose `.caf`.
    pub group: String,
    /// Engine path of the file holding the clip (`.dba` or `.caf`).
    pub source: String,
    pub fps: u16,
    /// Number of frames (the header's end frame + 1).
    pub frames: u32,
    /// The clip header's additive flag ([`AnimInfo::additive`]).
    pub additive: bool,
}

/// The clip catalogue of one sex and game build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipCatalogue {
    pub version: u32,
    /// `male` or `female`.
    pub gender: String,
    /// The game build of `Data.p4k` (as in the character build record).
    pub archive_build_id: String,
    /// Engine path of the player skeleton `.chr`.
    pub skeleton: String,
    /// Engine path of its `.chrparams`.
    pub chrparams: String,
    /// Sorted by group, then name.
    pub clips: Vec<ClipEntry>,
}

impl ClipCatalogue {
    /// The clip with id `id` (any case).
    pub fn clip(&self, id: &str) -> Option<&ClipEntry> {
        self.clips.iter().find(|c| c.id.eq_ignore_ascii_case(id))
    }

    /// The catalogue of `gender` from the game data (see the module docs).
    pub fn load(p4k: &MappedP4k, db: &Database, gender: Gender, archive_build_id: &str) -> Result<Self, BuildError> {
        let game_data = |m: String| BuildError::new("game_data", m);
        let skeleton = super::body::actor_skeleton_path(db, gender.tag())
            .ok_or_else(|| game_data(format!("no player skeleton for {}", gender.tag())))?;
        let chrparams = sibling_chrparams(&skeleton).ok_or_else(|| game_data(format!("{skeleton}: no file extension")))?;
        let bytes = read(p4k, &chrparams).map_err(|e| game_data(format!("the skeleton's .chrparams: {e}")))?;
        let params = ChrParams::from_bytes(&bytes).map_err(|e| game_data(format!("{chrparams}: {e}")))?;
        let sources = clip_sources(&params, p4k.entries().iter().map(|e| e.name.as_str()));

        let dbas = sources
            .dbas
            .par_iter()
            .map(|path| {
                let infos = read(p4k, path).and_then(|b| parse_dba_clip_infos(&b).map_err(|e| format!("{path}: {e}")));
                infos.map(|i| dba_entries(path, &i)).map_err(game_data)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let cafs = sources
            .cafs
            .par_iter()
            .map(|path| {
                let info = read(p4k, path).and_then(|b| caf_anim_info(&b).map_err(|e| format!("{path}: {e}")));
                info.map(|i| caf_entry(path, &i)).map_err(game_data)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            version: CLIP_CATALOGUE_VERSION,
            gender: gender.tag().to_lowercase(),
            archive_build_id: archive_build_id.into(),
            skeleton,
            chrparams,
            clips: merge_entries(dbas.into_iter().flatten(), cafs),
        })
    }
}

/// The `.chrparams` the engine reads for the skeleton `.chr` at `skeleton`:
/// the same path with the extension `.chrparams`.
pub fn sibling_chrparams(skeleton: &str) -> Option<String> {
    let file = skeleton.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let dot = file + skeleton[file..].rfind('.')?;
    (dot > file).then(|| format!("{}.chrparams", &skeleton[..dot]))
}

/// The bytes of the engine path `path` (`Animations/...`) in the archive.
pub(crate) fn read(p4k: &MappedP4k, path: &str) -> Result<Vec<u8>, String> {
    p4k.read_file(&archive_path(path)).map_err(|e| format!("{path}: {e}"))
}

/// The archive name of an engine path (`Data\...`).
pub(crate) fn archive_path(path: &str) -> String {
    format!(r"Data\{}", path.replace('/', r"\"))
}

/// An archive name (`Data\Animations\...`) as an engine path
/// (`Animations/...`), or `None` outside `Data`.
pub fn engine_path(archive_name: &str) -> Option<String> {
    let name = archive_name.replace('\\', "/");
    let (top, rest) = name.split_once('/')?;
    top.eq_ignore_ascii_case("data").then(|| rest.to_owned())
}

/// The files a `.chrparams` list names, as engine paths, each once and sorted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClipSources {
    /// The files that a `$TracksDatabase` pattern matches.
    pub dbas: Vec<String>,
    /// The `.caf` files that a wildcard rule matches.
    pub cafs: Vec<String>,
}

/// The `.dba` and loose `.caf` files of `params` among the archive names `names`.
pub fn clip_sources<'a>(params: &ChrParams, names: impl Iterator<Item = &'a str>) -> ClipSources {
    let names: Vec<&str> = names.collect();
    let (mut dbas, mut cafs): (Vec<String>, Vec<String>) = names
        .par_iter()
        .filter_map(|name| engine_path(name))
        .filter_map(|path| {
            if params.tracks_databases.iter().any(|p| wildcard_match(p, &path)) {
                Some((true, path))
            } else if path.to_ascii_lowercase().ends_with(".caf") && params.wildcard_rules.iter().any(|p| wildcard_match(p, &path)) {
                Some((false, path))
            } else {
                None
            }
        })
        .partition_map(|(dba, path)| if dba { rayon::iter::Either::Left(path) } else { rayon::iter::Either::Right(path) });
    for list in [&mut dbas, &mut cafs] {
        list.sort();
        list.dedup();
    }
    ClipSources { dbas, cafs }
}

/// The file stem of a path (`/` or `\`).
fn stem(path: &str) -> &str {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

fn entry(id: String, group: &str, source: &str, info: &AnimInfo) -> ClipEntry {
    ClipEntry {
        name: stem(&id).to_owned(),
        id,
        group: group.to_owned(),
        source: source.to_owned(),
        fps: info.fps,
        frames: info.frames(),
        additive: info.additive(),
    }
}

/// The clips of the `.dba` at the engine path `source`: one per named
/// metadata record (a record past the names table has no id and is left out).
pub fn dba_entries(source: &str, infos: &[DbaClipInfo]) -> Vec<ClipEntry> {
    let group = stem(source);
    infos
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| entry(c.name.replace('\\', "/").to_lowercase(), group, source, &c.info))
        .collect()
}

/// The clip of the loose `.caf` at the engine path `source`.
pub fn caf_entry(source: &str, info: &AnimInfo) -> ClipEntry {
    let folder = source.rsplit_once('/').map_or("", |(dir, _)| dir.rsplit('/').next().unwrap_or(dir));
    entry(source.to_lowercase(), folder, source, info)
}

/// One entry per id (the first `.dba` entry, else the loose `.caf`), sorted by
/// group, then name (then id).
pub fn merge_entries(dba: impl IntoIterator<Item = ClipEntry>, caf: impl IntoIterator<Item = ClipEntry>) -> Vec<ClipEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<ClipEntry> = dba.into_iter().chain(caf).filter(|e| seen.insert(e.id.clone())).collect();
    out.sort_by(|a, b| (&a.group, &a.name, &a.id).cmp(&(&b.group, &b.name, &b.id)));
    out
}

/// The clip catalogue of `gender` in the export root `root` for the game
/// build `archive_build_id`: the file there when it has this build and
/// version (kept), else one made from the game data and written atomically
/// under the export root lock (written).
pub fn ensure_clip_catalogue(
    p4k: &MappedP4k,
    db: &Database,
    root: &Path,
    gender: Gender,
    archive_build_id: &str,
) -> Result<(ClipCatalogue, WriteReport), BuildError> {
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let _lock = ExportRootLock::acquire(root).map_err(io)?;
    let file = clip_catalogue_file(gender);
    let path = root.join(&file);
    let existing = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<ClipCatalogue>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let mut report = WriteReport::default();
    if let Some(catalogue) = existing.filter(|c| c.version == CLIP_CATALOGUE_VERSION && c.archive_build_id == archive_build_id) {
        report.kept.push(file);
        return Ok((catalogue, report));
    }
    let catalogue = ClipCatalogue::load(p4k, db, gender, archive_build_id)?;
    write_atomic(root, &file, &serde_json::to_vec_pretty(&catalogue).expect("serialize clip catalogue")).map_err(io)?;
    report.written.push(file);
    Ok((catalogue, report))
}

#[cfg(test)]
#[path = "clip_catalogue_tests.rs"]
mod tests;
