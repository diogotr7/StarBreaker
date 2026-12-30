//! The blockers of the lamps in the paint table: [`PaintTable::lamp_properties`].
//!
//! The collection of a lamp (`lamp_blockers.rs`) can be another one in another paint: a paint that takes the
//! faces near the lamp away, or puts them there, changes what its rays meet. Such a lamp has a pointer to each of its
//! collections, and the list that says which one each paint uses.

use std::collections::HashMap;

use starbreaker_blend::IdPropValue;

use super::{PaintTable, EMPTY_SLOT};

impl PaintTable {
    /// The file has the projected decals of every paint, so each paint knows the meshes near its lamps.
    pub(in super::super) fn has_decals(&self) -> bool {
        self.has_decals
    }

    /// The file has the blockers of the lamps in the first `paints` of the table.
    pub(in super::super) fn add_blockers(&mut self, paints: usize) {
        self.has_blockers = self.has_decals && paints == self.paints.len();
    }

    /// The properties of a lamp; none when its collection is the same in each paint. `paints`: for each paint, lamp ->
    /// the address of its collection.
    pub(in super::super) fn lamp_properties(&self, lamp: usize, paints: &[HashMap<usize, u64>]) -> Vec<(String, IdPropValue)> {
        let shown: Vec<Option<u64>> = paints.iter().map(|collections| collections.get(&lamp).copied()).collect();
        if !self.has_blockers || shown.iter().all(|collection| *collection == shown[0]) {
            return Vec::new();
        }
        let mut collections: Vec<u64> = Vec::new();
        let mut place = |collection: u64| {
            collections.iter().position(|known| *known == collection).unwrap_or_else(|| {
                collections.push(collection);
                collections.len() - 1
            }) as i32
        };
        let places = shown.iter().map(|collection| collection.map_or(EMPTY_SLOT, &mut place)).collect();
        let mut properties = vec![("starbreaker_paint_blockers".to_string(), IdPropValue::IntArray(places))];
        let pointer = |(place, collection): (usize, &u64)| (format!("starbreaker_paint_blocker_{place}"), IdPropValue::Collection(*collection));
        properties.extend(collections.iter().enumerate().map(pointer));
        properties
    }
}
