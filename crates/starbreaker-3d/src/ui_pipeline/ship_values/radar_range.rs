//! At-rest cockpit-radar display range, derived from DataCore.
//!
//! The radar readout (`Text_RadarMagnification` in `MapDisplayMaster`) binds
//! `~/MapNamespace~/StarMapData/radarrangemeters`. A radar entity's
//! `UIMapEntityComponentParams.starMapParams.viewModes[]` point at
//! `MarkerTrackingViewModeParameters` records; the small (non-full-screen) radar
//! view mode's `displaySettings.defaultRadarRangeInMeters` is the range the game
//! shows after power-on (5.0 km in the WOR-2020 fleet capture, every ship).
//!
//! [`radar_range_paths_from_global`] reads every view-mode record and emits the
//! binding override; [`default_small_radar_range_m`] is the pure selection rule.

use std::collections::HashMap;

use serde_json::Value as Json;
use starbreaker_datacore::Database;
use starbreaker_ui::canvas::Value as UiValue;

/// The radar readout's range binding (same key as the static registry pin).
pub(crate) const RADAR_RANGE_PATH: &str = "~/mapnamespace~/starmapdata/radarrangemeters";

/// The default range (metres) of the small (non-full-screen) radar view mode.
/// `view_modes` are `MarkerTrackingViewModeParameters` record values. `None`
/// when no small view mode exists or when the small view modes disagree (then
/// the range would depend on which radar the ship carries, which this
/// ship-level derivation cannot tell).
pub(crate) fn default_small_radar_range_m(view_modes: &[Json]) -> Option<f64> {
    let mut ranges = view_modes.iter().filter_map(|mode| {
        let mode = mode.get("_RecordValue_").unwrap_or(mode);
        if mode.get("isFullScreen")?.as_bool()? {
            return None;
        }
        mode.get("displaySettings")?.get("defaultRadarRangeInMeters")?.as_f64()
    });
    let first = ranges.next()?;
    ranges.all(|r| r == first).then_some(first)
}

/// Derive the radar range override from the DataCore view-mode records.
pub(crate) fn radar_range_paths_from_global(db: &Database<'_>) -> HashMap<String, UiValue> {
    let modes: Vec<Json> = db
        .records_by_type_name("MarkerTrackingViewModeParameters")
        .filter_map(|record| super::record_json(db, record))
        .collect();
    let mut out = HashMap::new();
    if let Some(range) = default_small_radar_range_m(&modes) {
        out.insert(RADAR_RANGE_PATH.to_string(), UiValue::Float(range));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Synthetic values (not game data): only the selection rule is under test.
    fn mode(full_screen: bool, range: f64) -> Json {
        json!({"_RecordValue_": {"isFullScreen": full_screen,
            "displaySettings": {"defaultRadarRangeInMeters": range}}})
    }

    #[test]
    fn picks_the_small_view_mode_range() {
        let modes = [mode(true, 1111.0), mode(false, 2222.0)];
        assert_eq!(default_small_radar_range_m(&modes), Some(2222.0));
    }

    #[test]
    fn disagreeing_small_view_modes_give_none() {
        let modes = [mode(false, 1111.0), mode(false, 2222.0)];
        assert_eq!(default_small_radar_range_m(&modes), None);
    }

    #[test]
    fn no_small_view_mode_gives_none() {
        assert_eq!(default_small_radar_range_m(&[mode(true, 1111.0)]), None);
    }

    /// Live data: the derived range equals the static registry pin (the pin is
    /// the extracted fallback for renders without ship data; this re-checks it).
    #[test]
    fn live_range_matches_registry_pin() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let dcb = p4k
            .read_file("Data\\Game2.dcb")
            .or_else(|_| p4k.read_file("Data\\Game.dcb"))
            .expect("Game.dcb should be readable");
        let db = Database::from_bytes(&dcb).expect("Game.dcb should parse");
        let derived = radar_range_paths_from_global(&db);
        let value = derived.get(RADAR_RANGE_PATH).expect("radar range should derive");
        let registry = starbreaker_ui::DefaultValueRegistry::with_well_known_path_defaults();
        let pinned = registry.lookup_path(RADAR_RANGE_PATH).expect("registry pin");
        let as_f64 = |v: &UiValue| match v {
            UiValue::Float(f) => *f,
            UiValue::Int(i) => *i as f64,
            other => panic!("non-numeric radar range {other:?}"),
        };
        assert_eq!(as_f64(value), as_f64(pinned));
    }
}
