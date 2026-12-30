//! The node groups for the NoDraw faces and the glass panes are the ones that the add-on makes.
//!
//! `blender_addon/tests/test_glass_panes_blender.py` writes `fixtures/face_modifiers.json` with Blender 5.1 and
//! checks it: each group for one slot and for three slots.

mod group_fixture;

use serde_json::Value;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{glass_panes_group, nodraw_faces_group, zones_group};

#[test]
fn the_groups_are_the_ones_of_the_add_on() {
    let golden: Vec<Value> = serde_json::from_str(include_str!("fixtures/face_modifiers.json")).unwrap();
    let slots: [&[u32]; 2] = [&[3], &[0, 2, 21]];
    let groups = slots.iter().flat_map(|slots| [nodraw_faces_group, glass_panes_group].map(|group| group(&mut PtrAlloc::new(0x1000), slots)));
    let groups: Vec<_> = groups.collect();
    assert_eq!(groups.len(), golden.len());
    groups.iter().zip(&golden).for_each(|(group, golden)| group_fixture::assert_same(group, golden, &[]));
}

/// `blender_addon/tests/test_character_armour_blender.py` writes `fixtures/zones_group.json`. The add-on names its group
/// after the object, and all its nodes lie in one place.
#[test]
fn the_group_for_the_zones_is_the_one_of_the_add_on() {
    let mut golden: Value = serde_json::from_str(include_str!("fixtures/zones_group.json")).unwrap();
    let group = zones_group(&mut PtrAlloc::new(0x1000), "syn", &[7, 0xC0FF_EE01, 9]);
    assert_eq!(group.name(), "StarBreaker Zones of syn");
    golden["name"] = group.name().into();
    for (node, row) in group.tree.nodes().iter().zip(golden["nodes"].as_array_mut().unwrap()) {
        row["location"] = serde_json::json!(node.location);
    }
    group_fixture::assert_same(&group, &golden, &[]);
}
