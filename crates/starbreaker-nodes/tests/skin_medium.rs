//! The node group of a skin medium is the one that the add-on makes.
//!
//! `blender_addon/tests/test_skin_medium_blender.py` writes `fixtures/skin_medium.json` with
//! Blender 5.1 and checks it. The host `body` has the sources `head` and `teeth`.

mod group_fixture;

use serde_json::Value;
use starbreaker_blend::node_tree::NodeGroup;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{skin_medium_group, type_scatters, SkinSource};
use starbreaker_shadergraph::LightingType::*;

const NAMES: [(u64, &str); 4] = [(1, "head"), (2, "teeth"), (3, "head"), (4, "teeth")];

fn group() -> NodeGroup {
    let source = |name, object, materials| SkinSource { name, object, hidden: false, materials };
    skin_medium_group(&mut PtrAlloc::new(0x1000), "body", &[source("head", 1, &[3]), source("teeth", 2, &[4])])
}

#[test]
fn the_group_is_the_one_of_the_add_on() {
    let golden: Value = serde_json::from_str(include_str!("fixtures/skin_medium.json")).unwrap();
    group_fixture::assert_same(&group(), &golden, &NAMES);
}

/// Blender cuts a node name, and gives the second of two equal ones a number.
#[test]
fn a_long_object_name_is_cut() {
    let names = ["a", "b"].map(|end| format!("{}{end}", "x".repeat(70)));
    let sources = names.each_ref().map(|name| SkinSource { name, object: 1, hidden: true, materials: &[] });
    let group = skin_medium_group(&mut PtrAlloc::new(0x1000), "body", &sources);
    let switches: Vec<_> = group.tree.nodes().iter().filter(|node| node.idname() == "GeometryNodeSwitch").map(|node| node.name().to_string()).collect();
    assert_eq!(switches, [format!("Show {}", "x".repeat(58)), format!("Show {}.001", "x".repeat(54))]);
    group.write(&mut Vec::new()).expect("names that fit");
}

#[test]
fn only_the_light_of_skin_and_eyes_scatters() {
    let types = [Standard, Skin, Eye, Hair, Cloth, ClearCoat, Glass, Unlit, HairLobes];
    assert_eq!(types.into_iter().filter(|lighting| type_scatters(*lighting)).collect::<Vec<_>>(), [Skin, Eye]);
}
