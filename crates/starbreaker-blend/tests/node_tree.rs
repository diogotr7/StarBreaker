//! The node tree writer: the test file read back in Rust, and the errors it must
//! raise. `tests/data/node_tree_roundtrip.py` checks the same file in Blender.

#[path = "../examples/node_tree_fixture.rs"]
#[allow(dead_code)]
mod fixture;

use std::collections::HashSet;

use starbreaker_blend::dna::layout;
use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, NodeSpec, NodeTree, NodeTreeError, ObjectDrivers, SocketSpec, SocketValue::*, TreeKind, SOCK_MULTI_INPUT};
use starbreaker_blend::{reader::*, IdPropValue, PtrAlloc};

fn of<'a>(file: &'a BlendFile, name: &str) -> Vec<Block<'a>> {
    file.blocks().filter(|b| b.sdna == layout(name).sdna_index && b.data.len() == layout(name).size).collect()
}

fn at(block: &Block, name: &str, field: &str) -> u64 {
    ptr_at(block.data, layout(name).offset(field))
}

fn text(file: &BlendFile, ptr: u64) -> String {
    let block = file.block(ptr).expect("text block");
    cstr(block.data, 0, block.data.len()).to_owned()
}

/// `bNodeSocketValueVector` has `value[4]`, so its limits start at 20 (WOR-3216).
/// Blender repairs wrong ones on built-in nodes, but not on a group interface.
#[test]
fn vector_sockets_carry_their_limits_after_four_values() {
    let file = BlendFile::parse(&fixture::fixture()).unwrap();
    let vectors = of(&file, "bNodeSocketValueVector");
    assert!(!vectors.is_empty());
    for v in vectors {
        assert_eq!(f32_at(v.data, 16), 0.0, "value[3]");
        assert_eq!((f32_at(v.data, 20), f32_at(v.data, 24)), (f32::MIN, f32::MAX), "min, max");
        assert_eq!(i32_at(v.data, 28), 3, "dimensions");
    }
}

/// Every address is written once, and every link, socket and driver points at one.
#[test]
fn pointers_resolve_and_addresses_are_unique() {
    let file = BlendFile::parse(&fixture::fixture()).unwrap();
    let mut seen = HashSet::new();
    for b in file.blocks().filter(|b| (0x10_0000..0x100_0000).contains(&b.old_ptr)) {
        assert!(seen.insert(b.old_ptr), "two blocks at {:#x}", b.old_ptr);
    }
    let links = of(&file, "bNodeLink");
    assert!(links.len() > 14);
    for link in &links {
        let ends = [("fromnode", "fromsock", "outputs"), ("tonode", "tosock", "inputs")];
        for (node, socket, list) in ends {
            let node = file.block(at(link, "bNodeLink", node)).expect("node");
            let sockets = file.list(node.data, layout("bNode").offset(list));
            assert!(sockets.iter().any(|s| s.old_ptr == at(link, "bNodeLink", socket)), "{list}");
        }
        let to = file.block(at(link, "bNodeLink", "tosock")).unwrap();
        assert_eq!(at(&to, "bNodeSocket", "link"), link.old_ptr);
    }
    let node_names = |tree: &Block| {
        let nodes = file.list(tree.data, layout("bNodeTree").offset("nodes"));
        nodes.iter().map(|n| cstr(n.data, layout("bNode").offset("name"), 64).to_owned()).collect::<Vec<_>>()
    };
    for tree in of(&file, "bNodeTree") {
        let names = node_names(&tree);
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len(), "{names:?}");
    }
}

