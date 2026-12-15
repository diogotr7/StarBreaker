//! Tests of the port list rules on synthetic trees: the row rule, the
//! `transferable` rule, bone reasons, the item fit and the carry types.

use super::*;

/// Synthetic port names, bones and types (not game values).
fn port(name: &str, flags: &str, ty: &str) -> PortInfo {
    PortInfo {
        name: name.into(),
        display_key: format!("@key_{name}"),
        flags: flags.split_whitespace().map(str::to_owned).collect(),
        bone_port: true,
        bone: format!("{name}_bone"),
        types: vec![PortType { name: ty.into(), sub_types: Vec::new() }],
        min_size: 1,
        max_size: 3,
        ..Default::default()
    }
}
fn node(port: &str, class: &str, ports: Vec<PortInfo>, children: Vec<ItemNode>) -> ItemNode {
    let bones = ports.iter().map(|p| p.bone.clone()).collect();
    ItemNode { port: port.into(), class: class.into(), name: format!("{class} name"), ports, bones, children, ..Default::default() }
}
/// `Slot_Type` is the armour type of the synthetic catalogue.
fn is_slot(p: &PortInfo) -> bool {
    p.types.iter().any(|t| t.name == "Slot_Type")
}
fn rows(root: &ItemNode) -> Vec<CarryPort> {
    carry_ports(root, is_slot, |key| Some(key.trim_start_matches("@key_").to_uppercase()))
}
fn keys(rows: &[CarryPort]) -> Vec<String> {
    rows.iter().map(CarryPort::key).collect()
}

/// Rows: bone ports with no `invisible` / `uneditable` flag that take no
/// armour type; a hand (`usegripdata`) also with `uneditable`. Not rows: skin
/// ports, hidden ports, armour slots.
#[test]
fn rows_are_visible_bone_ports_that_are_not_armour_slots() {
    let skin = PortInfo { bone_port: false, ..port("skin", "", "Gear") };
    let body = node(
        "body",
        "",
        vec![
            port("hand", "selfphys uneditable usegripdata", "Gear"),
            port("pocket", "invisible", "Gear"),
            port("hud", "uneditable", "Gear"),
            port("slot", "body_attach", "Slot_Type"),
            port("gear", "body_attach", "Gear"),
            skin,
        ],
        vec![],
    );
    let rows = rows(&body);
    assert_eq!(keys(&rows), ["body/hand", "body/gear"]);
    assert!(rows[0].hand && !rows[1].hand);
    assert_eq!(rows[1].label, "GEAR");
    assert_eq!((rows[1].owner.as_str(), rows[1].owner_name.as_str()), ("", ""), "the body owns it");
}

/// A `transferable` port gives way to the port of the same name on an item
/// worn below its owner, at any depth: the backpack's back port wins over the
/// core's, the core's over the undersuit's. A port with no such child stays.
#[test]
fn a_transferable_port_gives_way_to_the_same_port_below() {
    let pack = node("backpack", "pack", vec![port("back", "", "Gun")], vec![]);
    let core = node("core", "core", vec![port("back", "transferable", "Gun"), port("ammo", "", "Mag")], vec![pack]);
    let suit = node("suit", "suit", vec![port("back", "transferable", "Gun"), port("ammo", "transferable", "Mag"), port("pen", "transferable", "Pen")], vec![core]);
    let rows = rows(&node("body", "", vec![], vec![suit]));
    assert_eq!(keys(&rows), ["body/suit/pen", "body/suit/core/ammo", "body/suit/core/backpack/back"]);
    let back = &rows[2];
    assert_eq!((back.owner.as_str(), back.owner_name.as_str()), ("pack", "pack name"));
}

/// A port with no `transferable` flag stays also when a child repeats it.
#[test]
fn a_port_without_the_flag_does_not_give_way() {
    let pack = node("backpack", "pack", vec![port("back", "", "Gun")], vec![]);
    let core = node("core", "core", vec![port("back", "", "Gun")], vec![pack]);
    assert_eq!(keys(&rows(&node("body", "", vec![], vec![core]))), ["body/core/back", "body/core/backpack/back"]);
}

/// A carried item fills its row; its own ports are no rows and take no
/// port over.
#[test]
fn a_carried_item_fills_its_row_and_adds_no_rows() {
    let gun = ItemNode { carried: true, ..node("back", "gun", vec![port("back", "", "Gun"), port("optic", "", "Sight")], vec![]) };
    let core = node("core", "core", vec![port("back", "transferable", "Gun")], vec![gun]);
    let rows = rows(&node("body", "", vec![], vec![core]));
    assert_eq!(keys(&rows), ["body/core/back"]);
    assert_eq!(rows[0].item, Some(CarriedItem { class: "gun".into(), name: "gun name".into() }));
}

