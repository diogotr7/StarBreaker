//! A SubGeometry variant whose mesh has no file must not replace a default mesh
//! that has one.
use starbreaker_datacore::Database;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::loadout::{
    EntityIndex, LoadoutNode, resolve_loadout_with_vehicle_port_flags,
};
use starbreaker_datacore::types::{
    CigGuid, DataMapping, Pointer, PropertyDefinition, Record, StringId2, StructDefinition,
};

/// `Ship` has an `Engine` on `mount`; `Carrier` has one on `hardpoint_lower`.
/// The engine is `default.cga` with a `lower` variant, `lower.cga`.
fn database() -> Vec<u8> {
    const ENTITIES: [&str; 3] = ["Ship", "Carrier", "Engine"];
    let mut b = DcbBuilder::new();
    let filename = b.add_string1("test.xml");
    for (name, parent, count, first, size) in [
        ("EntityClassDefinition", -1, 1, 0, 8),
        ("Component", -1, 0, 1, 0),
        ("SEntityComponentDefaultLoadoutParams", 1, 1, 1, 8),
        ("SItemPortLoadoutManualParams", -1, 1, 2, 8),
        ("SItemPortLoadoutEntryParams", -1, 2, 3, 8),
        ("SGeometryResourceParams", 1, 1, 5, 20),
        ("SGeometryNodeParams", -1, 3, 6, 20),
        ("SGeometryDataParams", -1, 2, 9, 8),
        ("GlobalResourceBase", -1, 1, 11, 4),
    ] {
        let name_offset = b.add_string2(name);
        b.struct_defs.push(StructDefinition {
            name_offset,
            parent_type_index: parent,
            attribute_count: count,
            first_attribute_index: first,
            struct_size: size,
        });
    }
    for (name, struct_index, data_type, conversion_type) in [
        ("Components", 1, 0x110, 1),
        ("loadout", 3, 0x110, 0),
        ("entries", 4, 0x10, 1),
        ("itemPortName", 0, 0x0a, 0),
        ("entityClassName", 0, 0x0a, 0),
        ("Geometry", 6, 0x10, 0),
        ("Geometry", 7, 0x10, 0),
        ("SubGeometry", 6, 0x10, 1),
        ("Tags", 0, 0x0a, 0),
        ("Geometry", 8, 0x10, 0),
        ("Material", 8, 0x10, 0),
        ("path", 0, 0x0a, 0),
    ] {
        let name_offset = b.add_string2(name);
        b.property_defs.push(PropertyDefinition {
            name_offset,
            struct_index,
            data_type,
            conversion_type,
            _padding: 0,
        });
    }
    for (struct_index, struct_count) in [3, 0, 3, 3, 2, 3, 1, 0, 0].into_iter().enumerate() {
        b.data_mappings.push(DataMapping { struct_count, struct_index: struct_index as i32 });
    }
    let mut data: Vec<i32> = Vec::new();
    for (i, name) in ENTITIES.iter().enumerate() {
        let name_offset = b.add_string2(&format!("EntityClassDefinition.{name}"));
        b.records.push(Record {
            name_offset,
            file_name_offset: filename,
            tag_offset: StringId2(-1),
            struct_index: 0,
            id: CigGuid::from_bytes([i as u8 + 1; 16]),
            instance_index: i as u16,
            struct_size: 8,
        });
        for struct_index in [2, 5] {
            b.strong_values.push(Pointer { struct_index, instance_index: i as _ });
        }
        data.extend([2, i as i32 * 2]); // Components: count, first
    }
    for i in 0..3 {
        data.extend([3, i]); // loadout pointer
    }
    data.extend([1, 0, 1, 1, 0, 0]); // entries: count, first
    for text in ["mount", "Engine", "hardpoint_lower", "Engine"] {
        data.push(b.add_string1(text).0);
    }
    // Geometry nodes: mesh, material, SubGeometry count and first, tags. The three
    // components come first, then the variant.
    for (mesh, material, variants, tags) in [
        ("", "", 0, ""),
        ("", "", 0, ""),
        ("default.cga", "default.mtl", 1, ""),
        ("lower.cga", "lower.mtl", 0, "lower"),
    ] {
        data.extend([b.add_string1(mesh).0, b.add_string1(material).0, variants, 0, b.add_string1(tags).0]);
    }
    b.instance_data = data.into_iter().flat_map(i32::to_le_bytes).collect();
    b.build()
}

fn paths(node: &LoadoutNode) -> (&str, &str) {
    (node.geometry_path.as_deref().unwrap(), node.material_path.as_deref().unwrap())
}

#[test]
fn a_variant_without_a_file_keeps_the_default_mesh() {
    let data = database();
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let ship = idx.find_record("Ship").unwrap();
    assert!(idx.insert_loadout_addition(ship, "extra", "Carrier", [0.0; 3]));

    let default = ("default.cga", "default.mtl");
    let variant = ("lower.cga", "lower.mtl");
    for (files, expected) in [
        (&["default.cga"][..], default),
        (&["default.cga", "lower.cga"], variant),
        (&["lower.cga"], variant),
        // Nothing to keep: the authored choice stands.
        (&[], variant),
    ] {
        let tree = resolve_loadout_with_vehicle_port_flags(
            &idx,
            ship,
            |_, port, _| (true, (port == "mount").then(|| "uneditable lower".to_owned())),
            &|path| files.contains(&path),
        );
        let [engine, carrier] = tree.root.children.as_slice() else { panic!("two ports") };
        assert_eq!(paths(engine), expected, "port flags, files {files:?}");
        assert_eq!(paths(&carrier.children[0]), expected, "port name in an addition, files {files:?}");
    }
}
