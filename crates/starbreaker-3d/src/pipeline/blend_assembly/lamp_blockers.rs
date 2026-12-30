//! Which meshes throw no shadow in the light of a lamp, in the Realistic lighting mode: [`Exclusions::find`],
//! the port of the add-on's `importer/lamp_blockers.py`.
//!
//! In that mode each lamp casts shadows, also one for which the game has none. The origin of such a lamp
//! can lie in or on its own fixture, which would then keep all of its light in. So the brush that the light
//! belongs to (`geom_link_brush_key`) and each mesh nearer to the origin than [`ORIGIN_TOLERANCE`] is a
//! blocker that the lamp leaves out. Lamps with the same blockers share a collection, as long as Cycles
//! has room for one more ([`grant`]).
//!
//! The rays see the objects as the add-on has them at the end of a load. They go through an object that throws
//! no shadow, such as a decal mesh, to the first one that throws one. An error is the reason why the add-on must
//! do the pass: a lamp is near an object that throws a shadow and whose shape only Blender knows, or whose
//! material is not finished.
//!
//! A paint changes what a ray meets when it gives an object another mesh, or other faces that are not drawn or
//! move. So the pass finds the blockers in each paint. Paints with the same objects near the lamps share the
//! result, and lists with the same objects share a collection ([`Exclusions::write`], `paint_table/lamps.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use glam::{Mat3, Vec3};
use rayon::prelude::*;
use serde::Deserialize;
use starbreaker_blend::blender_matrix::{self as matrix, Mat4};
use starbreaker_blend::custom_normals::vector_normalized;
use starbreaker_blend::dna::{layout, Record};
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::projected_decals::{safe_bounds, Modifiers};
use starbreaker_blend::reader::{i16_at, ptr_at, Block, BlendFile};
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::scene_matrices::world_matrices;
use starbreaker_blend::scene_rays::{ray_cast, RayMesh, RayObject};
use starbreaker_blend::{build_collection, IdPropValue, Properties, PtrAlloc};

use super::decal_receiver::modifiers;
use super::object_frame::quaternion;
use super::projected_decals::{displace, slots_of, Scene};
use super::scene_materials::{PaintedSlots, SceneMaterials};
use super::{interior_parent_empty_name, matrix_from_json_rows, scene_axis_matrix};

/// A mesh nearer to the origin of a lamp than this (metres) is a blocker (`LAMP_ORIGIN_SHADOW_TOLERANCE_M`).
const ORIGIN_TOLERANCE: f64 = 0.02;
/// How much the numbers of two placements of one brush can differ (`BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE`).
const PLACEMENT_TOLERANCE: f64 = 1e-5;
/// The most collections, and the most different sets of them, that Cycles can link lamps to (`CYCLES_LIGHT_LINKING_LIMIT`).
const LINK_LIMIT: usize = 64;
/// On a collection of the pass: the package root (`PROP_AREA_RECEIVERS`).
const OWNER_PROPERTY: &str = "starbreaker_area_receivers";
/// `COLLECTION_LIGHT_LINKING_STATE_EXCLUDE`.
const EXCLUDE: i8 = 1;
/// `COLLECTION_COLOR_NONE`.
const NO_COLOR: i8 = -1;
const OB_MESH: i16 = 1;
const HIDE_VIEWPORT: i16 = 1;
const HIDE_RENDER: i16 = 1 << 2;
const HIDE_SHADOW: i16 = 1 << 8;

/// A lamp of the scene.
pub(super) struct Lamp<'a> {
    pub(super) name: &'a str,
    /// `starbreaker_source_node_name`: its record has this name.
    pub(super) source_name: &'a str,
    pub(super) object: u64,
    /// Its `Object`.
    pub(super) data: &'a [u8],
}

/// The lamps that share a collection, and the objects in it.
#[derive(Clone)]
pub(super) struct Exclusion {
    /// The places in the list of lamps, in the order of the scene.
    pub(super) lamps: Vec<usize>,
    /// The addresses of the objects, by their names.
    objects: Vec<u64>,
}

/// The collections of the pass in one paint.
#[derive(Clone, Default)]
pub(super) struct Exclusions(pub(super) Vec<Exclusion>);

