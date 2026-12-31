//! Placed rocks, trees and plants in the `scene.blend` of a planet: [`PlanetScene::write_placed`].
//!
//! Each kind is one mesh of points (`starbreaker_nodes`, `placed_objects.rs` has the modifier). The models are linked
//! from the file of a [`ModelLibrary`], so each is stored one time. The collection of the models has a child for each
//! model and is not in the scene: only the modifier reads it. After the models come their simpler levels, and the object
//! `<body> Model Levels`, also not in the scene, has the distances where they start ([`ModelLevels`]).
//!
//! A point also has the values that the material of its model takes from the ground there, its own number and its season. On a
//! body of planet tech V5 it also has the season of its place and the height of its ground ([`point_values`]).

use std::collections::HashMap;

use glam::{DQuat, DVec3, EulerRot};
use starbreaker_gfx::uimesh_look::linear_to_srgb;
use starbreaker_blend::{build_id_stub, build_library_block, PtrAlloc};
use starbreaker_nodes::{placed_objects_group, placed_objects_modifier, write_model_levels, write_points, ModelLevels, Point, PointValue, PointValues, SceneObject, Shows, PLACED_OBJECTS_MODIFIER};

use super::planet_clouds::write_collection;
use super::planet_scene::{object, Place, PlanetScene};
use super::*;
use crate::pipeline::ModelLibrary;
use crate::planet::{CoverLook, ObjectKind, ObjectValues, PlacedObject, PlacedObjects, Season, SoilLook};

/// The Cycles setting for the number of see-through surfaces on one ray. With the 8 of a new scene thick grass is black
/// (WOR-4696). A chosen value, not game data.
pub(super) const LEAF_DEPTH: (&str, i32) = ("transparent_max_bounces", 32);

/// The objects on a body and the file with their models.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedScene<'a> {
    pub placed: &'a PlacedObjects,
    /// It has the models of `placed`, in the same order, and after them the simpler levels.
    pub library: &'a ModelLibrary,
    /// For each model of `placed` its simpler levels in `library`. The distances are in metres.
    pub levels: &'a [ModelLevels],
    /// The points keep their distance from here, in single precision: a place near the objects. Metres from the centre of
    /// the body, in the axes of the body.
    pub origin: DVec3,
    /// Where `origin` is in the scene, and the rotation of the axes of the body there.
    pub place: Place,
}

impl PlanetScene<'_> {
    /// Adds one object for each kind to `objects`, and their datablocks to `blocks`. Gives the blocks of the linked
    /// models, which come after all other datablocks.
    /// `air_shell` is the address of the shell of the air, for a camera inside it.
    pub(super) fn write_placed(
        &self, scene: &PlacedScene, air_shell: Option<u64>, ptrs: &mut PtrAlloc, objects: &mut Vec<u64>, blocks: &mut Vec<u8>,
    ) -> Result<Vec<u8>, Error> {
        let PlacedScene { placed, library, levels, origin, place } = *scene;
        let count = placed.models.len();
        let needed = levels.iter().map(|model| model.first as usize + model.from.len()).fold(count, usize::max);
        if library.models.len() != needed || levels.len() != count {
            return Err(Error::Other(format!("{} has {} models and the placed objects need {needed}", library.blend, library.models.len())));
        }
        if let Some(object) = placed.objects.iter().find(|object| object.model as usize >= count) {
            // Blender would take another model with no error.
            return Err(Error::Other(format!("a placed object has model {} of {count}", object.model)));
        }
        if let Some(climate) = placed.objects.iter().filter_map(PlacedObject::climate).find(|climate| !placed.soils.contains_key(climate)) {
            return Err(Error::Other(format!("the ground with the climate {climate:?} has no look")));
        }
        if placed.objects.iter().any(|object| object.climate().is_some() != placed.objects[0].climate().is_some()) {
            return Err(Error::Other("the placed objects are of bodies of two planet techs".into()));
        }

        let [library_ptr, models] = std::array::from_fn(|_| ptrs.alloc());
        let path = self.from_package(&library.blend);
        let mut linked = Vec::new();
        write_block(&mut linked, b"LI\0\0", SDNA_IDX_LIBRARY, library_ptr, 1, &build_library_block(blend_library_basename(&path), &path));
        // Two models can have the same objects.
        let mut stubs = HashMap::new();
        let children: Vec<u64> = library.models.iter().enumerate().map(|(number, names)| {
            let parts: Vec<u64> = names.iter().map(|name| *stubs.entry(name).or_insert_with(|| {
                let part = ptrs.alloc();
                write_block(&mut linked, b"ID\0\0", SDNA_IDX_ID, part, 1, &build_id_stub("OB", name, library_ptr));
                part
            })).collect();
            let child = ptrs.alloc();
            // Blender counts the models in the order of these names.
            write_collection(ptrs, blocks, child, &format!("{number:05} {}", names[0]), &parts, &[]);
            child
        }).collect();
        write_collection(ptrs, blocks, models, &format!("{} Models", self.body), &[], &children);
        let (name, mesh) = (format!("{} Model Levels", self.body), ptrs.alloc());
        let table = object(&name, Shows::Mesh { ptr: mesh, slots: &[] }, Place::default()).write(ptrs, blocks);
        write_model_levels(ptrs, blocks, mesh, &name, levels);
        let group = placed_objects_group(ptrs, models, table, air_shell);

        for kind in ObjectKind::ALL {
            let of_kind: Vec<&PlacedObject> = placed.objects.iter().filter(|object| object.kind == kind).collect();
            let points: Vec<Point> = of_kind.iter().map(|object| Point {
                position: (object.position - origin).as_vec3().to_array(),
                rotation: [object.rotation.w, object.rotation.x, object.rotation.y, object.rotation.z],
                size: object.size,
                model: object.model as i32,
            }).collect();
            if points.is_empty() {
                continue;
            }
            let (name, mesh) = (format!("{} {}", self.body, kind.plural()), ptrs.alloc());
            let shows = Shows::Modified { ptr: mesh, name: PLACED_OBJECTS_MODIFIER, modifier: placed_objects_modifier(ptrs, &group) };
            // The points and the models are in metres.
            objects.push(SceneObject { scale: [(1.0 / METERS_PER_UNIT) as f32; 3], ..object(&name, shows, place) }.write(ptrs, blocks));
            write_points(ptrs, blocks, mesh, &name, &points, &point_values(&of_kind, placed, place));
        }
        group.write(blocks).map_err(|error| Error::Other(format!("the node group of the placed objects: {error}")))?;
        Ok(linked)
    }
}

