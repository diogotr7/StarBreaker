//! Shield generators stay out of an export by their item type
//! (`AttachDef.Type`), not by a name: a gun shield is armour (WOR-3537).
use super::*;
use crate::decomposed::texture_container_tests::fixture::archive_with_extra;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::loadout::LoadoutNode;
use starbreaker_datacore::types::{
    CigGuid, DataMapping, Pointer, PropertyDefinition, StringId2, StructDefinition,
};

/// One entity per item type: `Components[SAttachableComponentParams].AttachDef.Type`.
fn database_bytes(item_types: &[&str]) -> Vec<u8> {
    let mut b = DcbBuilder::new();
    let filename = b.add_string1("test.xml");
    for (name, parent, count, first, size) in [
        ("EntityClassDefinition", -1, 1, 0, 8),
        ("Component", -1, 0, 1, 0),
        ("SAttachableComponentParams", 1, 1, 1, 4),
        ("SItemDefinition", -1, 1, 2, 4),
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
    for (name, struct_index, data_type, conversion_type) in
        [("Components", 1, 0x110, 1), ("AttachDef", 3, 0x10, 0), ("Type", 0, 0x0f, 0)]
    {
        let name_offset = b.add_string2(name);
        b.property_defs.push(PropertyDefinition { name_offset, struct_index, data_type, conversion_type, _padding: 0 });
    }
    let count = item_types.len() as u32;
    for (struct_index, struct_count) in [count, 0, count, 0].into_iter().enumerate() {
        b.data_mappings.push(DataMapping { struct_count, struct_index: struct_index as i32 });
    }
    for i in 0..item_types.len() {
        let name_offset = b.add_string2(&format!("EntityClassDefinition.Item{i}"));
        b.records.push(Record {
            name_offset,
            file_name_offset: filename,
            tag_offset: StringId2(-1),
            struct_index: 0,
            id: CigGuid::from_bytes([i as u8 + 1; 16]),
            instance_index: i as u16,
            struct_size: 8,
        });
        b.strong_values.push(Pointer { struct_index: 2, instance_index: i as _ });
        for value in [1, i as i32] {
            b.instance_data.extend_from_slice(&value.to_le_bytes());
        }
    }
    for item_type in item_types {
        let item_type = b.add_string1(item_type);
        b.instance_data.extend_from_slice(&item_type.0.to_le_bytes());
    }
    b.build()
}

/// The names of the items whose geometry stays in the export.
fn kept(items: &[(&str, &str, &str, &str)], include_shields: bool) -> Vec<String> {
    let types: Vec<&str> = items.iter().map(|item| item.0).collect();
    let bytes = database_bytes(&types);
    let db = Database::from_bytes(&bytes).unwrap();
    let nodes: Vec<LoadoutNode> = items
        .iter()
        .zip(db.records())
        .map(|((_, name, port, geometry), record)| LoadoutNode {
            record: *record,
            entity_name: name.to_string(),
            item_port_name: port.to_string(),
            helper_bone_name: None,
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            port_tags: String::new(),
            geometry_tag: None,
            geometry_path: Some(geometry.to_string()),
            material_path: None,
            unpainted: None,
            children: Vec::new(),
        })
        .collect();
    let archive = archive_with_extra(Vec::new());
    let opts = ExportOptions { include_shields, ..Default::default() };
    resolve_children(&db, &archive.p4k, &nodes, &opts, &HashSet::new())
        .into_iter()
        .filter(|node| node.geometry_path.is_some())
        .map(|node| node.entity_name)
        .collect()
}

#[test]
fn the_item_type_and_not_the_name_marks_a_shield_generator() {
    let items = [
        ("Misc", "Suit_Gun_Shield", "weapon_left", "Test/gun_shield.cgf"),
        ("Misc", "Plate", "hardpoint_shield_cover", "Test/shields/plate.cgf"),
        ("Shield", "SHLD_Generator", "hardpoint_shield_generator", "Test/shields/generator.cgf"),
        ("Shield", "Generator", "hardpoint_a", "Test/generator.cgf"),
        ("ShieldController", "Controller", "hardpoint_b", "Test/controller.cgf"),
    ];
    assert_eq!(kept(&items, false), ["Suit_Gun_Shield", "Plate"]);
    assert_eq!(kept(&items, true).len(), items.len(), "--include-shields keeps the generators");
}
