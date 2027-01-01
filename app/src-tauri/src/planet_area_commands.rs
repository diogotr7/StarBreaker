//! The choice of one area of a planet or moon in the Planets section.
//!
//! [`planet_area_open`] reads the ground of a body and keeps it in the [`AreaView`] of the app state, because it takes
//! seconds to read and up to 0.7 GB. The other commands answer from it until [`planet_area_close`]:
//! [`planet_area_globe`] draws the body, [`planet_area_preview`] one area from above, and [`planet_area_cost`] says what
//! the export of an area costs, with the function that the exporter uses. [`planet_area_objects`] does the same for its
//! rocks, trees and plants. That count can take minutes, so the next one or the close stops it.
//! [`planet_area_player`] finds the place of a player from the text that the game shows. It needs no open body.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use starbreaker_3d::planet::{
    Area, AreaCost, GroundView, OBJECTS_NOTE, ObjectChoice, ObjectCount, Picture, Planet, PlayerPlace, direction, find_planet, find_player, named_places, plan_area,
    plan_objects, planet_tree,
};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use tauri::State;

use crate::character_file::database_bytes;
use crate::error::AppError;
use crate::state::AppState;

/// Points on one side of a preview.
const PREVIEW_SIDE: u32 = 384;

/// An area as the user chose it: the numbers of `starbreaker planet export --at --width --detail --objects
/// --ground-cover-width`, in metres.
#[derive(Debug, Clone, Deserialize)]
pub struct AreaChoice {
    pub latitude: f64,
    pub longitude: f64,
    pub width: f64,
    /// Metres between two points; `None` for the finest detail that fits.
    pub detail: Option<f64>,
    #[serde(default)]
    pub objects: ObjectChoice,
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

/// Stops the count of [`planet_area_objects`] that runs now.
#[derive(Clone, Default)]
pub struct ObjectCountStop(Arc<Mutex<Arc<AtomicBool>>>);

impl ObjectCountStop {
    /// Stops the last count and gives the flag of the next one.
    fn next(&self) -> Arc<AtomicBool> {
        let next = Arc::<AtomicBool>::default();
        std::mem::replace(&mut *self.0.lock(), next.clone()).store(true, Ordering::Relaxed);
        next
    }
}

/// What the frontend needs to know of a body.
#[derive(Debug, Serialize)]
pub struct AreaBodyDto {
    /// Metres.
    pub radius: f64,
    /// Metres: the widest area that it can have.
    pub widest: f64,
    /// What a package with objects does not have.
    pub objects_note: &'static str,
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
        let info = AreaBodyDto { radius: planet.radius.into(), widest: Area::widest(&planet), objects_note: OBJECTS_NOTE, places };
        let ground = GroundView::load(&p4k, &planet, 0.0)?;
        *view = Some(Arc::new(OpenBody { p4k, planet, ground }));
        Ok(info)
    })
    .await
}

/// Give the memory of the ground back.
#[tauri::command]
pub async fn planet_area_close(state: State<'_, AppState>) -> Result<(), AppError> {
    state.object_count_stop.next();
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

/// How many objects the export of `area` of the open body has, and whether they fit. `None` when all switches are off.
#[tauri::command]
pub async fn planet_area_objects(state: State<'_, AppState>, body: String, area: AreaChoice) -> Result<Option<ObjectCount>, AppError> {
    let stop = state.object_count_stop.next();
    let view = state.area_view.clone();
    blocking(move || {
        if area.objects.is_empty() {
            return Ok(None);
        }
        let body = open_body(&view, &body)?;
        // Threads of its own: on the shared ones, the preview would wait for the end of the count.
        let threads = rayon::ThreadPoolBuilder::new().build().map_err(|e| AppError::Internal(format!("threads of the object count: {e}")))?;
        let plan = threads.install(|| plan_objects(&body.p4k, &body.planet, &area.plan(&body.p4k, &body.planet)?.0, area.objects, &stop).map_err(AppError::from))?;
        Ok(Some(plan.count().clone()))
    })
    .await
}

/// The place of a player in `text`, the position that the game shows. It can be on another body than `body`.
#[tauri::command]
pub async fn planet_area_player(state: State<'_, AppState>, body: String, text: String) -> Result<PlayerPlace, AppError> {
    let p4k = state.p4k.lock().as_ref().cloned().ok_or_else(|| AppError::Internal("P4K not loaded".into()))?;
    let dcb = database_bytes(&state)?;
    blocking(move || Ok(find_player(&planet_tree(&p4k, &Database::from_bytes(&dcb)?)?, &body, &text)?)).await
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields that the frontend sends (`PlanetArea` and `ChosenArea` in `commands.ts`).
    #[test]
    fn the_objects_of_an_area_are_off_until_they_are_chosen() {
        let area = |json: &str| serde_json::from_str::<AreaChoice>(json).unwrap();
        assert!(area(r#"{"latitude":1,"longitude":2,"width":3000,"detail":null}"#).objects.is_empty());
        let chosen = area(r#"{"latitude":1,"longitude":2,"width":3000,"detail":null,"objects":{"rocks":false,"trees":true,"plants":true,"ground_cover_width":500}}"#);
        assert_eq!(chosen.objects, ObjectChoice { rocks: false, trees: true, plants: true, ground_cover_width: Some(500.0) });
        let whole = area(r#"{"latitude":1,"longitude":2,"width":3000,"detail":null,"objects":{"rocks":true,"trees":false,"plants":false,"ground_cover_width":null}}"#);
        assert_eq!(whole.objects, ObjectChoice { rocks: true, ..Default::default() });
    }

    #[test]
    fn a_new_count_stops_only_the_one_before_it() {
        let stop = ObjectCountStop::default();
        let (first, second) = (stop.next(), stop.next());
        assert_eq!([&first, &second].map(|flag| flag.load(Ordering::Relaxed)), [true, false]);
    }
}
