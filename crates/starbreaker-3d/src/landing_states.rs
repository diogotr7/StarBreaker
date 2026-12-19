//! Interaction states that follow the landing gear, and the sequencer clips they play.
//! In DataCore a `LandingGearStateModifier` maps the gear phases (deploying / deployed / retracting /
//! retracted) onto states of one `SInteractionStateType`; an `AggregateStateModifier` of another state
//! type sends its machine to a state when a set of states holds. That state's `EnterStatePlaySequence`
//! (an `SEntityComponentSequencerParams` sequence) plays `SSequencerSkeletonAnimationTaskParams` clips on
//! a skeleton layer (the GAMA Hyun's cargo bay lowers `cargo_deploy` on layer 17 when landed).
//! [`query_state_sequences`] reads them for a record, [`state_sequences`] does the work on the record's
//! DataCore JSON, whose `_Pointer_` / `_PointsTo_` labels keep the weak-pointer links. Emitted as
//! `scene.json` `root_entity.landing.state_sequences`. Contract: docs/decomposed-export-contract.md.
use std::collections::HashMap;

use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;

/// The landing-gear rules of `record`; empty when it has none or its JSON cannot be written.
pub(crate) fn query_state_sequences(db: &Database, record: &Record) -> Vec<Json> {
    let json = starbreaker_datacore::export::to_json_compact(db, record)
        .map_err(|error| log::warn!("[landing] record JSON for interaction states: {error}"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Json>(&bytes).ok());
    json.map(|json| state_sequences(&json)).unwrap_or_default()
}

/// One entry per `AggregateStateParams` whose `aggregateStates` name a landing-gear state, in DataCore
/// order (state type, modifier, entry).
pub(crate) fn state_sequences(record: &Json) -> Vec<Json> {
    let mut targets = HashMap::new();
    index_pointers(record, &mut targets);
    let resolve = |label: &Json| label.as_str()?.strip_prefix("_PointsTo_:").and_then(|id| targets.get(id).copied());

    let state_types: Vec<&Json> = record["_RecordValue_"]["Components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["_Type_"] == "SInteractionStateMachineParams")
        .flat_map(|c| c["StateTypes"].as_array().into_iter().flatten())
        .collect();
    let modifiers = |kind: &'static str| {
        state_types.iter().flat_map(move |t| {
            t["StateModifiers"].as_array().into_iter().flatten().filter(move |m| m["_Type_"] == kind).map(move |m| (*t, m))
        })
    };

    // State identity is the pointed-to object; the type that owns it gives its `state_type`.
    let mut owner: HashMap<*const Json, &str> = HashMap::new();
    for state_type in &state_types {
        let name = state_type["StateTypeName"].as_str().unwrap_or_default();
        for state in state_type["States"].as_array().into_iter().flatten() {
            owner.insert(state as *const Json, name);
        }
    }
    let mut gear_phase: HashMap<*const Json, &str> = HashMap::new();
    for (_, modifier) in modifiers("LandingGearStateModifier") {
        for phase in ["deploying", "deployed", "retracting", "retracted"] {
            if let Some(state) = resolve(&modifier[phase]) {
                gear_phase.insert(state as *const Json, phase);
            }
        }
    }
    if gear_phase.is_empty() {
        return Vec::new();
    }

    let mut rules = Vec::new();
    for (state_type, modifier) in modifiers("AggregateStateModifier") {
        for params in modifier["aggregateStateParams"].as_array().into_iter().flatten() {
            let when: Vec<&Json> = params["aggregateStates"].as_array().into_iter().flatten().filter_map(&resolve).collect();
            if !when.iter().any(|s| gear_phase.contains_key(&(*s as *const Json))) {
                continue;
            }
            let Some(state) = resolve(&params["state"]) else { continue };
            let sequence = resolve(&state["EnterStatePlaySequence"]);
            let animations: Vec<Json> = sequence
                .and_then(|s| s["taskEntries"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|entry| resolve(&entry["task"]))
                .filter(|task| task["_Type_"] == "SSequencerSkeletonAnimationTaskParams")
                .map(|task| json!({
                    "task": task["taskName"],
                    "clip": task["animationName"],
                    "layer": task["layerId"],
                    "normalized_start_time": task["normalizedStartTime"],
                    "looping": task["looping"],
                    "playback_speed": task["playbackSpeed"],
                    "blend_in": task["blendIn"],
                }))
                .collect();
            let when: Vec<Json> = when
                .iter()
                .map(|s| {
                    let mut entry = json!({"state_type": owner.get(&(*s as *const Json)), "state": s["StateName"]});
                    if let Some(phase) = gear_phase.get(&(*s as *const Json)) {
                        entry["landing_gear"] = json!(phase);
                    }
                    entry
                })
                .collect();
            rules.push(json!({
                "state_type": state_type["StateTypeName"],
                "state": state["StateName"],
                "when": when,
                "sequence": sequence.map_or(Json::Null, |s| s["name"].clone()),
                "animations": animations,
            }));
        }
    }
    rules
}

/// Every weak-pointer target by `ptr:N`: objects in the record value carry `_Pointer_: "ptr:N"`, targets
/// the walk did not reach are listed under `_Pointers_` keyed by `ptr:N`.
fn index_pointers<'j>(value: &'j Json, targets: &mut HashMap<&'j str, &'j Json>) {
    match value {
        Json::Object(map) => {
            if let Some(Json::String(id)) = map.get("_Pointer_") {
                targets.insert(id, value);
            }
            if let Some(Json::Object(rest)) = map.get("_Pointers_") {
                for (id, target) in rest {
                    targets.insert(id, target);
                }
            }
            map.values().for_each(|v| index_pointers(v, targets));
        }
        Json::Array(items) => items.iter().for_each(|v| index_pointers(v, targets)),
        _ => {}
    }
}

#[cfg(test)]
#[path = "landing_states_tests.rs"]
mod tests;
