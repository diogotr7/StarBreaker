//! Engine-built holo volume of a map/radar display (WOR-2200).
//!
//! A radar display item whose `UIMapEntityComponentParams.frameType` is
//! `Sphere3D` (Gladius, Hornet, …) has no screen mesh: the engine builds the
//! hologram at the item's helper at run time, from the component's
//! `displayParams` (radius, orientation, position) and `displayMaterialPath`.
//! `Ellipse2DRTT` displays draw on a screen mesh instead. Without these values
//! a consumer has nothing to put the rendered radar canvas on.
//!
//! [`holo_volume_for_record`] reads them raw from DataCore into
//! [`crate::types::HoloVolume`]; [`holo_volume_from_record_json`] is the pure
//! parser over the record's JSON export (unit-tested). It also resolves the
//! view the radar shows when powered (`SRadarDisplayStateModifier.
//! onSmallRadarEnabled`), since the item's default state is `Off` and the
//! engine switches it on when the ship's radar powers up.

use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;

use crate::types::HoloVolume;

/// Read the holo volume of `record` from DataCore. `None` when the record has
/// no `UIMapEntityComponentParams` with a frame type.
pub(crate) fn holo_volume_for_record(db: &Database, record: &Record) -> Option<HoloVolume> {
    let bytes = starbreaker_datacore::export::to_json_compact(db, record).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    holo_volume_from_record_json(&json)
}

/// Parse the holo volume out of a record's JSON export (`_RecordValue_`).
pub(crate) fn holo_volume_from_record_json(json: &serde_json::Value) -> Option<HoloVolume> {
    let components = json.get("_RecordValue_")?.get("Components")?.as_array()?;
    let component = |ty: &str| {
        components
            .iter()
            .find(|c| c.get("_Type_").and_then(|v| v.as_str()) == Some(ty))
    };
    let map = component("UIMapEntityComponentParams")?;
    let frame_type = map.get("frameType")?.as_str().filter(|s| !s.is_empty())?.to_string();
    let display = map.get("displayParams");
    let vec3 = |key: &str| -> Option<[f32; 3]> {
        let v = display?.get(key)?;
        Some([
            v.get("x")?.as_f64()? as f32,
            v.get("y")?.as_f64()? as f32,
            v.get("z")?.as_f64()? as f32,
        ])
    };
    let non_empty = |v: Option<&serde_json::Value>| {
        v.and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
    };
    Some(HoloVolume {
        frame_type,
        radius: display.and_then(|d| d.get("radius")).and_then(|v| v.as_f64()).map(|v| v as f32),
        orientation_deg: vec3("orientation"),
        position: vec3("position"),
        display_material_path: non_empty(map.get("displayMaterialPath")),
        card_material_path: non_empty(
            component("UISimpleRenderNodeEntityComponentParams").and_then(|c| c.get("materialName")),
        ),
        // Set by the export once the sidecar is written (WOR-2220).
        card_material_sidecar: None,
        powered_view: powered_view(component("SInteractionStateMachineParams")),
    })
}

/// Name of the state `SRadarDisplayStateModifier.onSmallRadarEnabled` points at.
fn powered_view(state_machine: Option<&serde_json::Value>) -> Option<String> {
    let state_types = state_machine?.get("StateTypes")?.as_array()?;
    state_types.iter().find_map(|state_type| {
        let target = state_type
            .get("StateModifiers")?
            .as_array()?
            .iter()
            .find(|m| m.get("_Type_").and_then(|v| v.as_str()) == Some("SRadarDisplayStateModifier"))?
            .get("onSmallRadarEnabled")?
            .as_str()?
            .strip_prefix("_PointsTo_:")?;
        state_type.get("States")?.as_array()?.iter().find_map(|state| {
            (state.get("_Pointer_").and_then(|v| v.as_str()) == Some(target))
                .then(|| state.get("StateName")?.as_str().map(str::to_string))
                .flatten()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from `EntityClassDefinition.Radar_Display_Gladius_PU` (live DataCore).
    fn gladius_radar_json() -> serde_json::Value {
        serde_json::json!({"_RecordValue_": {"Components": [
            {"_Type_": "UISimpleRenderNodeEntityComponentParams",
             "materialName": "Materials/UI/ui_general_holo_primitive.mtl"},
            {"_Type_": "SInteractionStateMachineParams", "StateTypes": [{
                "StateTypeName": "ScreenState",
                "DefaultState": "_PointsTo_:ptr:2",
                "States": [
                    {"_Pointer_": "ptr:2", "StateName": "Off"},
                    {"_Pointer_": "ptr:3", "StateName": "SmallRadar"},
                    {"_Pointer_": "ptr:4", "StateName": "FullScreen"}],
                "StateModifiers": [{"_Type_": "SRadarDisplayStateModifier",
                    "onRadarPoweredOff": "_PointsTo_:ptr:2",
                    "onSmallRadarEnabled": "_PointsTo_:ptr:3",
                    "onFullScreenRadarEnabled": "_PointsTo_:ptr:4"}]}]},
            {"_Type_": "UIMapEntityComponentParams",
             "displayParams": {"radius": 0.19, "newRadarRadius": 0.0,
                "orientation": {"x": -105.0, "y": 0.0, "z": 180.0},
                "position": {"x": 0.0, "y": 0.0, "z": 0.0}},
             "frameType": "Sphere3D",
             "displayMaterialPath": "Materials/UI/AR_HoloVolume_standards/ui_holo_volume_container_radar.mtl"}
        ]}})
    }

    #[test]
    fn sphere3d_radar_exports_its_volume_and_powered_view() {
        let v = holo_volume_from_record_json(&gladius_radar_json()).unwrap();
        assert_eq!(v.frame_type, "Sphere3D");
        assert_eq!(v.radius, Some(0.19));
        assert_eq!(v.orientation_deg, Some([-105.0, 0.0, 180.0]));
        assert_eq!(v.position, Some([0.0, 0.0, 0.0]));
        assert_eq!(
            v.display_material_path.as_deref(),
            Some("Materials/UI/AR_HoloVolume_standards/ui_holo_volume_container_radar.mtl")
        );
        assert_eq!(v.card_material_path.as_deref(), Some("Materials/UI/ui_general_holo_primitive.mtl"));
        assert_eq!(v.powered_view.as_deref(), Some("SmallRadar"));
    }

    #[test]
    fn record_without_map_component_has_no_volume() {
        let json = serde_json::json!({"_RecordValue_": {"Components": [
            {"_Type_": "UISimpleRenderNodeEntityComponentParams", "materialName": "x.mtl"}]}});
        assert_eq!(holo_volume_from_record_json(&json), None);
    }
}
