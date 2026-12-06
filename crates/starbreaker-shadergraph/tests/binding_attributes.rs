//! Regressions for absent defaults versus present attributes without a value.

use starbreaker_shadergraph::binding::{LayerValues, MaterialValues, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::Kind;
use starbreaker_shadergraph::variant::Binding;

fn packed_table(layer: bool, factors: &[&str], if_missing: bool) -> Table {
    let field = serde_json::json!({
        "name": "Synthetic", "shift": 0, "width": 16, "encode": "half", "factors": factors,
        "if_missing": if_missing.then(|| serde_json::json!({"value": 0.0, "assumed": "assumed: synthetic test"})),
    });
    let mut json = serde_json::json!({
        "family": "Synthetic", "gbuffer_entry": "SyntheticPS", "material_block": "MAT.",
        "stage_input_prefix": "in.", "view_prefixes": [],
        "palette": {"entries_prefix": "PAL[", "words": {}},
    });
    json[if layer { "layer_words" } else { "material_words" }] = serde_json::json!({"word": [field]});
    Table::parse(&json.to_string()).unwrap()
}

#[test]
fn packed_material_attributes_default_only_when_absent() {
    for factor in ["material.Synthetic", "material.Synthetic.1"] {
        for if_missing in [false, true] {
            let table = packed_table(false, &[factor], if_missing);
            let mut values = MaterialValues::default();
            assert_eq!(TableBinding::new(&table, &values).value(Kind::I, "MAT.word"), Some(0));
            for vector in [vec![], vec![f32::NAN], vec![f32::INFINITY]] {
                values.attributes.insert("Synthetic".into(), vector);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::I, "MAT.word"), None, "{factor}");
            }
            if factor.ends_with(".1") {
                values.attributes.insert("Synthetic".into(), vec![3.0]);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::I, "MAT.word"), None);
                values.attributes.insert("Synthetic.1".into(), vec![5.0]);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::I, "MAT.word"), Some(0x4500));
                values.attributes.insert("Synthetic.1".into(), vec![]);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::I, "MAT.word"), None);
            }
        }
    }
}

#[test]
fn packed_if_missing_cannot_hide_invalid_factors_in_either_order() {
    for layer in [false, true] {
        for factors in [["param.Missing", "param.Invalid"], ["param.Invalid", "param.Missing"]] {
            let table = packed_table(layer, &factors, true);
            let leaf = if layer { "MAT.Primary.word" } else { "MAT.word" };
            let mut values = MaterialValues::default();
            values.layers.insert("Primary".into(), LayerValues::default());
            assert_eq!(TableBinding::new(&table, &values).value(Kind::I, leaf), Some(0));
            for vector in [vec![], vec![f32::NAN], vec![f32::INFINITY]] {
                if layer {
                    values.layers.get_mut("Primary").unwrap().sources.insert("param.Invalid".into(), vector);
                } else {
                    values.params.insert("Invalid".into(), vector);
                }
                assert_eq!(TableBinding::new(&table, &values).value(Kind::I, leaf), None, "{layer} {factors:?}");
            }
        }
    }
}

#[test]
fn invalid_control_attribute_cannot_select_foldable_input() {
    use starbreaker_shadergraph::variant::Unpack;
    let mut consumers = 0;
    for table in tables().unwrap() {
        for (leaf, rule) in &table.material_attributes {
            let Some(control) = &rule.controlled_with else { continue };
            consumers += 1;
            let mut values = MaterialValues::default();
            for vector in [vec![], vec![f32::NAN], vec![f32::INFINITY]] {
                values.attributes.insert(control.clone(), vector);
                let binding = TableBinding::new(&table, &values);
                assert!(binding.live(leaf, None, Unpack::Float).is_err(), "{} {leaf}", table.family);
            }
        }
    }
    assert!(consumers > 0);
}

#[test]
fn absent_attribute_defaults_do_not_replace_empty_or_short_authored_vectors() {
    for table in tables().unwrap() {
        for (leaf, rule) in &table.material_attributes {
            let Some(absent) = &rule.absent else { continue };
            let mut values = MaterialValues::default();
            assert!(
                TableBinding::new(&table, &values).value(Kind::F, leaf).is_some(),
                "{} {leaf}", table.family,
            );
            // A full source name has precedence, including when it is invalid.
            values.attributes.insert(rule.attribute.clone(), Vec::new());
            assert_eq!(TableBinding::new(&table, &values).value(Kind::F, leaf), None, "{} {leaf}", table.family);
            for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                values.attributes.insert(rule.attribute.clone(), vec![bad]);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::F, leaf), None, "{} {leaf}", table.family);
            }
            if let Some((base, index)) = rule.attribute.rsplit_once('.')
                && let Ok(index) = index.parse::<usize>()
            {
                values.attributes.clear();
                values.attributes.insert(base.into(), Vec::new());
                assert_eq!(TableBinding::new(&table, &values).value(Kind::F, leaf), None, "{} {leaf}", table.family);
                // A synthetic vector ending just before the requested component.
                values.attributes.insert(base.into(), vec![absent.value; index]);
                assert_eq!(TableBinding::new(&table, &values).value(Kind::F, leaf), None, "{} {leaf}", table.family);
            }
        }
    }
}