/// The lamps and the objects of the finished scene.
pub(super) struct Finished<'a> {
    pub(super) lamps: &'a [Lamp<'a>],
    /// The blocks of the objects that the scene has beside [`super::foreign_hosts::ObjectBlocks::file`].
    pub(super) added_blocks: &'a [u8],
    /// `ProjectedDecals::in_paints`.
    pub(super) decals: &'a HashMap<u64, Vec<Option<u64>>>,
    /// The address of each object, in the order of the view layer.
    pub(super) view_layer: &'a [u64],
    /// The anchor of each instance -> the asset of the instance.
    pub(super) assets: &'a HashMap<u64, &'a str>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    root_entity: Entity,
    #[serde(default)]
    children: Vec<Entity>,
    #[serde(default)]
    interiors: Vec<Interior>,
}

#[derive(Default, Deserialize)]
struct Entity {
    #[serde(default)]
    lights: Vec<Light>,
}

#[derive(Deserialize)]
struct Interior {
    #[serde(default)]
    name: String,
    parent_entity_name: Option<String>,
    #[serde(default)]
    lights: Vec<Light>,
    #[serde(default)]
    placements: Vec<Placement>,
}

#[derive(Deserialize)]
struct Light {
    #[serde(default)]
    name: String,
    shadow_casting: Option<bool>,
    /// `Some(None)`: the record has no container, and `None`: it does not say.
    #[serde(default, deserialize_with = "present")]
    source_container_index: Option<Option<usize>>,
    geom_link_brush_key: Option<String>,
}

fn present<'d, D: serde::Deserializer<'d>>(value: D) -> Result<Option<Option<usize>>, D::Error> {
    Option::deserialize(value).map(Some)
}

#[derive(Deserialize)]
struct Placement {
    mesh_asset: Option<String>,
    brush_key: Option<String>,
    #[serde(default)]
    transform: Vec<serde_json::Value>,
}

/// The records of the lights by name (`light_records_by_owner`).
struct Records<'a> {
    of_entities: HashMap<&'a str, &'a Light>,
    of_interiors: Vec<HashMap<&'a str, &'a Light>>,
}

impl<'a> Records<'a> {
    fn new(manifest: &'a Manifest) -> Self {
        let mut of_entities = HashMap::new();
        for light in [&manifest.root_entity].into_iter().chain(&manifest.children).flat_map(|entity| &entity.lights) {
            of_entities.entry(&*light.name).or_insert(light);
        }
        let of_interior = |interior: &'a Interior| interior.lights.iter().map(|light| (&*light.name, light)).collect();
        Self { of_entities, of_interiors: manifest.interiors.iter().map(of_interior).collect() }
    }

    /// `lamp_record`: the record of a lamp below the anchor of the interior `owner`. That one can hold a lamp of the ship too.
    fn of(&self, owner: Option<usize>, name: &str) -> Option<&'a Light> {
        owner.and_then(|owner| self.of_interiors[owner].get(name)).or_else(|| self.of_entities.get(name)).copied()
    }
}

/// The objects of the scene and how they hang together.
struct Tree {
    file: BlendFile,
    parents: HashMap<u64, u64>,
    children: HashMap<u64, Vec<u64>>,
}

impl Tree {
    fn new(file: BlendFile) -> Self {
        let parent = layout("Object").offset("parent");
        let parents: HashMap<u64, u64> = file.ids(b"OB").map(|object| (object.old_ptr, ptr_at(object.data, parent))).collect();
        let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
        for object in file.ids(b"OB") {
            children.entry(parents[&object.old_ptr]).or_default().push(object.old_ptr);
        }
        Self { file, parents, children }
    }

    /// The object and all below it, each one before its children (`Object.children_recursive`).
    fn below(&self, object: u64) -> Vec<u64> {
        let (mut out, mut open) = (Vec::new(), vec![object]);
        while let Some(object) = open.pop() {
            out.push(object);
            open.extend(self.children.get(&object).into_iter().flatten().rev());
        }
        out
    }

    /// The first object with a value in `of`, from the parent of `object` up.
    fn above(&self, object: u64, of: &HashMap<u64, usize>) -> Option<usize> {
        let mut next = self.parents.get(&object);
        while let Some(parent) = next {
            if let Some(&found) = of.get(parent) {
                return Some(found);
            }
            next = self.parents.get(parent);
        }
        None
    }