/// The values of the objects that their materials read, by the names of the shader graph contract ("Values of the object").
/// `place` has the rotation of the axes of the body in the scene. All objects are of one body.
fn point_values(objects: &[&PlacedObject], placed: &PlacedObjects, place: Place) -> Vec<PointValue> {
    let numbers = |name, values: Vec<f32>| PointValue { name, values: PointValues::Numbers(values) };
    let vectors = |name, values: Vec<[f32; 3]>| PointValue { name, values: PointValues::Vectors(values) };
    let [x, y, z] = place.rotation;
    let turn = DQuat::from_euler(EulerRot::ZYX, z, y, x);
    let up_direction = vectors("up_direction", objects.iter().map(|object| (turn * object.position.normalize()).as_vec3().to_array()).collect());

    let soils: Vec<SoilLook> = objects.iter()
        .map(|object| match object.values {
            ObjectValues::V4 { climate, .. } => placed.soils[&climate],
            ObjectValues::V5 { look, .. } => look,
        })
        .collect();
    // A model with no cover does not read the values of one.
    let no_cover = CoverLook { color: [0.0; 3], smoothness: 0.0, slope_limit: 0.0, falloff: 0.0, faces_up: false };
    let covers: Vec<CoverLook> = soils.iter().map(|soil| soil.cover.unwrap_or(no_cover)).collect();
    let own: Vec<Own> = objects.iter().map(|object| Own::of(&object.values)).collect();
    let own_number = |of: fn(&Own) -> f32| own.iter().map(of).collect::<Vec<_>>();
    let color = |[red, green, blue, _]: [f32; 4]| [red, green, blue];
    let cover = |of: fn(&CoverLook) -> f32| covers.iter().map(of).collect::<Vec<_>>();
    let mut values = vec![
        vectors("ground_color", soils.iter().map(|soil| color(soil.ground)).collect()),
        vectors("ground_color_srgb", objects.iter().zip(&soils).map(|(object, soil)| match object.values {
            ObjectValues::V4 { .. } => color(soil.ground),
            // The shader `Illum` takes the tint of the object there.
            ObjectValues::V5 { .. } => color(soil.bedrock),
        }.map(linear_to_srgb)).collect()),
        numbers("ground_gloss", soils.iter().map(|soil| soil.ground[3]).collect()),
        vectors("bedrock_color", soils.iter().map(|soil| color(soil.bedrock)).collect()),
        numbers("bedrock_gloss", soils.iter().map(|soil| soil.bedrock[3]).collect()),
        up_direction,
        vectors("cover_color", covers.iter().map(|cover| cover.color).collect()),
        numbers("cover_smoothness", cover(|cover| cover.smoothness)),
        numbers("cover_slope_limit", cover(|cover| cover.slope_limit)),
        numbers("cover_falloff", cover(|cover| cover.falloff)),
        numbers("cover_faces_up", cover(|cover| f32::from(u8::from(cover.faces_up)))),
        numbers("object_number", own_number(|own| own.number)),
        numbers("season_offset", own_number(|own| own.season_offset)),
        numbers("health", own_number(|own| own.health)),
    ];
    let place: Vec<[f32; 2]> = objects.iter()
        .filter_map(|object| match object.values {
            ObjectValues::V5 { season, ground_height, .. } => Some([season, ground_height]),
            ObjectValues::V4 { .. } => None,
        })
        .collect();
    if !place.is_empty() {
        let part = |index: usize| place.iter().map(|values| values[index]).collect();
        values.extend([numbers("place_season", part(0)), numbers("ground_height", part(1))]);
    }
    values
}

/// The values that do not come from the ground.
struct Own {
    number: f32,
    season_offset: f32,
    health: f32,
}

impl Own {
    fn of(values: &ObjectValues) -> Self {
        match *values {
            ObjectValues::V4 { number, season: Season { offset, health }, .. } => Self { number: number.into(), season_offset: offset, health },
            // The shader of a V5 body adds the season itself, where that of a V4 body adds the offset less a half. The material of a
            // rock does not read a health.
            ObjectValues::V5 { health, season, number, .. } => Self { number, season_offset: season + 0.5, health: health.unwrap_or(0.0) },
        }
    }
}
