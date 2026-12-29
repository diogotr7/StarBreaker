//! "Export to Blender" of the Character Builder (WOR-1674): the editor's
//! character as a Blender package, made by the same code as
//! `starbreaker character build` (`starbreaker_3d::character::build::build_character`)
//! with the raw file bytes ([`crate::character_file::with_face`]: the loaded
//! file, byte for byte, when the face is not edited). An edited face is
//! written as `Data/Characters/<package>/source.chf` and the build record
//! names that file ([`export_source`], WOR-1717), so the add-on's
//! `character build --chf <source.file>` (outfit swaps) rebuilds it.
//!
//! - [`character_export_blender`]: one export job. It reports on the export
//!   view's events (`export-progress`, `export-done`), so the frontend shows
//!   it with the same progress overlay. `build_character` has no progress
//!   hook: the job reports its start and its end.
//! - [`character_catalogue`]: the outfit menus (the export root's armour
//!   catalogue, `starbreaker_3d::character::catalogue`).
//! - [`character_choices_estimate`]: the count and size of a face choice set
//!   (`character choices`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use starbreaker_3d::character::build::{self, BuildError, CharacterRequest};
use starbreaker_3d::character::package::character_dir;
use starbreaker_3d::character::catalogue::{self, Category};
use starbreaker_3d::character::choices::{ChoiceSet, ChoiceSetKind};
use starbreaker_3d::character::choices_estimate::{self, ChoiceEstimate};
use starbreaker_common::export_path;
use tauri::{AppHandle, Emitter, State};

use crate::character_commands::DnaInput;
use crate::character_file::{base_chf, database_bytes, with_face};
use crate::commands::{ExportDone, ExportProgress};
use crate::error::AppError;
use crate::state::AppState;

/// One "Export to Blender".
#[derive(Debug, Clone, Deserialize)]
pub struct CharacterExportRequest {
    /// The export root (shared with the other packages).
    pub output_dir: String,
    /// The package name (`character build --package`).
    pub package: String,
    pub dna: DnaInput,
    pub texture_mip: u32,
    /// Catalogue classes to wear (`--wear`); empty: naked (the file's own items).
    pub wear: Vec<String>,
    pub choices: ChoiceSetKind,
    /// Option ids of `choices: selected` (`--style`).
    pub styles: Vec<String>,
}

/// The result of a finished export.
#[derive(Debug, Clone, Serialize)]
pub struct CharacterExportResult {
    pub ok: bool,
    /// The package's `scene.json`, relative to the export root.
    pub scene: String,
    /// The package was made by this call (false: it existed with the same options).
    pub created: bool,
    pub written: usize,
    pub kept: usize,
    /// `<class>: <cause>` of each piece that is not worn.
    pub not_worn: Vec<String>,
    pub error: Option<String>,
}

/// The choice set of a request, as the CLI makes it from `--choices` and `--style`.
pub fn choice_set(kind: ChoiceSetKind, styles: &[String]) -> ChoiceSet {
    ChoiceSet::of(kind, styles)
}

/// The character file an export sends to `build_character`: the editor's
/// face on `base` ([`with_face`]), and the source the build record names.
pub struct ExportSource {
    pub kind: &'static str,
    pub file: String,
    pub bytes: Vec<u8>,
    /// An edited face: `file` is this `.chf` (its path in the export root), which [`run_export`] writes with
    /// `bytes`, so `character build --chf <file>` (an outfit swap from
    /// Blender) builds the same character (WOR-1717).
    pub save_to: Option<String>,
}

/// File name of an edited face's `.chf` in the character folder.
const EDITED_CHF: &str = "source.chf";

/// The [`ExportSource`] of the editor's `dna` on `base`, for package
/// `package` in the export root `output_dir`.
pub fn export_source(
    base: crate::character_file::BaseChf,
    dna: &DnaInput,
    output_dir: &Path,
    package: &str,
) -> Result<ExportSource, AppError> {
    let bytes = with_face(&base.bytes, dna)?;
    if bytes == base.bytes {
        return Ok(ExportSource { kind: base.kind, file: base.file, bytes, save_to: None });
    }
    // An edited face is a character of its own, neither the game's file nor
    // the user's: it goes in the package's character folder (whose packages
    // must all be this character, `build::build_package`).
    let relative = format!("Data/{}/{EDITED_CHF}", character_dir(package));
    let path = output_dir.join(&relative);
    let path = std::path::absolute(&path).map_err(|e| AppError::Internal(format!("{}: {e}", path.display())))?;
    Ok(ExportSource { kind: "chf", file: path.display().to_string(), bytes, save_to: Some(relative) })
}