    fn object(&self, object: u64) -> Block<'_> {
        self.file.block(object).expect("an object of the scene")
    }

    fn is_mesh(&self, object: u64) -> bool {
        i16_at(self.object(object).data, layout("Object").offset("type")) == OB_MESH
    }

    fn visibility(&self, object: u64) -> i16 {
        i16_at(self.object(object).data, layout("Object").offset("restrictflag"))
    }

    /// The address of the mesh that the viewport shows, and `Scene.ray_cast` sees. `decals`: [`Finished::decals`].
    fn shown_mesh(&self, object: u64, decals: &HashMap<u64, Vec<Option<u64>>>, paint: usize) -> Option<u64> {
        match decals.get(&object) {
            Some(meshes) => meshes[paint],
            None => (self.is_mesh(object) && self.visibility(object) & HIDE_VIEWPORT == 0).then(|| ptr_at(self.object(object).data, layout("Object").offset("data"))),
        }
    }
}

impl Exclusions {
    /// The collections in each paint, or only in the first one when the add-on must do the pass in another.
    ///
    /// `paints`: the materials of each paint, first the one of the export. `scene`: what the relief pass over other objects
    /// and the projected decals gave in a paint; `None`: one of them is not finished. `anchor` gives the address of the
    /// empty of an interior by its name.
    pub(super) fn find<'a>(
        materials: &SceneMaterials, paints: &[&PaintedSlots], scene: impl Fn(usize) -> Option<Scene<'a>>, manifest: &serde_json::Value, finished: &Finished,
        anchor: impl Fn(&str) -> Option<u64>,
    ) -> Result<Vec<Self>, String> {
        let manifest = Manifest::deserialize(manifest).map_err(|error| format!("the lights of scene.json: {error}"))?;
        let records = Records::new(&manifest);
        // The parent of the lamp decides which record is its own, so each record with its name counts here.
        let has_no_shadow = |lamp: &Lamp| {
            let mut of_name = records.of_interiors.iter().chain([&records.of_entities]).filter_map(|own| own.get(lamp.source_name));
            of_name.any(|record| record.shadow_casting == Some(false))
        };
        let numbers: Vec<usize> = finished.lamps.iter().enumerate().filter(|(_, lamp)| has_no_shadow(lamp)).map(|(number, _)| number).collect();
        if numbers.is_empty() {
            return Ok(vec![Self::default(); paints.len()]);
        }
        let exported = scene(0).ok_or("meshes that a lamp can be in are not finished")?;
        let mut file = exported.blocks.file.clone();
        file.extend_from_slice(finished.added_blocks);
        for &number in &numbers {
            let Lamp { object, data, .. } = finished.lamps[number];
            starbreaker_blend::write_block(&mut file, b"OB\0\0", starbreaker_blend::SDNA_IDX_OBJECT, object, 1, data);
        }
        let tree = Tree::new(BlendFile::parse(&file)?);
        let worlds = world_matrices(&tree.file)?;

        let anchors: Vec<Option<u64>> = manifest.interiors.iter().enumerate()
            .map(|(index, interior)| anchor(&interior_parent_empty_name(&interior.name, interior.parent_entity_name.as_deref(), Some(index))))
            .collect();
        let mut interior_of = HashMap::new();
        for (index, anchor) in anchors.iter().enumerate() {
            anchor.map(|anchor| interior_of.entry(anchor).or_insert(index));
        }
        let number_of: HashMap<u64, usize> = numbers.iter().map(|&number| (finished.lamps[number].object, number)).collect();
        let in_order = tree.below(exported.blocks.package_root).into_iter().filter_map(|object| number_of.get(&object).copied());
        let lamps: Vec<(usize, Option<usize>, &Light)> = in_order
            .filter_map(|number| {
                let owner = tree.above(finished.lamps[number].object, &interior_of);
                let record = records.of(owner, finished.lamps[number].source_name)?;
                (record.shadow_casting == Some(false)).then_some((number, owner, record))
            })
            .collect();

        let origins: Vec<[f32; 3]> = lamps.iter().map(|(number, ..)| location(&worlds[&finished.lamps[*number].object])).collect();
        // A lamp has no faces, and the file has only those of `numbers`.
        let all_lamps: HashSet<u64> = finished.lamps.iter().map(|lamp| lamp.object).collect();
        // What throws no shadow, such as a decal mesh, does not stop a ray: a blocker can lie behind it.
        let throws_shadow = |object: u64| tree.visibility(object) & (HIDE_SHADOW | HIDE_RENDER) == 0;
        let others: Vec<u64> = finished.view_layer.iter().copied().filter(|object| !all_lamps.contains(object) && throws_shadow(*object)).collect();
        let stored = stored_meshes(&tree, &exported, finished.decals, &others, paints.len())?;
        let search = Search { tree: &tree, worlds: &worlds, decals: finished.decals, view_layer: &others, origins: &origins, stored };
        let find = |shapes: &[(u64, Shape)], absent: &BTreeSet<u64>| -> Result<Self, String> {
            let near = ray_objects(shapes, &worlds)?;
            let blockers_of = |(&(number, owner, record), &origin): (&(usize, Option<usize>, &Light), &[f32; 3])| {
                let container = record.source_container_index.unwrap_or(owner);
                let brush = record.geom_link_brush_key.as_deref().zip(container.filter(|&index| index < anchors.len()));
                let mut blockers = brush.map_or_else(BTreeSet::new, |(key, container)| {
                    brush_meshes(&tree, &worlds, finished.assets, &manifest.interiors[container].placements, anchors[container], key)
                });
                blockers.retain(|object| !absent.contains(object));
                let around: Vec<&(u64, RayObject)> = near.iter().filter(|(_, object)| object.is_near(origin, ORIGIN_TOLERANCE as f32)).collect();
                for direction in directions(&worlds[&finished.lamps[number].object]) {
                    let hit = ray_cast(around.iter().map(|(_, object)| object), origin, direction, ORIGIN_TOLERANCE as f32);
                    let Some((place, _)) = hit.filter(|(_, location)| distance(*location, origin) < ORIGIN_TOLERANCE) else { continue };
                    blockers.insert(around[place].0);
                }
                blockers
            };
            let blockers: Vec<BTreeSet<u64>> = lamps.par_iter().zip(&origins).map(blockers_of).collect();

            // The sets in the order of their first lamp.
            let (mut sets, mut place_of): (Vec<(BTreeSet<u64>, Vec<usize>)>, HashMap<BTreeSet<u64>, usize>) = Default::default();
            for ((number, ..), blockers) in lamps.iter().zip(blockers).filter(|(_, blockers)| !blockers.is_empty()) {
                let place = *place_of.entry(blockers.clone()).or_insert(sets.len());
                if place == sets.len() {
                    sets.push((blockers, Vec::new()));
                }
                sets[place].1.push(*number);
            }
            let granted = grant(finished.view_layer.len() - absent.len(), sets.iter().map(|(blockers, _)| blockers));
            log::info!(
                "[blend] {} of {} lamps cast no shadow in the game, {} sets of blockers, {} have a collection",
                lamps.len(), finished.lamps.len(), sets.len(), granted.iter().filter(|granted| **granted).count(),
            );
            let exclusion = |(blockers, lamps): (BTreeSet<u64>, Vec<usize>)| {
                let mut objects: Vec<u64> = blockers.into_iter().collect();
                objects.sort_by_key(|&object| tree.object(object).id_name().to_string());
                Exclusion { lamps, objects }
            };
            Ok(Self(sets.into_iter().zip(granted).filter(|(_, granted)| *granted).map(|(set, _)| exclusion(set)).collect()))
        };
        // The objects near the lamps and the decal objects that are not there -> the result.
        let mut done: HashMap<(Vec<(u64, ShapeKey)>, BTreeSet<u64>), Self> = HashMap::new();
        let mut found: Vec<Self> = Vec::new();
        for (paint, slots) in paints.iter().enumerate() {
            let mut in_paint = || -> Result<Self, String> {
                let scene = scene(paint).expect("the scene of each paint");
                let shapes = search.near_shapes(materials, slots, &scene, paint)?;
                let absent: BTreeSet<u64> = finished.decals.iter().filter(|(_, meshes)| meshes[paint].is_none()).map(|(object, _)| *object).collect();
                let near: Vec<(u64, ShapeKey)> = shapes.iter().map(|(object, shape)| (*object, shape.key())).collect();
                let input = (near, absent);
                if let Some(known) = done.get(&input) {
                    return Ok(known.clone());
                }
                let exclusions = find(&shapes, &input.1)?;
                done.insert(input, exclusions.clone());
                Ok(exclusions)
            };
            match in_paint() {
                Ok(exclusions) => found.push(exclusions),
                Err(reason) if paint == 0 => return Err(reason),
                Err(reason) => {
                    log::info!("[blend] at a paint change the add-on finds the blockers of the lamps: {reason}");
                    found.truncate(1);
                    break;
                }
            }
        }
        log::info!("[blend] blockers of the lamps: {} paints with {} different surroundings", found.len(), done.len());
        Ok(found)
    }

    /// The number of lamps that have a collection.
    pub(super) fn lamp_count(&self) -> usize {
        self.0.iter().map(|exclusion| exclusion.lamps.len()).sum()
    }

    /// Write the collections of all `paints`, each one once. Gives for each paint: lamp -> the address of its collection.
    /// `name`: the name of a lamp.
    pub(super) fn write<'n>(paints: &[Self], ptrs: &mut PtrAlloc, out: &mut Vec<u8>, package_root: u64, name: impl Fn(usize) -> &'n str) -> Vec<HashMap<usize, u64>> {
        // Its objects -> its address; and how many collections have a name.
        let (mut written, mut names): (HashMap<&[u64], u64>, HashMap<&str, usize>) = Default::default();
        let mut of_paints = Vec::new();
        for exclusions in paints {
            let mut collections = HashMap::new();
            for Exclusion { lamps, objects } in &exclusions.0 {
                let collection = *written.entry(objects.as_slice()).or_insert_with(|| {
                    let name = name(lamps[0]);
                    let count = names.entry(name).or_default();
                    let suffix = if *count == 0 { String::new() } else { format!(".{count:03}") };
                    *count += 1;
                    write_collection(ptrs, out, package_root, &format!("SB Shadow Exclusions {name}{suffix}"), objects)
                });
                collections.extend(lamps.iter().map(|&lamp| (lamp, collection)));
            }
            of_paints.push(collections);
        }
        of_paints
    }
}

