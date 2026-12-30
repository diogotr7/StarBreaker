//! A damaged CryXmlB file is refused by `from_bytes`, so that no later call can panic or
//! recurse without end.

use starbreaker_cryxml::{CryXmlError, CryXmlNode, MAX_DEPTH, from_bytes};

/// Offsets into [`STRINGS`].
const TAG: u32 = 0;
const KEY: u32 = 4;
const VALUE: u32 = 8;
const STRINGS: &[u8] = b"Tag\0key\0value\0";

fn node(attributes: (i32, u16), children: (i32, u16)) -> CryXmlNode {
    CryXmlNode {
        tag_string_offset: TAG,
        item_type: 0,
        attribute_count: attributes.1,
        child_count: children.1,
        parent_index: -1,
        first_attribute_index: attributes.0,
        first_child_index: children.0,
        reserved: 0,
    }
}

fn file(nodes: &[CryXmlNode], children: &[i32], attributes: &[(u32, u32)]) -> Vec<u8> {
    let mut out = b"CryXmlB\0".to_vec();
    let counts = [
        0, // xml_size and the table positions are not read
        0,
        nodes.len(),
        0,
        attributes.len(),
        0,
        children.len(),
        0,
        STRINGS.len(),
    ];
    out.extend(counts.iter().flat_map(|&count| (count as u32).to_le_bytes()));
    for node in nodes {
        out.extend(node.tag_string_offset.to_le_bytes());
        out.extend(node.item_type.to_le_bytes());
        out.extend(node.attribute_count.to_le_bytes());
        out.extend(node.child_count.to_le_bytes());
        out.extend(node.parent_index.to_le_bytes());
        out.extend(node.first_attribute_index.to_le_bytes());
        out.extend(node.first_child_index.to_le_bytes());
        out.extend(node.reserved.to_le_bytes());
    }
    out.extend(children.iter().flat_map(|child| child.to_le_bytes()));
    out.extend(attributes.iter().flat_map(|(key, value)| [key.to_le_bytes(), value.to_le_bytes()].concat()));
    out.extend(STRINGS);
    out
}

/// A chain of `depth` nodes, each the only child of the one before.
fn chain(depth: usize) -> Vec<u8> {
    let mut nodes: Vec<_> = (0..depth as i32 - 1).map(|index| node((0, 0), (index, 1))).collect();
    nodes.push(node((0, 0), (0, 0)));
    file(&nodes, &(1..depth as i32).collect::<Vec<_>>(), &[])
}

/// The error for `bytes`. A reader that accepts them is used like a caller uses it, which
/// shows the crash.
fn refusal(bytes: &[u8]) -> CryXmlError {
    match from_bytes(bytes) {
        Err(error) => error,
        Ok(xml) => panic!("accepted; output of {} bytes", xml.to_string().len()),
    }
}

const LEAF: (i32, u16) = (0, 0);

#[test]
fn a_sound_file_opens() {
    let bytes = file(&[node((0, 1), (0, 2)), node(LEAF, LEAF), node((1, 0), (2, 0))], &[1, 2], &[(KEY, VALUE)]);
    assert_eq!(
        from_bytes(&bytes).unwrap().to_string(),
        "<Tag key=\"value\">\n  <Tag />\n  <Tag />\n</Tag>\n"
    );
}

#[test]
fn child_number_outside_the_node_table() {
    for child in [2, -1] {
        let bytes = file(&[node(LEAF, (0, 1)), node(LEAF, LEAF)], &[child], &[]);
        assert!(matches!(refusal(&bytes), CryXmlError::ChildIndex { .. }));
    }
}

#[test]
fn text_offset_outside_the_text_data() {
    let end = STRINGS.len() as u32;
    let mut tag = node(LEAF, LEAF);
    tag.tag_string_offset = end + 1;
    for bytes in [
        file(&[tag], &[], &[]),
        file(&[node((0, 1), LEAF)], &[], &[(end + 1, VALUE)]),
        file(&[node((0, 1), LEAF)], &[], &[(KEY, u32::MAX)]),
        file(&[node((0, 1), LEAF)], &[], &[(KEY, end)]),
    ] {
        assert!(matches!(refusal(&bytes), CryXmlError::StringOffset { .. }));
    }
}

#[test]
fn no_nodes() {
    assert!(matches!(refusal(&file(&[], &[], &[])), CryXmlError::NoNodes));
}

