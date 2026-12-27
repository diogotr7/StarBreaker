//! Paint-local selection of the relief solver's retained shapes and cut by ordered mesh identity.

use starbreaker_blend::relief_hosts::{self, Answer, Kept, RunTiming, Scene};

struct Entry {
    meshes: Vec<usize>,
    kept: Kept,
}

/// Keep the first mesh set for the life of the paint loop and replace only the alternate.
#[derive(Default)]
pub(super) struct KeptPaints {
    first: Option<Entry>,
    alternate: Option<Entry>,
}

impl KeptPaints {
    /// Mesh addresses stay valid while the caller owns the linked meshes and split starts.
    /// Object order, transforms and visibility are fixed across these scenes.
    pub(super) fn solve(&mut self, meshes: &[usize], scene: &Scene, timing: &mut RunTiming) -> Result<Answer, String> {
        let first = self.first.get_or_insert_with(|| Entry { meshes: meshes.to_vec(), kept: Kept::default() });
        let (entry, label) = if first.meshes.as_slice() == meshes {
            (first, "first")
        } else {
            if self.alternate.as_ref().is_none_or(|entry| entry.meshes.as_slice() != meshes) {
                // Drop the evicted shapes and cut before any solver allocations for this set. The new entry
                // starts with the cuts of single objects of the first one, which stay in memory anyway.
                self.alternate = Some(Entry { meshes: meshes.to_vec(), kept: first.kept.for_other_meshes() });
            }
            (self.alternate.as_mut().expect("alternate entry selected"), "alternate")
        };
        let answer = relief_hosts::find_foreign_hosts_timed(scene, &mut entry.kept, timing)?;
        if !timing.cut_reused && log::log_enabled!(log::Level::Info) {
            log::info!(
                "[blend] relief retained shapes: entry={label} objects={} shape_bytes={} mesh_key_bytes={}",
                entry.meshes.len(),
                entry.kept.shape_bytes(),
                entry.meshes.capacity() * size_of::<usize>(),
            );
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use starbreaker_blend::blender_bmesh::MeshArrays;
    use starbreaker_blend::blender_matrix::IDENTITY;
    use starbreaker_blend::relief_hosts::{Material, Mesh, Object, Slot};

    use super::*;

    /// Synthetic scene with one host triangle and one relief triangle above it.
    fn triangle(x: f32, z: f32, material: u32) -> Object {
        Object {
            mesh: Arc::new(Mesh {
                arrays: MeshArrays {
                    positions: vec![[x, 0.0, z], [x + 1.0, 0.0, z], [x, 1.0, z]],
                    edges: vec![[0, 1], [1, 2], [2, 0]],
                    corner_verts: vec![0, 1, 2],
                    corner_edges: vec![0, 1, 2],
                    face_offsets: vec![0, 3],
                    material_index: vec![0],
                    ..MeshArrays::default()
                },
                ..Mesh::default()
            }),
            matrix: IDENTITY,
            is_drawn: true,
            takes_decals: true,
            decal_lift: 0.0,
            lift_group: None,
            items: Vec::new(),
            slots: vec![Slot::Material(material)],
            added_slots: Vec::new(),
        }
    }

    fn solve(cache: &mut KeptPaints, timing: &mut RunTiming, objects: &[Object], refused: BTreeSet<(u32, u32)>) -> Answer {
        let materials = [
            Material { is_host: true, ..Material::default() },
            Material { is_relief: true, ..Material::default() },
        ];
        let scene = Scene { objects, materials: &materials, refused: &refused, alpha_map: &|_| None, layers: &[] };
        let meshes = objects.iter().map(|object| Arc::as_ptr(&object.mesh) as usize).collect::<Vec<_>>();
        let answer = cache.solve(&meshes, &scene, timing).unwrap();
        assert_eq!(answer, relief_hosts::find_foreign_hosts(&scene).unwrap());
        answer
    }

    #[test]
    fn returning_to_first_meshes_reuses_their_cut() {
        let decal = triangle(0.0, 0.001, 1);
        let a = [triangle(0.0, 0.0, 0), decal.clone()];
        let b = [triangle(3.0, 0.0, 0), decal];
        let (mut cache, mut timing) = (KeptPaints::default(), RunTiming::default());

        let first = solve(&mut cache, &mut timing, &a, BTreeSet::new());
        assert!(first.objects.iter().any(|object| object.bound > 0));
        assert!(!timing.cut_reused);
        let alternate = solve(&mut cache, &mut timing, &b, BTreeSet::new());
        assert_eq!(alternate, Answer::default());
        assert!(!timing.cut_reused);

        // Changing a binding rule keeps the cut input equal but requires a new answer.
        let last = solve(&mut cache, &mut timing, &a, BTreeSet::from([(1, 0)]));
        assert!(timing.cut_reused);
        assert_ne!(last, first);
    }

    #[test]
    fn a_third_mesh_set_evicts_only_the_alternate() {
        let decal = triangle(0.0, 0.001, 1);
        let a = [triangle(0.0, 0.0, 0), decal.clone()];
        let b = [triangle(3.0, 0.0, 0), decal.clone()];
        let c = [triangle(5.0, 0.0, 0), decal];
        let (mut cache, mut timing) = (KeptPaints::default(), RunTiming::default());

        for (objects, reused) in [(&a, false), (&b, false), (&c, false), (&a, true), (&b, false)] {
            solve(&mut cache, &mut timing, objects, BTreeSet::new());
            assert_eq!(timing.cut_reused, reused);
        }
    }
}
