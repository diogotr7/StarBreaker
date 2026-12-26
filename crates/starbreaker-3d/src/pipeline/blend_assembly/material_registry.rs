//! The materials of a table in `scene.blend`, by number: [`MaterialRegistry`].
//!
//! The package root has a real pointer for each number, so Blender keeps the materials that no slot
//! shows now. The rows of the objects have the numbers. The paint table (`paint_table.rs`) and the
//! choice table (`choice_table.rs`) each have one.

use std::collections::HashMap;

use starbreaker_blend::{build_material_with_node_tree_and_properties, IdPropValue, MaterialPointers};

use crate::error::Error;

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

    /// The property of the package root: number as text -> pointer to the material. `blocks`: the
    /// address and the name of each material of the file.
    pub(super) fn property(&self, name: &str, blocks: &[(u64, String)]) -> Result<(String, IdPropValue), Error> {
        let error = |error| Error::Other(format!("{name} of scene.blend: {error}"));
        let blocks: Vec<_> =
            blocks.iter().map(|(ptr, name)| (*ptr, build_material_with_node_tree_and_properties(name, 0, 0))).collect();
        let pointers = MaterialPointers::new(&blocks).map_err(error)?;
        let registry: Result<Vec<_>, _> =
            self.names.iter().enumerate().map(|(number, name)| Ok((number.to_string(), pointers.value(name)?))).collect();
        Ok((name.to_string(), IdPropValue::Group(registry.map_err(error)?)))
    }
}
