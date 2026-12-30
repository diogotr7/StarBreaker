//! Reader and writer for CryXmlB, the binary XML of the game files.
//!
//! [`from_bytes`] checks the whole document once. A walk
//! over any [`CryXml`] therefore ends, at most [`MAX_DEPTH`] levels deep, and its methods index the tables without a check of their own.

use std::fmt::{self, Write};
use std::ops::Range;

use starbreaker_common::SpanReader;
use zerocopy::IntoBytes;

use crate::error::CryXmlError;
use crate::types::{CryXmlAttribute, CryXmlHeader, CryXmlNode};

const MAGIC: &[u8; 8] = b"CryXmlB\0";

/// The most levels of nodes a document may have; a lone root is one level.
///
/// The functions that walk a [`CryXml`] are recursive, so the depth of the file is the depth of
/// their stack. The deepest of the 207,646 documents in the LIVE `Data.p4k` of 30 Dec 2026 has 22
/// levels (`cargo run -p starbreaker-3d --example cryxml_census`). 256 leaves room for more than
/// ten times that, and still allows each level 8 KiB of a 2 MiB thread stack.
pub const MAX_DEPTH: usize = 256;

/// The most nodes and attributes that a walk over a document may visit. A node that is listed
/// as a child more than once counts each time, with everything below it: without a limit, 100
/// nodes can make a tree of 2^100. The largest LIVE document has 7,384,475 (same census), and
/// this is nine times that.
pub const MAX_ITEMS: u64 = 1 << 26;

/// A parsed CryXmlB document that borrows directly from the input bytes.
pub struct CryXml<'a> {
    nodes: &'a [CryXmlNode],
    child_indices: &'a [i32],
    attributes: &'a [CryXmlAttribute],
    string_data: &'a [u8],
}

/// Returns `true` if `data` begins with the `CryXmlB\0` magic.
pub fn is_cryxmlb(data: &[u8]) -> bool {
    data.len() > MAGIC.len() && data[..MAGIC.len()] == *MAGIC
}

/// Parse a CryXmlB binary blob into a zero-copy [`CryXml`] handle.
///
/// Refuses a document whose tables do not describe a tree, or whose text is not in the string data.
pub fn from_bytes(data: &[u8]) -> Result<CryXml<'_>, CryXmlError> {
    if data.len() < MAGIC.len() || data[..MAGIC.len()] != *MAGIC {
        return Err(CryXmlError::InvalidMagic);
    }

    let mut reader = SpanReader::new(data);
    // Skip past the magic we already validated.
    reader.advance(MAGIC.len())?;

    let header: &CryXmlHeader = reader.read_type()?;

    let node_count = header.node_count as usize;
    let attribute_count = header.attribute_count as usize;
    let child_count = header.child_count as usize;
    let string_data_size = header.string_data_size as usize;

    let nodes = reader.read_slice::<CryXmlNode>(node_count)?;
    let child_indices = reader.read_slice::<i32>(child_count)?;
    let attributes = reader.read_slice::<CryXmlAttribute>(attribute_count)?;
    let string_data = reader.read_bytes(string_data_size)?;

    let xml = CryXml {
        nodes,
        child_indices,
        attributes,
        string_data,
    };
    xml.validate()?;
    Ok(xml)
}

/// The `count` entries from `first` on, if they all lie inside a table of `len` entries.
fn table_range(first: i32, count: u16, len: usize) -> Option<Range<usize>> {
    let start = usize::try_from(first).ok()?;
    let end = start.checked_add(usize::from(count))?;
    (end <= len).then_some(start..end)
}

