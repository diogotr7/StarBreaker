//! The projected decals in the paint table: [`PaintTable::decal_properties`].
//!
//! A decal object that some paint changes has a row for each paint, as the other objects, and its slots all belong
//! to its mesh. It has the list of its meshes too, and one that says which paints hide it. The mark
//! [`HAS_DECALS`] on the package root says that the file has the decals of every paint. The add-on takes it off when
//! it makes the decals itself.
//!
//! The empties of the projectors and the root have texts about the decals: [`PaintTable::changing_texts`] gives
//! those of the other paints.

use serde_json::{Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_python_json;

use super::{PaintTable, EMPTY_SLOT, NO_RECORD};

pub(super) const HAS_DECALS: &str = "starbreaker_paint_decals";

/// What a decal object shows in one paint.
#[derive(Clone, PartialEq)]
pub(in super::super) struct DecalRow {
    /// The place in the meshes of the object.
    pub(in super::super) mesh: usize,
    /// The material of each slot, and its copy when the slot is a raised sheet.
    pub(in super::super) materials: Vec<String>,
    pub(in super::super) copies: Vec<Option<String>>,
}

impl PaintTable {
    /// The file has the projected decals of the first `paints` of the table.
    pub(in super::super) fn add_decals(&mut self, paints: usize) {
        self.has_decals = !self.is_empty() && paints == self.paints.len();
    }

    /// The properties of a decal object; none when it is the same in each paint. `paints`: `None` hides it. The first
    /// of the `meshes` is the one that the file shows.
    pub(in super::super) fn decal_properties(&mut self, paints: &[Option<DecalRow>], meshes: &[u64]) -> Vec<(String, IdPropValue)> {
        if !self.has_decals || paints.iter().all(|paint| *paint == paints[0]) {
            return Vec::new();
        }
        let property = |name: String, numbers: Vec<i32>| (name, IdPropValue::IntArray(numbers));
        let slots = paints.iter().flatten().next().map_or(0, |row| row.materials.len());
        let mut properties = Vec::new();
        for (paint, row) in paints.iter().enumerate() {
            let numbers = match row {
                Some(row) => row.materials.iter().map(|name| self.registry.number(name)).collect(),
                None => vec![NO_RECORD; slots],
            };
            properties.push(property(format!("starbreaker_paint_slots_{paint}"), numbers));
            if let Some(row) = row.as_ref().filter(|row| row.copies.iter().any(Option::is_some)) {
                let numbers = row.copies.iter().map(|copy| copy.as_ref().map_or(EMPTY_SLOT, |name| self.registry.number(name))).collect();
                properties.push(property(format!("starbreaker_paint_sheets_{paint}"), numbers));
            }
        }
        properties.push(property("starbreaker_paint_meshes".into(), paints.iter().map(|row| row.as_ref().map_or(0, |row| row.mesh) as i32).collect()));
        properties.extend(meshes.iter().enumerate().map(|(place, mesh)| (format!("starbreaker_paint_mesh_{place}"), IdPropValue::LinkedMesh(*mesh))));
        if paints.iter().any(Option::is_none) {
            properties.push(property("starbreaker_paint_hidden".into(), paints.iter().map(|row| i32::from(row.is_none())).collect()));
        }
        properties
    }

    /// The texts that are not the same in each paint, by the name of their property. `texts`: the text for each paint.
    pub(in super::super) fn changing_texts(&self, texts: &[(&str, Vec<String>)]) -> Option<(String, IdPropValue)> {
        let changing = texts.iter().filter(|(_, texts)| texts.iter().any(|text| *text != texts[0]));
        let changing: Map<String, Value> = changing.map(|(name, texts)| (name.to_string(), Value::from(texts.clone()))).collect();
        let is_wanted = self.has_decals && !changing.is_empty();
        is_wanted.then(|| ("starbreaker_paint_texts".to_string(), IdPropValue::String(to_python_json(&Value::Object(changing)))))
    }
}
