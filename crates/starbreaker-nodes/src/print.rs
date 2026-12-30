//! Which materials are prints: the port of `_is_print` in `importer/translated.py` at the tag
//! `last-material-builder`, which has the reasons (WOR-3546). A print has a group of its own
//! (`lighting_group_name`).

use serde_json::{Map, Value};
use starbreaker_shadergraph::{LightingType, Ref, ShaderGraph, ValueType};

/// `TO_PRINCIPLED_F0_MAX`: no real surface reflects more light.
const F0_MAX: f64 = 0.99;

/// No texture read reaches the reflectance, and a colour that does reach it reflects all light.
pub fn is_print(graph: &ShaderGraph, values: &Map<String, Value>) -> bool {
    if !matches!(graph.outputs.lighting_type, LightingType::Standard | LightingType::Cloth | LightingType::ClearCoat) {
        return false;
    }
    let Some(reflectance) = &graph.outputs.reflectance else { return false };
    if let Ref::Float(value) = reflectance {
        return *value > F0_MAX; // one number for all channels
    }
    let mut full = false;
    let (mut todo, mut seen) = (vec![reflectance], Vec::new());
    while let Some(value) = todo.pop() {
        match value {
            Ref::Op { op, .. } if !seen.contains(&op) => {
                seen.push(op);
                let Some(op) = graph.ops.iter().find(|other| other.id == *op) else { continue };
                if op.op.is_sample() {
                    return false;
                }
                todo.extend(&op.args);
            }
            Ref::Vector(colour) => full |= colour.iter().all(|channel| *channel > F0_MAX),
            Ref::Input { input } => {
                let is_colour = graph.inputs.iter().any(|item| item.name == *input && item.value_type == Some(ValueType::Vector));
                let colour = values.get(input).filter(|_| is_colour).and_then(Value::as_array);
                full |= colour.is_some_and(|colour| colour.iter().all(|channel| channel.as_f64().is_some_and(|c| c > F0_MAX)));
            }
            _ => {}
        }
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_shadergraph::parse_graph_value;

    /// `blender_addon/tests/test_graph_plan_parity.py` at the tag `last-material-builder` wrote the
    /// file.
    #[test]
    fn a_print_is_what_the_add_on_says() {
        let cases: Vec<Map<String, Value>> = serde_json::from_str(include_str!("../tests/fixtures/prints.json")).unwrap();
        for case in &cases {
            let graph = parse_graph_value(case["graph"].clone()).unwrap();
            assert_eq!(Value::Bool(is_print(&graph, case["values"].as_object().unwrap())), case["print"], "{}", case["name"]);
        }
        assert!(cases.iter().any(|case| case["print"] == true) && cases.iter().any(|case| case["print"] == false));
    }
}