impl<'a> CryXml<'a> {
    /// Check every count, index and offset, and that a walk from the root ends.
    ///
    /// Two quirks of the game's writer are not damage. Of two like siblings it lists the first
    /// one twice, so a node may be a child more than once. The second one stays in the table
    /// with no parent and with a child range that was never filled in, which can lead anywhere.
    /// So the loop, depth and size rules hold for the nodes that the root reaches.
    fn validate(&self) -> Result<(), CryXmlError> {
        if self.nodes.is_empty() {
            return Err(CryXmlError::NoNodes);
        }
        for attribute in self.attributes {
            self.check_string(attribute.key_string_offset)?;
            self.check_string(attribute.value_string_offset)?;
        }
        // Child ranges may overlap, so the size of the table does not limit the work below.
        let links: u64 = self.nodes.iter().map(|node| u64::from(node.child_count)).sum();
        if links > MAX_ITEMS {
            return Err(CryXmlError::TooManyItems);
        }
        for (index, node) in self.nodes.iter().enumerate() {
            self.check_string(node.tag_string_offset)?;
            table_range(node.first_attribute_index, node.attribute_count, self.attributes.len())
                .ok_or(CryXmlError::AttributeRange { node: index })?;
            let children = table_range(node.first_child_index, node.child_count, self.child_indices.len())
                .ok_or(CryXmlError::ChildRange { node: index })?;
            for &child in &self.child_indices[children] {
                if !usize::try_from(child).is_ok_and(|child| child < self.nodes.len()) {
                    return Err(CryXmlError::ChildIndex { node: index, child });
                }
            }
        }

        let reached = self.reached();
        // How often each node is listed as a child of a reached node.
        let mut listed = vec![0u32; self.nodes.len()];
        for (index, _) in reached.iter().enumerate().filter(|(_, reached)| **reached) {
            for child in self.child_nodes(index) {
                listed[child] += 1;
            }
        }
        if listed[0] != 0 {
            return Err(CryXmlError::Loop);
        }

        // Take a node when all its parents are taken: a node in a loop is never taken.
        // `walk` is the level of each node and how often a walk visits it.
        let mut walk = vec![(0usize, 0u64); self.nodes.len()];
        walk[0] = (1, 1);
        let mut ready = vec![0];
        let (mut taken, mut items) = (0, 0u64);
        while let Some(index) = ready.pop() {
            let (level, visits) = walk[index];
            taken += 1;
            items = items.saturating_add(visits.saturating_mul(1 + u64::from(self.nodes[index].attribute_count)));
            if level > MAX_DEPTH {
                return Err(CryXmlError::TooDeep);
            }
            if items > MAX_ITEMS {
                return Err(CryXmlError::TooManyItems);
            }
            for child in self.child_nodes(index) {
                let (child_level, child_visits) = &mut walk[child];
                *child_level = (*child_level).max(level + 1);
                *child_visits = child_visits.saturating_add(visits);
                listed[child] -= 1;
                if listed[child] == 0 {
                    ready.push(child);
                }
            }
        }
        if taken == reached.iter().filter(|reached| **reached).count() {
            Ok(())
        } else {
            Err(CryXmlError::Loop)
        }
    }

    /// For each node, whether a walk from the root comes to it.
    fn reached(&self) -> Vec<bool> {
        let mut reached = vec![false; self.nodes.len()];
        reached[0] = true;
        let mut open = vec![0];
        while let Some(index) = open.pop() {
            for child in self.child_nodes(index) {
                if !std::mem::replace(&mut reached[child], true) {
                    open.push(child);
                }
            }
        }
        reached
    }

