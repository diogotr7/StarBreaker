//! Deterministic decomposed-export provenance: archive, exporter, entity, options and UI bytes.
//! [`request_of`] reads the entity and the options back, to make the same export again.
use crate::{error::Error, pipeline::{ExportFormat, ExportKind, ExportOptions}};
use serde::Serializer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use starbreaker_p4k::MappedP4k;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::Path,
};

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) const SOURCE_SHA256: &str = env!("STARBREAKER_SOURCE_SHA256");

pub(crate) fn serialize_socpak_filter<S: Serializer>(
    filter: &Option<HashSet<String>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    filter
        .as_ref()
        .map(|set| set.iter().collect::<BTreeSet<_>>())
        .serialize(serializer)
}

fn manifest_build_id(path: &Path) -> Result<Option<String>, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Other(format!("reading archive build manifest: {e}"))),
    };
    let value: Value = serde_json::from_slice(&bytes)?;
    value["Data"]["BuildId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| Some(s.to_owned()))
        .ok_or_else(|| Error::Other("build_manifest.id missing Data.BuildId".into()))
}

pub(crate) fn archive_build_id(p4k: &MappedP4k) -> Result<String, Error> {
    if let Some(id) = manifest_build_id(&p4k.path().with_file_name("build_manifest.id"))? {
        return Ok(id);
    }
    Ok(archive_directory_build_id(p4k))
}

/// Identify a P4K from its directory entries, independently of the install manifest.
pub fn archive_directory_build_id(p4k: &MappedP4k) -> String {
    let mut entries: Vec<_> = p4k.entries().iter().collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut hash = Sha256::new();
    for e in entries {
        hash.update((e.name.len() as u64).to_le_bytes());
        hash.update(e.name.as_bytes());
        hash.update(e.crc32.to_le_bytes());
        hash.update(e.uncompressed_size.to_le_bytes());
        hash.update(e.compressed_size.to_le_bytes());
        hash.update(e.compression_method.to_le_bytes());
        hash.update(e.offset.to_le_bytes());
        hash.update([u8::from(e.is_encrypted)]);
    }
    format!("directory-sha256:{}", hex(&hash.finalize()))
}

pub(crate) fn stamp<'a>(
    build_id: &str,
    entity: &str,
    options: &ExportOptions,
    files: impl Iterator<Item = (&'a str, &'a [u8])>,
) -> Result<Value, Error> {
    let generated_files: BTreeMap<_, _> = files
        .map(|(name, bytes)| (name.to_owned(), hex(&Sha256::digest(bytes))))
        .collect();
    let mut stamp_options = options.clone();
    if let (Some(_), Some(root)) = (&options.stream_output_root, &options.decomposed_output_root) {
        stamp_options.stream_output_root = Some(root.clone());
    }
    Ok(json!({
        "schema_version": 2,
        "archive_build_id": build_id,
        "exporter": { "name": "starbreaker-3d", "version": env!("CARGO_PKG_VERSION"), "source_sha256": SOURCE_SHA256 },
        "entity": entity,
        "options": serde_json::to_value(stamp_options)?,
        "generated_files": generated_files,
    }))
}

/// What an export stamp says of its export, to make it again (WOR-4575).
#[derive(Debug)]
pub struct StampedExport {
    /// The record name of the entity.
    pub entity: String,
    pub options: ExportOptions,
    archive_build_id: String,
    source_sha256: String,
}

impl StampedExport {
    /// True when this very program made the package from this archive: it would write the same again.
    pub fn is_current(&self, p4k: &MappedP4k) -> Result<bool, Error> {
        Ok(self.source_sha256 == SOURCE_SHA256 && self.archive_build_id == archive_build_id(p4k)?)
    }
}

