//! Placed rocks, trees and plants in the `scene.blend` of a planet: [`PlanetScene::write_placed`].
//!
//! Each kind is one mesh of points (`starbreaker_nodes`, `placed_objects.rs` has the modifier). The models are linked
//! from the file of a [`ModelLibrary`], so each is stored one time. The collection of the models has a child for each
//! model and is not in the scene: only the modifier reads it.

use glam::DVec3;
use starbreaker_blend::{build_id_stub, build_library_block, NodesModifier, PtrAlloc};
use starbreaker_nodes::{placed_objects_group, write_points, Point, SceneObject, Shows, PLACED_OBJECTS_MODIFIER};

use super::planet_clouds::write_collection;
use super::planet_scene::{object, Place, PlanetScene};
use super::*;
use crate::pipeline::ModelLibrary;
use crate::planet::{ObjectKind, PlacedObjects};

/// The Cycles setting for the number of see-through surfaces on one ray. With the 8 of a new scene thick grass is black
/// (WOR-4696). A chosen value, not game data.
pub(super) const LEAF_DEPTH: (&str, i32) = ("transparent_max_bounces", 32);

/// The objects on a body and the file with their models.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedScene<'a> {
    pub placed: &'a PlacedObjects,
    /// It has the models of `placed`, in the same order.
    pub library: &'a ModelLibrary,
    /// The points keep their distance from here, in single precision: a place near the objects. Metres from the centre of
    /// the body, in the axes of the body.
    pub origin: DVec3,
    /// Where `origin` is in the scene, and the rotation of the axes of the body there.
    pub place: Place,
}

impl PlanetScene<'_> {
    /// Adds one object for each kind to `objects`, and their datablocks to `blocks`. Gives the blocks of the linked
    /// models, which come after all other datablocks.
    pub(super) fn write_placed(
        &self, scene: &PlacedScene, ptrs: &mut PtrAlloc, objects: &mut Vec<u64>, blocks: &mut Vec<u8>,
    ) -> Result<Vec<u8>, Error> {
        let PlacedScene { placed, library, origin, place } = *scene;
        let count = library.models.len();
        if placed.models.len() != count {
            return Err(Error::Other(format!("{} has {count} models and the placed objects need {}", library.blend, placed.models.len())));
        }
        if let Some(object) = placed.objects.iter().find(|object| object.model as usize >= count) {
            // Blender would take another model with no error.
            return Err(Error::Other(format!("a placed object has model {} of {count}", object.model)));
        }

        let [library_ptr, models] = std::array::from_fn(|_| ptrs.alloc());
        let path = self.from_package(&library.blend);
        let mut linked = Vec::new();
        write_block(&mut linked, b"LI\0\0", SDNA_IDX_LIBRARY, library_ptr, 1, &build_library_block(blend_library_basename(&path), &path));
        let children: Vec<u64> = library.models.iter().enumerate().map(|(number, names)| {
            let parts: Vec<u64> = names.iter().map(|name| {
                let part = ptrs.alloc();
                write_block(&mut linked, b"ID\0\0", SDNA_IDX_ID, part, 1, &build_id_stub("OB", name, library_ptr));
                part
            }).collect();
            let child = ptrs.alloc();
            // Blender counts the models in the order of these names.
            write_collection(ptrs, blocks, child, &format!("{number:05} {}", names[0]), &parts, &[]);
            child
        }).collect();
        write_collection(ptrs, blocks, models, &format!("{} Models", self.body), &[], &children);
        let group = placed_objects_group(ptrs, models);

        for kind in ObjectKind::ALL {
            let points: Vec<Point> = placed.objects.iter().filter(|object| object.kind == kind).map(|object| Point {
                position: (object.position - origin).as_vec3().to_array(),
                rotation: [object.rotation.w, object.rotation.x, object.rotation.y, object.rotation.z],
                size: object.size,
                model: object.model as i32,
            }).collect();
            if points.is_empty() {
                continue;
            }
            let (name, mesh) = (format!("{} {}", self.body, kind.plural()), ptrs.alloc());
            let shows = Shows::Modified { ptr: mesh, name: PLACED_OBJECTS_MODIFIER, modifier: NodesModifier::new(ptrs, group.ptr()) };
            // The points and the models are in metres.
            objects.push(SceneObject { scale: [(1.0 / METERS_PER_UNIT) as f32; 3], ..object(&name, shows, place) }.write(ptrs, blocks));
            write_points(ptrs, blocks, mesh, &name, &points);
        }
        group.write(blocks).map_err(|error| Error::Other(format!("the node group of the placed objects: {error}")))?;
        Ok(linked)
    }
}
