//! Synthetic CryXmlB documents that exercise text serialization.

/// Two nodes in the wire format, with text on either node and no attributes.
fn document(parent_content: u32, child_content: u32) -> Vec<u8> {
    let strings = b"\0Root\0Child\0a < b & c\0";
    let nodes_offset = 44;
    let children_offset = nodes_offset + 2 * 28;
    let strings_offset = children_offset + 4;
    let mut bytes = b"CryXmlB\0".to_vec();
    for field in [
        strings_offset + strings.len() as u32,
        nodes_offset,
        2,
        strings_offset,
        0,
        children_offset,
        1,
        strings_offset,
        strings.len() as u32,
    ] {
        bytes.extend(field.to_le_bytes());
    }
    for (tag, content, children, parent) in [
        (1u32, parent_content, 1u16, u32::MAX),
        (6u32, child_content, 0u16, 0),
    ] {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(content.to_le_bytes());
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(children.to_le_bytes());
        bytes.extend(parent.to_le_bytes());
        bytes.extend([0; 12]);
    }
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(strings);
    bytes
}

#[test]
fn leaf_text_is_escaped() {
    let bytes = document(0, 12);
    let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap().to_string();
    assert_eq!(xml, "<Root>\n  <Child>a &lt; b &amp; c</Child>\n</Root>\n");
}

#[test]
fn a_text_node_with_children_gains_no_whitespace() {
    let bytes = document(12, 0);
    let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap().to_string();
    assert_eq!(xml, "<Root>a &lt; b &amp; c<Child /></Root>\n");
}
