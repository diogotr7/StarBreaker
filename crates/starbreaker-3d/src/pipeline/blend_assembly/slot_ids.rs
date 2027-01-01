//! Authored material IDs of the slots that `scene.blend` links.
//!
//! A mesh asset's material datablocks hold `starbreaker_source_material_id`
//! ([`SOURCE_ID_PROPERTY`], the slot's index in the material sidecar).
//! [`source_id`] reads it back from the file, so a reused file gives its own
//! IDs, and none when it was written without them. [`object_property`] makes
//! the scene object's copy, one entry per slot: placeholder materials are
//! shared by name, so they cannot hold an ID. [`host_slots`] reads the host of each slot of the
//! decal host split, which the mesh datablock holds. [`is_cards`] reads the mark of a slot that draws the cards of a far plant.

use std::collections::{HashMap, HashSet};

use starbreaker_blend::{IdPropValue, IDP_ARRAY, IDP_INT};

use super::decal_host::HOST_SLOTS_PROPERTY;
use super::BlendMaterialSlot;
use crate::mtl::MtlFile;
use crate::picture_cards::draws_cards;
use crate::types::Mesh;

pub(super) const SOURCE_ID_PROPERTY: &str = "starbreaker_source_material_id";
/// On the material of a slot with the cards of a far plant.
pub(super) const CARDS_PROPERTY: &str = "starbreaker_picture_cards";
const OBJECT_IDS_PROPERTY: &str = "starbreaker_source_material_ids";

/// The block of the property `name` of type `kind`, in the custom properties at `properties_ptr`
/// (a root group). Offsets: `starbreaker_blend::build_idproperty`.
fn property<'d>(properties_ptr: u64, data_by_ptr: &HashMap<u64, &'d [u8]>, name: &str, kind: u8) -> Option<&'d [u8]> {
    let mut next = ptr_at(data_by_ptr.get(&properties_ptr)?, 96)?;
    let mut visited = HashSet::new();
    while visited.insert(next) {
        let property = *data_by_ptr.get(&next)?;
        let found = property.get(20..84)?.split(|&byte| byte == 0).next()?;
        if found == name.as_bytes() && property[16] == kind {
            return Some(property);
        }
        next = ptr_at(property, 0)?;
    }
    None
}

fn ptr_at(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..at + 8).map(|bytes| u64::from_le_bytes(bytes.try_into().expect("8 bytes")))
}

/// The authored ID in the custom properties of a material.
pub(super) fn source_id(properties_ptr: u64, data_by_ptr: &HashMap<u64, &[u8]>) -> Option<u32> {
    let value = property(properties_ptr, data_by_ptr, SOURCE_ID_PROPERTY, IDP_INT)?.get(120..124)?;
    u32::try_from(i32::from_le_bytes(value.try_into().expect("4 bytes"))).ok()
}

/// The material draws the cards of a far plant ([`CARDS_PROPERTY`]).
pub(super) fn is_cards(properties_ptr: u64, data_by_ptr: &HashMap<u64, &[u8]>) -> bool {
    property(properties_ptr, data_by_ptr, CARDS_PROPERTY, IDP_INT).is_some()
}

/// The property that the file of this mesh needs: one without it is of an older export.
pub(super) fn needed_properties(mesh: &Mesh, materials: &Option<MtlFile>) -> Option<&'static str> {
    let materials = materials.as_ref()?;
    mesh.submeshes.iter().any(|part| draws_cards(mesh, part.material_id, materials)).then_some(CARDS_PROPERTY)
}

/// The host slot of each slot in the custom properties of a mesh. Empty: the mesh has no split.
pub(super) fn host_slots(properties_ptr: u64, data_by_ptr: &HashMap<u64, &[u8]>) -> Vec<Option<usize>> {
    let values = property(properties_ptr, data_by_ptr, HOST_SLOTS_PROPERTY, IDP_ARRAY).and_then(|array| data_by_ptr.get(&ptr_at(array, 88)?));
    let slots = values.into_iter().flat_map(|values| values.chunks_exact(4)).map(|slot| i32::from_le_bytes(slot.try_into().expect("4 bytes")));
    slots.map(|slot| usize::try_from(slot).ok()).collect()
}

/// The int array of a scene object: the ID of each slot, -1 for a slot with
/// none. `None` when no slot has one.
pub(super) fn object_property(slots: &[BlendMaterialSlot]) -> Option<(String, IdPropValue)> {
    slots.iter().any(|slot| slot.source_id.is_some()).then(|| {
        let ids = slots.iter().map(|slot| slot.source_id.map_or(-1, |id| id as i32)).collect();
        (OBJECT_IDS_PROPERTY.to_string(), IdPropValue::IntArray(ids))
    })
}