#[test]
fn attribute_or_child_range_outside_its_table() {
    for range in [(0, 2), (1, 1), (-1, 1), (-1, 0), (i32::MAX, u16::MAX)] {
        let bytes = file(&[node(range, LEAF)], &[], &[(KEY, VALUE)]);
        assert!(matches!(refusal(&bytes), CryXmlError::AttributeRange { .. }));
        let bytes = file(&[node(LEAF, range), node(LEAF, LEAF)], &[1], &[]);
        assert!(matches!(refusal(&bytes), CryXmlError::ChildRange { .. }));
    }
}

/// Before the check this overflowed the stack, which stops the whole test process.
#[test]
fn node_that_is_its_own_child() {
    let bytes = file(&[node(LEAF, (0, 1))], &[0], &[]);
    assert!(matches!(refusal(&bytes), CryXmlError::Loop));
}

/// 34,887 of the 207,646 documents in the LIVE `Data.p4k` of 30 Dec 2026 do this.
#[test]
fn node_listed_as_a_child_twice_is_written_twice() {
    // Twice under one parent, and once under each of two parents.
    let twice = file(&[node(LEAF, (0, 2)), node(LEAF, LEAF)], &[1, 1], &[]);
    let shared = file(
        &[node(LEAF, (0, 2)), node(LEAF, (2, 1)), node(LEAF, (2, 1)), node(LEAF, LEAF)],
        &[1, 2, 3],
        &[],
    );
    for (bytes, written) in [(twice, 3), (shared, 5)] {
        assert_eq!(from_bytes(&bytes).unwrap().to_string().matches("<Tag").count(), written);
    }
}

/// Every level lists the next one twice: 100 nodes that would be written 2^100 times. Not
/// walked, because an accepted file would never finish.
#[test]
fn shared_children_that_grow_without_bound() {
    let mut nodes: Vec<_> = (0..99).map(|index| node(LEAF, (index * 2, 2))).collect();
    nodes.push(node(LEAF, LEAF));
    let children: Vec<i32> = (1..100).flat_map(|child| [child, child]).collect();
    let bytes = file(&nodes, &children, &[]);
    assert!(matches!(from_bytes(&bytes).err(), Some(CryXmlError::TooManyItems)));
}

#[test]
fn loop_of_two_nodes_below_the_root() {
    let bytes = file(&[node(LEAF, (0, 1)), node(LEAF, (1, 1)), node(LEAF, (2, 1))], &[1, 2, 1], &[]);
    assert!(matches!(refusal(&bytes), CryXmlError::Loop));
}

/// Of two like siblings the game's writer lists the first one twice. The second one stays in
/// the table with no parent and a stale child range, here one that leads back to itself.
#[test]
fn loop_that_the_root_does_not_reach_is_never_walked() {
    let bytes = file(&[node(LEAF, (0, 2)), node(LEAF, LEAF), node(LEAF, (2, 1))], &[1, 1, 2], &[]);
    let xml = from_bytes(&bytes).unwrap();
    assert_eq!(xml.to_string(), "<Tag>\n  <Tag />\n  <Tag />\n</Tag>\n");

    let seen = std::cell::Cell::new(0);
    let copy = xml.with_attributes(|_| {
        seen.set(seen.get() + 1);
        Vec::new()
    });
    assert_eq!(seen.get(), 2);
    assert_eq!(from_bytes(&copy.unwrap()).unwrap().to_string(), xml.to_string());
}

#[test]
fn chain_deeper_than_the_limit() {
    let deepest = chain(MAX_DEPTH);
    let text = from_bytes(&deepest).unwrap().to_string();
    assert_eq!(text.matches("<Tag").count(), MAX_DEPTH);
    assert!(matches!(refusal(&chain(MAX_DEPTH + 1)), CryXmlError::TooDeep));
}

#[test]
fn with_attributes_writes_a_file_that_opens_or_an_error() {
    // The root has one attribute fewer than a node can hold.
    let count = u16::MAX - 1;
    let bytes = file(&[node((0, count), LEAF)], &[], &vec![(KEY, VALUE); usize::from(count)]);
    let xml = from_bytes(&bytes).unwrap();

    let full = xml.with_attributes(|_| vec![("a", "x")]).unwrap();
    let full = from_bytes(&full).unwrap();
    assert_eq!(full.node_attributes(full.root()).last(), Some(("a", "x")));
    assert_eq!(full.node_attributes(full.root()).count(), usize::from(u16::MAX));

    let too_many = xml.with_attributes(|_| vec![("a", "x"), ("b", "x")]);
    assert!(matches!(too_many, Err(CryXmlError::TooLarge)));
}
