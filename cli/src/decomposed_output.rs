//! Stages streamed and buffered CLI export bytes, then publishes them with rollback.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use starbreaker_3d::DecomposedExport;
use starbreaker_common::export_path;
use starbreaker_p4k::MappedP4k;

use crate::common::ExportOpts;
use crate::entity::{
    apply_source_mtime, existing_asset_matches_source_mtime, should_skip_existing_decomposed_asset,
};
use crate::error::{CliError, Result};

pub(crate) fn with_decomposed_export(
    output_dir: &Path,
    scene_path: &str,
    opts: &ExportOpts,
    p4k: &MappedP4k,
    assemble: impl FnOnce(&Path, &Path) -> Result<DecomposedExport>,
) -> Result<()> {
    export_path::validate(scene_path)?;
    fs::create_dir_all(output_dir)?;
    let root = output_dir.canonicalize()?;
    let lock_path = export_path::file(&root, ".starbreaker-export.lock", false)?;
    // Keep a stable lock inode so simultaneous CLI runs serialize reuse, writes and rollback.
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path)?;
    lock.lock()?;

    let stage_builder = staging_directory();
    let stage = stage_builder.tempdir_in(&root)?;
    let payload = stage.path().join("payload");
    fs::create_dir(&payload)?;
    let export = assemble(&root, &payload)?;
    let files = prepare_files(&root, &payload, &export, scene_path, opts, p4k)?;

    let mut directories = HashMap::new();
    let publication = prepare_publication(files, &stage_builder, &mut directories)?;
    if let Err(failure) = publish(&publication) {
        return Err(match failure.rollback {
            Ok(()) => failure.error,
            Err(rollback) => {
                let recovery: Vec<_> = directories.into_values().map(tempfile::TempDir::keep).collect();
                CliError::InvalidInput(format!(
                    "{}. Rollback failed: {rollback}. Recovery directories: {recovery:?}",
                    failure.error,
                ))
            }
        });
    }
    Ok(())
}

fn staging_directory() -> tempfile::Builder<'static> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".starbreaker-export-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder
}

fn prepare_publication(
    files: Vec<(PathBuf, PathBuf)>,
    builder: &tempfile::Builder<'_>,
    directories: &mut HashMap<PathBuf, tempfile::TempDir>,
) -> io::Result<Vec<Publication>> {
    files
        .into_iter()
        .map(|(source, target)| {
            let parent = target.parent().expect("validated target has a parent");
            let name = target.file_name().expect("validated target has a file name");
            let directory = match directories.entry(parent.to_path_buf()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let directory = builder.tempdir_in(parent)?;
                    fs::create_dir(directory.path().join("incoming"))?;
                    entry.insert(directory)
                }
            };
            let incoming = directory.path().join("incoming").join(name);
            let backup = directory.path().join("previous").join(name);
            // Stage the incoming file and rollback copy on the destination's
            // filesystem before replacing any live files.
            match fs::rename(&source, &incoming) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    copy_with_mtime(&source, &incoming)?;
                    fs::remove_file(&source)?;
                }
                Err(error) => return Err(error),
            }
            Publication::prepare(incoming, target, backup)
        })
        .collect()
}

fn prepare_files(
    root: &Path,
    payload: &Path,
    export: &DecomposedExport,
    scene_path: &str,
    opts: &ExportOpts,
    p4k: &MappedP4k,
) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut paths = HashSet::new();
    let mut jobs = Vec::new();
    let mut scene = None;
    for file in &export.files {
        let relative = &file.relative_path;
        let in_export_tree = relative.split_once('/').is_some_and(|(top, _)| {
            top.eq_ignore_ascii_case("Data") || top.eq_ignore_ascii_case("Packages")
        });
        if !in_export_tree || !paths.insert(relative.to_lowercase())
        {
            return Err(CliError::InvalidInput(format!("unexpected or duplicate export path {relative:?}")));
        }
        let target = export_path::file(root, relative, true)?;
        let streamed = export.streamed_paths.contains(relative);
        if !streamed
            && should_skip_existing_decomposed_asset(file, opts.skip_existing_assets)
            && target.is_file()
            && existing_asset_matches_source_mtime(&target, p4k, relative)?
        {
            continue;
        }

        let source = export_path::file(payload, relative, true)?;
        let job = (file, source, target, streamed);
        if relative == scene_path {
            scene = Some(job);
        } else {
            jobs.push(job);
        }
    }
    let scene = scene.ok_or_else(|| {
        CliError::NotFound(format!("decomposed export did not produce {scene_path}"))
    })?;
    let stage = |(file, source, target, streamed): (&starbreaker_3d::ExportedFile, PathBuf, PathBuf, bool)| {
        if streamed {
            if !export_path::file_exists(&source)? {
                return Err(CliError::NotFound(format!("missing streamed output {}", source.display())));
            }
        } else {
            OpenOptions::new().write(true).create_new(true).open(&source)?.write_all(&file.bytes)?;
        }
        apply_source_mtime(&source, p4k, &file.relative_path)?;
        Ok((source, target))
    };
    let mut prepared = jobs.into_par_iter().map(&stage).collect::<Result<Vec<_>>>()?;
    prepared.push(stage(scene)?);
    Ok(prepared)
}