/// The group's interface, both users, and its Group Input / Output agree on the identifiers.
#[test]
fn a_group_is_written_once_and_its_users_carry_its_identifiers() {
    let file = BlendFile::parse(&fixture::fixture()).unwrap();
    let groups: Vec<_> = file.ids(b"NT").collect();
    assert_eq!(groups.iter().map(|g| g.id_name()).collect::<Vec<_>>(), ["SB Test Group"]);
    let tree = layout("bNodeTree");
    let items = file.ptr_array(at(&groups[0], "bNodeTree", "tree_interface.root_panel.items_array"));
    let count = i32_at(groups[0].data, tree.offset("tree_interface.root_panel.items_num"));
    assert_eq!((count, i32_at(groups[0].data, tree.offset("tree_interface.next_uid"))), (8, 8));
    let item = layout("bNodeTreeInterfaceSocket");
    let interface = |flag: i32| -> Vec<String> {
        let sockets = items.iter().map(|&p| file.block(p).expect("interface item"));
        sockets
            .filter(|s| i32_at(s.data, item.offset("flag")) == flag)
            .map(|s| text(&file, at(&s, item.name, "identifier")))
            .collect()
    };
    assert_eq!(interface(1), ["Socket_0", "Socket_1", "Socket_2", "Socket_3", "Socket_4", "Socket_5"]);
    assert_eq!(interface(2), ["Socket_6", "Socket_7"]);

    let identifiers = |node: &Block, list: &str| -> Vec<String> {
        let sockets = file.list(node.data, layout("bNode").offset(list));
        let ids = sockets.iter().map(|s| cstr(s.data, layout("bNodeSocket").offset("identifier"), 64).to_owned());
        ids.filter(|id| id != "__extend__").collect()
    };
    let nodes = of(&file, "bNode");
    let named = |idname: &str| -> Vec<&Block> {
        nodes.iter().filter(|n| cstr(n.data, layout("bNode").offset("idname"), 64) == idname).collect()
    };
    let users = named("ShaderNodeGroup");
    assert_eq!(users.len(), 2);
    for user in users {
        assert_eq!(at(user, "bNode", "id"), groups[0].old_ptr);
        assert_eq!((identifiers(user, "inputs"), identifiers(user, "outputs")), (interface(1), interface(2)));
    }
    assert_eq!(identifiers(named("NodeGroupInput")[0], "outputs"), interface(1));
    assert_eq!(identifiers(named("NodeGroupOutput")[0], "inputs"), interface(2));
}

fn value_node(tree: &mut NodeTree, ptrs: &mut PtrAlloc, name: &str) -> usize {
    let socket = || vec![("Value", "Value", Float(0.0))];
    tree.node(ptrs, name, "ShaderNodeMath", 115, [0.0; 2], socket(), socket())
}

fn write(tree: &NodeTree) -> Result<(), NodeTreeError> {
    let mut out = Vec::new();
    let result = tree.write_embedded(&mut out, 0x10, 0x20);
    assert_eq!(result.is_err(), out.is_empty(), "an invalid tree writes nothing");
    result
}

#[test]
fn a_wrong_socket_or_type_is_an_error() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let group = NodeGroup::new(&mut ptrs, "G", &[("Gain", Float(0.0))], &[("Out", Float(0.0))]);
    let mut tree = NodeTree::default();
    let user = tree.group_node(&mut ptrs, "user", &group, [0.0; 2]);
    assert!(tree.input(user, "Socket_0").is_ok() && tree.output(user, "Socket_1").is_ok());
    let missing = tree.input(user, "Gain").unwrap_err();
    assert_eq!(missing.to_string(), r#"node "user" has no input socket "Gain""#);
    let wrong = tree.set_input((user, 0), Int(1)).unwrap_err();
    assert!(matches!(wrong, NodeTreeError::WrongType { .. }), "{wrong}");
}

#[test]
fn an_invalid_tree_is_not_written() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut tree = NodeTree::default();
    let (a, b) = (value_node(&mut tree, &mut ptrs, "a"), value_node(&mut tree, &mut ptrs, "b"));
    tree.link(&mut ptrs, (a, 0), (b, 0));
    assert_eq!(write(&tree), Ok(()));

    let mut bad = tree.clone();
    bad.link(&mut ptrs, (a, 0), (b, 0));
    assert!(matches!(write(&bad), Err(NodeTreeError::InputLinkedTwice { .. })));

    let mut bad = tree.clone();
    bad.link(&mut ptrs, (a, 1), (b, 0));
    assert!(matches!(write(&bad), Err(NodeTreeError::NoSocket { side: "output", .. })));

    let mut bad = tree.clone();
    bad.drive_output(&mut ptrs, (9, 0), "1", vec![]);
    assert!(matches!(write(&bad), Err(NodeTreeError::NoSocket { .. })));

    let mut bad = tree.clone();
    bad.node_mut(a).label = "x".repeat(64);
    assert!(matches!(write(&bad), Err(NodeTreeError::BadText { what: "node label", .. })));

    let twice = vec![("Value", "A", Float(0.0)), ("Value", "B", Float(0.0))];
    tree.node(&mut ptrs, "c", "ShaderNodeMath", 115, [0.0; 2], twice, vec![]);
    assert!(matches!(write(&tree), Err(NodeTreeError::DuplicateSocket { .. })));
}

