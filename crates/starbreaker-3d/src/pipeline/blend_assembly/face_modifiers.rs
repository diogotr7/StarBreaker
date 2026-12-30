//! The modifiers of `scene.blend` that take the NoDraw faces out of an object and move its glass panes
//! apart: [`FaceModifiers`], the port of the add-on's `importer/nodraw_faces.py` and `importer/glass_panes.py`.
//!
//! They follow the slots and the faces that the file shows, so [`FaceModifiers::plan`] comes after the last
//! pass that changes a slot or a mesh. The node groups are in `starbreaker-nodes` (`face_modifiers.rs`), and the rule
//! for a slot is in `decal_receiver.rs`: the projected decals and the lamps use what the modifiers give.
//! At a paint change the add-on sets them again (`runtime/paint_table.py`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use starbreaker_blend::node_tree::NodeGroup;
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::{NodesModifier, PtrAlloc};
use starbreaker_nodes::{glass_panes_group, nodraw_faces_group};

use super::decal_receiver::modifiers;
use super::foreign_hosts::read_meshes;
use super::package_files::PackageFiles;
use super::scene_materials::SceneMaterial;
use super::LinkedMeshInstance;
use crate::error::Error;

/// A mesh object as the file shows it.
pub(super) struct ShownObject<'a> {
    /// Its place in the mesh objects of the scene.
    pub(super) entry: usize,
    pub(super) instance: &'a LinkedMeshInstance,
    /// `None`: the linked mesh, which nobody has read yet.
    pub(super) mesh: Option<&'a Arc<Mesh>>,
    /// The finished material of each slot.
    pub(super) materials: Vec<Option<&'a SceneMaterial>>,
}

/// Each slot of the objects has a finished material. An object with no sidecar does not count.
pub(super) fn have_finished_slots(objects: &[ShownObject]) -> bool {
    objects.iter().filter(|object| object.instance.material_sidecar.is_some()).all(|object| object.materials.iter().all(Option::is_some))
}

/// Objects with the same slots share a group.
#[derive(Default)]
struct Groups(BTreeMap<Vec<u32>, NodeGroup>);

impl Groups {
    fn modifier(&mut self, ptrs: &mut PtrAlloc, slots: Vec<u32>, new: fn(&mut PtrAlloc, &[u32]) -> NodeGroup) -> Option<NodesModifier> {
        if slots.is_empty() {
            return None;
        }
        let group = self.0.entry(slots).or_insert_with_key(|slots| new(ptrs, slots)).ptr();
        Some(NodesModifier::new(ptrs, group))
    }
}

/// The modifiers of one `scene.blend`.
#[derive(Default)]
pub(super) struct FaceModifiers {
    nodraw_faces: Groups,
    glass_panes: Groups,
    /// By entry: the modifier for the NoDraw faces and the one for the glass panes.
    pub(super) objects: HashMap<usize, (Option<NodesModifier>, Option<NodesModifier>)>,
}

impl FaceModifiers {
    /// An error: a linked mesh cannot be read. The file then has no such modifiers, and the step
    /// `materials` stays open.
    pub(super) fn plan(ptrs: &mut PtrAlloc, files: &PackageFiles, objects: Vec<ShownObject>) -> Result<Self, String> {
        let with_slots = objects.into_iter().filter_map(|object| {
            let slots = modifiers(&object.materials, None, None);
            (!slots.removed.is_empty() || !slots.panes.is_empty()).then_some((object, slots))
        });
        let with_slots: Vec<_> = with_slots.collect();
        let linked = read_meshes(files, with_slots.iter().filter(|(object, _)| object.mesh.is_none()).map(|(object, _)| object.instance))?;
        let mut made = Self::default();
        for (ShownObject { entry, instance, mesh, .. }, slots) in with_slots {
            let mesh = mesh.unwrap_or_else(|| &linked[&(&*instance.mesh_asset, &*instance.mesh_name)].0);
            let used = used_slots(mesh);
            let of_faces = |slots: Vec<u32>| slots.into_iter().filter(|slot| used.contains(&i64::from(*slot))).collect();
            let nodraw_faces = made.nodraw_faces.modifier(ptrs, of_faces(slots.removed), nodraw_faces_group);
            let glass_panes = made.glass_panes.modifier(ptrs, of_faces(slots.panes), glass_panes_group);
            made.objects.insert(entry, (nodraw_faces, glass_panes));
        }
        Ok(made)
    }

    /// The node groups of the modifiers.
    pub(super) fn write_groups(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        let mut groups = self.nodraw_faces.0.values().chain(self.glass_panes.0.values());
        groups.try_for_each(|group| group.write(out)).map_err(|error| Error::Other(format!("face modifiers of scene.blend: {error}")))
    }
}

/// The slots that at least one face has.
fn used_slots(mesh: &Mesh) -> HashSet<i64> {
    let faces = 0..mesh.arrays.face_offsets.len().saturating_sub(1);
    faces.map(|face| mesh.arrays.material_index.get(face).map_or(0, |&slot| i64::from(slot))).collect()
}