struct Publication {
    source: PathBuf,
    target: PathBuf,
    backup: Option<PathBuf>,
}

impl Publication {
    fn prepare(source: PathBuf, target: PathBuf, backup: PathBuf) -> io::Result<Self> {
        let backup = if export_path::file_exists(&target)? {
            fs::create_dir_all(backup.parent().expect("backup path has a parent"))?;
            // Copy the recovery file on volumes that cannot hard-link it.
            if fs::hard_link(&target, &backup).is_err() {
                copy_with_mtime(&target, &backup)?;
            }
            Some(backup)
        } else {
            None
        };
        Ok(Self { source, target, backup })
    }

    fn restore(&self) -> io::Result<()> {
        match &self.backup {
            Some(backup) => fs::rename(backup, &self.target),
            None => fs::remove_file(&self.target),
        }
    }
}

fn copy_with_mtime(source: &Path, target: &Path) -> io::Result<()> {
    let modified = filetime::FileTime::from_last_modification_time(&fs::metadata(source)?);
    fs::copy(source, target)?;
    filetime::set_file_mtime(target, modified)
}

struct PublishFailure {
    error: CliError,
    rollback: io::Result<()>,
}

fn publish(files: &[Publication]) -> std::result::Result<(), PublishFailure> {
    for (index, file) in files.iter().enumerate() {
        if let Err(source) = fs::rename(&file.source, &file.target) {
            let mut rollback = Ok(());
            for committed in files[..index].iter().rev() {
                if let Err(error) = committed.restore() {
                    rollback = Err(io::Error::new(
                        error.kind(),
                        format!("{}: {error}", committed.target.display()),
                    ));
                }
            }
            return Err(PublishFailure {
                error: CliError::IoPath { path: file.target.display().to_string(), source },
                rollback,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exported(relative_path: &str, kind: starbreaker_3d::ExportedFileKind) -> starbreaker_3d::ExportedFile {
        starbreaker_3d::ExportedFile { relative_path: relative_path.into(), bytes: Vec::new(), kind }
    }

    #[test]
    fn failed_reexport_preserves_package_and_shared_assets() {
        use clap::Parser;
        use starbreaker_3d::ExportedFileKind as Kind;
        use std::fs;

        #[derive(Parser)]
        struct Options {
            #[command(flatten)]
            export: ExportOpts,
        }

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("output");
        let archive = temp.path().join("source.p4k");
        // An empty ZIP end-of-central-directory record is sufficient for mtime lookup.
        let mut eocd = [0; 22];
        eocd[..4].copy_from_slice(b"PK\x05\x06");
        fs::write(&archive, eocd).unwrap();
        let p4k = MappedP4k::open(archive).unwrap();
        let opts = Options::parse_from(["test"]).export;

        let stream = "Data/texture.png";
        let buffered = "Data/object.blend";
        let scene = "Packages/Ship/scene.json";
        let blocked = "Data/blocked.blend";
        let old_scene = br#"{"texture":"Data/texture.png","mesh":"Data/object.blend"}"#;
        let sibling = root.join("Packages/Sibling/scene.json");
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(&sibling, old_scene).unwrap();
        fs::create_dir_all(root.join("Packages/Ship")).unwrap();
        fs::create_dir_all(root.join(blocked)).unwrap();
        fs::write(root.join(stream), b"old texture").unwrap();
        fs::write(root.join(buffered), b"old mesh").unwrap();
        fs::write(root.join(scene), old_scene).unwrap();

        let stage_texture = |stage: &std::path::Path| {
            fs::create_dir_all(stage.join("Data")).unwrap();
            fs::write(stage.join(stream), b"new texture").unwrap();
        };
        let assert_old_package = || {
            let manifest = fs::read(root.join(scene)).unwrap();
            assert_eq!(manifest, old_scene);
            let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
            for (field, bytes) in [("texture", b"old texture".as_slice()), ("mesh", b"old mesh")] {
                assert_eq!(fs::read(root.join(manifest[field].as_str().unwrap())).unwrap(), bytes);
            }
        };
        let fail_assembly = with_decomposed_export(&root, scene, &opts, &p4k, |_, stage| {
            stage_texture(stage);
            Err(CliError::InvalidInput("assembly failed".into()))
        });
        assert!(fail_assembly.is_err());
        assert_old_package();

        let reexport = |_: &std::path::Path, stage: &std::path::Path| {
            stage_texture(stage);
            let mut mesh = exported(buffered, Kind::MeshAsset);
            mesh.bytes = b"new mesh".to_vec();
            let mut manifest = exported(scene, Kind::PackageManifest);
            manifest.bytes = old_scene.to_vec();
            Ok(starbreaker_3d::DecomposedExport {
                files: vec![exported(stream, Kind::TextureAsset), mesh,
                            exported(blocked, Kind::MeshAsset), manifest],
                streamed_paths: [stream.into()].into(),
            })
        };
        assert!(with_decomposed_export(&root, scene, &opts, &p4k, reexport).is_err());
        assert_old_package();

        fs::remove_dir(root.join(blocked)).unwrap();
        #[cfg(unix)]
        {
            let outside = temp.path().join("outside.blend");
            fs::write(&outside, b"outside file").unwrap();
            std::os::unix::fs::symlink(&outside, root.join(blocked)).unwrap();
            assert!(with_decomposed_export(&root, scene, &opts, &p4k, reexport).is_err());
            assert_eq!(fs::read(outside).unwrap(), b"outside file");
            assert_old_package();
            fs::remove_file(root.join(blocked)).unwrap();
        }
        with_decomposed_export(&root, scene, &opts, &p4k, reexport).unwrap();
        assert_eq!(fs::read(root.join(stream)).unwrap(), b"new texture");
        assert_eq!(fs::read(root.join(buffered)).unwrap(), b"new mesh");
        assert_eq!(fs::read(root.join(scene)).unwrap(), old_scene);
        assert_eq!(fs::read(sibling).unwrap(), old_scene);
    }

    #[test]
    fn publishes_on_the_destination_filesystem() {
        let root = tempfile::tempdir().unwrap();
        // CI can also exercise the actual cross-filesystem copy path.
        let target_dir = match std::env::var_os("STARBREAKER_TEST_EXPORT_VOLUME") {
            Some(directory) => tempfile::tempdir_in(directory).unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let source = root.path().join("incoming");
        let target = target_dir.path().join("texture");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let source_mtime = filetime::FileTime::from_unix_time(1_700_000_000, 0);
        filetime::set_file_mtime(&source, source_mtime).unwrap();

        let scene = root.path().join("scene.json");
        let staged_scene = root.path().join("incoming-scene");
        fs::write(&scene, b"old scene").unwrap();
        fs::write(&staged_scene, b"new scene").unwrap();
        let prepare = || {
            let mut directories = HashMap::new();
            let files = prepare_publication(
                vec![(source.clone(), target.clone()), (staged_scene.clone(), scene.clone())],
                &staging_directory(),
                &mut directories,
            )
            .unwrap();
            (directories, files)
        };

        let (_directories, files) = prepare();
        fs::remove_file(&files[1].source).unwrap();
        let Err(failure) = publish(&files) else {
            panic!("publication should fail when the staged scene is unavailable");
        };
        failure.rollback.unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&scene).unwrap(), b"old scene");

        fs::write(&source, b"new").unwrap();
        filetime::set_file_mtime(&source, source_mtime).unwrap();
        fs::write(&staged_scene, b"new scene").unwrap();
        let (_directories, files) = prepare();
        assert!(publish(&files).is_ok());
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(&scene).unwrap(), b"new scene");
        assert_eq!(filetime::FileTime::from_last_modification_time(&fs::metadata(&target).unwrap()), source_mtime);
    }

    #[test]
    fn rolls_back_published_replacements_and_new_files() {
        let root = tempfile::tempdir().unwrap();
        let replaced = root.path().join("shared");
        let added = root.path().join("added");
        let manifest = root.path().join("scene.json");
        let replacement = root.path().join("new-shared");
        let new_asset = root.path().join("new-added");
        fs::write(&replaced, b"old asset").unwrap();
        fs::write(&manifest, b"old manifest").unwrap();
        fs::write(&replacement, b"changed asset").unwrap();
        fs::write(&new_asset, b"new asset").unwrap();

        let files = [
            Publication::prepare(replacement, replaced.clone(), root.path().join("old-shared")).unwrap(),
            Publication::prepare(new_asset, added.clone(), root.path().join("old-added")).unwrap(),
            Publication::prepare(root.path().join("missing-stage-file"), manifest.clone(), root.path().join("old-scene")).unwrap(),
        ];
        let Err(failure) = publish(&files) else {
            panic!("publication should fail when a staged file is unavailable");
        };
        failure.rollback.unwrap();
        assert_eq!(fs::read(replaced).unwrap(), b"old asset");
        assert!(!added.exists());
        assert_eq!(fs::read(manifest).unwrap(), b"old manifest");
    }
}