#[test]
fn a_taken_node_name_gets_a_suffix_that_fits() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut tree = NodeTree::default();
    let long = "é".repeat(31); // 62 bytes
    for (wanted, got) in [
        ("a", "a".to_string()),
        ("a", "a.001".to_string()),
        ("a", "a.002".to_string()),
        (&long, long.clone()),
        (&long, format!("{}.001", "é".repeat(29))),
    ] {
        let node = value_node(&mut tree, &mut ptrs, wanted);
        assert_eq!(tree.node_ref(node).name(), got);
    }
    assert_eq!(write(&tree), Ok(()));
}

/// Blender keeps the whole name in the interface of a group and cuts it on each node.
#[test]
fn a_long_socket_name_is_cut_on_the_nodes_only() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let long = format!("{}é", "x".repeat(62));
    let mut group = NodeGroup::new(&mut ptrs, "G", &[(&long, Float(0.0))], &[]);
    group.input_node(&mut ptrs, [0.0; 2]);
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    group.write(&mut out).unwrap();
    let file = BlendFile::parse(&out).unwrap();
    let item = &of(&file, "bNodeTreeInterfaceSocket")[0];
    assert_eq!(text(&file, at(item, "bNodeTreeInterfaceSocket", "name")), long);
    let names: Vec<_> = of(&file, "bNodeSocket").iter().map(|s| cstr(s.data, layout("bNodeSocket").offset("name"), 64).to_owned()).collect();
    assert_eq!(names, ["x".repeat(62), String::new()]);
}

#[test]
fn a_removed_node_takes_its_links_and_the_others_stay() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut tree = NodeTree::default();
    let [old, user, new, last] = ["old", "user", "new", "last"].map(|name| value_node(&mut tree, &mut ptrs, name));
    tree.link(&mut ptrs, (old, 0), (user, 0));
    tree.link(&mut ptrs, (last, 0), (old, 0));
    tree.link(&mut ptrs, (user, 0), (last, 0));
    tree.drive_output(&mut ptrs, (last, 0), "1", vec![]);
    tree.redirect((old, 0), (new, 0));
    tree.remove(old);
    let name = |node: usize| tree.node_ref(node).name();
    let links: Vec<_> = tree.links().map(|(from, to)| (name(from.0), name(to.0))).collect();
    assert_eq!(links, [("new", "user"), ("user", "last")]);
    assert_eq!(write(&tree), Ok(()), "the driver has its node");
    let again = value_node(&mut tree, &mut ptrs, "old");
    assert_eq!(tree.node_ref(again).name(), "old");
}

#[test]
fn a_copied_group_shares_no_block() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut group = NodeGroup::new(&mut ptrs, "G", &[("In", Float(0.0))], &[("Out", Float(0.0))]);
    let (input, output) = (group.input_node(&mut ptrs, [0.0; 2]), group.output_node(&mut ptrs, [0.0; 2]));
    group.tree.link(&mut ptrs, (input, 0), (output, 0));
    group.tree.drive_output(&mut ptrs, (input, 0), "1", vec![]);
    let copy = group.copied(&mut ptrs, "G card");
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    group.write(&mut out).unwrap();
    let half = BlendFile::parse(&out).unwrap().blocks().count();
    copy.write(&mut out).unwrap();
    let file = BlendFile::parse(&out).unwrap();
    let addresses: HashSet<_> = file.blocks().map(|block| block.old_ptr).collect();
    assert_eq!((file.blocks().count(), addresses.len()), (2 * half, 2 * half));
    assert_eq!(file.ids(b"NT").map(|block| block.id_name().to_owned()).collect::<Vec<_>>(), ["G", "G card"]);
}

/// Only an input that Blender marks for it takes more than one link, in the order of the links.
#[test]
fn a_multi_input_numbers_its_links() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut group = NodeGroup::new(&mut ptrs, "G", &[("Geometry", Geometry)], &[("Geometry", Geometry)]);
    group.kind = TreeKind::Geometry;
    let input = group.input_node(&mut ptrs, [0.0; 2]);
    let socket = |flag| SocketSpec { flag, ..("Geometry", "Geometry", Geometry).into() };
    let join = NodeSpec {
        name: "Join Geometry".into(), idname: "GeometryNodeJoinGeometry".into(), node_type: 1010, storage: None, width: 140.0,
        inputs: vec![socket(SOCK_MULTI_INPUT)], outputs: vec![socket(0)],
    };
    let join = group.tree.add(&mut ptrs, join, [0.0; 2]);
    for _ in 0..3 {
        group.tree.link(&mut ptrs, (input, 0), (join, 0));
    }
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    group.write(&mut out).unwrap();
    let file = BlendFile::parse(&out).unwrap();
    let place = layout("bNodeLink").offset("multi_input_socket_index");
    assert_eq!(of(&file, "bNodeLink").iter().map(|link| i32_at(link.data, place)).collect::<Vec<_>>(), [0, 1, 2]);
    let tree = file.ids(b"NT").next().unwrap();
    let field = |name| layout("bNodeTree").offset(name);
    assert_eq!((cstr(tree.data, field("idname"), 64), i32_at(tree.data, field("type"))), ("GeometryNodeTree", 3));
}

