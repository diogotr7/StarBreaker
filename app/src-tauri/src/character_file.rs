//! The loaded character file of the Character Builder (WOR-1674): the app
//! keeps the whole `.chf`, not only its face.
//!
//! - [`chf_default_folder`]: the game's saved-character folder, found beside
//!   the open `Data.p4k` ([`custom_character_folders`]).
//! - [`chf_load`]: read a `.chf`, keep its bytes and head items in
//!   [`crate::state::AppState::loaded_chf`], and return its face and its
//!   summary (`starbreaker_3d::character::file_summary`). [`chf_unload`]
//!   drops it (the editor goes back to the game's default file).
//! - [`base_chf`] / [`with_face`]: the file that "Export .chf", the preview
//!   and "Export to Blender" start from (the loaded file when its sex is the
//!   editor's, else the game's default file), with only the face changed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use starbreaker_3d::character::{self, file_summary::FileSummary, items::HeadItemMesh};
use tauri::State;

use crate::character_commands::DnaInput;
use crate::error::AppError;
use crate::state::AppState;

/// A `.chf` the user loaded.
pub struct LoadedChf {
    /// As chosen in the open dialog.
    pub path: String,
    pub bytes: Vec<u8>,
    pub dna: starbreaker_chf::Dna,
    /// Its head items (hair, brows, beard, lashes), for the preview.
    pub items: Vec<HeadItemMesh>,
}

/// What the frontend gets for a loaded file.
#[derive(Serialize)]
pub struct LoadedChfDto {
    pub path: String,
    pub dna: DnaInput,
    pub summary: FileSummary,
}

/// The saved-character folders of a game install (the folder of its
/// `Data.p4k`): `user/client/<n>/customcharacters`, sorted.
pub fn custom_character_folders(install: &Path) -> Vec<PathBuf> {
    let Ok(clients) = std::fs::read_dir(install.join("user").join("client")) else { return Vec::new() };
    let mut out: Vec<PathBuf> =
        clients.flatten().map(|c| c.path().join("customcharacters")).filter(|p| p.is_dir()).collect();
    out.sort();
    out
}

fn p4k_of(state: &State<'_, AppState>) -> Result<Arc<starbreaker_p4k::MappedP4k>, AppError> {
    state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))
}

pub(crate) fn database_bytes(state: &State<'_, AppState>) -> Result<Vec<u8>, AppError> {
    state.dcb_bytes.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("DataCore not loaded".into()))
}

/// The first saved-character folder of the open game install, if any.
#[tauri::command]
pub fn chf_default_folder(state: State<'_, AppState>) -> Result<Option<String>, AppError> {
    let p4k = p4k_of(&state)?;
    let install = p4k.path().parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(custom_character_folders(&install).into_iter().next().map(|p| p.display().to_string()))
}

fn parse(bytes: &[u8], what: &str) -> Result<(starbreaker_chf::ChfFile, starbreaker_chf::ChfData), AppError> {
    let file = starbreaker_chf::ChfFile::from_chf(bytes).map_err(|e| AppError::Internal(format!("{what}: {e}")))?;
    let data = file.parse().map_err(|e| AppError::Internal(format!("{what}: {e}")))?;
    Ok((file, data))
}

/// Read the `.chf` at `path` and keep it as the loaded character.
#[tauri::command]
pub async fn chf_load(state: State<'_, AppState>, path: String) -> Result<LoadedChfDto, AppError> {
    let p4k = p4k_of(&state)?;
    let dcb = database_bytes(&state)?;
    let localization = state.localization.lock().clone();
    let (loaded, dto) = tokio::task::spawn_blocking(move || -> Result<(LoadedChf, LoadedChfDto), AppError> {
        let bytes = std::fs::read(&path)?;
        let (_, data) = parse(&bytes, &path)?;
        let db = starbreaker_datacore::Database::from_bytes(&dcb)?;
        let summary = character::file_summary::summarize(&db, &data, &localization);
        let gender = character::gender_tag(data.dna.gender_hash);
        let items = character::items::load_head_items(&p4k, &character::items::resolve_head_items(&db, &data.itemport, gender));
        let dto = LoadedChfDto { path: path.clone(), dna: DnaInput::from_chf_dna(&data.dna), summary };
        Ok((LoadedChf { path, bytes, dna: data.dna, items }, dto))
    })
    .await
    .map_err(|e| AppError::Internal(format!("load task: {e}")))??;
    *state.loaded_chf.lock() = Some(Arc::new(loaded));
    Ok(dto)
}

/// Forget the loaded character.
#[tauri::command]
pub fn chf_unload(state: State<'_, AppState>) {
    *state.loaded_chf.lock() = None;
}

