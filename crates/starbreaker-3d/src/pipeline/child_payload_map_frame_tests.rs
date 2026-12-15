//! Live-data tests for `UiBinding::ui_map_frame_type` (WOR-2020): a radar's
//! `UIMapEntityComponentParams.frameType` tells a 3D holo radar (`Sphere3D`,
//! drawn in game as a holographic volume, no flat plane) from a radar drawn
//! into a render target on a screen mesh (`Ellipse2DRTT`). Skips when no
//! Data.p4k is available.

use super::{find_entity_record_by_name, ui_binding_for_record};

fn frame_type_of(entity: &str) -> Option<Option<String>> {
    let p4k = crate::test_p4k::p4k()?;
    let dcb = p4k
        .read_file("Data\\Game2.dcb")
        .or_else(|_| p4k.read_file("Data\\Game.dcb"))
        .expect("Game.dcb should be readable");
    let db = starbreaker_datacore::database::Database::from_bytes(&dcb).expect("Game.dcb should parse");
    let record = find_entity_record_by_name(&db, entity).unwrap_or_else(|| panic!("{entity} not in DataCore"));
    let binding = ui_binding_for_record(&db, record).unwrap_or_else(|| panic!("{entity} has no UI binding"));
    Some(binding.ui_map_frame_type)
}

#[test]
fn holo_radar_binding_carries_sphere3d_frame_type() {
    let Some(frame) = frame_type_of("Radar_Display_GAMA_Syulen") else { return };
    assert_eq!(frame.as_deref(), Some("Sphere3D"));
}

#[test]
fn screen_radar_binding_carries_ellipse2drtt_frame_type() {
    let Some(frame) = frame_type_of("Radar_Display_Screen_GroundVehicle") else { return };
    assert_eq!(frame.as_deref(), Some("Ellipse2DRTT"));
}

#[test]
fn non_map_binding_has_no_frame_type() {
    let Some(frame) = frame_type_of("H_Dashboard_Projector_HUD_GAMA_Hyun") else { return };
    assert_eq!(frame, None);
}
