//! Tests for `landing_states`: `root_entity.landing.state_sequences` from a synthetic
//! record JSON shaped like the DataCore export (weak pointers as `_PointsTo_:ptr:N`).
use super::*;

/// A record with a gear state type, a bay state type that follows the gear, a
/// sequencer and its skeleton-animation tasks. All names are synthetic.
fn record() -> Json {
    json!({"_RecordValue_": {"Components": [
        {"_Type_": "SAnimationControllerParams", "AnimationTasks": [
            {"_Pointer_": "ptr:31", "_Type_": "SSequencerSkeletonAnimationTaskParams", "taskName": "T_Lower",
             "animationName": "clip_lower", "layerId": 7, "looping": false, "playbackSpeed": 1.0,
             "blendIn": 0.0, "transitionType": "Linear", "normalizedStartTime": 0.0},
            {"_Pointer_": "ptr:33", "_Type_": "SSequencerSkeletonAnimationTaskParams", "taskName": "T_Lower_Snap",
             "animationName": "clip_lower", "layerId": 7, "looping": false, "playbackSpeed": 1.0,
             "blendIn": 0.0, "transitionType": "Linear", "normalizedStartTime": 1.0}
        ]},
        {"_Type_": "SEntityInteractableParams", "Interactable": {"interactionTasks": [
            {"_Pointer_": "ptr:32", "_Type_": "SSequencerInteractionTask", "interaction": "Done"}
        ]}},
        {"_Type_": "SInteractionStateMachineParams", "StateTypes": [
            {"StateTypeName": "Gear", "States": [
                {"_Pointer_": "ptr:5", "StateName": "Gear_Lowering", "EnterStatePlaySequence": null},
                {"_Pointer_": "ptr:6", "StateName": "Gear_Down", "EnterStatePlaySequence": null},
                {"_Pointer_": "ptr:7", "StateName": "Gear_Raising", "EnterStatePlaySequence": null},
                {"_Pointer_": "ptr:8", "StateName": "Gear_Up", "EnterStatePlaySequence": null}
            ], "StateModifiers": [
                {"_Type_": "LandingGearStateModifier", "deploying": "_PointsTo_:ptr:5",
                 "deployed": "_PointsTo_:ptr:6", "retracting": "_PointsTo_:ptr:7", "retracted": "_PointsTo_:ptr:8"}
            ]},
            {"StateTypeName": "Bay", "States": [
                {"_Pointer_": "ptr:20", "StateName": "Bay_Shut", "EnterStatePlaySequence": null},
                {"_Pointer_": "ptr:22", "StateName": "Bay_Override_Lowering", "EnterStatePlaySequence": "_PointsTo_:ptr:12"},
                {"_Pointer_": "ptr:21", "StateName": "Bay_Override_Low", "EnterStatePlaySequence": "_PointsTo_:ptr:15"}
            ], "StateModifiers": [
                {"_Type_": "AggregateStateModifier", "aggregateStateParams": [
                    {"aggregateStates": ["_PointsTo_:ptr:6", "_PointsTo_:ptr:20"], "state": "_PointsTo_:ptr:22", "elseState": null},
                    {"aggregateStates": ["_PointsTo_:ptr:6", "_PointsTo_:ptr:21"], "state": "_PointsTo_:ptr:21", "elseState": null}
                ]},
                {"_Type_": "AggregateStateModifier", "aggregateStateParams": [
                    {"aggregateStates": ["_PointsTo_:ptr:20"], "state": "_PointsTo_:ptr:21", "elseState": null}
                ]}
            ]}
        ]},
        {"_Type_": "SEntityComponentSequencerParams", "sequences": [
            {"_Pointer_": "ptr:12", "_Type_": "SReplicatedSequencerDefSequenceParams", "name": "SEQ_Lower", "taskEntries": [
                {"task": "_PointsTo_:ptr:31"}, {"task": "_PointsTo_:ptr:32"}
            ]},
            {"_Pointer_": "ptr:15", "_Type_": "SReplicatedSequencerDefSequenceParams", "name": "SEQ_Lower_Snap", "taskEntries": [
                {"task": "_PointsTo_:ptr:33"}
            ]}
        ]}
    ]}})
}

#[test]
fn a_state_that_follows_the_landing_gear_carries_its_sequence_clips() {
    let rules = state_sequences(&record());
    assert_eq!(rules.len(), 2, "{rules:#?}");
    let first = &rules[0];
    assert_eq!(first["state_type"], "Bay");
    assert_eq!(first["state"], "Bay_Override_Lowering");
    assert_eq!(first["when"], json!([
        {"state_type": "Gear", "state": "Gear_Down", "landing_gear": "deployed"},
        {"state_type": "Bay", "state": "Bay_Shut"},
    ]));
    assert_eq!(first["sequence"], "SEQ_Lower");
    // The interaction task in the sequence is not a skeleton animation: not carried.
    assert_eq!(first["animations"], json!([
        {"task": "T_Lower", "clip": "clip_lower", "layer": 7, "normalized_start_time": 0.0,
         "looping": false, "playback_speed": 1.0, "blend_in": 0.0},
    ]));
    assert_eq!(rules[1]["sequence"], "SEQ_Lower_Snap");
    assert_eq!(rules[1]["animations"][0]["normalized_start_time"], 1.0);
}

#[test]
fn an_aggregate_rule_without_a_landing_gear_state_is_not_carried() {
    let rules = state_sequences(&record());
    assert!(rules.iter().all(|rule| rule["when"].as_array().unwrap().iter().any(|w| w.get("landing_gear").is_some())));
}

#[test]
fn a_record_without_a_landing_gear_modifier_has_no_rules() {
    let mut record = record();
    let types = record["_RecordValue_"]["Components"][2]["StateTypes"].as_array_mut().unwrap();
    types[0]["StateModifiers"] = json!([]);
    assert!(state_sequences(&record).is_empty());
}

/// Live data (skips without `Data.p4k`): a landed Hyun lowers its cargo column, `cargo_deploy` on
/// layer 17. Deployed with the bay closed it plays the clip from the start; with the bay open it snaps
/// to the end. Either way the landed pose is the clip's end.
#[test]
fn live_hyun_landed_bay_plays_cargo_deploy_on_layer_17() {
    let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let record = db.records_by_type_name("EntityClassDefinition")
        .find(|r| db.resolve_string2(r.name_offset).rsplit('.').next() == Some("GAMA_Hyun"))
        .expect("GAMA_Hyun record");
    let rules = query_state_sequences(&db, record);
    let deployed: Vec<&Json> = rules.iter()
        .filter(|r| r["when"].as_array().unwrap().iter().any(|w| w["landing_gear"] == "deployed"))
        .collect();
    assert!(!deployed.is_empty(), "{rules:#?}");
    for rule in &deployed {
        assert_eq!(rule["state_type"], "Cargobay_State", "{rule:#}");
        let anim = &rule["animations"][0];
        assert_eq!(anim["clip"], "cargo_deploy", "{rule:#}");
        assert_eq!(anim["layer"], 17, "{rule:#}");
    }
    assert!(deployed.iter().any(|r| r["sequence"] == "SEQ_CargoDeploy_Snap"
        && r["animations"][0]["normalized_start_time"] == 1.0), "{rules:#?}");
    assert!(rules.iter().any(|r| r["state"] == "Cargobay_Closing"
        && r["when"][0]["landing_gear"] == "retracting"), "{rules:#?}");
}