/// The loaded character, when its sex is `dna`'s.
pub(crate) fn loaded_for(state: &State<'_, AppState>, dna: &DnaInput) -> Option<Arc<LoadedChf>> {
    state.loaded_chf.lock().as_ref().filter(|l| l.dna.gender_hash == dna.gender.gender_hash()).cloned()
}

/// Where a character to export or save comes from.
pub struct BaseChf {
    /// `chf` (a file on disk) or `default` (the game's default file), as the
    /// build record names it (`starbreaker_3d::character::build::BuildSource`).
    pub kind: &'static str,
    /// The path on disk, or inside `Data.p4k`.
    pub file: String,
    pub bytes: Vec<u8>,
}

/// The file the editor's `dna` applies to: the loaded file of its sex, else
/// the game's default file of its sex.
pub(crate) fn base_chf(state: &State<'_, AppState>, dna: &DnaInput) -> Result<BaseChf, AppError> {
    if let Some(loaded) = loaded_for(state, dna) {
        return Ok(BaseChf { kind: "chf", file: loaded.path.clone(), bytes: loaded.bytes.clone() });
    }
    let gender = character::Gender::from_hash(dna.gender.gender_hash());
    let (file, bytes) = character::default_wearer_chf_file(&*p4k_of(state)?, gender)?;
    Ok(BaseChf { kind: "default", file, bytes })
}

/// The face of a DNA as comparable values: the part count and each part's
/// four (value, head id) blends.
fn face_key(dna: &starbreaker_chf::Dna) -> (u16, Vec<(starbreaker_chf::FacePart, [(u16, u16); 4])>) {
    (dna.part_count, dna.face_parts.iter().map(|(p, b)| (*p, b.map(|x| (x.value, x.head_id)))).collect())
}

/// `base` (a `.chf`) with the face of `dna` and nothing else changed: the
/// items, materials and colours stay. `base` itself, byte for byte, when
/// the face is the same (so an export of an unedited file is an export of
/// the file).
pub fn with_face(base: &[u8], dna: &DnaInput) -> Result<Vec<u8>, AppError> {
    let (file, mut data) = parse(base, "character file")?;
    let edited = dna.to_chf_dna();
    if face_key(&data.dna) == face_key(&edited) {
        return Ok(base.to_vec());
    }
    data.dna.face_parts = edited.face_parts;
    data.dna.max_head_id = edited.max_head_id;
    data.dna.part_count = edited.part_count;
    let out = starbreaker_chf::ChfFile { data: data.write(), unknown: file.unknown, is_modded: true };
    out.to_chf().map_err(|e| AppError::Internal(format!("write chf: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_character_folders_are_found_under_each_client() {
        let root = std::env::temp_dir().join(format!("sb-wor1674-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for client in ["0", "1"] {
            std::fs::create_dir_all(root.join("user").join("client").join(client).join("customcharacters")).unwrap();
        }
        std::fs::create_dir_all(root.join("user").join("client").join("2")).unwrap();
        let found = custom_character_folders(&root);
        assert_eq!(
            found,
            ["0", "1"].map(|c| root.join("user").join("client").join(c).join("customcharacters")).to_vec()
        );
        assert!(custom_character_folders(&root.join("none")).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A face edit changes the face only; no edit keeps the bytes. Uses the
    /// game's default female file (skips with no `Data.p4k`).
    #[test]
    fn a_face_edit_keeps_items_and_materials() {
        let Ok(found) = starbreaker_common::discover::find_p4k() else {
            eprintln!("skip: no Data.p4k");
            return;
        };
        let p4k = starbreaker_p4k::MappedP4k::open(found.path).unwrap();
        let (_, base) = character::default_wearer_chf_file(&p4k, character::Gender::Female).unwrap();
        let (_, before) = parse(&base, "base").unwrap();
        let mut dna = DnaInput::from_chf_dna(&before.dna);
        assert_eq!(with_face(&base, &dna).unwrap(), base, "no edit: the same bytes");
        dna.face_parts[4][0].value = dna.face_parts[4][0].value.wrapping_add(1000);
        let (_, after) = parse(&with_face(&base, &dna).unwrap(), "edited").unwrap();
        assert_ne!(face_key(&after.dna), face_key(&before.dna), "the face changed");
        assert_eq!(DnaInput::from_chf_dna(&after.dna).face_parts[4][0].value, dna.face_parts[4][0].value);
        assert_eq!(serde_json::to_value(&after.itemport).unwrap(), serde_json::to_value(&before.itemport).unwrap(), "items kept");
        assert_eq!(serde_json::to_value(&after.materials).unwrap(), serde_json::to_value(&before.materials).unwrap(), "materials kept");
        assert_eq!(after.body_type_id, before.body_type_id);
        assert_eq!(after.dna.gender_hash, before.dna.gender_hash);
    }
}