fn write_collection(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, package_root: u64, name: &str, objects: &[u64]) -> u64 {
    let collection = ptrs.alloc();
    let entries: Vec<u64> = objects.iter().map(|_| ptrs.alloc()).collect();
    let properties = Properties::new(ptrs, vec![(OWNER_PROPERTY.to_string(), IdPropValue::Object(package_root))]);
    let mut block = Record::from_bytes("Collection", build_collection(name, 0, 0, 0, 0));
    block.list("gobject", &entries).ptr("id.properties", properties.root_ptr()).i8("color_tag", NO_COLOR);
    block.write(out, b"GR\0\0", collection);
    properties.blocks().into_iter().for_each(|blocks| starbreaker_blend::write_idprop_blocks(out, blocks));
    for (place, (&entry, &object)) in entries.iter().zip(objects).enumerate() {
        let neighbour = |place: Option<usize>| place.and_then(|place| entries.get(place)).copied().unwrap_or(0);
        let mut block = Record::new("CollectionObject");
        block.ptr("next", neighbour(Some(place + 1))).ptr("prev", neighbour(place.checked_sub(1))).ptr("ob", object);
        block.i8("light_linking.link_state", EXCLUDE);
        block.write(out, b"DATA", entry);
    }
    collection
}

/// `grant_receivers`: which of the `sets` get a collection, in their order, while Cycles has room for the
/// collections and for the different memberships of the `objects` of the scene. No object is in a collection yet.
fn grant<'a>(objects: usize, sets: impl Iterator<Item = &'a BTreeSet<u64>>) -> Vec<bool> {
    let mut members: HashMap<u64, Vec<usize>> = HashMap::new();
    // Membership -> the number of objects that have it.
    let mut counts: HashMap<Vec<usize>, usize> = HashMap::from([(Vec::new(), objects)]);
    let mut granted = Vec::new();
    let mut count = 0;
    for (number, set) in sets.enumerate() {
        let mut trial = counts.clone();
        let mut changed = Vec::new();
        for object in set {
            let old = members.get(object).cloned().unwrap_or_default();
            let of_old = trial.get_mut(&old).expect("each object of the scene is counted");
            *of_old -= 1;
            if *of_old == 0 {
                trial.remove(&old);
            }
            let new = [old, vec![number]].concat();
            *trial.entry(new.clone()).or_default() += 1;
            changed.push((*object, new));
        }
        let fits = count < LINK_LIMIT && trial.len() <= LINK_LIMIT;
        granted.push(fits);
        if fits {
            count += 1;
            counts = trial;
            members.extend(changed);
        }
    }
    granted
}

