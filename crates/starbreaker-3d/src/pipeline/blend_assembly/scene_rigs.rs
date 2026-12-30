//! The armatures of scene.blend: one per entity (scene instance) with a
//! skeleton, and what follows each.
//!
//! - [`SceneRig`]: the input — each mesh asset's skeleton (root `.cga` NMC
//!   rig, child `.chr`/`.skin` skeleton or NMC rig), each skinned asset's
//!   joint names, and the root entity's clips.
//! - [`SceneRigs::plan`]: an entity's armature sits at the entity's anchor
//!   with an identity local transform, because its bones are in entity space
//!   (the NMC node bind frames, `rig::bone_rests`). A skinned mesh binds to the
//!   armature (the root entity's, then its own entity's) that holds the most
//!   of its joints, the root on a tie. A non-skinned NMC node object whose
//!   node has a bone of the same name in its own entity's armature follows it
//!   with a Copy Transforms constraint (local to local, after the owner's own
//!   transform): a bone at rest leaves the object where it is, a posed bone
//!   moves the part and, through the object hierarchy, its children. A node
//!   named like its asset wrapper (the outermost object) is written as
//!   `<name>_mesh` below it, so that object follows the bone and the wrapper
//!   does not. An entity gets an
//!   armature only when something binds or links to it.

use std::collections::{HashMap, HashSet};

use starbreaker_blend::PtrAlloc;
use starbreaker_blend::constraint::{CopyTransforms, set_object_constraints};

use super::{LinkedMeshInstance, rig, unique_scene_object_name};
use crate::skeleton::Bone;

/// The skeletons of scene.blend.
pub(crate) struct SceneRig<'a> {
    /// The root entity's skeleton (it may have no mesh, hence no instance).
    pub root_bones: &'a [Bone],
    /// Each child mesh asset's skeleton, by lowercase mesh asset path.
    pub bones_by_asset: &'a HashMap<String, Vec<Bone>>,
    /// Joint names of each skinned mesh asset.
    pub skin_joints: &'a HashMap<String, Vec<String>>,
    /// The number of vertices of each mesh, by its lowercase mesh asset path and object name.
    pub vertex_counts: &'a HashMap<(String, String), usize>,
    /// Clips whose bone tracks animate the root entity's armature.
    pub clips: &'a [crate::clip::Clip],
}

/// The scene objects a rig can drive.
pub(super) struct RigObjects<'a> {
    /// The entity root object: the root armature's parent when the root
    /// entity has no mesh (no instance, no anchor).
    pub entity_root: u64,
    /// Anchor object of each instance, by instance index.
    pub anchors: Vec<u64>,
    /// (object, instance index) of each local mesh object, by mesh entry.
    pub meshes: Vec<(u64, usize)>,
    /// (object, instance index, NMC node name) of each source-node empty.
    pub nodes: Vec<(u64, usize, &'a str)>,
}

struct Entity<'a> {
    anchor: u64,
    name: &'a str,
    bones: &'a [Bone],
    /// Lowercase bone name → bone name.
    names: HashMap<String, String>,
}

#[derive(Default)]
pub(super) struct SceneRigs {
    rigs: Vec<rig::RigObject>,
    root: Option<usize>,
    /// Armature object each mesh entry binds to.
    bound: Vec<Option<u64>>,
    links: HashMap<u64, CopyTransforms>,
}

