//! Finds every star system's sky in the P4k and bakes it into the shared `Data/` tree.
//!
//! A system sky is a "Skybox OC" container whose ALE places brushes (the nebula) and
//! that the system container in its own directory places (`system_placement`).
//! A star container places no brush, so it is not a sky (its type can also be empty).
//! A local backdrop (a ring or belt `_bg`) is a "Skybox OC" with brushes in a
//! sub-directory of the system: no archive beside it places it, so it is not a sky.
//! [`export_system_skyboxes`] writes each world EXR and the index `Data/skyboxes.json`
//! and reports each sky to a progress callback before it bakes;
//! each index entry also holds the system's `star` light (`star::system_star`).
//! [`system_sky`] finds the sky of the system that holds a container.

use std::path::Path;

use rayon::prelude::*;
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::{MappedP4k, P4kArchive};

use super::star::system_star;
use super::{export_world, inner_name, read_archive_file, skybox_descriptor, system_placements, world_error};
use crate::decomposed::{OutputFiles, normalize_source_path};
use crate::socpak::normalize_socpak_path;
use crate::{Error, IncludedObjects};

/// Index of the exported system skies, relative to the export root.
pub const SKYBOX_INDEX: &str = "Data/skyboxes.json";

/// Socpak paths of every system sky, sorted by system name (then path).
pub fn system_skyboxes(p4k: &MappedP4k) -> Result<Vec<String>, Error> {
    let candidates: Vec<&str> = p4k.entries().iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| name.to_ascii_lowercase().ends_with(".socpak"))
        .collect();
    let found: Vec<String> = candidates.par_iter()
        .map(|path| is_system_sky(p4k, path).map(|sky| sky.then(|| (*path).to_owned())))
        .collect::<Result<Vec<_>, Error>>()?
        .into_iter()
        .flatten()
        .collect();
    let mut keyed = found.into_iter()
        .map(|path| Ok(((system_name(&path)?.to_ascii_lowercase(), path.to_ascii_lowercase()), path)))
        .collect::<Result<Vec<_>, Error>>()?;
    keyed.sort();
    Ok(keyed.into_iter().map(|(_, path)| path).collect())
}

/// Bakes every system sky under `output_root` and writes the index.
/// Returns the index JSON. `progress(done, count, system)` is called before
/// each sky is baked (`done` skies of `count` are baked).
///
/// Each index entry carries either the baked `world` or the `error` that
/// refused the bake, and the system `star`. It fails when no sky bakes at
/// all, or when a system's star cannot be read.
pub fn export_system_skyboxes(
    p4k: &MappedP4k,
    db: &Database,
    output_root: &Path,
    progress: &mut dyn FnMut(usize, usize, &str),
) -> Result<serde_json::Value, Error> {
    let mut files = OutputFiles::with_stream_root(Some(output_root.to_path_buf()));
    let mut skies = Vec::new();
    let mut baked = 0;
    let paths = system_skyboxes(p4k)?;
    for (done, path) in paths.iter().enumerate() {
        let system = system_name(path)?;
        progress(done, paths.len(), &system);
        let star = system_star(p4k, db, path)?;
        let entry = match export_world(p4k, path, &mut files) {
            Ok(world) => {
                baked += 1;
                serde_json::json!({ "system": system, "world": world, "star": star })
            }
            Err(error) => serde_json::json!({ "system": system, "container": normalize_source_path(p4k, path), "error": error.to_string(), "star": star }),
        };
        skies.push(entry);
    }
    if baked == 0 {
        return Err(world_error(format!("no system sky in the P4k could be baked: {skies:?}")));
    }
    let index = serde_json::json!({ "skyboxes": skies });
    starbreaker_common::export_path::write(output_root, SKYBOX_INDEX, &serde_json::to_vec_pretty(&index)?)
        .map_err(|error| world_error(format!("{}: {error}", output_root.join(SKYBOX_INDEX).display())))?;
    Ok(index)
}

/// The system sky in the directory of `container`, which is a container of the same system.
pub(crate) fn system_sky(p4k: &MappedP4k, container: &str) -> Result<String, Error> {
    let directory = system_directory(container)?;
    let mut skies = Vec::new();
    for path in socpaks_in(p4k, directory) {
        if is_system_sky(p4k, path)? {
            skies.push(path.to_owned());
        }
    }
    let [sky] = skies.as_slice() else {
        return Err(world_error(format!("{directory} needs one system sky; found {skies:?}")));
    };
    Ok(sky.clone())
}

/// The directory of the P4k that holds `path`.
pub(super) fn system_directory(path: &str) -> Result<&str, Error> {
    path.rsplit_once(['/', '\\']).map(|(directory, _)| directory)
        .ok_or_else(|| world_error(format!("{path} is not inside a system directory")))
}

/// Every `.socpak` directly in `directory`.
pub(super) fn socpaks_in<'a>(p4k: &'a MappedP4k, directory: &str) -> impl Iterator<Item = &'a str> {
    p4k.entries().iter().map(|entry| entry.name.as_str()).filter(move |path| {
        path.rsplit_once('\\').is_some_and(|(parent, name)| {
            parent.eq_ignore_ascii_case(directory) && name.to_ascii_lowercase().ends_with(".socpak")
        })
    })
}

/// The system is the directory that holds the sky and the system container
/// that places it (see `system_placement`).
pub fn system_name(path: &str) -> Result<String, Error> {
    let mut parts = path.rsplit(['/', '\\']);
    parts.next();
    parts.next().map(str::to_owned)
        .ok_or_else(|| world_error(format!("{path} is not inside a system directory")))
}

fn is_system_sky(p4k: &MappedP4k, path: &str) -> Result<bool, Error> {
    let data = read_archive_file(p4k, &normalize_socpak_path(path))?;
    let archive = P4kArchive::from_bytes(&data).map_err(Error::P4k)?;
    Ok(skybox_descriptor(&archive, path)?
        && places_brushes(&archive, path)?
        && !system_placements(p4k, path)?.is_empty())
}

fn places_brushes(archive: &P4kArchive<'_>, path: &str) -> Result<bool, Error> {
    let name = inner_name(path, "ale");
    let Some(entry) = archive.entry_case_insensitive(&name) else {
        return Ok(false);
    };
    let bytes = archive.read(entry).map_err(Error::P4k)?;
    let ChunkFile::CrCh(chunks) = ChunkFile::from_bytes(&bytes)? else {
        return Err(world_error(format!("expected a CrCh ALE in {path}")));
    };
    for chunk in chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::INCLUDED_OBJECTS) {
        if chunk.version != 1 || chunk.big_endian {
            return Err(world_error(format!("expected version-1 IncludedObjects in {path}")));
        }
        if IncludedObjects::from_bytes(chunks.chunk_data(chunk))?.objects.is_empty() {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::system_name;

    #[test]
    fn system_is_the_directory_of_the_sky() {
        assert_eq!(system_name(r"Data\ObjectContainers\PU\system\pyro\pyroskybox.socpak").unwrap(), "pyro");
        assert!(system_name("pyroskybox.socpak").is_err());
    }
}
