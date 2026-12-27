//! Synthetic materialized loadout trees exercising per-port default inheritance.

use super::{EntityIndex, collect_entries_recursive};
use crate::database::Database;
use crate::dcb_builder::DcbBuilder;
use crate::query::value::Value;
use crate::types::{CigGuid, Record, StringId2, StructDefinition};

fn object(kind: &'static str, fields: Vec<(&'static str, Value<'static>)>) -> Value<'static> {
    Value::Object {
        type_name: kind,
        fields,
        record_id: None,
    }
}

fn loadout(entries: Vec<Value<'static>>) -> Value<'static> {
    object(
        "SItemPortLoadoutManualParams",
        vec![("entries", Value::Array(entries))],
    )
}

fn entry(
    port: &'static str,
    entity: Option<Value<'static>>,
    nested: Option<Value<'static>>,
) -> Value<'static> {
    let mut fields = vec![("itemPortName", Value::String(port))];
    if let Some(entity) = entity {
        fields.push(("entityClassReference", entity));
    }
    if let Some(nested) = nested {
        fields.push(("loadout", nested));
    }
    object("LoadoutEntry", fields)
}

fn item(name: &'static str, nested: Option<Value<'static>>) -> Value<'static> {
    let geom = object("Geometry", vec![("path", Value::String("synthetic.cgf"))]);
    let mut components = vec![object(
        "SGeometryResourceParams",
        vec![(
            "Geometry",
            object(
                "Node",
                vec![("Geometry", object("Data", vec![("Geometry", geom)]))],
            ),
        )],
    )];
    if let Some(nested) = nested {
        components.push(object(
            "SEntityComponentDefaultLoadoutParams",
            vec![("loadout", nested)],
        ));
    }
    object(
        "EntityClassDefinition",
        vec![
            ("className", Value::String(name)),
            ("Components", Value::Array(components)),
        ],
    )
}

/// One unrelated record satisfies the resolver's placeholder for inline items.
fn fixture_dcb() -> Vec<u8> {
    let mut builder = DcbBuilder::new();
    let struct_name = builder.add_string2("EntityClassDefinition");
    builder.struct_defs.push(StructDefinition {
        name_offset: struct_name,
        parent_type_index: -1,
        attribute_count: 0,
        first_attribute_index: 0,
        struct_size: 0,
    });
    let name_offset = builder.add_string2("EntityClassDefinition.placeholder");
    let file_name_offset = builder.add_string1("synthetic.xml");
    builder.records.push(Record {
        name_offset,
        file_name_offset,
        tag_offset: StringId2(-1),
        struct_index: 0,
        id: CigGuid::from_bytes([1; 16]),
        instance_index: 0,
        struct_size: 0,
    });
    builder.build()
}

#[test]
fn nested_entries_override_defaults_port_by_port() {
    let bytes = fixture_dcb();
    let db = Database::from_bytes(&bytes).unwrap();
    let index = EntityIndex::new(&db);
    let defaults = loadout(vec![
        entry("optic", Some(item("default_optic", None)), None),
        entry("barrel", Some(item("default_barrel", None)), None),
        entry("grip", Some(item("default_grip", None)), None),
    ]);
    let nested = loadout(vec![
        entry("OPTIC", Some(item("explicit_optic", None)), None),
        entry("barrel", None, None),
    ]);
    let tree = loadout(vec![entry(
        "mount",
        Some(item("base", Some(defaults))),
        Some(nested),
    )]);
    let mut nodes = Vec::new();
    collect_entries_recursive(&index, &tree, &mut nodes, 0);
    let children: Vec<_> = nodes[0]
        .children
        .iter()
        .map(|n| (n.item_port_name.as_str(), n.entity_name.as_str()))
        .collect();
    assert_eq!(
        children,
        [("OPTIC", "explicit_optic"), ("grip", "default_grip")]
    );
}
