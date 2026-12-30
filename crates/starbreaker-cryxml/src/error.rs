//! The errors of the CryXmlB reader and writer.

/// Errors produced when reading or writing CryXmlB binary data.
#[derive(Debug, thiserror::Error)]
pub enum CryXmlError {
    /// The data did not start with the expected `CryXmlB\0` magic bytes.
    #[error("invalid magic: expected CryXmlB")]
    InvalidMagic,

    /// A lower-level binary parse error occurred.
    #[error(transparent)]
    Parse(#[from] starbreaker_common::ParseError),

    /// The node table is empty, so there is no root.
    #[error("damaged CryXmlB: no nodes")]
    NoNodes,

    /// The attributes of a node are not all inside the attribute table.
    #[error("damaged CryXmlB: node {node} has attributes outside the attribute table")]
    AttributeRange { node: usize },

    /// The child list of a node is not all inside the child table.
    #[error("damaged CryXmlB: node {node} has children outside the child table")]
    ChildRange { node: usize },

    /// A child list names a node that does not exist.
    #[error("damaged CryXmlB: node {node} has child {child}, which is not in the node table")]
    ChildIndex { node: usize, child: i32 },

    /// A tag, key or value starts outside the string data.
    #[error("damaged CryXmlB: string offset {offset} is outside the {size} bytes of string data")]
    StringOffset { offset: u32, size: usize },

    /// Following the children from the root leads back to a node on the way.
    #[error("damaged CryXmlB: the nodes form a loop")]
    Loop,

    /// Nodes that are listed as a child many times make the tree larger than
    /// [`crate::MAX_ITEMS`].
    #[error("damaged CryXmlB: more than {} nodes and attributes in the whole tree", crate::MAX_ITEMS)]
    TooManyItems,

    /// The tree has more than [`crate::MAX_DEPTH`] levels.
    #[error("damaged CryXmlB: more than {} levels of nodes", crate::MAX_DEPTH)]
    TooDeep,

    /// A document does not fit in the integer widths of the format.
    #[error("document too large for CryXmlB")]
    TooLarge,
}