/// `_geom_link_meshes`: the meshes of the placed brush with this key in an interior.
fn brush_meshes(
    tree: &Tree, worlds: &HashMap<u64, Mat4>, assets: &HashMap<u64, &str>, placements: &[Placement], anchor: Option<u64>, key: &str,
) -> BTreeSet<u64> {
    let placement = placements.iter().find(|placement| placement.brush_key.as_deref() == Some(key));
    let Some((anchor, placement)) = anchor.zip(placement) else { return BTreeSet::new() };
    let Some((asset, transform)) = placement.mesh_asset.as_deref().zip(matrix_from_json_rows(&placement.transform)) else { return BTreeSet::new() };
    let axes = scene_axis_matrix();
    let wanted = (axes * transform * axes.inverse()).to_cols_array();
    let inverse = matrix::inverse(&worlds[&anchor]).unwrap_or([[0.0; 4]; 4]);
    let is_placed = |object: &u64| {
        let local = matrix::mul(&inverse, &worlds[object]);
        let is_same = |(&own, &wanted): (&f32, &f32)| (f64::from(own) - f64::from(wanted)).abs() <= PLACEMENT_TOLERANCE;
        local.as_flattened().iter().zip(&wanted).all(is_same)
    };
    let brushes = tree.children.get(&anchor).into_iter().flatten().filter(|child| assets.get(child) == Some(&asset)).filter(|child| is_placed(child));
    brushes.flat_map(|&brush| tree.below(brush)).filter(|&object| tree.is_mesh(object)).collect()
}

