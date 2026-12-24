//! Tests for where a scene child hangs when its parent part has no node of the
//! authored name (`part_tree`, WOR-3543).

use super::tests_5a_scene_blend::{cstr_at, object_block_by_name, parse_blend_blocks};
use super::*;

/// One part of one mesh object; `parent` is `(entity, node)`, none for the ship.
fn part(id: usize, entity: &str, name: &str, parent: Option<(&str, &str)>, nodes: &[&str]) -> LinkedMeshInstance {
    LinkedMeshInstance {
        scene_instance_id: id,
        landing_gear_index: None,
        entity_name: entity.to_string(),
        parent_entity_name: parent.map(|(owner, _)| owner.to_string()),
        parent_empty_name: None,
        parent_empty_parent_entity_name: None,
        parent_empty_parent_node_name: None,
        parent_empty_loc: [0.0; 3],
        parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
        parent_empty_scale: [1.0; 3],
        is_interior: false,
        source_object_name: format!("{entity}_geo"),
        name: name.to_string(),
        mesh_name: format!("{name}_data"),
        material_names: Vec::new(),
        material_sidecar: None,
        palette_id: None,
        ui_bindings: Vec::new(),
        source_nodes: nodes
            .iter()
            .map(|node| LinkedSourceNode {
                name: node.to_string(),
                parent_name: None,
                loc: [0.0; 3],
                quat: [1.0, 0.0, 0.0, 0.0],
                scale: [1.0; 3],
            })
            .collect(),
        source_ancestors: Vec::new(),
        source_loc: [0.0; 3],
        source_quat: [1.0, 0.0, 0.0, 0.0],
        source_scale: [1.0; 3],
        source_parent_name: None,
        parent_node_name: parent.map(|(_, node)| node.to_string()),
        blend_path: format!("//../../Data/{entity}.blend"),
        mesh_asset: format!("Data/{entity}.blend"),
        position: [0.0; 3],
        rotation: [1.0, 0.0, 0.0, 0.0],
        scale: [1.0; 3],
        hidden: false,
        missile_without_offset: false,
        instance_glow: None,
    }
}

/// The name of the object each named part's anchor hangs on.
fn parents(instances: &[LinkedMeshInstance], of: &[&str]) -> Vec<String> {
    let bytes = create_scene_blend_with_instances("ship", instances, &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    of.iter()
        .map(|name| {
            let anchor = object_block_by_name(&blocks, &format!("{name}_anchor"));
            let parent = u64::from_le_bytes(anchor.data[496..504].try_into().unwrap());
            let block = blocks.iter().find(|block| block.old_ptr == parent).expect("parent block");
            cstr_at(block.data, 42, 256).to_string()
        })
        .collect()
}

#[test]
fn unknown_node_hangs_on_the_parent_part() {
    let mut ring = part(2, "ring", "ring", Some(("turret", "no_such_node")), &[]);
    ring.position = [1.0, 2.0, 3.0];
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "turret", "turret", Some(("ship", "hull_port")), &["gun_port"]),
        // A second mesh object of the turret: the part hangs on the turret's first anchor.
        part(1, "turret", "turret_door", Some(("ship", "hull_port")), &[]),
        ring,
        // The mesh objects of one part stay together.
        part(2, "ring", "ring_glass", Some(("turret", "no_such_node")), &[]),
        part(3, "gun", "gun", Some(("turret", "GUN_PORT")), &[]),
    ];
    assert_eq!(
        parents(&scene, &["turret", "ring", "ring_glass", "gun"]),
        ["hull_0_hull_port", "turret_anchor", "turret_anchor", "turret_0_gun_port"]
    );

    // Its transform is relative to the parent part's anchor, with no axis turn added.
    let bytes = create_scene_blend_with_instances("ship", &scene, &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let anchor = object_block_by_name(&blocks, "ring_anchor").data;
    let floats = |offset: usize, len: usize| -> Vec<f32> {
        anchor[offset..offset + len * 4].chunks_exact(4).map(|raw| f32::from_le_bytes(raw.try_into().unwrap())).collect()
    };
    assert_eq!(floats(736, 3), [1.0, 2.0, 3.0], "loc");
    assert_eq!(floats(820, 4), [1.0, 0.0, 0.0, 0.0], "quat");
    assert_eq!(floats(884, 16), glam::Mat4::IDENTITY.to_cols_array(), "parentinv");
}

