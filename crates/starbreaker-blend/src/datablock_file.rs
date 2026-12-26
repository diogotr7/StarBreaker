//! A `.blend` file that has only datablocks to append, with no scene: [`build_datablock_file`].
//!
//! The address of each block comes from its place in the file. So the same datablocks give the
//! same bytes, whatever else the export wrote before them.

use rustc_hash::FxHashMap;

use crate::dna::{layout_at, PointerField};
use crate::{build_file_global, write_block, write_block_header, BLEND_MAGIC, DNA1_BYTES, SDNA_IDX_DNA1, SDNA_IDX_FILE_GLOBAL};

const BLOCK_HEADER_SIZE: usize = 32;
/// The address of the first block, and the step to the next one (as `PtrAlloc`).
const FIRST_ADDRESS: u64 = 0x1000;
const ADDRESS_STEP: u64 = 0x10;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DatablockFileError {
    #[error("block {0} does not fit its struct or the file")]
    Block(usize),
    #[error("two blocks have the address {0:#x}")]
    SameAddress(u64),
    #[error("{0}.{1} points at a block that is not in the file")]
    NotInFile(&'static str, &'static str),
}

struct Block {
    sdna_index: u32,
    count: usize,
    /// Where the data is.
    start: usize,
    end: usize,
}

/// The file of `blocks`: whole datablocks, each followed by its data. Every block that one of them
/// points at must be there too.
pub fn build_datablock_file(mut blocks: Vec<u8>) -> Result<Vec<u8>, DatablockFileError> {
    renumber(&mut blocks)?;
    let mut out = Vec::with_capacity(BLEND_MAGIC.len() + blocks.len() + DNA1_BYTES.len() + 1024);
    out.extend_from_slice(BLEND_MAGIC);
    write_block(&mut out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &build_file_global(0, 0, 0));
    out.extend_from_slice(&blocks);
    write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
    Ok(out)
}

/// Give each block the address of its place, and each pointer the new address of its block.
fn renumber(bytes: &mut [u8]) -> Result<(), DatablockFileError> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut addresses: FxHashMap<u64, (u64, usize)> = FxHashMap::default();
    let mut at = 0;
    while at < bytes.len() {
        let index = blocks.len();
        let start = at + BLOCK_HEADER_SIZE;
        let header = bytes.get(at..start).ok_or(DatablockFileError::Block(index))?;
        let number = |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().expect("4 bytes"));
        let (sdna_index, len, count) = (number(4), number(16) as usize, number(24) as usize);
        let old = read_address(header, 8);
        let new = FIRST_ADDRESS + index as u64 * ADDRESS_STEP;
        if start + len > bytes.len() {
            return Err(DatablockFileError::Block(index));
        }
        if addresses.insert(old, (new, index)).is_some() {
            return Err(DatablockFileError::SameAddress(old));
        }
        bytes[at + 8..at + 16].copy_from_slice(&new.to_le_bytes());
        blocks.push(Block { sdna_index, count, start, end: start + len });
        at = start + len;
    }
    // Blocks of addresses, with the field that points at each: they have no struct of their own.
    let mut arrays: Vec<(usize, &'static str, &'static str)> = Vec::new();
    let mut pointers: FxHashMap<u32, Vec<PointerField>> = FxHashMap::default();
    for (index, block) in blocks.iter().enumerate().filter(|(_, block)| block.sdna_index != 0) {
        let layout = layout_at(block.sdna_index).ok_or(DatablockFileError::Block(index))?;
        if block.end - block.start != layout.size * block.count {
            return Err(DatablockFileError::Block(index));
        }
        let fields = pointers.entry(block.sdna_index).or_insert_with(|| layout.pointers());
        for element in (block.start..block.end).step_by(layout.size) {
            for field in fields.iter() {
                let target = replace(bytes, element + field.offset, &addresses, (layout.name, field.name))?;
                if let Some(target) = target.filter(|_| field.to_addresses) {
                    arrays.push((target, layout.name, field.name));
                }
            }
        }
    }
    for (target, name, field) in arrays {
        for at in (blocks[target].start..blocks[target].end).step_by(8) {
            replace(bytes, at, &addresses, (name, field))?;
        }
    }
    Ok(())
}

/// Replace the address at `at`. Gives the block that it points at.
fn replace(
    bytes: &mut [u8], at: usize, addresses: &FxHashMap<u64, (u64, usize)>, (name, field): (&'static str, &'static str),
) -> Result<Option<usize>, DatablockFileError> {
    let old = read_address(bytes, at);
    if old == 0 {
        return Ok(None);
    }
    let &(new, target) = addresses.get(&old).ok_or(DatablockFileError::NotInFile(name, field))?;
    bytes[at..at + 8].copy_from_slice(&new.to_le_bytes());
    Ok(Some(target))
}

fn read_address(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_tree::{NodeGroup, SocketValue};
    use crate::reader::{ptr_at, BlendFile};
    use crate::{allocate_idprop_blocks, build_material_with_node_tree_and_properties, write_idprop_blocks, IdPropValue, PtrAlloc};
    use crate::dna::{layout, Record};

    /// A material with a property and a group, after `before` other blocks of the export.
    fn blocks(before: usize) -> Vec<u8> {
        let mut ptrs = PtrAlloc::new(0x1000);
        (0..before).for_each(|_| {
            ptrs.alloc();
        });
        let group = NodeGroup::new(&mut ptrs, "group", &[], &[("a", SocketValue::Float(1.0)), ("b", SocketValue::Float(2.0))]);
        let properties = allocate_idprop_blocks(&mut ptrs, vec![("key".into(), IdPropValue::String("text".into()))]).unwrap();
        let mut out = Vec::new();
        let material = build_material_with_node_tree_and_properties("m", 0, properties.root_ptr);
        Record::from_bytes("Material", material).write(&mut out, b"MA\0\0", ptrs.alloc());
        write_idprop_blocks(&mut out, &properties);
        group.write(&mut out).unwrap();
        out
    }

    #[test]
    fn the_same_datablocks_give_the_same_file() {
        let file = build_datablock_file(blocks(0)).unwrap();
        assert_ne!(blocks(0), blocks(7));
        assert_eq!(file, build_datablock_file(blocks(7)).unwrap());

        let blend = BlendFile::parse(&file).unwrap();
        let material = blend.ids(b"MA").next().unwrap();
        assert_eq!(blend.block(ptr_at(material.data, layout("ID").offset("properties"))).unwrap().sdna, crate::SDNA_IDX_IDPROPERTY);
        let group = blend.ids(b"NT").next().unwrap();
        let items = blend.ptr_array(ptr_at(group.data, layout("bNodeTree").offset("tree_interface.root_panel.items_array")));
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| blend.block(*item).is_some()), "an array of addresses has the new ones");
    }

    #[test]
    fn a_pointer_out_of_the_file_is_an_error() {
        let mut out = Vec::new();
        Record::new("Material").ptr("nodetree", 0x5000).write(&mut out, b"MA\0\0", 0x1000);
        assert_eq!(build_datablock_file(out), Err(DatablockFileError::NotInFile("Material", "nodetree")));
    }
}
