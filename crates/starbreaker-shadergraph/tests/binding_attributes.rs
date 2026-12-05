//! Regressions for absent defaults versus present attributes without a value.

use starbreaker_shadergraph::binding::{MaterialValues, TableBinding, tables};
use starbreaker_shadergraph::graph::Kind;
use starbreaker_shadergraph::variant::Binding;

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
