//! Environment probe records of the decomposed `scene.json` (WOR-1823).
//!
//! [`probe_records`] serialises the baked probes of one interior container and
//! exports their specular (`*_cm.dds`) and diffuse (`*_cm_diff.dds`) cubes to the
//! export root as ZIP16 half-float EXR: mip 0, the six faces stacked top to bottom in DDS face
//! order (+X, -X, +Y, -Y, +Z, -Z), each face in stored row order
//! ([`CUBE_LAYOUT`]). Cube bytes come from the probe's socpak when it holds them,
//! else from the P4k. Cubes are encoded in bounded parallel batches and
//! inserted in first-seen order.
use std::collections::{HashMap, HashSet};

use exr::prelude::Encoding;
use rayon::prelude::*;
use starbreaker_p4k::MappedP4k;

use super::{
    ExistingAssetPaths, OutputFiles, existing_asset, insert_binary_file, normalize_source_path,
    replace_extension, rgb_to_exr,
};
use crate::error::Error;
use crate::socpak::environment_probe::{EnvironmentProbe, diffuse_sibling};

/// `cube_layout` value of every exported probe cube.
pub(crate) const CUBE_LAYOUT: &str = "dds_faces_stacked_y";

/// Exported cube path (or `None` when it failed) per authored source path.
pub(crate) type CubeCache = HashMap<String, Option<String>>;

/// Bound the number of cubes holding decode and EXR encode buffers at once.
const CUBE_BATCH_SIZE: usize = 4;

struct CubeJob<'a> {
    source: String,
    exr_path: String,
    socpak_bytes: Option<&'a [u8]>,
}

/// Export one container's cubes and return its probe records in authored order.
pub(crate) fn probe_records(
    probes: &[EnvironmentProbe],
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    cache: &mut CubeCache,
) -> Result<Vec<serde_json::Value>, Error> {
    export_cubes(probes, files, p4k, existing_asset_paths, cache, |source| {
        log::warn!(
            "environment probe cube '{source}' not exported: missing, unreadable, or not a BC6H cube"
        );
    });
    probes.iter().map(|probe| probe_record(probe, cache)).collect()
}

fn probe_record(
    probe: &EnvironmentProbe,
    cache: &CubeCache,
) -> Result<serde_json::Value, Error> {
    let mut value = serde_json::to_value(probe)?;
    let source = probe.cubemap_source.as_deref();
    let specular = source.and_then(|src| cache[src].as_deref());
    let diffuse = source
        .and_then(diffuse_sibling)
        .and_then(|src| cache[&src].as_deref());
    value["specular_cube"] = serde_json::json!(specular);
    value["diffuse_cube"] = serde_json::json!(diffuse);
    value["cube_layout"] = serde_json::json!(CUBE_LAYOUT);
    Ok(value)
}

fn export_cubes<'a>(
    probes: &'a [EnvironmentProbe],
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    cache: &mut CubeCache,
    mut warn_missing: impl FnMut(&str),
) {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    let mut queue = |source: &str, socpak_bytes: Option<&'a [u8]>| {
        // Match the cache's authored source key and retain the first probe's
        // bytes, including None, which requests a read from the archive.
        if cache.contains_key(source) || !seen.insert(source.to_owned()) {
            return;
        }
        let exr_path = replace_extension(&normalize_source_path(p4k, source), ".exr");
        if let Some(path) = existing_asset(existing_asset_paths, &exr_path) {
            cache.insert(source.to_owned(), Some(path));
        } else {
            jobs.push(CubeJob { source: source.to_owned(), exr_path, socpak_bytes });
        }
    };
    for probe in probes {
        if let Some(source) = probe.cubemap_source.as_deref() {
            queue(source, probe.specular_cube_dds.as_deref());
            if let Some(diffuse) = diffuse_sibling(source) {
                queue(&diffuse, probe.diffuse_cube_dds.as_deref());
            }
        }
    }

    // Rayon collects the indexed slice in input order. Keep insertion serial:
    // distinct authored sources can normalize to the same output path.
    for batch in jobs.chunks_mut(CUBE_BATCH_SIZE) {
        let encoded: Vec<_> = batch
            .par_iter()
            .map(|job| cube_exr(p4k, &job.source, job.socpak_bytes))
            .collect();
        for (job, exr) in batch.iter_mut().zip(encoded) {
            let result = exr.map(|bytes| {
                insert_binary_file(files, std::mem::take(&mut job.exr_path), bytes)
            });
            if result.is_none() {
                warn_missing(&job.source);
            }
            cache.insert(std::mem::take(&mut job.source), result);
        }
    }
}

