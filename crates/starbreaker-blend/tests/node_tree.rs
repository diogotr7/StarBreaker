//! The node tree writer: the test file read back in Rust, and the errors it must
//! raise. `tests/data/node_tree_roundtrip.py` checks the same file in Blender.

#[path = "../examples/node_tree_fixture.rs"]
#[allow(dead_code)]
mod fixture;

use std::collections::HashSet;

use starbreaker_blend::dna::layout;
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, NodeTreeError, SocketValue::*};
use starbreaker_blend::{reader::*, PtrAlloc};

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
