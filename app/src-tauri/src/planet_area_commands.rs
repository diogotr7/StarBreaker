//! The choice of one area of a planet or moon in the Planets section.
//!
//! [`planet_area_open`] reads the ground of a body and keeps it in the [`AreaView`] of the app state, because it takes
//! seconds to read and up to 0.7 GB. The other commands answer from it until [`planet_area_close`]:
//! [`planet_area_globe`] draws the body, [`planet_area_preview`] one area from above, and [`planet_area_cost`] says what
//! the export of an area costs, with the function that the exporter uses.

use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use starbreaker_3d::planet::{Area, AreaCost, GroundView, Picture, Planet, direction, find_planet, named_places, plan_area};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use tauri::State;

use crate::character_file::database_bytes;
use crate::error::AppError;
use crate::state::AppState;

/// Points on one side of a preview.
const PREVIEW_SIDE: u32 = 384;

/// An area as the user chose it: the numbers of `starbreaker planet export --at --width --detail`, in metres.
#[derive(Debug, Clone, Deserialize)]
pub struct AreaChoice {
    pub latitude: f64,
    pub longitude: f64,
    pub width: f64,
    /// Metres between two points; `None` for the finest detail that fits.
    pub detail: Option<f64>,
}

impl AreaChoice {
    /// The area and its cost, by the rule of the exporter.
    pub fn plan(&self, p4k: &MappedP4k, planet: &Planet) -> Result<(Area, AreaCost), AppError> {
        Ok(plan_area(p4k, planet, direction(self.latitude, self.longitude), self.width, self.detail)?)
    }
}

/// The body that the user chooses an area on.
pub struct OpenBody {
    p4k: Arc<MappedP4k>,
    planet: Planet,
    ground: GroundView,
}

/// It is locked while a body is read, so the commands after it wait for it.
pub type AreaView = Arc<Mutex<Option<Arc<OpenBody>>>>;

/// What the frontend needs to know of a body.
#[derive(Debug, Serialize)]
pub struct AreaBodyDto {
    /// Metres.
    pub radius: f64,
    /// Metres: the widest area that it can have.
    pub widest: f64,
    pub places: Vec<PlaceDto>,
}

/// A place with a name in the star map.
#[derive(Debug, Serialize)]
pub struct PlaceDto {
    pub name: String,
    /// Tells places with one name apart.
    pub entity: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// Read the ground of `body`, an id of `planet_list`.
#[tauri::command]
pub async fn planet_area_open(state: State<'_, AppState>, body: String) -> Result<AreaBodyDto, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    let view = state.area_view.clone();
    blocking(move || {
        let mut view = view.lock();
        // Two bodies would need the memory two times.
        *view = None;
        let planet = find_planet(&p4k, &body)?;
        let places = named_places(&p4k, &Database::from_bytes(&dcb)?, &planet)?.into_iter()
            .map(|place| {
                let [latitude, longitude] = place.latitude_longitude();
                PlaceDto { name: place.name, entity: place.entity, latitude, longitude }
            })
            .collect();
        let info = AreaBodyDto { radius: planet.radius.into(), widest: Area::widest(&planet), places };
        let ground = GroundView::load(&p4k, &planet)?;
        *view = Some(Arc::new(OpenBody { p4k, planet, ground }));
        Ok(info)
    })
    .await
}

/// Give the memory of the ground back.
#[tauri::command]
pub async fn planet_area_close(state: State<'_, AppState>) -> Result<(), AppError> {
    let view = state.area_view.clone();
    blocking(move || {
        *view.lock() = None;
        Ok(())
    })
    .await
}

/// The open body as a PNG: the longitude from -180 to 180 across, the latitude from 90 to -90 down.
#[tauri::command]
pub async fn planet_area_globe(state: State<'_, AppState>, body: String) -> Result<tauri::ipc::Response, AppError> {
    let view = state.area_view.clone();
    blocking(move || png(&open_body(&view, &body)?.ground.globe())).await
}

/// `area` of the open body from above as a PNG, north at the top.
#[tauri::command]
pub async fn planet_area_preview(state: State<'_, AppState>, body: String, area: AreaChoice) -> Result<tauri::ipc::Response, AppError> {
    let view = state.area_view.clone();
    blocking(move || {
        let body = open_body(&view, &body)?;
        let step = area.width / f64::from(PREVIEW_SIDE - 1);
        let area = Area::new(&body.planet, direction(area.latitude, area.longitude), area.width, step)?;
        png(&body.ground.relief(&area))
    })
    .await
}

/// What the export of `area` of the open body costs.
#[tauri::command]
pub async fn planet_area_cost(state: State<'_, AppState>, body: String, area: AreaChoice) -> Result<AreaCost, AppError> {
    let view = state.area_view.clone();
    blocking(move || {
        let body = open_body(&view, &body)?;
        Ok(area.plan(&body.p4k, &body.planet)?.1)
    })
    .await
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| AppError::Internal(format!("planet area task: {e}")))?
}

fn open_body(view: &AreaView, id: &str) -> Result<Arc<OpenBody>, AppError> {
    view.lock().as_ref().filter(|body| body.planet.id == id).cloned().ok_or_else(|| AppError::Internal(format!("{id} is not open")))
}

fn png(picture: &Picture) -> Result<tauri::ipc::Response, AppError> {
    Ok(tauri::ipc::Response::new(picture.png()?))
}