/// The meshes of the objects that no instance of the scene has (the decal objects), by their addresses, in each paint.
fn stored_meshes(
    tree: &Tree, scene: &Scene, decals: &HashMap<u64, Vec<Option<u64>>>, view_layer: &[u64], paints: usize,
) -> Result<HashMap<u64, Arc<Mesh>>, String> {
    let own = view_layer.iter().copied().filter(|object| !scene.blocks.meshes.contains_key(object));
    let meshes: BTreeSet<u64> = own.flat_map(|object| (0..paints).filter_map(move |paint| tree.shown_mesh(object, decals, paint))).collect();
    let read = |mesh: u64| -> Result<(u64, Arc<Mesh>), String> { Ok((mesh, Arc::new(StoredMesh::read_at(&tree.file, mesh)?.mesh))) };
    meshes.into_par_iter().map(read).collect()
}

/// What is the same in each paint when the pass looks for the objects near the lamps.
struct Search<'a> {
    tree: &'a Tree,
    worlds: &'a HashMap<u64, Mat4>,
    decals: &'a HashMap<u64, Vec<Option<u64>>>,
    /// Only the objects that throw a shadow.
    view_layer: &'a [u64],
    origins: &'a [[f32; 3]],
    stored: HashMap<u64, Arc<Mesh>>,
}

