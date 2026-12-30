//! `entity export-again`: make the package of an entity again, with the same options, over the old one (WOR-4575).
//!
//! The Blender add-on calls it for a ship of an old export. The export stamp of the package
//! (`Packages/<package>/.export_stamp.json`) holds the entity and each option, also the ones that `entity export` has
//! no flag for. A package that this very program made from this archive stays as it is. [`run`] prints one JSON
//! result, errors included, and the stage of the export as lines on stderr.

use std::path::Path;

use serde_json::json;
use starbreaker_3d::StampedExport;
use starbreaker_common::progress::Progress;
use starbreaker_datacore::database::Database;

use crate::common::{ExportOpts, load_dcb_bytes};
use crate::entity::write_decomposed;
use crate::error::{CliError, Result};

/// Far more than a stamp has (6 kB). The add-on has the same limit.
const STAMP_BYTES: u64 = 1 << 20;
/// Version of the JSON result.
const RESULT_VERSION: u32 = 1;

pub(crate) fn run(root: &Path, scene: &str, p4k: Option<&Path>) -> Result<()> {
    let outcome = export_again(root, scene, p4k);
    let (written, errors) = match &outcome {
        Ok(written) => (written.as_slice(), Vec::new()),
        Err(e) => (&[][..], vec![json!({ "code": "export_failed", "message": e.to_string() })]),
    };
    let result = json!({
        "schema": "starbreaker.entity_export_again",
        "version": RESULT_VERSION,
        "ok": outcome.is_ok(),
        "export_root": root.display().to_string(),
        "scene": scene,
        "files": { "written": written },
        "errors": errors,
    });
    println!("{}", serde_json::to_string_pretty(&result)?);
    if outcome.is_err() {
        std::process::exit(1); // the error is in the result
    }
    Ok(())
}

fn export_again(root: &Path, scene: &str, p4k: Option<&Path>) -> Result<Vec<String>> {
    let stamped = request(root, scene)?;
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k, None)?;
    let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for entity export-again".into()))?;
    if root.join(scene).with_file_name("scene.blend").is_file() && stamped.is_current(&p4k)? {
        return Ok(Vec::new());
    }
    let StampedExport { entity, options, .. } = stamped;
    let db = Database::from_bytes(&dcb_bytes)?;
    let record = db
        .struct_id("EntityClassDefinition")
        .and_then(|id| db.records_of_type(id).find(|r| db.resolve_string2(r.name_offset) == entity))
        .ok_or_else(|| CliError::NotFound(format!("the game data has no {entity}")))?;
    let index = starbreaker_3d::archive_entity_index(&db, &p4k);
    let show = |fraction: f32, stage: &str| {
        eprintln!("{:.0} % {stage}", fraction * 100.0);
        true
    };
    let progress = Progress::with_callback(&show);
    write_decomposed(&db, &p4k, record, &index, root, &ExportOpts::default(), options, Some(&progress))
}

/// The entity and the options of the package of `scene`.
fn request(root: &Path, scene: &str) -> Result<StampedExport> {
    use std::io::Read;

    let folder = scene.rsplit_once('/').map_or("", |(folder, _)| folder);
    let stamp = starbreaker_common::export_path::file(root, &format!("{folder}/.export_stamp.json"), false)?;
    let mut bytes = Vec::new();
    std::fs::File::open(&stamp)
        .and_then(|file| file.take(STAMP_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|source| CliError::IoPath { source, path: stamp.display().to_string() })?;
    if bytes.len() as u64 > STAMP_BYTES {
        return Err(CliError::InvalidInput(format!("{} is too big for an export stamp", stamp.display())));
    }
    let stamped = starbreaker_3d::export_request_of_stamp(&bytes)?;
    let made = starbreaker_3d::package_scene_path(&stamped.entity, &stamped.options);
    if made != scene {
        return Err(CliError::InvalidInput(format!("the export would write {made}, not {scene}: the package was renamed")));
    }
    Ok(stamped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(root: &Path, folder: &str) -> String {
        let options = starbreaker_3d::ExportOptions {
            kind: starbreaker_3d::ExportKind::Decomposed,
            format: starbreaker_3d::ExportFormat::Blend,
            lod_level: 0,
            texture_mip: 4,
            ..Default::default()
        };
        let folder = root.join("Packages").join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let stamp = json!({ "schema_version": 2, "archive_build_id": "b", "exporter": { "source_sha256": "s" }, "entity": "EntityClassDefinition.SYNT_Test_Ship", "options": options });
        std::fs::write(folder.join(".export_stamp.json"), stamp.to_string()).unwrap();
        format!("Packages/{}/scene.json", folder.file_name().unwrap().to_str().unwrap())
    }

    #[test]
    fn the_stamp_of_a_package_gives_its_request() {
        let root = tempfile::tempdir().unwrap();
        let scene = package(root.path(), "SYNT Test Ship_LOD0_TEX4");
        let StampedExport { entity, options, .. } = request(root.path(), &scene).unwrap();
        assert_eq!((entity.as_str(), options.lod_level, options.texture_mip), ("EntityClassDefinition.SYNT_Test_Ship", 0, 4));
    }

    #[test]
    fn a_renamed_package_or_one_with_no_stamp_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let scene = package(root.path(), "My ship");
        assert!(request(root.path(), &scene).unwrap_err().to_string().contains("renamed"));
        assert!(request(root.path(), "Packages/none/scene.json").is_err());
        assert!(request(root.path(), "../scene.json").is_err());
        assert!(request(root.path(), "scene.json").is_err());
    }

    #[test]
    fn a_stamp_that_is_too_big_or_a_link_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let scene = package(root.path(), "SYNT Test Ship_LOD0_TEX4");
        let stamp = root.path().join(&scene).with_file_name(".export_stamp.json");
        let text = std::fs::read_to_string(&stamp).unwrap();
        std::fs::write(&stamp, text.clone() + &" ".repeat(STAMP_BYTES as usize)).unwrap();
        assert!(request(root.path(), &scene).unwrap_err().to_string().contains("too big"));
        #[cfg(unix)]
        {
            let other = root.path().join("other.json");
            std::fs::write(&other, text).unwrap();
            std::fs::remove_file(&stamp).unwrap();
            std::os::unix::fs::symlink(&other, &stamp).unwrap();
            assert!(request(root.path(), &scene).unwrap_err().to_string().contains("regular file"));
        }
    }
}
