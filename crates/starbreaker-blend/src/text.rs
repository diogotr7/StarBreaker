//! Text datablocks: [`write_text`].
//!
//! A custom property of a text can point at a datablock. Blender keeps that datablock in the file, but does not
//! give it to the render, as it does with a pointer on an object, a mesh, a collection or an image (measured in
//! Blender 5.3.1, WOR-4551).

use crate::dna::Record;
use crate::idprop::{write_idprop_blocks, Properties};
use crate::{write_block, BlendSink, IdPropValue, PtrAlloc};

/// `TXT_ISDIRTY | TXT_ISMEM`: a text with no file on disk, as `BKE_text_add` makes it.
const IN_MEMORY: i32 = 1 | 4;

/// Write a text of one line with these custom properties. Gives its address.
pub fn write_text(out: &mut dyn BlendSink, ptrs: &mut PtrAlloc, name: &str, line: &str, properties: Vec<(String, IdPropValue)>) -> u64 {
    assert!(!line.contains('\n'), "one line: {line:?}");
    let [text, text_line, characters] = std::array::from_fn(|_| ptrs.alloc());
    let properties = Properties::new(ptrs, properties);
    Record::new("Text")
        .text("id.name", &format!("TX{name}"))
        .ptr("id.properties", properties.root_ptr())
        .i32("flags", IN_MEMORY)
        .list("lines", &[text_line])
        .ptr("curl", text_line)
        .ptr("sell", text_line)
        .write(out, b"TX\0\0", text);
    if let Some(properties) = properties.blocks() {
        write_idprop_blocks(out, properties);
    }
    let len = i32::try_from(line.len()).expect("a line of a text");
    Record::new("TextLine").ptr("line", characters).i32("len", len).write(out, b"DATA", text_line);
    write_block(out, b"DATA", 0, characters, 1, &[line.as_bytes(), &[0]].concat());
    text
}