/// A port whose bone the outfit lacks has a reason; a skinned owner's bone
/// may come from another skin (one armature), a rigid owner's must be its own node.
#[test]
fn a_missing_bone_is_a_reason() {
    let mut core = node("core", "core", vec![port("back", "", "Gun"), port("ammo", "", "Mag")], vec![]);
    core.bones.clear();
    let mut suit = node("suit", "suit", vec![], vec![core]);
    suit.bones.insert("back_bone".into());
    let mut pack = node("backpack", "pack", vec![port("gadget", "", "Gear")], vec![]);
    pack.rigid = true;
    pack.bones.clear();
    suit.children.push(pack);
    // The rigid pack's node does not count for the armature, and the other way round.
    suit.bones.insert("gadget_bone".into());
    let rows = rows(&node("body", "", vec![], vec![suit]));
    let reason = |key: &str| rows.iter().find(|r| r.key() == key).unwrap().reason.clone();
    assert_eq!(reason("body/suit/core/back"), "");
    assert_eq!(reason("body/suit/core/ammo"), "the outfit has no bone ammo_bone for this port");
    assert_eq!(reason("body/suit/backpack/gadget"), "the outfit has no bone gadget_bone for this port");
}

/// An item fits a row by type and sub-type, size and the required tags.
#[test]
fn an_item_fits_by_type_size_and_tags() {
    let mut row = rows(&node("body", "", vec![port("back", "", "Gun")], vec![])).remove(0);
    row.types[0].sub_types = vec!["Medium".into()];
    row.required_tags = vec!["$strap".into()];
    let fit = |ty: &str, sub: &str, size: i64, tags: &[&str]| ItemFit {
        item_type: ty.into(),
        sub_type: sub.into(),
        size,
        tags: tags.iter().map(|t| t.to_string()).collect(),
    };
    assert_eq!(row.accepts(&fit("gun", "medium", 2, &["Strap"])), None);
    assert!(row.accepts(&fit("Gun", "Small", 2, &["strap"])).is_some(), "sub-type");
    assert!(row.accepts(&fit("Gun", "Medium", 4, &["strap"])).is_some(), "size");
    assert!(row.accepts(&fit("Gun", "Medium", 2, &[])).is_some(), "tags");
    assert!(row.accepts(&fit("Food", "Medium", 2, &["strap"])).is_some(), "type");
}

/// The carry types: each type of a carry row of the pieces, sub-types
/// merged; an empty list (any) wins. Hands and armour slots add none.
#[test]
fn carry_types_merge_the_carry_rows_of_the_pieces() {
    let typed = |name: &str, ty: &str, subs: &[&str]| PortInfo {
        types: vec![PortType { name: ty.into(), sub_types: subs.iter().map(|s| s.to_string()).collect() }],
        ..port(name, "", ty)
    };
    let a = vec![typed("back", "Gun", &["Medium"]), port("hand", "usegripdata", "Food"), port("slot", "", "Slot_Type")];
    let b = vec![typed("back", "Gun", &["Large", "medium"]), typed("pen", "Pen", &[]), typed("pen2", "Pen", &["Small"])];
    let types = carry_types([a.as_slice(), b.as_slice()], is_slot);
    let got: Vec<(&str, Vec<&str>)> = types.iter().map(|t| (t.name.as_str(), t.sub_types.iter().map(String::as_str).collect())).collect();
    assert_eq!(got, [("Gun", vec!["Medium", "Large"]), ("Pen", vec![])]);
}

/// A worn rigid item gives back, when it comes off, the rows that its ports
/// took over (WOR-1983): the backpack's back port gives the core's back; the
/// undersuit's stays under the core's. The rows are the port list of the tree
/// without the item. A carried item and a rigid item that takes no port over
/// give nothing back.
#[test]
fn a_rigid_item_gives_back_the_ports_it_took_over() {
    let gun = ItemNode { carried: true, rigid: true, ..node("grip", "gun", vec![port("optic", "", "Sight")], vec![]) };
    let pack = ItemNode { rigid: true, ..node("backpack", "pack", vec![port("back", "", "Gun"), port("grip", "", "Gun")], vec![gun]) };
    let light = ItemNode { rigid: true, ..node("lamp", "light", vec![port("bulb", "", "Bulb")], vec![]) };
    let core = node("core", "core", vec![port("back", "transferable", "Gun"), port("backpack", "", "Pack"), port("lamp", "", "Lamp")], vec![pack, light]);
    let suit = node("suit", "suit", vec![port("back", "transferable", "Gun")], vec![core]);
    let root = node("body", "", vec![], vec![suit]);
    let back = ports_given_back(&root, is_slot, |key| Some(key.trim_start_matches("@key_").to_uppercase()));
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0].port_path, ["body", "suit", "core", "backpack"]);
    let given: Vec<CarryPort> = back[0].ports.iter().map(|g| g.port.clone()).collect();
    assert_eq!(keys(&given), ["body/suit/core/back"]);
    let row = &given[0];
    assert_eq!((row.owner.as_str(), row.label.as_str(), row.item.is_none()), ("core", "BACK", true));
    // The list less the backpack's rows, with each row at its index, is the
    // list of the tree without the backpack, in its order (the add-on's rebuild).
    let mut off = root.clone();
    off.children[0].children[0].children.retain(|c| c.port != "backpack");
    let mut rebuilt: Vec<CarryPort> = rows(&root).into_iter().filter(|r| !r.key().starts_with("body/suit/core/backpack/")).collect();
    for g in &back[0].ports {
        rebuilt.insert(g.index, g.port.clone());
    }
    assert_eq!(keys(&rebuilt), keys(&rows(&off)));
    // The core's own backpack row empties as the item comes off (a separate step).
    rebuilt.iter_mut().filter(|r| r.key() == "body/suit/core/backpack").for_each(|r| r.item = None);
    assert_eq!(rebuilt, rows(&off));
}