/// Write the `.chf` of an edited face ([`ExportSource::save_to`]) in the export root `output_dir`.
pub fn save_source(output_dir: &Path, source: &ExportSource) -> std::io::Result<()> {
    let Some(relative) = &source.save_to else { return Ok(()) };
    let path = export_path::file(output_dir, relative, false)?;
    if std::fs::read(path).is_ok_and(|on_disk| on_disk == source.bytes) {
        return Ok(());
    }
    export_path::write(output_dir, relative, &source.bytes)
}

/// One export: `build_character` (the code of `starbreaker character build`)
/// with the request's options. With no `wear` this is
/// `character build --chf <file> --package <name> --texture-mip <n>`. An
/// edited face's `.chf` is written after the package is made: a refused
/// build (another character of that name) leaves the folder as it is.
pub fn run_export(
    p4k: &starbreaker_p4k::MappedP4k,
    db: &starbreaker_datacore::Database,
    request: &CharacterExportRequest,
    source: &ExportSource,
) -> Result<build::BuildOutcome, BuildError> {
    let outcome = build_with(p4k, db, request, source)?;
    save_source(Path::new(&request.output_dir), source).map_err(|e| BuildError::new("io", format!("{}: {e}", source.file)))?;
    Ok(outcome)
}

fn build_with(
    p4k: &starbreaker_p4k::MappedP4k,
    db: &starbreaker_datacore::Database,
    request: &CharacterExportRequest,
    source: &ExportSource,
) -> Result<build::BuildOutcome, BuildError> {
    let character = CharacterRequest {
        package: &request.package,
        source_kind: source.kind,
        source_file: &source.file,
        chf_bytes: &source.bytes,
        texture_mip: request.texture_mip,
        wear: &request.wear,
        outfit: !request.wear.is_empty(),
        attach: &[],
        choices: choice_set(request.choices, &request.styles),
        fast_only: false,
    };
    build::build_character(p4k, db, &PathBuf::from(&request.output_dir), &character)
}

fn progress(package: &str, fraction: f32, stage: &str, error: Option<String>) -> ExportProgress {
    ExportProgress {
        current: usize::from(fraction >= 1.0),
        total: 1,
        fraction,
        entity_name: package.to_owned(),
        entity_id: String::new(),
        stage: stage.to_owned(),
        error,
    }
}

/// Start "Export to Blender"; the result comes as `character-export-result`
/// (and `export-done` for the shared progress overlay).
#[tauri::command]
pub async fn character_export_blender(
    app: AppHandle,
    state: State<'_, AppState>,
    request: CharacterExportRequest,
) -> Result<(), AppError> {
    build::check_package_name(&request.package).map_err(|e| AppError::Internal(e.message))?;
    if request.output_dir.trim().is_empty() {
        return Err(AppError::Internal("choose an export folder first".into()));
    }
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    let source =
        export_source(base_chf(&state, &request.dna)?, &request.dna, Path::new(&request.output_dir), &request.package)?;
    let _ = app.emit("export-progress", progress(&request.package, 0.05, "Building the character package", None));
    tokio::task::spawn_blocking(move || {
        let outcome = starbreaker_datacore::Database::from_bytes(&dcb)
            .map_err(|e| BuildError::new("game_data", e.to_string()))
            .and_then(|db| run_export(&p4k, &db, &request, &source));
        let result = match &outcome {
            Ok(o) => CharacterExportResult {
                ok: true,
                scene: o.scene.clone(),
                created: o.created,
                written: o.files.written.len(),
                kept: o.files.kept.len(),
                not_worn: o.not_worn.iter().map(|n| format!("{}: {}", n.class, n.cause)).collect(),
                error: None,
            },
            Err(e) => CharacterExportResult {
                ok: false,
                scene: String::new(),
                created: false,
                written: 0,
                kept: 0,
                not_worn: Vec::new(),
                error: Some(e.to_string()),
            },
        };
        let stage = if result.ok { "Done" } else { "Failed" };
        let _ = app.emit("export-progress", progress(&request.package, 1.0, stage, result.error.clone()));
        let _ = app.emit("character-export-result", result.clone());
        let _ = app.emit(
            "export-done",
            ExportDone {
                success: usize::from(result.ok),
                errors: usize::from(!result.ok),
                succeeded_ids: if result.ok { vec![result.scene.clone()] } else { Vec::new() },
            },
        );
    });
    Ok(())
}