    /// The node numbers of the children of node `index`.
    fn child_nodes(&self, index: usize) -> impl Iterator<Item = usize> + 'a {
        let node = &self.nodes[index];
        let start = node.first_child_index as usize;
        self.child_indices[start..start + usize::from(node.child_count)]
            .iter()
            .map(|&child| child as usize)
    }

    fn check_string(&self, offset: u32) -> Result<(), CryXmlError> {
        let size = self.string_data.len();
        if (offset as usize) < size {
            Ok(())
        } else {
            Err(CryXmlError::StringOffset { offset, size })
        }
    }

    /// The root node of the document (always index 0).
    pub fn root(&self) -> &CryXmlNode {
        &self.nodes[0]
    }

    /// Resolve the tag name for a node.
    pub fn node_tag(&self, node: &CryXmlNode) -> &'a str {
        self.get_string(node.tag_string_offset)
    }

    /// Iterate over `(key, value)` attribute pairs for a node.
    pub fn node_attributes(
        &self,
        node: &CryXmlNode,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        let start = node.first_attribute_index as usize;
        let count = node.attribute_count as usize;
        self.attributes[start..start + count].iter().map(|attr| {
            let key = self.get_string(attr.key_string_offset);
            let val = self.get_string(attr.value_string_offset);
            (key, val)
        })
    }

    /// Iterate over the direct child nodes.
    pub fn node_children(&self, node: &CryXmlNode) -> impl Iterator<Item = &'a CryXmlNode> + '_ {
        let start = node.first_child_index as usize;
        let count = node.child_count as usize;
        self.child_indices[start..start + count]
            .iter()
            .map(|&idx| &self.nodes[idx as usize])
    }

    /// Resolve a null-terminated string from the string data section.
    fn get_string(&self, offset: u32) -> &'a str {
        let data = &self.string_data[offset as usize..];
        let len = data.iter().position(|&b| b == 0).unwrap_or(data.len());
        if len == 0 {
            return "";
        }
        // The data is ASCII so this should always succeed.
        std::str::from_utf8(&data[..len]).unwrap_or("")
    }

    /// A copy of the document as CryXmlB bytes, with the attributes that `set` returns for a
    /// node put on that node. A key the node already has gets the new value; another is added.
    /// `set` does not see the nodes that the root does not reach (see `validate`).
    /// Fails if a count or an offset no longer fits in its field.
    pub fn with_attributes<'b>(
        &'b self,
        set: impl Fn(&CryXmlNode) -> Vec<(&'b str, &'b str)>,
    ) -> Result<Vec<u8>, CryXmlError> {
        fn field<T: TryFrom<usize>>(value: usize) -> Result<T, CryXmlError> {
            T::try_from(value).map_err(|_| CryXmlError::TooLarge)
        }
        fn intern(strings: &mut Vec<u8>, value: &str) -> Result<u32, CryXmlError> {
            let offset = field(strings.len())?;
            strings.extend(value.as_bytes());
            strings.push(0);
            Ok(offset)
        }
        let mut nodes = self.nodes.to_vec();
        let mut attributes = self.attributes.to_vec();
        let mut strings = self.string_data.to_vec();
        // The last string may end at the end of the data, with no terminator.
        strings.push(0);
        for (node, reached) in nodes.iter_mut().zip(self.reached()) {
            if !reached {
                continue;
            }
            let changes = set(node);
            if changes.is_empty() {
                continue;
            }
            let mut own: Vec<(&str, &str)> = self.node_attributes(node).collect();
            for (key, value) in changes {
                match own.iter_mut().find(|(name, _)| *name == key) {
                    Some(attribute) => attribute.1 = value,
                    None => own.push((key, value)),
                }
            }
            node.first_attribute_index = field(attributes.len())?;
            node.attribute_count = field(own.len())?;
            for (key, value) in own {
                attributes.push(CryXmlAttribute {
                    key_string_offset: intern(&mut strings, key)?,
                    value_string_offset: intern(&mut strings, value)?,
                });
            }
        }

        let node_table = MAGIC.len() + size_of::<CryXmlHeader>();
        let child_table = node_table + size_of_val(nodes.as_slice());
        let attribute_table = child_table + size_of_val(self.child_indices);
        let string_data = attribute_table + size_of_val(attributes.as_slice());
        let header = CryXmlHeader {
            xml_size: field(string_data + strings.len())?,
            node_table_position: field(node_table)?,
            node_count: field(nodes.len())?,
            attribute_table_position: field(attribute_table)?,
            attribute_count: field(attributes.len())?,
            child_table_position: field(child_table)?,
            child_count: field(self.child_indices.len())?,
            string_data_position: field(string_data)?,
            string_data_size: field(strings.len())?,
        };
        Ok([
            MAGIC.as_slice(),
            header.as_bytes(),
            nodes.as_bytes(),
            self.child_indices.as_bytes(),
            attributes.as_bytes(),
            &strings,
        ]
        .concat())
    }

    // ── XML text output ──────────────────────────────────────────────────

    fn write_node(&self, buf: &mut String, node_index: usize, depth: usize) {
        let node = &self.nodes[node_index];
        let tag = self.get_string(node.tag_string_offset);
        let indent = "  ".repeat(depth);

        let _ = write!(buf, "{indent}<{tag}");

        // Write attributes.
        let attr_start = node.first_attribute_index as usize;
        let attr_count = node.attribute_count as usize;
        for attr in &self.attributes[attr_start..attr_start + attr_count] {
            let key = self.get_string(attr.key_string_offset);
            let val = self.get_string(attr.value_string_offset);
            let _ = write!(buf, " {key}=\"{}\"", escape_xml_attr(val));
        }

        let child_start = node.first_child_index as usize;
        let child_count = node.child_count as usize;

        if child_count == 0 {
            buf.push_str(" />\n");
        } else {
            buf.push_str(">\n");
            for &child_idx in &self.child_indices[child_start..child_start + child_count] {
                self.write_node(buf, child_idx as usize, depth + 1);
            }
            let _ = writeln!(buf, "{indent}</{tag}>");
        }
    }
}

impl fmt::Display for CryXml<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buf = String::new();
        self.write_node(&mut buf, 0, 0);
        f.write_str(&buf)
    }
}

/// Escape the five XML-special characters inside attribute values.
fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}