/// Read a stamp. An error when it does not describe a whole native Blender package of an entity.
pub fn request_of(stamp: &[u8]) -> Result<StampedExport, Error> {
    #[derive(serde::Deserialize)]
    struct Exporter {
        source_sha256: String,
    }
    #[derive(serde::Deserialize)]
    struct Stamp {
        schema_version: u32,
        archive_build_id: String,
        exporter: Exporter,
        entity: String,
        options: ExportOptions,
    }
    let refuse = |why: &str| Err(Error::Other(format!("the export stamp cannot be used: {why}")));
    let Stamp { schema_version, archive_build_id, exporter, entity, mut options } =
        serde_json::from_slice(stamp).map_err(|e| Error::Other(format!("the export stamp cannot be read: {e}")))?;
    if schema_version != 2 {
        return refuse(&format!("it has version {schema_version}, not 2"));
    }
    if options.kind != ExportKind::Decomposed || options.format != ExportFormat::Blend {
        return refuse("it is not of a Blender package");
    }
    if options.ui_only_files {
        // It replaced the stamp of the full export, and does not say all that export had (a world).
        return refuse("the last export wrote only the screens of the ship");
    }
    // Not a choice any more: a package with no graphs strips the records that the other packages need (WOR-2508).
    options.shader_graphs = true;
    options.stream_output_root = None;
    options.threads = 0; // a choice for the computer that made the stamp
    Ok(StampedExport { entity, options, archive_build_id, source_sha256: exporter.source_sha256 })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stamp_is_stable_and_tracks_inputs_including_unordered_filters() {
        let mut options = ExportOptions::default();
        options.socpak_path_filter = Some(["synthetic/b", "synthetic/a"].map(str::to_owned).into());
        let make = |build, entity, opts: &ExportOptions| {
            stamp(
                build,
                entity,
                opts,
                [("Data/UI/Generated/synthetic.png", &[1, 2][..])].into_iter(),
            )
            .unwrap()
        };
        let first = make("build-a", "entity-a", &options);
        options.socpak_path_filter = Some(["synthetic/a", "synthetic/b"].map(str::to_owned).into());
        assert_eq!(first, make("build-a", "entity-a", &options));
        assert_ne!(first, make("build-b", "entity-a", &options));
        assert_ne!(first, make("build-a", "entity-b", &options));
        options.include_animations = !options.include_animations;
        assert_ne!(first, make("build-a", "entity-a", &options));
        let mut published = ExportOptions {
            stream_output_root: Some("published".into()),
            ..options
        };
        let live = make("build-a", "entity-a", &published);
        published.decomposed_output_root = published.stream_output_root.take();
        assert!(make("build-a", "entity-a", &published)["options"]["stream_output_root"].is_null());
        published.stream_output_root = Some("private-staging".into());
        assert_eq!(live, make("build-a", "entity-a", &published));
        assert!(first.get("written_at_epoch_s").is_none());
        assert_eq!(first["exporter"]["source_sha256"], SOURCE_SHA256);
    }

    fn stamp_bytes(options: &ExportOptions) -> Vec<u8> {
        serde_json::to_vec(&stamp("build", "EntityClassDefinition.synthetic", options, std::iter::empty()).unwrap()).unwrap()
    }

    fn package_options() -> ExportOptions {
        ExportOptions {
            kind: ExportKind::Decomposed,
            format: ExportFormat::Blend,
            shader_graphs: true,
            ..ExportOptions::default()
        }
    }

    #[test]
    fn request_of_a_stamp_gives_each_option_back() {
        let options = ExportOptions {
            // Not one of them is the default, and `entity export` has no flag for most.
            include_animations: true,
            apply_default_animation_pose: false,
            include_attachments: false,
            include_interior: false,
            include_lights: false,
            include_nodraw: true,
            include_shields: true,
            include_physics: true,
            lod_level: 0,
            texture_mip: 4,
            texture_container: crate::pipeline::TextureContainer::Dds,
            material_mode: crate::pipeline::MaterialMode::All,
            decomposed_package_subdir: Some("ship".into()),
            geometry_tag: Some("tag".into()),
            world_socpak: Some("synthetic/world.socpak".into()),
            socpak_path_filter: Some(["synthetic/a".to_owned()].into()),
            default_animation_tags: vec!["synthetic".into()],
            ..package_options()
        };
        let read = request_of(&stamp_bytes(&options)).unwrap();
        assert_eq!(read.entity, "EntityClassDefinition.synthetic");
        assert_eq!((read.archive_build_id.as_str(), read.source_sha256.as_str()), ("build", SOURCE_SHA256));
        assert_eq!(serde_json::to_value(&read.options).unwrap(), serde_json::to_value(&options).unwrap());
    }

    #[test]
    fn request_of_a_stamp_drops_the_old_folder_and_threads_and_always_translates_shaders() {
        let options = ExportOptions {
            shader_graphs: false,
            stream_output_root: Some("/old/place".into()),
            threads: 60_000,
            ..package_options()
        };
        let read = request_of(&stamp_bytes(&options)).unwrap().options;
        assert!(read.shader_graphs && read.stream_output_root.is_none() && read.threads == 0);
    }

    #[test]
    fn request_of_a_stamp_refuses_what_is_no_whole_blender_package() {
        for (options, why) in [
            (ExportOptions { ui_only_files: true, ..package_options() }, "only the screens"),
            (ExportOptions { format: ExportFormat::Glb, ..package_options() }, "not of a Blender package"),
        ] {
            let error = request_of(&stamp_bytes(&options)).unwrap_err().to_string();
            assert!(error.contains(why), "{error}");
        }
        let mut other: Value = serde_json::from_slice(&stamp_bytes(&package_options())).unwrap();
        other["options"]["synthetic_new_option"] = json!(1);
        assert!(request_of(other.to_string().as_bytes()).is_err(), "an option that this program does not know");
        other["schema_version"] = json!(1);
        assert!(request_of(other.to_string().as_bytes()).is_err());
    }
}
