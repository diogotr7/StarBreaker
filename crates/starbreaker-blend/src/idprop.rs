//! Allocation and block-writing helpers for Blender IDProperty trees.
//!
//! [`allocate_idprop_blocks`] builds the properties of one ID, groups in groups
//! included, and [`write_idprop_blocks`] writes them. [`Properties`] also keeps their values,
//! so a copy of a datablock can have the same ones. [`MaterialPointers`] holds the
//! addresses of the materials a file writes, for properties that point at one.

use rustc_hash::FxHashMap;

use crate::reader::cstr;
use crate::{build_idprop_tree, write_block, IdPropValue, PtrAlloc, SDNA_IDX_IDPROPERTY};

/// The address of a material block. Only [`MaterialPointers`] makes one, so a
/// property cannot point at a material the file does not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialPointer(u64);

impl MaterialPointer {
    pub(crate) fn address(self) -> u64 {
        self.0
    }
}

/// Why a property cannot point at a material.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MaterialPointerError {
    #[error("a custom property points at material {0:?}, which is not in the file")]
    NotInFile(String),
    #[error("two materials in the file have the name {0:?}")]
    Duplicate(String),
}

/// The materials of one file by name.
#[derive(Clone, Debug)]
pub struct MaterialPointers(FxHashMap<String, u64>);

impl MaterialPointers {
    /// `blocks` are the `MA` blocks the file writes, `(address, bytes)`: the names
    /// come from the bytes, so they are the names Blender sees.
    pub fn new(blocks: &[(u64, Vec<u8>)]) -> Result<Self, MaterialPointerError> {
        let mut by_name = FxHashMap::default();
        for (address, data) in blocks {
            let name = cstr(data, 42, 256); // ID.name, after the "MA"
            if by_name.insert(name.to_owned(), *address).is_some() {
                return Err(MaterialPointerError::Duplicate(name.to_owned()));
            }
        }
        Ok(Self(by_name))
    }

    /// The property value that points at the material `name`.
    pub fn value(&self, name: &str) -> Result<IdPropValue, MaterialPointerError> {
        let address = self.0.get(name).ok_or_else(|| MaterialPointerError::NotInFile(name.to_owned()))?;
        Ok(IdPropValue::Material(MaterialPointer(*address)))
    }
}

/// Allocated IDProperty blocks ready to write after their owning ID block.
#[derive(Clone, Debug)]
pub struct IdPropBlocks {
    pub root_ptr: u64,
    pub root: Vec<u8>,
    /// Every property below the root, the members of nested groups included.
    pub children: Vec<(u64, Vec<u8>)>,
    /// Raw DATA blocks a child points at: string text and array values.
    pub strings: Vec<(u64, Vec<u8>)>,
}

/// The custom properties of one datablock or node, with their blocks. Empty by default.
#[derive(Clone, Debug, Default)]
pub struct Properties {
    values: Vec<(String, IdPropValue)>,
    blocks: Option<IdPropBlocks>,
}

impl Properties {
    pub fn new(ptrs: &mut PtrAlloc, values: Vec<(String, IdPropValue)>) -> Self {
        Self { blocks: allocate_idprop_blocks(ptrs, values.clone()), values }
    }

    /// The same properties for a copy of their owner: each block has an address of its own.
    pub fn renewed(&self, ptrs: &mut PtrAlloc) -> Self {
        Self::new(ptrs, self.values.clone())
    }

    pub fn values(&self) -> &[(String, IdPropValue)] {
        &self.values
    }

    /// The text of the property `name`.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.values.iter().find_map(|(key, value)| match value {
            IdPropValue::String(text) if key == name => Some(&**text),
            _ => None,
        })
    }

    pub fn blocks(&self) -> Option<&IdPropBlocks> {
        self.blocks.as_ref()
    }

    /// The address for `ID.properties` or `bNode.prop`: 0 when there are none.
    pub fn root_ptr(&self) -> u64 {
        self.blocks.as_ref().map_or(0, |blocks| blocks.root_ptr)
    }
}

/// Allocate and build IDProperty blocks using Blender's required block order.
pub fn allocate_idprop_blocks(
    ptrs: &mut PtrAlloc,
    props: Vec<(String, IdPropValue)>,
) -> Option<IdPropBlocks> {
    if props.is_empty() {
        return None;
    }
    let root_ptr = ptrs.alloc();
    let child_ptrs = (0..props.len()).map(|_| ptrs.alloc()).collect::<Vec<_>>();
    let string_ptrs = props
        .iter()
        .filter(|(_, value)| value.has_data_block())
        .map(|_| ptrs.alloc())
        .collect::<Vec<_>>();
    let (root, mut children, mut strings) = build_idprop_tree(root_ptr, &child_ptrs, &string_ptrs, &props);
    for (idx, (_, value)) in props.into_iter().enumerate() {
        let IdPropValue::Group(members) = value else { continue };
        let Some(group) = allocate_idprop_blocks(ptrs, members) else { continue };
        // The member list (first, last) and its length; the child keeps its own name and links.
        for range in [96..112, 128..136] {
            children[idx].1[range.clone()].copy_from_slice(&group.root[range]);
        }
        children.extend(group.children);
        strings.extend(group.strings);
    }
    Some(IdPropBlocks {
        root_ptr,
        root,
        children,
        strings,
    })
}

/// Write allocated IDProperty blocks in Blender-compatible root/child/data order.
pub fn write_idprop_blocks(out: &mut dyn crate::BlendSink, props: &IdPropBlocks) {
    write_block(
        out,
        b"DATA",
        SDNA_IDX_IDPROPERTY,
        props.root_ptr,
        1,
        &props.root,
    );
    for (child_ptr, child_data) in &props.children {
        write_block(out, b"DATA", SDNA_IDX_IDPROPERTY, *child_ptr, 1, child_data);
        if let Some((string_ptr, string_data)) = props.strings.iter().find(|(ptr, _)| {
            u64::from_le_bytes(child_data[88..96].try_into().unwrap()) == *ptr
        }) {
            write_block(out, b"DATA", 0, *string_ptr, 1, string_data);
        }
    }
}