impl SceneRigs {
    pub fn plan(
        rig: Option<&SceneRig<'_>>,
        root_entity_name: &str,
        instances: &[LinkedMeshInstance],
        objects: &RigObjects<'_>,
        ptrs: &mut PtrAlloc,
    ) -> Result<Self, crate::error::Error> {
        let Some(scene_rig) = rig else {
            return Ok(Self::default());
        };
        let asset = |idx: usize| instances[idx].mesh_asset.to_ascii_lowercase();

        let named = |bones: &[Bone]| -> HashMap<String, String> {
            rig::bone_rests(bones).into_iter().map(|r| (r.name.to_ascii_lowercase(), r.name)).collect()
        };

        // The root entity first, at its anchor or (no mesh) the entity root.
        let mut entity_of: HashMap<usize, usize> = HashMap::new();
        let mut entities: Vec<Entity> = Vec::new();
        let root_instance = instances.iter().position(|i| i.parent_entity_name.is_none() && !i.is_interior);
        let root_names = named(scene_rig.root_bones);
        let root = (!root_names.is_empty()).then(|| {
            if let Some(idx) = root_instance {
                entity_of.insert(instances[idx].scene_instance_id, 0);
            }
            entities.push(Entity {
                anchor: root_instance.map_or(objects.entity_root, |idx| objects.anchors[idx]),
                name: root_entity_name,
                bones: scene_rig.root_bones,
                names: root_names,
            });
            0
        });
        for (idx, instance) in instances.iter().enumerate() {
            let in_root = root_instance.is_some_and(|r| instances[r].scene_instance_id == instance.scene_instance_id);
            if instance.is_interior || in_root || entity_of.contains_key(&instance.scene_instance_id) {
                continue;
            }
            let Some(bones) = scene_rig.bones_by_asset.get(&asset(idx)) else { continue };
            let names = named(bones);
            if names.is_empty() {
                continue;
            }
            entity_of.insert(instance.scene_instance_id, entities.len());
            entities.push(Entity { anchor: objects.anchors[idx], name: &instance.entity_name, bones, names });
        }
        let own = |idx: usize| entity_of.get(&instances[idx].scene_instance_id).copied();

        // Skinned meshes: the candidate holding the most joints, root first.
        let bound_entity: Vec<Option<usize>> = objects
            .meshes
            .iter()
            .map(|&(_, idx)| {
                let joints = scene_rig.skin_joints.get(&asset(idx))?;
                let covered = |e: usize| joints.iter().filter(|j| entities[e].names.contains_key(&j.to_ascii_lowercase())).count();
                let mut best: Option<(usize, usize)> = None;
                for e in root.into_iter().chain(own(idx)) {
                    let n = covered(e);
                    if n > 0 && best.is_none_or(|(_, b)| n > b) {
                        best = Some((e, n));
                    }
                }
                best.map(|(e, _)| e)
            })
            .collect();

        // Node objects linked to a same-named bone of their own entity; a
        // skinned mesh already follows its bones through the Armature modifier.
        let node_objects = objects
            .meshes
            .iter()
            .zip(&bound_entity)
            .filter(|(_, bound)| bound.is_none())
            .map(|(&(ptr, idx), _)| (ptr, idx, instances[idx].source_object_name.as_str()))
            .chain(objects.nodes.iter().copied());
        // A node named like its asset wrapper (the asset's outermost object)
        // is written as `<wrapper>_mesh` (`nmc_export_object_names`, exact
        // name, at any depth): that object is the node, at the node's frame;
        // the wrapper keeps the name but not the frame. Any other `<X>_mesh`
        // is an ordinary node and links by its own name.
        // The renamed node always sits below the wrapper, so an object with no
        // ancestors has no renamed node to look for.
        let wrapper = |idx: usize| instances[idx].source_ancestors.first().map(|a| a.name.as_str());
        let is_renamed = |idx: usize, object: &str| wrapper(idx).is_some_and(|w| object == super::wrapper_named_node_object_name(w));
        let node_objects: Vec<(u64, usize, &str)> = node_objects.collect();
        let renamed_roots: HashSet<usize> = node_objects
            .iter()
            .filter(|&&(_, idx, object)| is_renamed(idx, object))
            .map(|&(_, idx, _)| instances[idx].scene_instance_id)
            .collect();
        let node_name = |idx: usize, object: &str| -> Option<String> {
            match wrapper(idx) {
                Some(w) if is_renamed(idx, object) => Some(w.to_ascii_lowercase()),
                Some(w) if object == w && renamed_roots.contains(&instances[idx].scene_instance_id) => None,
                _ => Some(object.to_ascii_lowercase()),
            }
        };
        let mut link_bones: Vec<(u64, usize, String)> = Vec::new();
        for (ptr, idx, object) in node_objects {
            let Some(e) = own(idx) else { continue };
            if let Some(bone) = node_name(idx, object).and_then(|node| entities[e].names.get(&node)) {
                link_bones.push((ptr, e, bone.clone()));
            }
        }

        let mut rig_of: HashMap<usize, usize> = HashMap::new();
        let mut rigs = Vec::new();
        let mut used_names = HashMap::new();
        let needed = |e: usize| bound_entity.contains(&Some(e)) || link_bones.iter().any(|l| l.1 == e);
        for (e, entity) in entities.iter().enumerate().filter(|(e, _)| needed(*e)) {
            let name = unique_scene_object_name(&format!("{}_armature", entity.name), &mut used_names);
            let clips = if root == Some(e) { scene_rig.clips } else { &[] };
            if let Some(object) =
                rig::RigObject::new(&name, entity.bones, clips, entity.anchor, [0.0; 3], [1.0, 0.0, 0.0, 0.0], [1.0; 3], ptrs)?
            {
                rig_of.insert(e, rigs.len());
                rigs.push(object);
            }
        }
        let armature = |e: usize| rig_of.get(&e).map(|&r| rigs[r].object_ptr);
        let bound = bound_entity.iter().map(|e| e.and_then(armature)).collect();
        let links = link_bones
            .into_iter()
            .filter_map(|(ptr, e, bone)| Some((ptr, CopyTransforms::new(armature(e)?, &bone, ptrs))))
            .collect();
        Ok(Self { root: root.and_then(|e| rig_of.get(&e).copied()), rigs, bound, links })
    }

    pub fn objects(&self) -> &[rig::RigObject] {
        &self.rigs
    }

    /// The root entity's armature (bone parents of port children use it).
    pub fn root(&self) -> Option<&rig::RigObject> {
        self.root.map(|r| &self.rigs[r])
    }

    /// The armature object mesh entry `entry` binds to, if it is skinned.
    pub fn bound_armature(&self, entry: usize) -> Option<u64> {
        self.bound.get(entry).copied().flatten()
    }

    /// The armature of mesh entry `entry`, when no clip moves it.
    pub fn armature_at_rest(&self, entry: usize) -> Option<u64> {
        self.bound_armature(entry).filter(|&armature| self.rigs.iter().any(|rig| rig.object_ptr == armature && rig.is_at_rest()))
    }

    /// Hang `object`'s bone link (if any) on its object data.
    pub fn link_object(&self, data: &mut [u8], object: u64) {
        if let Some(link) = self.links.get(&object) {
            set_object_constraints(data, link.ptr);
        }
    }

    /// Write `object`'s bone link blocks (after its `OB` block).
    pub fn write_link(&self, out: &mut dyn starbreaker_blend::BlendSink, object: u64) {
        if let Some(link) = self.links.get(&object) {
            link.write(out);
        }
    }
}