#[test]
fn child_of_the_ship_keeps_the_ship_as_its_parent() {
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "relay", "relay", Some(("ship", "no_such_node")), &[]),
        part(2, "loose", "loose", Some(("never_exported", "no_such_node")), &[]),
    ];
    assert_eq!(parents(&scene, &["relay", "loose"]), ["ship", "ship"]);
}

#[test]
fn node_of_a_part_further_up_wins_over_the_parent_part() {
    // A wheel of a tread names a node of the hull; a part may also have its parent's name.
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "tread", "tread", Some(("ship", "hull_port")), &["laser_port"]),
        part(2, "wheel", "wheel", Some(("tread", "Hull_Port")), &[]),
        part(3, "laser", "laser_arm", Some(("tread", "laser_port")), &[]),
        part(4, "laser", "laser_head", Some(("laser", "laser_port")), &[]),
        part(5, "tip", "tip", Some(("laser", "no_such_node")), &[]),
    ];
    assert_eq!(
        parents(&scene, &["wheel", "laser_head", "tip"]),
        ["hull_0_hull_port", "tread_0_laser_port", "laser_head_anchor"]
    );
}

#[test]
fn node_of_an_unrelated_part_does_not_take_the_child() {
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "lift", "lift", Some(("ship", "hull_port")), &["button"]),
        part(2, "door", "door", Some(("ship", "hull_port")), &[]),
        part(3, "panel", "panel", Some(("door", "button")), &[]),
    ];
    assert_eq!(parents(&scene, &["panel"]), ["door_anchor"]);
}

#[test]
fn two_parts_with_one_name_each_get_their_own_child() {
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "bottle", "bottle_a", Some(("ship", "hull_port")), &[]),
        part(2, "valve", "valve_a", Some(("bottle", "no_such_node")), &[]),
        part(3, "bottle", "bottle_b", Some(("ship", "hull_port")), &[]),
        part(4, "valve", "valve_b", Some(("bottle", "no_such_node")), &[]),
    ];
    assert_eq!(parents(&scene, &["valve_a", "valve_b"]), ["bottle_a_anchor", "bottle_b_anchor"]);
}

/// Whether the anchor and the mesh object of each named part are hidden in viewport and render.
fn hidden(instances: &[LinkedMeshInstance], of: &[&str]) -> Vec<bool> {
    let bytes = create_scene_blend_with_instances("ship", instances, &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let flag = |name: &str| {
        let object = object_block_by_name(&blocks, name);
        i16::from_le_bytes(object.data[1082..1084].try_into().unwrap()) == 5
    };
    of.iter()
        .map(|name| {
            let anchor = flag(&format!("{name}_anchor"));
            assert_eq!(anchor, flag(name), "{name}: anchor and mesh differ");
            anchor
        })
        .collect()
}

#[test]
fn missile_with_no_node_and_no_offset_is_hidden() {
    let missile = |id, name, node| LinkedMeshInstance {
        missile_without_offset: true,
        ..part(id, "missile", name, Some(("rack", node)), &[])
    };
    let scene = [
        part(0, "ship", "hull", None, &["hull_port"]),
        part(1, "rack", "rack", Some(("ship", "hull_port")), &["missile_01_attach"]),
        missile(2, "on_node", "Missile_01_Attach"),
        missile(3, "on_hull_node", "hull_port"),
        missile(4, "lost", "missile_02_attach"),
        // A second mesh object of the same missile.
        missile(4, "lost_fin", "missile_02_attach"),
        // A turret ring, or a missile whose port has an offset.
        part(5, "ring", "ring", Some(("rack", "no_such_node")), &[]),
    ];
    assert_eq!(
        hidden(&scene, &["rack", "on_node", "on_hull_node", "lost", "lost_fin", "ring"]),
        [false, false, false, true, true, false]
    );
}

#[test]
fn only_a_missile_with_a_zero_offset_has_no_offset() {
    let child = |item_type: &str, position: [f32; 3], rotation: [f32; 3]| {
        part_tree::missile_without_offset(&serde_json::json!({
            "item_type": item_type, "offset_position": position, "offset_rotation": rotation,
        }))
    };
    assert!(child("Missile", [0.0; 3], [0.0; 3]));
    assert!(!child("Missile", [0.0, 0.5, 0.0], [0.0; 3]));
    assert!(!child("Missile", [0.0; 3], [0.0, 0.0, 90.0]));
    assert!(!child("TurretBase", [0.0; 3], [0.0; 3]));
    assert!(!part_tree::missile_without_offset(&serde_json::json!({})), "a package with no item_type");
}