impl Search<'_> {
    fn is_near(&self, bounds: Option<([f64; 3], [f64; 3])>) -> bool {
        // Room for the rounding of the bounds.
        let reach = 2.0 * ORIGIN_TOLERANCE;
        let is_in = |low: &[f64; 3], high: &[f64; 3], origin: &[f32; 3]| (0..3).all(|i| (low[i] - reach..=high[i] + reach).contains(&f64::from(origin[i])));
        bounds.is_some_and(|(low, high)| self.origins.iter().any(|origin| is_in(&low, &high, origin)))
    }

    /// The objects of `view_layer` that a ray from one of the origins can meet in a paint, in the order of the view layer.
    fn near_shapes(&self, materials: &SceneMaterials, slots: &PaintedSlots, scene: &Scene, paint: usize) -> Result<Vec<(u64, Shape)>, String> {
        let changed = scene.changed_meshes();
        let shape = |&object: &u64| -> Result<Option<(u64, Shape)>, String> {
            let Some(shown) = self.tree.shown_mesh(object, self.decals, paint) else { return Ok(None) };
            let block = self.tree.object(object);
            let name = block.id_name();
            let world = &self.worlds[&object];
            let Some(&(instance, _)) = scene.blocks.meshes.get(&object) else {
                if ptr_at(block.data, layout("Object").offset("modifiers")) != 0 {
                    return Err(format!("{name}: only Blender can apply its modifiers"));
                }
                let mesh = &self.stored[&shown];
                let is_near = self.is_near(safe_bounds(mesh, world, &Modifiers::default()));
                return Ok(is_near.then(|| (object, Shape { mesh: mesh.clone(), modifiers: Modifiers::default() })));
            };
            let (mesh, stored, added) = scene.mesh_of(instance, &changed).ok_or_else(|| format!("{name}: only the viewport shows it"))?;
            let displace = displace(scene, object, stored);
            // Most objects are near no lamp, and then their materials do not matter. Any slot can be a pane.
            if !self.is_near(safe_bounds(mesh, world, &Modifiers { removed: Vec::new(), panes: vec![0], armature: None, displace })) {
                return Ok(None);
            }
            let armature = scene.armature_of(object, stored).ok_or_else(|| format!("{name}: a lamp is near it, and only Blender can apply its modifiers"))?;
            let slots = slots_of(materials, slots, &scene.instances[instance], instance, added);
            if let Some(slot) = slots.unfinished.first() {
                return Err(format!("{name}: a lamp is near it, and the material of slot {slot} is not finished"));
            }
            let of_slots: Vec<_> = slots.names.iter().map(|name| Some(&materials.materials[name.as_ref()?])).collect();
            Ok(Some((object, Shape { mesh: mesh.clone(), modifiers: modifiers(&of_slots, armature, displace) })))
        };
        let shapes = self.view_layer.par_iter().map(shape).collect::<Result<Vec<_>, String>>()?;
        Ok(shapes.into_iter().flatten().collect())
    }
}

/// The objects as the rays see them.
fn ray_objects(shapes: &[(u64, Shape)], worlds: &HashMap<u64, Mat4>) -> Result<Vec<(u64, RayObject)>, String> {
    // Many lamps have the same fixture: objects with one shape share its triangles.
    let mut meshes: BTreeMap<ShapeKey, Option<Arc<RayMesh>>> = shapes.iter().map(|(_, shape)| (shape.key(), None)).collect();
    let first: HashMap<ShapeKey, &Shape> = shapes.iter().rev().map(|(_, shape)| (shape.key(), shape)).collect();
    meshes.par_iter_mut().try_for_each(|(key, made)| -> Result<(), String> {
        let shape = first[key];
        let (mesh, positions) = shape.modifiers.shape(shape.mesh.clone())?;
        *made = RayMesh::new(&mesh.arrays, positions)?.map(Arc::new);
        Ok(())
    })?;
    let object = |(object, shape): &(u64, Shape)| Some((*object, RayObject::new(meshes[&shape.key()].clone()?, worlds[object])));
    Ok(shapes.iter().filter_map(object).collect())
}

/// A mesh and what its modifiers do to it.
struct Shape {
    mesh: Arc<Mesh>,
    modifiers: Modifiers,
}

/// The address of the mesh, and the modifiers (an armature is of one object). The scene and [`Search`] keep each mesh as long as the pass runs.
type ShapeKey = (usize, Vec<u32>, Vec<u32>, Option<usize>, Option<(u32, Option<u32>)>);

impl Shape {
    fn key(&self) -> ShapeKey {
        let Modifiers { removed, panes, armature, displace } = &self.modifiers;
        (Arc::as_ptr(&self.mesh) as usize, removed.clone(), panes.clone(), armature.as_ref().map(|pose| Arc::as_ptr(pose) as usize), displace.map(|displace| (displace.strength.to_bits(), displace.group)))
    }
}

fn location(world: &Mat4) -> [f32; 3] {
    [world[3][0], world[3][1], world[3][2]]
}

