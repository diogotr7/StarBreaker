//! Authored material IDs of the slots that `scene.blend` links.
//!
//! A mesh asset's material datablocks hold `starbreaker_source_material_id`
//! ([`SOURCE_ID_PROPERTY`], the slot's index in the material sidecar).
//! [`source_id`] reads it back from the file, so a reused file gives its own
//! IDs, and none when it was written without them. [`object_property`] makes
//! the scene object's copy, one entry per slot: placeholder materials are
//! shared by name, so they cannot hold an ID.

use std::collections::{HashMap, HashSet};

use starbreaker_blend::{IdPropValue, IDP_INT};

use super::BlendMaterialSlot;

pub(super) const SOURCE_ID_PROPERTY: &str = "starbreaker_source_material_id";
const OBJECT_IDS_PROPERTY: &str = "starbreaker_source_material_ids";

/// The authored ID in the custom properties at `properties_ptr` (the root
/// group of a material). Offsets: `starbreaker_blend::build_idproperty`.
pub(super) fn source_id(properties_ptr: u64, data_by_ptr: &HashMap<u64, Vec<u8>>) -> Option<u32> {
    let ptr_at = |data: &[u8], at: usize| {
        data.get(at..at + 8).map(|bytes| u64::from_le_bytes(bytes.try_into().expect("8 bytes")))
    };
    let mut next = ptr_at(data_by_ptr.get(&properties_ptr)?, 96)?;
    let mut visited = HashSet::new();
    while visited.insert(next) {
        let property = data_by_ptr.get(&next)?;
        let name = property.get(20..84)?.split(|&byte| byte == 0).next()?;
        if name == SOURCE_ID_PROPERTY.as_bytes() && property[16] == IDP_INT {
            let value = property.get(120..124)?;
            return u32::try_from(i32::from_le_bytes(value.try_into().expect("4 bytes"))).ok();
        }
        next = ptr_at(property, 0)?;
    }
    None
}

/// The int array of a scene object: the ID of each slot, -1 for a slot with
/// none. `None` when no slot has one.
pub(super) fn object_property(slots: &[BlendMaterialSlot]) -> Option<(String, IdPropValue)> {
    slots.iter().any(|slot| slot.source_id.is_some()).then(|| {
        let ids = slots.iter().map(|slot| slot.source_id.map_or(-1, |id| id as i32)).collect();
        (OBJECT_IDS_PROPERTY.to_string(), IdPropValue::IntArray(ids))
    })
}
