//! An attached item keeps its class default loadout on each port that the ship
//! entry does not name; the ship entry wins on the ports that it names.
use starbreaker_datacore::Database;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::loadout::{EntityIndex, LoadoutNode, resolve_loadout_indexed};
use starbreaker_datacore::types::{
    CigGuid, DataMapping, PropertyDefinition, Record, StringId2, StructDefinition,
};

/// `(port, class, nested loadout)`; the nested index points into the loadout list.
type Entry = (&'static str, &'static str, Option<usize>);

/// Entity `i` has loadout `i` as its default; later loadouts are nested ones.
fn database(entities: &[&str], loadouts: &[&[Entry]]) -> Vec<u8> {
    let mut b = DcbBuilder::new();
    let filename = b.add_string1("test.xml");
    // Entity.Components[] -> DefaultLoadoutParams.loadout -> Manual.entries[] -> Entry
    for (name, parent, count, first, size) in [
        ("EntityClassDefinition", -1, 1, 0, 8),
        ("Component", -1, 0, 1, 0),
        ("SEntityComponentDefaultLoadoutParams", 1, 1, 1, 8),
        ("SItemPortLoadoutManualParams", -1, 1, 2, 8),
        ("SItemPortLoadoutEntryParams", -1, 3, 3, 16),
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
        ("loadout", 3, 0x110, 0),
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
    let entry_count: usize = loadouts.iter().map(|entries| entries.len()).sum();
    for (struct_index, count) in [entities.len(), 0, entities.len(), loadouts.len(), entry_count].into_iter().enumerate() {
        b.data_mappings.push(DataMapping { struct_count: count as u32, struct_index: struct_index as i32 });
    }
    let put = |b: &mut DcbBuilder, value: i32| b.instance_data.extend_from_slice(&value.to_le_bytes());
    for (i, name) in entities.iter().enumerate() {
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
        b.strong_values.push(starbreaker_datacore::types::Pointer { struct_index: 2, instance_index: i as _ });
        put(&mut b, 1);
        put(&mut b, i as i32);
    }
    for i in 0..entities.len() {
        put(&mut b, 3);
        put(&mut b, i as i32);
    }
    let mut first = 0;
    for entries in loadouts {
        put(&mut b, entries.len() as i32);
        put(&mut b, first);
        first += entries.len() as i32;
    }
    for (port, class, nested) in loadouts.iter().copied().flatten() {
        let (port, class) = (b.add_string1(port), b.add_string1(class));
        put(&mut b, port.0);
        put(&mut b, class.0);
        put(&mut b, if nested.is_some() { 3 } else { -1 });
        put(&mut b, nested.map_or(-1, |index| index as i32));
    }
    b.build()
}

fn tree(nodes: &[LoadoutNode]) -> String {
    let parts: Vec<String> = nodes
        .iter()
        .map(|node| match node.children.as_slice() {
            [] => format!("{}={}", node.item_port_name, node.entity_name),
            children => format!("{}={}({})", node.item_port_name, node.entity_name, tree(children)),
        })
        .collect();
    parts.join(" ")
}

const ENTITIES: &[&str] = &["Ship", "Turret", "Gun", "Barrel", "OtherGun"];
const LOADOUTS: &[&[Entry]] = &[
    &[("front", "Turret", None), ("rear", "Turret", Some(5))],
    &[("left", "Gun", None), ("right", "Gun", None), ("top", "Gun", None)],
    &[("bar", "Barrel", None)],
    &[],
    &[],
    // The ship's own entry for the rear turret: another gun, and one empty port.
    &[("Left", "OtherGun", None), ("right", "", None)],
];

#[test]
fn named_items_keep_their_default_parts_and_the_ship_entry_wins() {
    let data = database(ENTITIES, LOADOUTS);
    let db = Database::from_bytes(&data).unwrap();
    let idx = EntityIndex::new(&db);
    let ship = resolve_loadout_indexed(&idx, idx.find_record("Ship").unwrap());
    assert_eq!(
        tree(&ship.root.children),
        "front=Turret(left=Gun(bar=Barrel) right=Gun(bar=Barrel) top=Gun(bar=Barrel)) \
         rear=Turret(Left=OtherGun top=Gun(bar=Barrel))"
    );
}

#[test]
fn an_addition_fills_only_a_port_the_loadout_leaves_out() {
    let data = database(ENTITIES, LOADOUTS);
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let ship = idx.find_record("Turret").unwrap();
    assert!(idx.insert_loadout_addition(ship, "bottom", "Gun"));
    assert!(!idx.insert_loadout_addition(ship, "BOTTOM", "Gun"), "one addition per port");
    assert!(!idx.insert_loadout_addition(ship, "back", "Unknown"));
    assert!(idx.insert_loadout_addition(ship, "Top", "OtherGun"));
    let turret = resolve_loadout_indexed(&idx, ship);
    assert_eq!(
        tree(&turret.root.children),
        "left=Gun(bar=Barrel) right=Gun(bar=Barrel) top=Gun(bar=Barrel) bottom=Gun(bar=Barrel)"
    );
}
