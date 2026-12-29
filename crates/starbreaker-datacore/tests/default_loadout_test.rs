//! An attached item keeps its class default loadout on each port that the ship
//! entry does not name; the ship entry wins on the ports that it names. An entry
//! that names one item and references another attaches the named one, unless only
//! the referenced one fits. A port that no loadout names holds the item that the
//! port itself names (`SItemPortDef.defaultItem`).
use starbreaker_datacore::Database;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::loadout::{EntityIndex, LoadoutNode, resolve_loadout_indexed};
use starbreaker_datacore::loadout_repairs::{
    LoadoutAdditionEntry, LoadoutAliasEntry, LoadoutRepairs, insert_addition, insert_alias,
};
use starbreaker_datacore::types::{
    CigGuid, DataMapping, PropertyDefinition, Record, StringId2, StructDefinition,
};

/// `(port, class, nested loadout)`; the nested index points into the loadout list.
/// The class `"Gun|Mount"` has the name `Gun` and a reference to `Mount`.
type Entry = (&'static str, &'static str, Option<usize>);

/// `(attachment type, [(item port, accepted type)])`
/// The accepted type `"WeaponGun|Gun"` also gives the port the default item `Gun`.
type Item = (&'static str, &'static [(&'static str, &'static str)]);

fn database(entities: &[&str], loadouts: &[&[Entry]]) -> Vec<u8> {
    database_with_ports(entities, loadouts, &vec![("", &[][..]); entities.len()])
}