/// A driver as Blender's `driver_add` makes it: its curve maps each value to itself.
#[test]
fn an_object_property_is_driven_by_another_object() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let hidden = DriverVariable { name: "hidden".into(), object: Some(0x77), data_path: "hide_render".into(), fallback: None };
    let drivers = ObjectDrivers::new(&mut ptrs, &["visible_camera", "visible_shadow"], "hidden", &hidden);
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    drivers.write(&mut out);
    let file = BlendFile::parse(&out).unwrap();
    let anim = file.block(drivers.anim_data_ptr()).unwrap();
    let curves = file.list(anim.data, layout("AnimData").offset("drivers"));
    let paths: Vec<_> = curves.iter().map(|curve| text(&file, at(curve, "FCurve", "rna_path"))).collect();
    assert_eq!(paths, ["visible_camera", "visible_shadow"]);
    let keys = file.block(at(&curves[0], "FCurve", "bezt")).unwrap();
    let size = layout("BezTriple").size;
    assert_eq!((keys.count, keys.data.len()), (2, 2 * size));
    let points: Vec<_> = keys.data.chunks_exact(size).map(|key| (f32_at(key, 12), f32_at(key, 16))).collect();
    assert_eq!(points, [(0.0, 0.0), (1.0, 1.0)]);
    let driver = file.block(at(&curves[0], "FCurve", "driver")).unwrap();
    let variable = &file.list(driver.data, layout("ChannelDriver").offset("variables"))[0];
    let target = |name: &str| layout("DriverVar").offset("targets") + layout("DriverTarget").offset(name);
    assert_eq!((ptr_at(variable.data, target("id")), text(&file, ptr_at(variable.data, target("rna_path"))).as_str()), (0x77, "hide_render"));
    assert_eq!(variable.data[layout("DriverVar").offset("type")], 0, "a property of the object");
}

/// A copy has the text of a property in a block of its own.
#[test]
fn a_copy_keeps_its_custom_properties() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut group = NodeGroup::new(&mut ptrs, "G", &[], &[("Out", Float(0.0))]);
    let node = value_node(&mut group.tree, &mut ptrs, "slot");
    let text = |text: &str| vec![("mark".to_string(), IdPropValue::String(text.into()))];
    group.tree.node_mut(node).set_properties(&mut ptrs, text("of the node"));
    group.set_properties(&mut ptrs, text("of the group"));
    let copy = group.copied(&mut ptrs, "G copy");
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    group.write(&mut out).unwrap();
    copy.write(&mut out).unwrap();
    let file = BlendFile::parse(&out).unwrap();
    for text in [&b"of the node\0"[..], b"of the group\0"] {
        assert_eq!(file.blocks().filter(|block| block.data == text).count(), 2);
    }
    let addresses: HashSet<_> = file.blocks().map(|block| block.old_ptr).collect();
    assert_eq!(addresses.len(), file.blocks().count());
}

/// A node of another tree comes with its settings and values, but with no links and no properties.
#[test]
fn a_node_is_copied_to_another_tree() {
    let mut ptrs = PtrAlloc::new(0x1000);
    let (mut from, mut to) = (NodeTree::default(), NodeTree::default());
    let node = value_node(&mut from, &mut ptrs, "Value.007");
    from.node_mut(node).label = "size".into();
    from.node_mut(node).set_properties(&mut ptrs, vec![("mark".to_string(), IdPropValue::Bool(true))]);
    let first = value_node(&mut to, &mut ptrs, "Value");
    let copy = to.add_copy(&mut ptrs, from.node_ref(node), "Value");
    assert_eq!((to.node_ref(copy).name(), &*to.node_ref(copy).label), ("Value.001", "size"));
    to.link(&mut ptrs, (first, 0), (copy, 0));
    to.relink(&mut ptrs, (copy, 0), (copy, 0));
    assert_eq!(to.source((copy, 0)), Some((copy, 0)));
    assert_eq!(to.links().count(), 1, "the new link is in place of the old one");
    let mut out = starbreaker_blend::BLEND_MAGIC.to_vec();
    to.write_embedded(&mut out, 1, 2).unwrap();
    assert!(of(&BlendFile::parse(&out).unwrap(), "IDProperty").is_empty());
}
