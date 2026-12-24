//! Which part of the scene each scene instance hangs on (`PartTree`).
//!
//! A port may attach to the part itself and not to a helper (DataCore: empty
//! helper name, `useEntityAttachment`). `scene.json` then still gives the port
//! name as `parent_node_name`, and the transform is relative to the parent
//! part. The add-on import has the same rule in `importer/part_tree.py`.
//!
//! A missile is the exception (`missile_without_offset`): its rack is not a place
//! for it, only a node or an offset is. Without both the game data do not say
//! where it goes, so it stays in the scene, hidden.

use std::collections::HashMap;

use super::LinkedMeshInstance;

/// Whether a `scene.json` child is a missile (DataCore `AttachDef.Type`) whose
/// port has no offset of its own.
pub(super) fn missile_without_offset(child: &serde_json::Value) -> bool {
    let zero = |key| super::manifest_vec3(child, key).is_none_or(|offset| offset == [0.0; 3]);
    child.get("item_type").and_then(|value| value.as_str()) == Some("Missile")
        && zero("offset_position")
        && zero("offset_rotation")
}

struct Part {
    /// First anchor of the part: its frame, in scene axes like every anchor.
    anchor: u64,
    /// `scene_instance_id` of the parent part. `None` for the ship itself and
    /// for a part whose parent is not in the scene.
    parent: Option<usize>,
    is_ship: bool,
}

/// The scene parts placed so far, keyed by `scene_instance_id`.
#[derive(Default)]
pub(super) struct PartTree<'a> {
    parts: HashMap<usize, Part>,
    /// The last part of each entity name: a child follows its own parent in `scene.json`.
    last_by_name: HashMap<&'a str, usize>,
}

impl<'a> PartTree<'a> {
    /// Record the part of `instance`; its further mesh objects change nothing.
    pub fn place(&mut self, instance: &'a LinkedMeshInstance, anchor: u64) {
        let id = instance.scene_instance_id;
        if self.parts.contains_key(&id) {
            return;
        }
        let owner = instance.parent_entity_name.as_deref();
        let parent = owner.and_then(|name| self.last_by_name.get(name).copied());
        // Every child names its parent entity; only the ship has none.
        self.parts.insert(id, Part { anchor, parent, is_ship: owner.is_none() });
        self.last_by_name.insert(&instance.entity_name, id);
    }

    /// The parent part of `id`, then the parts further up, closest first.
    pub fn ancestors(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        let up = |id: usize| self.parts.get(&id).and_then(|part| part.parent);
        std::iter::successors(up(id), move |&id| up(id))
    }

    /// The anchor of the parent part of `id`: where it hangs when no part above
    /// it has its node. `None` for a child of the ship, which stays on the ship
    /// root, and for a part whose parent is not in the scene.
    pub fn parent_anchor(&self, id: usize) -> Option<u64> {
        let parent = self.parts.get(&self.parts.get(&id)?.parent?)?;
        (!parent.is_ship).then_some(parent.anchor)
    }
}