/// Entity `i` has loadout `i` as its default; later loadouts are nested ones.
/// Entity `i` has the type and the item ports of `items[i]`.
fn database_with_ports(entities: &[&str], loadouts: &[&[Entry]], items: &[Item]) -> Vec<u8> {
    let mut b = DcbBuilder::new();
    let filename = b.add_string1("test.xml");
    // Entity.Components[] -> DefaultLoadoutParams.loadout -> Manual.entries[] -> Entry
    //                     -> AttachableParams.AttachDef.Type
    //                     -> PortContainer.Ports[].Types[].Type
    //                                             .defaultItem.entityClass
    //                                             .AttachmentImplementation.Helper.Helper.Name
    for (name, parent, count, first, size) in [
        ("EntityClassDefinition", -1, 1, 0, 8),
        ("Component", -1, 0, 1, 0),
        ("SEntityComponentDefaultLoadoutParams", 1, 1, 1, 8),
        ("SItemPortLoadoutManualParams", -1, 1, 2, 8),
        ("SItemPortLoadoutEntryParams", -1, 4, 3, 36),
        ("SAttachableComponentParams", 1, 1, 7, 4),
        ("SItemDefinition", -1, 1, 8, 4),
        ("SItemPortContainerComponentParams", 1, 1, 9, 8),
        ("SItemPortDef", -1, 4, 10, 36),
        ("SItemPortDefTypes", -1, 1, 14, 4),
        ("SItemPortDefaultItemDef", -1, 1, 15, 20),
        ("SItemPortDefAttachmentImplementationBone", -1, 1, 16, 4),
        ("SItemPortDefHelperNode", -1, 1, 17, 4),
        ("SItemPortDefHelper", -1, 1, 18, 4),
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
        ("entityClassReference", 0, 0x310, 0),
        ("AttachDef", 6, 0x10, 0),
        ("Type", 0, 0x0f, 0),
        ("Ports", 8, 0x10, 1),
        ("Name", 0, 0x0a, 0),
        ("Types", 9, 0x10, 1),
        ("defaultItem", 10, 0x10, 0),
        ("AttachmentImplementation", 11, 0x10, 0),
        ("Type", 0, 0x0f, 0),
        ("entityClass", 0, 0x310, 0),
        ("Helper", 12, 0x10, 0),
        ("Helper", 13, 0x10, 0),
        ("Name", 0, 0x0a, 0),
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
    let port_count: usize = items.iter().map(|(_, ports)| ports.len()).sum();
    let count = entities.len();
    let counts = [count, 0, count, loadouts.len(), entry_count, count, 0, count, port_count, port_count, 0, 0, 0, 0];
    for (struct_index, count) in counts.into_iter().enumerate() {
        b.data_mappings.push(DataMapping { struct_count: count as u32, struct_index: struct_index as i32 });
    }
    let put = |b: &mut DcbBuilder, value: i32| b.instance_data.extend_from_slice(&value.to_le_bytes());
    // Record GUIDs are `[index + 1; 16]`; the zero GUID is the null reference.
    let put_reference = |b: &mut DcbBuilder, name: &str| {
        let target = entities.iter().position(|entity| *entity == name);
        put(b, target.map_or(-1, |index| index as i32));
        b.instance_data.extend_from_slice(&[target.map_or(0, |index| index as u8 + 1); 16]);
    };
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
        for struct_index in [2, 5, 7] {
            b.strong_values.push(starbreaker_datacore::types::Pointer { struct_index, instance_index: i as _ });
        }
        put(&mut b, 3);
        put(&mut b, 3 * i as i32);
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
        let (class, reference) = class.split_once('|').unwrap_or((class, ""));
        let (port, class) = (b.add_string1(port), b.add_string1(class));
        put(&mut b, port.0);
        put(&mut b, class.0);
        put(&mut b, if nested.is_some() { 3 } else { -1 });
        put(&mut b, nested.map_or(-1, |index| index as i32));
        put_reference(&mut b, reference);
    }
    for (item_type, _) in items {
        let item_type = b.add_string1(item_type);
        put(&mut b, item_type.0);
    }
    let mut first = 0;
    for (_, ports) in items {
        put(&mut b, ports.len() as i32);
        put(&mut b, first);
        first += ports.len() as i32;
    }
    let ports = || items.iter().flat_map(|(_, ports)| ports.iter());
    for (i, (port, accepted)) in ports().enumerate() {
        let (port, helper) = (b.add_string1(port), b.add_string1(&format!("$slot_{port}")));
        put(&mut b, port.0);
        put(&mut b, 1);
        put(&mut b, i as i32);
        put_reference(&mut b, accepted.split_once('|').map_or("", |(_, default_item)| default_item));
        put(&mut b, helper.0);
    }
    for (_, accepted) in ports() {
        let accepted = b.add_string1(accepted.split('|').next().unwrap());
        put(&mut b, accepted.0);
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
fn a_reference_to_another_item_wins_only_when_the_named_item_does_not_fit() {
    let data = database_with_ports(
        &["Ship", "Gun", "ShipGun", "Mount", "Missile"],
        &[
            &[
                // The nested entry fills a port that only the mount has.
                ("wing", "Gun|Mount", Some(5)),
                // Both items fit: the name is the ship's own variant.
                ("nose", "ShipGun|Gun", None),
                // The mount's port takes guns only.
                ("tail", "Mount", Some(6)),
            ],
            &[],
            &[],
            &[],
            &[],
            &[("Class_2", "Gun", None)],
            &[("class_2", "Missile|Gun", None)],
        ],
        &[
            ("Vehicle", &[]),
            ("WeaponGun", &[("barrel", "Barrel")]),
            ("WeaponGun", &[("barrel", "Barrel")]),
            ("Turret", &[("class_2", "WeaponGun")]),
            ("Missile", &[]),
        ],
    );
    let db = Database::from_bytes(&data).unwrap();
    let idx = EntityIndex::new(&db);
    let ship = resolve_loadout_indexed(&idx, idx.find_record("Ship").unwrap());
    assert_eq!(
        tree(&ship.root.children),
        "wing=Mount(Class_2=Gun) nose=ShipGun tail=Mount(class_2=Gun)"
    );
}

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
fn a_port_that_no_loadout_names_holds_its_default_item() {
    let petals: Item = ("Thruster", &[("Petal_1", "Misc|Petal"), ("petal_2", "Misc|Petal"), ("petal_3", "Misc|Petal"), ("fuel", "Misc")]);
    let data = database_with_ports(
        &["Ship", "Engine", "Petal", "OtherPetal"],
        &[
            // The ship fills port 2 of the first engine, and leaves port 3 empty.
            &[("left", "Engine", Some(4)), ("right", "Engine", None)],
            // The engine's own loadout leaves port 1 empty.
            &[("petal_1", "", None)],
            &[],
            &[],
            &[("Petal_2", "OtherPetal", None), ("Petal_3", "", None)],
        ],
        &[("Vehicle", &[("nose", "Misc|Petal")]), petals, ("Misc", &[]), ("Misc", &[])],
    );
    let db = Database::from_bytes(&data).unwrap();
    let idx = EntityIndex::new(&db);
    let ship = resolve_loadout_indexed(&idx, idx.find_record("Ship").unwrap());
    assert_eq!(
        tree(&ship.root.children),
        "left=Engine(Petal_2=OtherPetal) right=Engine(petal_2=Petal petal_3=Petal) nose=Petal"
    );
}

/// The ports of an item can reference items that reference further items, so the
/// whole graph is far larger than the item. The port's own data is still read.
#[test]
fn a_port_keeps_its_helper_when_its_items_reference_a_large_graph() {
    const PORTS: &[(&str, &str)] = &[
        ("a", "Misc|A"), ("b", "Misc|B"), ("c", "Misc|C"), ("d", "Misc|D"),
        ("e", "Misc|E"), ("f", "Misc|F"), ("g", "Misc|G"), ("h", "Misc|H"),
    ];
    // Every port is named as empty, so the loadout tree itself stays small.
    const EMPTY: &[Entry] = &[
        ("a", "", None), ("b", "", None), ("c", "", None), ("d", "", None),
        ("e", "", None), ("f", "", None), ("g", "", None), ("h", "", None),
    ];
    let mut loadouts = [EMPTY; 10];
    loadouts[0] = &[("a", "Panel", None), ("b", "", None), ("c", "", None), ("d", "", None),
        ("e", "", None), ("f", "", None), ("g", "", None), ("h", "", None)];
    loadouts[9] = &[];
    let mut items = [("Misc", PORTS); 10];
    items[9] = ("Misc", &[]);
    let data = database_with_ports(
        &["Door", "A", "B", "C", "D", "E", "F", "G", "H", "Panel"], &loadouts, &items,
    );
    let db = Database::from_bytes(&data).unwrap();
    let idx = EntityIndex::new(&db);
    let door = resolve_loadout_indexed(&idx, idx.find_record("Door").unwrap());
    assert_eq!(tree(&door.root.children), "a=Panel");
    assert_eq!(door.root.children[0].helper_bone_name.as_deref(), Some("$slot_a"));
}

#[test]
fn a_default_item_that_holds_itself_ends() {
    let data = database_with_ports(&["Chain"], &[&[]], &[("Misc", &[("next", "Misc|Chain")])]);
    let db = Database::from_bytes(&data).unwrap();
    let idx = EntityIndex::new(&db);
    let chain = resolve_loadout_indexed(&idx, idx.find_record("Chain").unwrap());
    assert_eq!(tree(&chain.root.children).matches("next=Chain").count(), 8);
}

#[test]
fn an_addition_fills_only_a_port_the_loadout_leaves_out() {
    let data = database(ENTITIES, LOADOUTS);
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let ship = idx.find_record("Turret").unwrap();
    assert!(idx.insert_loadout_addition(ship, "bottom", "Gun", [0.0; 3]));
    assert!(!idx.insert_loadout_addition(ship, "BOTTOM", "Gun", [0.0; 3]), "one addition per port");
    assert!(!idx.insert_loadout_addition(ship, "back", "Unknown", [0.0; 3]));
    assert!(idx.insert_loadout_addition(ship, "Top", "OtherGun", [0.0; 3]));
    let turret = resolve_loadout_indexed(&idx, ship);
    assert_eq!(
        tree(&turret.root.children),
        "left=Gun(bar=Barrel) right=Gun(bar=Barrel) top=Gun(bar=Barrel) bottom=Gun(bar=Barrel)"
    );
}

#[test]
fn a_replacement_takes_a_port_the_loadout_fills() {
    let data = database(ENTITIES, LOADOUTS);
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let ship = idx.find_record("Turret").unwrap();
    assert!(idx.insert_loadout_replacement(ship, "TOP", "Barrel"));
    assert!(!idx.insert_loadout_addition(ship, "top", "Gun", [0.0; 3]), "a later entry does not undo it");
    assert!(idx.insert_loadout_replacement(ship, "bottom", "Barrel"), "an empty port is fine too");
    let turret = resolve_loadout_indexed(&idx, ship);
    assert_eq!(
        tree(&turret.root.children),
        "left=Gun(bar=Barrel) right=Gun(bar=Barrel) TOP=Barrel bottom=Barrel",
        "the old item goes with everything on it"
    );
}

#[test]
fn an_addition_cannot_attach_an_entity_to_itself() {
    let data = database(ENTITIES, LOADOUTS);
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let gun = idx.find_record("Gun").unwrap();
    assert!(!idx.insert_loadout_addition(gun, "bottom", "gUN", [0.0; 3]));
    assert_eq!(tree(&resolve_loadout_indexed(&idx, gun).root.children), "bar=Barrel");
}

#[test]
fn additions_cannot_attach_an_entity_to_itself_through_other_items() {
    let data = database(&["Ship", "Pod", "Gun"], &[&[], &[], &[]]);
    let db = Database::from_bytes(&data).unwrap();
    let mut idx = EntityIndex::new(&db);
    let [ship, pod, gun] = ["Ship", "Pod", "Gun"].map(|name| idx.find_record(name).unwrap());
    assert!(idx.insert_loadout_addition(ship, "side", "Pod", [0.0; 3]));
    let two = idx.insert_loadout_addition(pod, "back", "Ship", [0.0; 3]);
    assert_eq!(tree(&resolve_loadout_indexed(&idx, ship).root.children), "side=Pod");
    assert!(!two, "the ship and the pod add each other");

    assert!(idx.insert_loadout_addition(pod, "top", "Gun", [0.0; 3]), "a chain that ends is fine");
    let three = idx.insert_loadout_addition(gun, "bar", "ship", [0.0; 3]);
    assert_eq!(tree(&resolve_loadout_indexed(&idx, ship).root.children), "side=Pod(top=Gun)");
    assert!(!three, "ship, pod, gun, ship");
    let reason = insert_addition(&mut idx, gun, "bar", "Ship", [0.0; 3]).unwrap_err();
    assert!(reason.contains("itself"), "{reason}");
}

#[test]
fn repairs_are_used_only_where_the_data_needs_them() {
    // The ship asks for "Turret2" and "Lost", which do not exist.
    let data = database(
        &["Ship", "Turret", "Gun"],
        &[&[("front", "Turret2", None), ("rear", "Lost", None), ("top", "Gun", None)], &[], &[]],
    );
    let db = Database::from_bytes(&data).unwrap();
    let alias = |missing: &str, surviving: &str, geometry: Option<&str>| LoadoutAliasEntry {
        missing_class: missing.into(),
        surviving_class: surviving.into(),
        geometry_path: geometry.map(Into::into),
        evidence: None,
    };
    let repairs = LoadoutRepairs {
        aliases: vec![
            alias("Turret2", "Turret", Some("Data/turret.cga")),
            alias("Gun", "Turret", None),
            alias("Lost", "Gone", None),
            alias("Lost", "Turret", Some("Data/gone.cga")),
        ],
        additions: vec![LoadoutAdditionEntry {
            entities: vec!["Ship".into(), "OtherShip".into()],
            ports: vec!["Top".into(), "side".into()],
            class: "Gun".into(),
            rotation: [-52.0, 0.0, 0.0],
            evidence: "test".into(),
        }],
    };
    let find_mesh = |path: &str| (path == "Data/turret.cga").then(|| "Data\\Turret.cga".to_owned());
    let mut idx = EntityIndex::new(&db);
    let skipped = repairs.apply(&mut idx, &find_mesh);
    assert_eq!(skipped.len(), 4, "existing class, two absent replacements, unknown entity: {skipped:#?}");
    let ship = resolve_loadout_indexed(&idx, idx.find_record("Ship").unwrap());
    assert_eq!(tree(&ship.root.children), "front=Turret2 top=Gun side=Gun");
    assert_eq!(ship.root.children[0].geometry_path.as_deref(), Some("Data\\Turret.cga"));
    // The addition is turned; the item that the game puts on "top" is not.
    let turns: Vec<_> = ship.root.children.iter().map(|child| child.offset_rotation).collect();
    assert_eq!(turns, [[0.0; 3], [0.0; 3], [-52.0, 0.0, 0.0]]);

    // An entry that is already there wins.
    let mut idx = EntityIndex::new(&db);
    assert_eq!(insert_alias(&mut idx, &alias("turret2", "Gun", None), &find_mesh), Ok(true));
    repairs.apply(&mut idx, &find_mesh);
    let ship = resolve_loadout_indexed(&idx, idx.find_record("Ship").unwrap());
    assert_eq!(ship.root.children[0].record.id, idx.find_record("Gun").unwrap().id);
}

#[test]
fn every_built_in_repair_has_evidence() {
    let repairs = LoadoutRepairs::built_in();
    for entry in &repairs.aliases {
        assert!(entry.evidence.as_deref().is_some_and(|text| !text.trim().is_empty()), "{entry:?}");
    }
    for entry in &repairs.additions {
        assert!(!entry.evidence.trim().is_empty(), "{entry:?}");
    }
}
