//! `starbreaker character clips` (WOR-2076): the body clip catalogue of a
//! sex in an export root (`starbreaker_3d::character::clip_catalogue`) and
//! the clip asset of each `--clip` (`starbreaker_3d::character::clip_asset`).
//! [`run`] prints one JSON result object with `--json` ([`clips_result`], in
//! the envelope of the other `character` commands), errors included.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::json;
use starbreaker_3d::character::Gender;
use starbreaker_3d::character::build::{BuildError, WriteReport};
use starbreaker_3d::character::{clip_asset, clip_catalogue};

use crate::common::load_dcb_bytes;
use crate::error::{CliError, Result};

/// What `character clips` did.
#[derive(Debug)]
pub(crate) struct ClipsOutcome {
    /// Export-root-relative path of the catalogue.
    catalogue: String,
    /// Clip id to the export-root-relative path of its asset.
    clips: BTreeMap<String, String>,
    files: WriteReport,
}

/// The JSON result of `character clips` (contract:
/// `docs/decomposed-export-contract.md`, "Character clips").
pub(crate) fn clips_result(outcome: &std::result::Result<ClipsOutcome, BuildError>) -> serde_json::Value {
    let (catalogue, clips, files, errors) = match outcome {
        Ok(o) => (json!(o.catalogue), json!(o.clips), json!(o.files), json!([])),
        Err(e) => (json!(null), json!({}), json!(WriteReport::default()), json!([e])),
    };
    json!({
        "schema": "starbreaker.character_clips",
        "version": 1,
        "ok": outcome.is_ok(),
        "catalogue": catalogue,
        "clips": clips,
        "files": files,
        "errors": errors,
    })
}

/// The catalogue of `gender` in `root`, then the assets of `ids`.
fn clips(root: &Path, gender: &str, p4k_path: Option<&Path>, ids: &[String]) -> std::result::Result<ClipsOutcome, BuildError> {
    let gender: Gender = gender.parse().map_err(|e: String| BuildError::new("invalid_input", e))?;
    let game_data = |e: CliError| BuildError::new("game_data", e.to_string());
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path, None).map_err(game_data)?;
    let p4k = p4k.ok_or_else(|| BuildError::new("game_data", "Data.p4k is required"))?;
    let db = starbreaker_datacore::Database::from_bytes(&dcb_bytes).map_err(|e| BuildError::new("game_data", e.to_string()))?;
    let build_id = starbreaker_3d::character::build::archive_build_id(&p4k)?;
    let (catalogue, mut files) = clip_catalogue::ensure_clip_catalogue(&p4k, &db, root, gender, &build_id)?;
    let (clips, assets) = clip_asset::ensure_clip_assets(&p4k, &catalogue, root, ids)?;
    files.written.extend(assets.written);
    files.kept.extend(assets.kept);
    Ok(ClipsOutcome { catalogue: clip_catalogue::clip_catalogue_file(gender), clips, files })
}

/// `character clips`: with `json` the result object on stdout (exit 1 on an
/// error), else a summary on stderr.
pub(crate) fn run(root: &Path, gender: &str, p4k: Option<&Path>, ids: &[String], json: bool) -> Result<()> {
    let started = std::time::Instant::now();
    let outcome = clips(root, gender, p4k, ids);
    if json {
        println!("{}", serde_json::to_string_pretty(&clips_result(&outcome)).expect("serialize clips result"));
    }
    match outcome {
        Ok(o) => {
            if !json {
                eprintln!(
                    "{}: {} files written, {} kept ({:.1} s)",
                    o.catalogue,
                    o.files.written.len(),
                    o.files.kept.len(),
                    started.elapsed().as_secs_f64()
                );
                for (id, path) in &o.clips {
                    eprintln!("{id}: {path}");
                }
            }
            Ok(())
        }
        Err(_) if json => std::process::exit(1),
        Err(error) => Err(CliError::InvalidInput(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_in_the_result_form() {
        let err = clips(Path::new("r"), "other", Some(Path::new("no-such.p4k")), &[]).unwrap_err();
        assert_eq!(err.code, "invalid_input", "the gender is checked before the game data");
        let value = clips_result(&Err(err));
        assert_eq!(value["schema"], "starbreaker.character_clips");
        assert_eq!(value["ok"], false);
        assert_eq!(value["errors"][0]["code"], "invalid_input");
        assert!(value["catalogue"].is_null());
        assert_eq!(value["files"], json!({"written": [], "kept": []}));
        assert_eq!(value["clips"], json!({}));
        let err = clips(Path::new("r"), "female", Some(Path::new("no-such.p4k")), &[]).unwrap_err();
        assert_eq!(err.code, "game_data");
    }
}