/// Mip 0 of a BC6H cube as an EXR, faces stacked per [`CUBE_LAYOUT`].
pub(crate) fn cube_exr(p4k: &MappedP4k, source: &str, socpak_bytes: Option<&[u8]>) -> Option<Vec<u8>> {
    let dds = match socpak_bytes {
        Some(bytes) => starbreaker_dds::DdsFile::from_bytes(bytes).ok()?,
        None => {
            let p4k_path = crate::pipeline::datacore_path_to_p4k(source);
            let bytes = p4k.read(p4k.entry_case_insensitive(&p4k_path)?).ok()?;
            let siblings = crate::pipeline::P4kSiblingReader { p4k, base_path: p4k_path };
            starbreaker_dds::DdsFile::from_split(&bytes, &siblings).ok()?
        }
    };
    let (face, rgb) = dds.decode_bc6h_cube_faces(0).ok()??;
    encode_cube(face, &rgb)
}

/// The six stacked faces of a cube as a half-float EXR.
pub(crate) fn encode_cube(face: u32, rgb: &[f32]) -> Option<Vec<u8>> {
    rgb_to_exr(face, face * 6, rgb, true, Encoding::SMALL_LOSSLESS)
}

#[cfg(test)]
#[path = "decomposed_env_probe_tests.rs"]
mod tests;

#[cfg(test)]
mod live_tests {
    /// Live check on one ship interior with baked probes (Drake Clipper): every
    /// probe that names a cube gets both cubes from its socpak, and the cubes
    /// decode as six stacked faces. `SB_PROBE_EXR_DIR` keeps the EXRs.
    #[test]
    #[ignore = "needs SC_DATA_P4K"]
    fn clipper_interior_probes_carry_both_cubes() {
        let Ok(path) = std::env::var("SC_DATA_P4K") else { return };
        let p4k = starbreaker_p4k::MappedP4k::open(&path).expect("open SC_DATA_P4K");
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let payload = crate::socpak::load_interior_from_socpak(
            &p4k,
            "Data/ObjectContainers/Ships/DRAK/Clipper/base_int_body_main.socpak",
            identity,
            identity,
            std::slice::from_ref(&identity),
        )
        .expect("load socpak");
        let baked: Vec<_> = payload.environment_probes.iter().filter(|p| p.cubemap_source.is_some()).collect();
        assert!(!baked.is_empty(), "no baked probes");
        for probe in baked {
            let source = probe.cubemap_source.as_deref().unwrap();
            for (kind, bytes, src) in [
                ("specular", probe.specular_cube_dds.as_deref(), source.to_owned()),
                ("diffuse", probe.diffuse_cube_dds.as_deref(), super::diffuse_sibling(source).unwrap()),
            ] {
                assert!(bytes.is_some(), "{} {kind} cube not read from the socpak", probe.name);
                let exr = super::cube_exr(&p4k, &src, bytes).unwrap_or_else(|| panic!("{} {kind}", probe.name));
                eprintln!("{} {kind} {:?} intensity {:?} box {:?} -> {} bytes", probe.name, probe.position, probe.intensity, probe.box_size_m, exr.len());
                if let Ok(dir) = std::env::var("SB_PROBE_EXR_DIR") {
                    let name = src.rsplit('/').next().unwrap().replace(".dds", ".exr");
                    std::fs::write(std::path::Path::new(&dir).join(name), exr).unwrap();
                }
            }
        }
    }
}
