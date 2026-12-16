//! RTT camera of a metre-space UI entity (WOR-2179).
//!
//! [`ui_rtt_stage_for_record`] reads, from a UI entity record, the camera that
//! renders a world-root RTT preview scene whose cards sit on the stage sphere
//! (`UIBuildingBlocksEntityComponentParams.defaultPreviewScene.cardsUseStageRadius`,
//! authored by `BuildingBlocks_PreviewSceneEnhancedRealityRtt` /
//! `...AugmentedRealityRtt`, e.g. every `H_Dashboard_Projector_HUD_*`): the
//! `UIRenderToTextureEntityComponentParams.fieldOfView` and the
//! `UISimpleRenderNodeEntityComponentParams.cardStageRadius`. The UI layout maps
//! the canvas's metres to pixels with it (`starbreaker_ui::bb_layout::RttStage`).
//! Keyed on that data only, never on an entity or canvas name.

use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_ui::bb_layout::RttStage;

const PREVIEW_SCENE: &str = "Components[UIBuildingBlocksEntityComponentParams].defaultPreviewScene";
const FIELD_OF_VIEW: &str = "Components[UIRenderToTextureEntityComponentParams].fieldOfView";
const CARD_STAGE_RADIUS: &str = "Components[UISimpleRenderNodeEntityComponentParams].cardStageRadius";

/// The record's RTT stage, or `None` when its preview scene does not put the
/// cards on the stage radius or the camera / radius is missing.
pub(crate) fn ui_rtt_stage_for_record(db: &Database, record: &Record) -> Option<RttStage> {
    let preview = query_one(db, record, PREVIEW_SCENE)?;
    if !cards_use_stage_radius(&preview) {
        return None;
    }
    let stage = RttStage {
        field_of_view_deg: query_f32(db, record, FIELD_OF_VIEW)?,
        card_stage_radius_m: query_f32(db, record, CARD_STAGE_RADIUS)?,
    };
    stage.canvas_units_per_metre(1.0).map(|_| stage)
}

fn cards_use_stage_radius(preview: &Value<'_>) -> bool {
    let Value::Object { fields, .. } = preview else { return false };
    fields
        .iter()
        .any(|(name, value)| *name == "cardsUseStageRadius" && matches!(value, Value::Bool(true)))
}

fn query_one<'a>(db: &'a Database<'a>, record: &'a Record, path: &str) -> Option<Value<'a>> {
    db.compile_path::<Value>(record.struct_id(), path)
        .ok()
        .and_then(|compiled| db.query_no_references(&compiled, record).ok())
        .and_then(|mut values| (!values.is_empty()).then(|| values.remove(0)))
}

fn query_f32(db: &Database, record: &Record, path: &str) -> Option<f32> {
    match query_one(db, record, path)? {
        Value::Float(v) => Some(v),
        Value::Double(v) => Some(v as f32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_preview_scene_with_cards_on_the_stage_radius_counts() {
        let er = Value::Object {
            type_name: "BuildingBlocks_PreviewSceneEnhancedRealityRtt",
            fields: vec![("renderLayer", Value::Enum("Hologram")), ("cardsUseStageRadius", Value::Bool(true))],
            record_id: None,
        };
        let off = Value::Object {
            type_name: "BuildingBlocks_PreviewSceneEnhancedRealityRtt",
            fields: vec![("cardsUseStageRadius", Value::Bool(false))],
            record_id: None,
        };
        let rtt_root = Value::Object {
            type_name: "BuildingBlocks_PreviewSceneRttRoot",
            fields: vec![("entityScale", Value::Float(1.0))],
            record_id: None,
        };
        assert!(cards_use_stage_radius(&er));
        assert!(!cards_use_stage_radius(&off));
        assert!(!cards_use_stage_radius(&rtt_root));
        assert!(!cards_use_stage_radius(&Value::Null));
    }
}