/// `(a - b).length` of `mathutils`.
fn distance(a: [f32; 3], b: [f32; 3]) -> f64 {
    (0..3).map(|i| f64::from(a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// The ways that the rays go: to the faces, the edges and the corners of a cube around the origin, and
/// the way that the lamp shines.
fn directions(world: &Mat4) -> impl Iterator<Item = [f32; 3]> {
    let steps = [-1.0, 0.0, 1.0];
    let cube = steps.into_iter().flat_map(move |x| steps.into_iter().flat_map(move |y| steps.map(|z| [x, y, z])));
    cube.filter(|axis| *axis != [0.0; 3]).map(vector_normalized).chain([forward(world)])
}

/// `(matrix_world.to_quaternion() @ Vector((0, 0, -1))).normalized()` (`mat4_to_quat`, `mul_qt_v3`).
fn forward(world: &Mat4) -> [f32; 3] {
    let axis = |i: usize| vector_unit([world[i][0], world[i][1], world[i][2]]);
    let mut axes = Mat3::from_cols(axis(0), axis(1), axis(2));
    if axes.determinant() < 0.0 {
        axes = -axes;
    }
    let [x, y, z, w] = quaternion(axes).to_array();
    // The products with the zeros of the vector are left out.
    let (t0, r) = (z, [-y, x, -w]);
    vector_normalized([
        t0 * -x + r[0] * w - r[1] * z + r[2] * y,
        t0 * -y + r[1] * w - r[2] * x + r[0] * z,
        t0 * -z + r[2] * w - r[0] * y + r[1] * x,
    ])
}

/// `normalize_v3`.
fn vector_unit(axis: [f32; 3]) -> Vec3 {
    let axis = Vec3::from(axis);
    axis * axis.length().recip()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(objects: impl IntoIterator<Item = u64>) -> BTreeSet<u64> {
        objects.into_iter().collect()
    }

    #[test]
    fn cycles_has_room_for_63_sets_beside_the_objects_in_none() {
        let sets: Vec<_> = (0..70).map(|object| set([object])).collect();
        let granted = grant(100, sets.iter());
        assert_eq!(granted.iter().filter(|granted| **granted).count(), 63);
        assert!(granted[..63].iter().all(|granted| *granted), "the first ones");
    }

    /// A set that needs more memberships than are left does not stop a later one that fits.
    #[test]
    fn a_set_that_does_not_fit_is_left_out_alone() {
        let mut sets: Vec<_> = (0..63).map(|object| set([object])).collect(); // 64 memberships
        sets.push(set([0, 200])); // one new one in place of an old one, and one more
        sets.push(set([0, 1])); // two new ones in place of two old ones
        assert_eq!(grant(1000, sets.iter())[63..], [false, true]);
    }

    #[test]
    fn when_each_object_is_in_a_set_none_is_left_for_the_default() {
        let sets: Vec<_> = (0..64).map(|object| set([object])).collect();
        assert!(grant(64, sets.iter()).iter().all(|granted| *granted));
    }

    #[test]
    fn a_lamp_shines_along_its_negative_z() {
        // A quarter turn about X takes -Z to +Y.
        let turned: Mat4 = [[2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 2.0, 0.0], [0.0, -2.0, 0.0, 0.0], [5.0, 6.0, 7.0, 1.0]];
        let [x, y, z] = forward(&turned);
        assert!(x.abs() < 1e-6 && (y - 1.0).abs() < 1e-6 && z.abs() < 1e-6, "{x} {y} {z}");
        assert_eq!(forward(&matrix::IDENTITY), [0.0, 0.0, -1.0]);
        assert_eq!(directions(&matrix::IDENTITY).count(), 27);
    }

    #[test]
    fn a_record_that_does_not_name_its_container_is_not_one_with_none() {
        let light = |text: &str| serde_json::from_str::<Light>(text).unwrap().source_container_index;
        assert_eq!([light("{}"), light(r#"{"source_container_index": null}"#), light(r#"{"source_container_index": 2}"#)], [None, Some(None), Some(Some(2))]);
    }

    #[test]
    fn the_record_of_the_interior_comes_before_the_one_of_the_ship() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"root_entity": {"lights": [{"name": "a", "shadow_casting": true}, {"name": "b", "shadow_casting": true}]},
                "children": [{"lights": [{"name": "b", "shadow_casting": false}]}],
                "interiors": [{"name": "x", "lights": [{"name": "a", "shadow_casting": false}]}]}"#,
        )
        .unwrap();
        let records = Records::new(&manifest);
        let shadow = |owner, name| records.of(owner, name).and_then(|record| record.shadow_casting);
        assert_eq!([shadow(Some(0), "a"), shadow(None, "a"), shadow(Some(0), "b"), shadow(None, "c")], [Some(false), Some(true), Some(true), None]);
    }
}
