//! The materials of a table in `scene.blend`, by number: [`MaterialRegistry`] and [`registry_property`].
//!
//! The package root points at a text datablock, and the text has a real pointer for each number, so Blender keeps
//! the materials that no slot shows now. The rows of the objects have the numbers. The paint table (`paint_table.rs`),
//! the choice table (`choice_table.rs`) and the Game match table (`game_match.rs`) each have one.
//!
//! Why a text: Blender gives the render each material that a custom property of an object points at, with its images,
//! also when nothing shows it. It does not follow the pointers of a text (WOR-4551).

use std::collections::HashMap;

use starbreaker_blend::{build_material_with_node_tree_and_properties, write_text, IdPropValue, MaterialPointers, PtrAlloc};

use crate::error::Error;

/// The line of the text: the user sees it in Blender's Text Editor.
const NOTE: &str = "The StarBreaker add-on needs this text. It keeps materials that no object shows now: of other paints, \
                    of other hair, or of the Game match lighting mode. Do not delete it.";

#[derive(Default)]
pub(super) struct MaterialRegistry {
    names: Vec<String>,
    numbers: HashMap<String, i32>,
}

impl MaterialRegistry {
    /// The number of the material, a new one for a name that is not there.
    pub(super) fn number(&mut self, name: &str) -> i32 {
        *self.numbers.entry(name.to_string()).or_insert_with(|| {
            self.names.push(name.to_string());
            self.names.len() as i32 - 1
        })
    }

    /// The materials in the order of their numbers.
    pub(super) fn names(&self) -> &[String] {
        &self.names
    }
}

/// The property `property` of the package root: a pointer to the text `text`, which this writes to `texts`. The text
/// has number as text -> pointer to the material, for `names` in the order of their numbers. `blocks`: the address and
/// the name of each material of the file.
pub(super) fn registry_property(
    ptrs: &mut PtrAlloc, texts: &mut Vec<u8>, (property, text): (&str, &str), names: &[String], blocks: &[(u64, String)],
) -> Result<(String, IdPropValue), Error> {
    let error = |error| Error::Other(format!("{property} of scene.blend: {error}"));
    let blocks: Vec<_> =
        blocks.iter().map(|(ptr, name)| (*ptr, build_material_with_node_tree_and_properties(name, 0, 0))).collect();
    let pointers = MaterialPointers::new(&blocks).map_err(error)?;
    let registry: Result<Vec<_>, _> =
        names.iter().enumerate().map(|(number, name)| Ok((number.to_string(), pointers.value(name)?))).collect();
    let text = write_text(texts, ptrs, text, NOTE, registry.map_err(error)?);
    Ok((property.to_string(), IdPropValue::Text(text)))
}