/// One set of armour pieces for the outfit menu.
#[derive(Debug, Clone, Serialize)]
pub struct OutfitSet {
    /// The set key (`catalogue::set_key`).
    pub key: String,
    /// The pieces (classes) of the set that `gender` has a mesh for.
    pub pieces: Vec<String>,
    /// Their display names, in the same order.
    pub names: Vec<String>,
}

/// The armour sets of the export root's catalogue that `gender` (`Male`,
/// `Female`) can wear, sorted by key. The catalogue is written into the export
/// root if it is not there (as `character build` does).
#[tauri::command]
pub async fn character_catalogue(
    state: State<'_, AppState>,
    output_dir: String,
    gender: String,
) -> Result<Vec<OutfitSet>, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    tokio::task::spawn_blocking(move || -> Result<Vec<OutfitSet>, AppError> {
        let db = starbreaker_datacore::Database::from_bytes(&dcb)?;
        let err = |e: BuildError| AppError::Internal(e.to_string());
        let build_id = build::archive_build_id(&p4k).map_err(err)?;
        let (catalogue, _) = catalogue::ensure_catalogue(&p4k, &db, &PathBuf::from(output_dir), &build_id).map_err(err)?;
        Ok(outfit_sets(&catalogue.pieces, &gender))
    })
    .await
    .map_err(|e| AppError::Internal(format!("catalogue task: {e}")))?
}

/// The armour sets of `pieces` for `gender`.
pub fn outfit_sets(pieces: &[catalogue::CatalogueEntry], gender: &str) -> Vec<OutfitSet> {
    let mut sets: std::collections::BTreeMap<&str, OutfitSet> = Default::default();
    for piece in pieces {
        let Some(key) = piece.set.as_deref() else { continue };
        if piece.category != Category::Armour || !piece.sexes.iter().any(|s| s.eq_ignore_ascii_case(gender)) {
            continue;
        }
        let set = sets.entry(key).or_insert_with(|| OutfitSet { key: key.to_owned(), pieces: Vec::new(), names: Vec::new() });
        set.pieces.push(piece.class.clone());
        set.names.push(piece.display_name.clone());
    }
    sets.into_values().collect()
}

