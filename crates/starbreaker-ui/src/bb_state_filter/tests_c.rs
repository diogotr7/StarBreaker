//! State-filter tests for gates that combine a state-group variable with an
//! integer-state overlay switch: the at-rest `BooleanFromIntegerSwitch` on a
//! runtime `IntegerVariable`, and the `And(condition, stateVar)` cold-default
//! pattern (the engineering terminal's `I_Ter_ResourceNetwork_Main` shape).

use super::*;
use serde_json::json;

fn field_op(widget: u32, field: &str, input: u32) -> serde_json::Value {
    json!({
        "_Type_": "BuildingBlocks_BindingsBooleanField",
        "widget": format!("_PointsTo_:ptr:{widget}"),
        "field": field,
        "input": format!("_PointsTo_:ptr:{input}")
    })
}

fn variable_op(ptr: u32, binding: &str) -> serde_json::Value {
    json!({
        "_Pointer_": format!("ptr:{ptr}"),
        "_Type_": "BuildingBlocks_BindingsBooleanVariable",
        "binding": binding
    })
}

fn integer_variable_op(ptr: u32, binding: &str) -> serde_json::Value {
    json!({
        "_Pointer_": format!("ptr:{ptr}"),
        "_Type_": "BuildingBlocks_BindingsIntegerVariable",
        "binding": binding
    })
}

fn switch_op(ptr: u32, exceptions: &[i64], input: u32) -> serde_json::Value {
    json!({
        "_Pointer_": format!("ptr:{ptr}"),
        "_Type_": "BuildingBlocks_BindingsBooleanFromIntegerSwitch",
        "defaultValue": false,
        "exceptions": exceptions,
        "input": format!("_PointsTo_:ptr:{input}")
    })
}

fn scene_canvas(ptr: u32) -> serde_json::Value {
    json!({ "_Pointer_": format!("ptr:{ptr}"), "_Type_": "BuildingBlocks_WidgetCanvas" })
}

/// An `IsActive` gated by a `BooleanFromIntegerSwitch` over a runtime
/// `IntegerVariable` with no static value resolves to the switch's at-rest
/// `defaultValue`. The "unset runtime variable keeps the widget visible"
/// override must not undo that: the switch IS the at-rest resolution of the
/// integer, so the overlay it gates (an event such as a command transfer)
/// stays hidden.
#[test]
fn integer_switch_over_unset_integer_variable_keeps_overlay_hidden() {
    let rv = json!({
        "_Type_": "BuildingBlocks_Canvas",
        "operations": [
            integer_variable_op(53, "synthetic/eventState"),
            switch_op(55, &[1, 3], 53),
            field_op(54, "IsActive", 55),
        ],
    });
    let result = instantiated_false_widgets(&rv);
    assert!(
        result.contains(&54),
        "IntegerSwitch default-false over an unset IntegerVariable must hide the overlay: {result:?}"
    );
}

/// Sibling state canvases gated `And(Invert(eventSwitch), state.X)`: the
/// state-group variable inside the `And` is the cold-default candidate, in
/// operations order, exactly like a direct-variable gate. With the event
/// switch at rest, the first state (here `LoggedOut`) shows, the other
/// (`LoggedIn`) and the event overlay stay hidden.
#[test]
fn and_gated_state_variable_is_a_cold_default_candidate() {
    let rv = json!({
        "_Type_": "BuildingBlocks_Canvas",
        "operations": [
            field_op(3, "IsActive", 4),
            variable_op(57, "state.Synthetic.First"),
            field_op(1, "IsActive", 5),
            variable_op(58, "state.Synthetic.Second"),
            field_op(3, "Instantiated", 4),
            field_op(8, "Instantiated", 5),
            integer_variable_op(53, "synthetic/eventState"),
            switch_op(55, &[1, 3], 53),
            field_op(54, "IsActive", 55),
            json!({"_Pointer_":"ptr:56","_Type_":"BuildingBlocks_BindingsBooleanInvert","input":"_PointsTo_:ptr:55"}),
            json!({"_Pointer_":"ptr:4","_Type_":"BuildingBlocks_BindingsBooleanEvaluateAnd","inputs":["_PointsTo_:ptr:56","_PointsTo_:ptr:57"]}),
            json!({"_Pointer_":"ptr:5","_Type_":"BuildingBlocks_BindingsBooleanEvaluateAnd","inputs":["_PointsTo_:ptr:56","_PointsTo_:ptr:58"]}),
        ],
        "scene": [ scene_canvas(1), scene_canvas(3), scene_canvas(54) ],
    });
    let result = instantiated_false_widgets(&rv);
    assert!(!result.contains(&3), "first And-gated state (cold default) must show: {result:?}");
    assert!(result.contains(&1), "second state must stay hidden: {result:?}");
    assert!(result.contains(&8), "second state's canvas must stay uninstantiated: {result:?}");
    assert!(result.contains(&54), "event overlay must stay hidden at rest: {result:?}");
}
