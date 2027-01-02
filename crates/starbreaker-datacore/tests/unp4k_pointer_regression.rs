//! Regression tests for full-width DataCore pointer indices in unp4k XML.
//!
//! Fixtures contain distinct child values on both sides of the 65535 boundary.

use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::types::{
    CigGuid, DataMapping, Pointer, PropertyDefinition, Record, StringId2, StructDefinition,
};
use starbreaker_datacore::{Database, error::ExportError, export};

const CHILD_COUNT: i32 = 66810;

#[derive(Clone, Copy, Debug)]
enum Shape {
    StrongScalar,
    WeakScalar,
    StrongArray,
    WeakArray,
}

fn fixture(shape: Shape, struct_index: i32, instance_index: i32) -> Vec<u8> {
    let mut b = DcbBuilder::new();
    let file = b.add_string1("pointer-test.xml");
    let parent = b.add_string2("Parent");
    let child = b.add_string2("Child");
    let link = b.add_string2("link");
    let value = b.add_string2("value");
    b.struct_defs.push(StructDefinition {
        name_offset: parent,
        parent_type_index: -1,
        attribute_count: 1,
        first_attribute_index: 0,
        struct_size: 8,
    });
    b.struct_defs.push(StructDefinition {
        name_offset: child,
        parent_type_index: -1,
        attribute_count: 1,
        first_attribute_index: 1,
        struct_size: 4,
    });
    let (data_type, conversion_type) = match shape {
        Shape::StrongScalar => (0x110, 0),
        Shape::WeakScalar => (0x210, 0),
        Shape::StrongArray => (0x110, 1),
        Shape::WeakArray => (0x210, 1),
    };
    b.property_defs.push(PropertyDefinition {
        name_offset: link,
        struct_index: 1,
        data_type,
        conversion_type,
        _padding: 0,
    });
    b.property_defs.push(PropertyDefinition {
        name_offset: value,
        struct_index: 0,
        data_type: 4,
        conversion_type: 0,
        _padding: 0,
    });
    b.data_mappings.push(DataMapping {
        struct_index: 0,
        struct_count: 1,
    });
    b.data_mappings.push(DataMapping {
        struct_index: 1,
        struct_count: CHILD_COUNT as u32,
    });
    b.records.push(Record {
        name_offset: parent,
        file_name_offset: file,
        tag_offset: StringId2(-1),
        struct_index: 0,
        id: CigGuid::EMPTY,
        instance_index: 0,
        struct_size: 8,
    });
    let ptr = Pointer {
        struct_index,
        instance_index,
    };
    match shape {
        Shape::StrongScalar | Shape::WeakScalar => {
            b.instance_data
                .extend_from_slice(&struct_index.to_le_bytes());
            b.instance_data
                .extend_from_slice(&instance_index.to_le_bytes());
        }
        Shape::StrongArray | Shape::WeakArray => {
            b.instance_data.extend_from_slice(&1i32.to_le_bytes());
            b.instance_data.extend_from_slice(&0i32.to_le_bytes());
            match shape {
                Shape::StrongArray => b.strong_values.push(ptr),
                _ => b.weak_values.push(ptr),
            }
        }
    }
    for i in 0..CHILD_COUNT {
        b.instance_data.extend_from_slice(&i.to_le_bytes());
    }
    b.build()
}

fn export_xml(bytes: &[u8]) -> Result<String, ExportError> {
    let db = Database::from_bytes(bytes).unwrap();
    export::to_unp4k_xml(&db, &db.records()[0]).map(|v| String::from_utf8(v).unwrap())
}

fn assert_index(shape: Shape, index: i32) {
    let xml = export_xml(&fixture(shape, 1, index)).unwrap();
    let expected = match shape {
        Shape::WeakScalar => format!("Child[{index:04X}]"),
        _ => format!("value=\"{index}\""),
    };
    assert!(
        xml.contains(&expected),
        "{shape:?}, index={index}, expected {expected}, got {xml}"
    );
}

#[test]
fn low_boundary_all_shapes() {
    for shape in [
        Shape::StrongScalar,
        Shape::WeakScalar,
        Shape::StrongArray,
        Shape::WeakArray,
    ] {
        assert_index(shape, 65535);
    }
}

#[test]
fn strong_scalar_full_width() {
    assert_index(Shape::StrongScalar, 65536);
    assert_index(Shape::StrongScalar, 66809);
}
#[test]
fn weak_scalar_full_width() {
    assert_index(Shape::WeakScalar, 65536);
    assert_index(Shape::WeakScalar, 66809);
}
#[test]
fn strong_array_full_width() {
    assert_index(Shape::StrongArray, 65536);
    assert_index(Shape::StrongArray, 66809);
}
#[test]
fn weak_array_full_width() {
    assert_index(Shape::WeakArray, 65536);
    assert_index(Shape::WeakArray, 66809);
}

#[test]
fn nulls_do_not_dereference() {
    for shape in [
        Shape::StrongScalar,
        Shape::WeakScalar,
        Shape::StrongArray,
        Shape::WeakArray,
    ] {
        let xml = export_xml(&fixture(shape, -1, -1)).unwrap();
        assert!(!xml.contains("Child["));
        assert!(!xml.contains("<Child"));
    }
}