/// The count and estimated size of a face choice set for the editor's character.
#[tauri::command]
pub async fn character_choices_estimate(
    state: State<'_, AppState>,
    dna: DnaInput,
    choices: ChoiceSetKind,
    styles: Vec<String>,
) -> Result<ChoiceEstimate, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    let bytes = with_face(&base_chf(&state, &dna)?.bytes, &dna)?;
    tokio::task::spawn_blocking(move || -> Result<ChoiceEstimate, AppError> {
        let db = starbreaker_datacore::Database::from_bytes(&dcb)?;
        let chf = starbreaker_chf::ChfFile::from_chf(&bytes)
            .map_err(|e| AppError::Internal(format!("character file: {e}")))?
            .parse()
            .map_err(|e| AppError::Internal(format!("character file: {e}")))?;
        Ok(choices_estimate::estimate_chf(&p4k, &db, &chf, &choice_set(choices, &styles)))
    })
    .await
    .map_err(|e| AppError::Internal(format!("estimate task: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(class: &str, set: Option<&str>, category: Category, sexes: &[&str]) -> catalogue::CatalogueEntry {
        catalogue::CatalogueEntry {
            class: class.into(),
            record: String::new(),
            display_name: format!("{class} name"),
            item_type: String::new(),
            category,
            sub_type: String::new(),
            sexes: sexes.iter().map(|s| (*s).into()).collect(),
            mesh_assets: Default::default(),
            rigid: false,
            set: set.map(Into::into),
        }
    }

    #[test]
    fn outfit_sets_keep_the_armour_of_the_sex() {
        // Synthetic classes and set keys.
        let pieces = [
            piece("set_a_core", Some("set a"), Category::Armour, &["Male", "Female"]),
            piece("set_a_legs", Some("set a"), Category::Armour, &["Male"]),
            piece("set_b_core", Some("set b"), Category::Armour, &["Female"]),
            piece("lone_core", None, Category::Armour, &["Male"]),
            piece("shirt", Some("set a"), Category::Clothes, &["Male"]),
        ];
        let male = outfit_sets(&pieces, "Male");
        assert_eq!(male.len(), 1);
        assert_eq!(male[0].key, "set a");
        assert_eq!(male[0].pieces, ["set_a_core", "set_a_legs"]);
        assert_eq!(male[0].names, ["set_a_core name", "set_a_legs name"]);
        let female: Vec<String> = outfit_sets(&pieces, "Female").into_iter().map(|s| s.key).collect();
        assert_eq!(female, ["set a", "set b"]);
    }

    #[test]
    fn a_choice_set_is_the_clis() {
        let set = choice_set(ChoiceSetKind::Selected, &[" Hair_33 ".into(), "hair_33".into(), "".into(), "makeup_a".into()]);
        assert_eq!(set.styles, ["hair_33", "makeup_a"]);
        assert_eq!(set.set, ChoiceSetKind::Selected);
    }

    /// An edited face (WOR-1717): the build record names a `.chf` on disk with
    /// the exported bytes, so `character build --chf <source.file>` (an outfit
    /// swap from Blender) is the same character. Uses the game's default
    /// female file (skips with no `Data.p4k`).
    #[test]
    fn an_edited_face_names_a_file_with_the_exported_bytes() {
        use starbreaker_3d::character::build::BuildSource;
        let Ok(found) = starbreaker_common::discover::find_p4k() else {
            eprintln!("skip: no Data.p4k");
            return;
        };
        let p4k = starbreaker_p4k::MappedP4k::open(&found.path).unwrap();
        let gender = starbreaker_3d::character::Gender::Female;
        let (p4k_file, base) = starbreaker_3d::character::default_wearer_chf_file(&p4k, gender).unwrap();
        let data = starbreaker_chf::ChfFile::from_chf(&base).unwrap().parse().unwrap();
        let mut dna = DnaInput::from_chf_dna(&data.dna);
        dna.face_parts[4][0].value = dna.face_parts[4][0].value.wrapping_add(1000);
        let root = std::env::temp_dir().join(format!("sb-wor1717-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // A user's file on disk, edited in the app: the record must not name it.
        let user_file = root.join("user.chf");
        std::fs::write(&user_file, &base).unwrap();
        let bases = [
            crate::character_file::BaseChf { kind: "default", file: p4k_file, bytes: base.clone() },
            crate::character_file::BaseChf { kind: "chf", file: user_file.display().to_string(), bytes: base.clone() },
        ];
        for base_chf in bases {
            let source = export_source(base_chf, &dna, &root, "Edited").unwrap();
            save_source(&root, &source).unwrap();
            assert_eq!(source.kind, "chf", "an edited face is a character file of its own");
            assert_ne!(source.file, user_file.display().to_string(), "not the unedited file");
            let on_disk = std::fs::read(&source.file).expect("source.file is a file");
            // What `character build --chf <source.file>` records, against the app's record.
            let cli = BuildSource::new("chf", &source.file, &on_disk);
            assert_eq!(cli, BuildSource::new(source.kind, &source.file, &source.bytes), "no package_conflict");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// "Export to Blender" of a saved character against `starbreaker character
/// build` of the same file (WOR-1674): the same package, file for file.
///
/// Heavy (two character exports), so it runs only when
/// `SB_APP_EXPORT_COMPARE` names a scratch folder and `STARBREAKER_CLI`
/// names the `starbreaker` program; it uses the first saved character beside
/// `Data.p4k` (`<install>/user/client/*/customcharacters/*.chf`).
#[cfg(test)]
pub(crate) mod compare_with_cli {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;

    pub(crate) fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    out.insert(rel, std::fs::read(&path).unwrap());
                }
            }
        }
        out
    }

    #[test]
    fn the_app_export_is_the_cli_package() {
        let (Ok(work), Ok(cli)) = (std::env::var("SB_APP_EXPORT_COMPARE"), std::env::var("STARBREAKER_CLI")) else {
            eprintln!("skip: set SB_APP_EXPORT_COMPARE and STARBREAKER_CLI");
            return;
        };
        let found = starbreaker_common::discover::find_p4k().expect("Data.p4k");
        let p4k = starbreaker_p4k::MappedP4k::open(&found.path).unwrap();
        let install = found.path.parent().unwrap();
        let chf = crate::character_file::custom_character_folders(install)
            .iter()
            .flat_map(|d| std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("chf")))
            .expect("a saved character");
        let bytes = std::fs::read(&chf).unwrap();
        let data = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        let dna = DnaInput::from_chf_dna(&data.dna);
        let base = crate::character_file::BaseChf { kind: "chf", file: chf.display().to_string(), bytes: bytes.clone() };
        let source = export_source(base, &dna, Path::new(&work), "Compare").unwrap();
        assert_eq!(source.bytes, bytes, "an unedited face sends the file's own bytes");
        let (app_root, cli_root) = (Path::new(&work).join("app"), Path::new(&work).join("cli"));
        let request = CharacterExportRequest {
            output_dir: app_root.display().to_string(),
            package: "Compare".into(),
            dna,
            texture_mip: 2,
            wear: Vec::new(),
            choices: ChoiceSetKind::File,
            styles: Vec::new(),
        };
        let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
        let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
        let outcome = run_export(&p4k, &db, &request, &source).expect("app export");
        assert!(outcome.created);
        let status = std::process::Command::new(&cli)
            .args(["character", "build"])
            .arg(&cli_root)
            .args(["--package", "Compare", "--texture-mip", "2", "--chf"])
            .arg(&chf)
            .arg("--p4k")
            .arg(&found.path)
            .status()
            .unwrap();
        assert!(status.success(), "character build");
        let (app, cli) = (files(&app_root), files(&cli_root));
        let names = |m: &BTreeMap<String, Vec<u8>>| m.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&app), names(&cli), "the same files");
        let differ: Vec<&String> = app.iter().filter(|(k, v)| cli[*k] != **v).map(|(k, _)| k).collect();
        eprintln!("{} files compared, {} differ: {differ:?}", app.len(), differ.len());
        assert!(differ.is_empty(), "the same bytes: {differ:?}");
    }

    /// An app export of an edited default face, then the request the add-on's
    /// outfit swap sends (`character build --chf <source.file> --outfit`, as
    /// `cli/src/character.rs` makes it): the same package, no conflict
    /// (WOR-1717). Heavy (two exports): runs only when `SB_APP_EXPORT_COMPARE`
    /// names a scratch folder.
    #[test]
    fn an_edited_face_export_takes_an_outfit_swap() {
        let Ok(work) = std::env::var("SB_APP_EXPORT_COMPARE") else {
            eprintln!("skip: set SB_APP_EXPORT_COMPARE");
            return;
        };
        let found = starbreaker_common::discover::find_p4k().expect("Data.p4k");
        let p4k = starbreaker_p4k::MappedP4k::open(&found.path).unwrap();
        let gender = starbreaker_3d::character::Gender::Female;
        let (file, bytes) = starbreaker_3d::character::default_wearer_chf_file(&p4k, gender).unwrap();
        let data = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        let mut dna = DnaInput::from_chf_dna(&data.dna);
        dna.face_parts[4][0].value = dna.face_parts[4][0].value.wrapping_add(1000);
        let root = Path::new(&work).join("edited");
        let base = crate::character_file::BaseChf { kind: "default", file, bytes };
        let source = export_source(base, &dna, &root, "Edited").unwrap();
        let request = CharacterExportRequest {
            output_dir: root.display().to_string(),
            package: "Edited".into(),
            dna,
            texture_mip: 2,
            wear: Vec::new(),
            choices: ChoiceSetKind::File,
            styles: Vec::new(),
        };
        let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
        let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
        let made = run_export(&p4k, &db, &request, &source).expect("app export");
        assert!(made.created);
        // The swap: the record's source, read from disk as the CLI does.
        let chf_bytes = std::fs::read(&made.record.source.file).expect("the record names a file");
        let swap = CharacterRequest {
            package: "Edited",
            source_kind: "chf",
            source_file: &made.record.source.file,
            chf_bytes: &chf_bytes,
            texture_mip: 2,
            wear: &[],
            outfit: true,
            attach: &[],
            choices: choice_set(ChoiceSetKind::File, &[]),
            fast_only: false,
        };
        let swapped = build::build_character(&p4k, &db, &root, &swap).expect("the swap builds the same package");
        assert!(!swapped.created && swapped.outfit.is_some());
    }
}
