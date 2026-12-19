//! Check legacy Unp4k tag spelling and the original DataCore name attribute.

use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::types::{CigGuid, DataMapping, Record, StringId2, StructDefinition};
use starbreaker_datacore::{Database, export};

fn xml(name: &str) -> String {
    let mut builder = DcbBuilder::new();
    let record_name = builder.add_string2(name);
    let struct_name = builder.add_string2("Fixture");
    let file = builder.add_string1("fixture.xml");
    builder.struct_defs.push(StructDefinition {
        name_offset: struct_name,
        parent_type_index: -1,
        attribute_count: 0,
        first_attribute_index: 0,
        struct_size: 0,
    });
    builder.data_mappings.push(DataMapping {
        struct_index: 0,
        struct_count: 1,
    });
    builder.records.push(Record {
        name_offset: record_name,
        file_name_offset: file,
        tag_offset: StringId2(-1),
        struct_index: 0,
        id: CigGuid::EMPTY,
        instance_index: 0,
        struct_size: 0,
    });
    let bytes = builder.build();
    let db = Database::from_bytes(&bytes).unwrap();
    String::from_utf8(export::to_unp4k_xml(&db, &db.records()[0]).unwrap()).unwrap()
}

#[test]
fn original_names_are_written_even_when_no_cleanup_is_needed() {
    for name in ["EntityClassDefinition.Plain", "EntityClassDefinition.A_B"] {
        let output = xml(name);
        assert!(output.starts_with(&format!("<{name} ")), "{output}");
        assert!(
            output.contains(&format!("__recordName=\"{name}\"")),
            "{output}"
        );
    }
}

#[test]
fn legacy_tags_remain_unchanged_and_original_names_are_escaped() {
    for (name, clean, escaped) in [
        (
            "EntityClassDefinition.A-B",
            "EntityClassDefinition.A_B",
            "EntityClassDefinition.A-B",
        ),
        (
            "EntityClassDefinition.\u{5EA7}\u{6905}",
            "EntityClassDefinition.__",
            "EntityClassDefinition.\u{5EA7}\u{6905}",
        ),
        (
            "EntityClassDefinition.A B",
            "EntityClassDefinition.A_B",
            "EntityClassDefinition.A B",
        ),
        (
            "MissionOrganization.A&B",
            "MissionOrganization.A_B",
            "MissionOrganization.A&amp;B",
        ),
        (
            "StarMapObject.A'B",
            "StarMapObject.A_B",
            "StarMapObject.A&apos;B",
        ),
        (
            "EntityClassDefinition.\u{6D4B} \u{8BD5}",
            "EntityClassDefinition.___",
            "EntityClassDefinition.\u{6D4B} \u{8BD5}",
        ),
        ("Thing:Unbound", "Thing_Unbound", "Thing:Unbound"),
    ] {
        let output = xml(name);
        assert!(
            output.starts_with(&format!("<{clean} ")),
            "{name}: {output}"
        );
        assert!(
            output.contains(&format!("__recordName=\"{escaped}\"")),
            "{name}: {output}"
        );
        let mut reader = quick_xml::Reader::from_str(&output);
        let quick_xml::events::Event::Empty(element) = reader.read_event().unwrap() else {
            panic!("expected an empty record element: {output}");
        };
        let attribute = element.try_get_attribute("__recordName").unwrap().unwrap();
        assert_eq!(quick_xml::escape::unescape(&attribute.value).unwrap(), name);
    }
}

#[test]
fn cleaned_collisions_remain_distinguishable_by_original_name() {
    let a = xml("EntityClassDefinition.A B");
    let b = xml("EntityClassDefinition.A&B");
    assert!(a.starts_with("<EntityClassDefinition.A_B "));
    assert!(b.starts_with("<EntityClassDefinition.A_B "));
    assert!(a.contains("__recordName=\"EntityClassDefinition.A B\""));
    assert!(b.contains("__recordName=\"EntityClassDefinition.A&amp;B\""));
}
