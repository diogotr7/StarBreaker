//! The Planets section: the star systems as a tree, and the export of stars, planets and moons.
//!
//! Both come from the code of `starbreaker planet` (`starbreaker_3d::planet`), so the app shows the same tree and
//! writes the same packages.
//!
//! - [`planet_list`]: the tree. A body that cannot be exported has the reason in `blocked`.
//! - [`planet_export`]: one export job. It reports each body on `planet-export-progress` with the payload of
//!   `export-progress`, so the frontend shows it with the shared progress overlay. `export_planet` has no progress
//!   hook: a body reports its start and the start of the write.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use starbreaker_3d::planet::{Body, StarSystem, export_planet, export_star, find_planet, find_star, planet_tree};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use tauri::{AppHandle, Emitter, State};

use crate::character_file::database_bytes;
use crate::commands::{ExportProgress, decomposed_package_directory_name, prepare_decomposed_output_root, write_decomposed_file};
use crate::error::AppError;
use crate::state::AppState;

/// One star system of the list.
#[derive(Debug, Serialize)]
pub struct SystemDto {
    pub id: String,
    pub bodies: Vec<BodyDto>,
}

/// A star, planet or moon with the bodies that go around it.
#[derive(Debug, Serialize)]
pub struct BodyDto {
    /// The `<body>` of `starbreaker planet export`.
    pub id: String,
    pub name: String,
    /// `star`, `planet` or `moon`; `None` when the game data does not say.
    pub kind: Option<String>,
    /// Why the body cannot be exported.
    pub blocked: Option<String>,
    pub children: Vec<BodyDto>,
}

impl From<&StarSystem> for SystemDto {
    fn from(system: &StarSystem) -> Self {
        Self { id: system.id.clone(), bodies: system.bodies.iter().map(BodyDto::from).collect() }
    }
}

impl From<&Body> for BodyDto {
    fn from(body: &Body) -> Self {
        Self {
            id: body.id.clone(),
            name: body.name.clone(),
            kind: body.kind.map(|kind| kind.to_string()),
            blocked: body.export_block(),
            children: body.children.iter().map(Self::from).collect(),
        }
    }
}

/// The result of an export job.
#[derive(Debug, Default, Serialize)]
pub struct PlanetExportDone {
    /// Ids of the bodies that have a package now.
    pub exported: Vec<String>,
    /// `<id>: <cause>` of each body that failed.
    pub errors: Vec<String>,
}

/// Every star system of the open game data.
#[tauri::command]
pub async fn planet_list(state: State<'_, AppState>) -> Result<Vec<SystemDto>, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    tokio::task::spawn_blocking(move || -> Result<Vec<SystemDto>, AppError> {
        let systems = planet_tree(&p4k, &Database::from_bytes(&dcb)?)?;
        Ok(systems.iter().map(SystemDto::from).collect())
    })
    .await
    .map_err(|e| AppError::Internal(format!("planet list task: {e}")))?
}

/// Export `bodies` (ids of [`planet_list`]) to `output_dir`. `cancel_export` stops it before the next body.
#[tauri::command]
pub async fn planet_export(
    app: AppHandle,
    state: State<'_, AppState>,
    bodies: Vec<String>,
    output_dir: String,
) -> Result<PlanetExportDone, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    let cancel = state.export_cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    tokio::task::spawn_blocking(move || -> Result<PlanetExportDone, AppError> {
        let db = Database::from_bytes(&dcb)?;
        Ok(export_bodies(&p4k, &db, &bodies, Path::new(&output_dir), &cancel, &|progress| {
            let _ = app.emit("planet-export-progress", progress);
        }))
    })
    .await
    .map_err(|e| AppError::Internal(format!("planet export task: {e}")))?
}

/// Export `bodies` one after the other: the export of one body is parallel inside. A body that fails does not stop
/// the others.
pub(crate) fn export_bodies(
    p4k: &MappedP4k,
    db: &Database,
    bodies: &[String],
    output_root: &Path,
    cancel: &AtomicBool,
    report: &dyn Fn(ExportProgress),
) -> PlanetExportDone {
    let mut done = PlanetExportDone::default();
    for (current, id) in bodies.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let progress = |part: f32, stage: &str, error: Option<String>| {
            report(ExportProgress {
                current,
                total: bodies.len(),
                fraction: (current as f32 + part) / bodies.len() as f32,
                entity_name: id.clone(),
                entity_id: id.clone(),
                stage: stage.to_owned(),
                error,
            });
        };
        progress(0.05, "Building the package", None);
        match export_body(p4k, db, id, output_root, &|| progress(0.9, "Writing the files", None)) {
            Ok(()) => done.exported.push(id.clone()),
            Err(error) => {
                let error = format!("{id}: {error}");
                progress(1.0, "Failed", Some(error.clone()));
                done.errors.push(error);
            }
        }
    }
    done
}

fn export_body(p4k: &MappedP4k, db: &Database, id: &str, output_root: &Path, writing: &dyn Fn()) -> Result<(), AppError> {
    let export = match find_star(p4k, db, id)? {
        Some(star) => export_star(p4k, &star)?,
        None => export_planet(p4k, db, &find_planet(p4k, id)?)?,
    };
    writing();
    prepare_decomposed_output_root(output_root, &decomposed_package_directory_name(&export.files, id), &export.files)?;
    for file in &export.files {
        write_decomposed_file(file, output_root, true, None, p4k)?;
    }
    Ok(())
}
