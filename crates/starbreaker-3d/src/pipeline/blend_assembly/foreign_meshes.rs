//! The result of the relief pass over other objects in `scene.blend`: [`SceneMaterials::make_foreign_meshes`]
//! gives each object that the pass (`foreign_hosts.rs`) changed its own mesh, and the materials of the slots
//! that the pass added. The pass runs for every paint of the ship: an object has one mesh for each different
//! result ([`ObjectMeshes`]), and the paint table says which one each paint shows. A paint in which the object has another
//! decal host split (`paint_splits.rs`) has a mesh of its own too, also where the pass changes nothing.
//!
//! The file then holds a local copy of the linked mesh with the new faces, slots and host values. The added
//! slots belong to the mesh, the others to the object. In a package with a paint table the mesh points to
//! the one it came from (`runtime/source_mesh.py`), so that a paint change can start again from there.
//!
//! The file of an item of an outfit has the new meshes of its objects too ([`MeshBlocks::add_for_item`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::relief_hosts::{self, ObjectAnswer, Slot, Variant};
use starbreaker_blend::{
    build_id_stub, build_mat_ptr_array_from_ptrs, write_i32, write_ptr, IdPropValue, Properties, PtrAlloc,
};

use super::decal_host::HOST_SLOTS_PROPERTY;
use super::foreign_hosts::{ForeignHosts, PaintAnswer};
use super::mesh_shape::mesh_shape;
use super::scene_materials::SceneMaterials;
use super::LinkedMeshInstance;
use crate::error::Error;

/// The slots that the pass added (`PROP_DECAL_FOREIGN_HOST_SLOTS`).
const ADDED_SLOTS_PROPERTY: &str = "starbreaker_decal_foreign_host_slots";
/// The mesh before the pass, and the shape after it (`runtime/source_mesh.py`).
const SOURCE_PROPERTY: &str = "starbreaker_source_mesh";
const SHAPE_PROPERTY: &str = "starbreaker_source_mesh_shape";

/// The meshes of one object that the pass changed in some paint.
pub(super) struct ObjectMeshes {
    pub(super) instance: usize,
    /// The different ones, first the one of the paint of the export when it has one.
    pub(super) meshes: Vec<ForeignMesh>,
    /// For each paint.
    pub(super) paints: Vec<ObjectInPaint>,
}

/// What an object shows in one paint. The default: the linked mesh as it is.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ObjectInPaint {
    /// The place in [`ObjectMeshes::meshes`]. `None`: the linked mesh.
    pub(super) mesh: Option<usize>,
    /// The material of each slot after those of the object; `None`: an empty slot.
    pub(super) added: Vec<Option<String>>,
}

impl ObjectMeshes {
    /// The new mesh that the file shows, and the materials of its added slots.
    pub(super) fn exported(&self) -> Option<(&ForeignMesh, &[Option<String>])> {
        self.in_paint(0)
    }

    /// The new mesh that the paint shows, and the materials of its added slots.
    pub(super) fn in_paint(&self, paint: usize) -> Option<(&ForeignMesh, &[Option<String>])> {
        Some((&self.meshes[self.paints[paint].mesh?], &self.paints[paint].added))
    }
}

/// One new mesh. The paints that share it can have other materials in its added slots.
pub(super) struct ForeignMesh {
    /// The mesh of the library, or of the split of the paint, for all but the arrays.
    pub(super) stored: Arc<StoredMesh>,
    pub(super) mesh: Arc<relief_hosts::Mesh>,
    /// The numbers of the slots that the pass added.
    added_slots: Vec<i32>,
}

impl ForeignMesh {
    /// The custom properties of the mesh with this number of slots.
    fn properties(&self, slots: usize) -> Vec<(String, IdPropValue)> {
        let mut properties = self.stored.int_properties.clone();
        if !self.added_slots.is_empty() {
            for (name, value) in &mut properties {
                if let (HOST_SLOTS_PROPERTY, IdPropValue::IntArray(hosts)) = (&**name, value) {
                    // An empty list has no slot of the decal host split.
                    if !hosts.is_empty() {
                        hosts.resize(slots, -1);
                    }
                }
            }
            properties.push((ADDED_SLOTS_PROPERTY.to_string(), IdPropValue::IntArray(self.added_slots.clone())));
        }
        properties
    }

    /// The digest property for a mesh whose source the add-on tracks.
    pub(super) fn shape(&self) -> (String, IdPropValue) {
        (SHAPE_PROPERTY.to_string(), IdPropValue::String(mesh_shape(&self.mesh)))
    }
}

/// The new meshes of a scene.
pub(super) struct ForeignMeshes {
    pub(super) objects: Vec<ObjectMeshes>,
    /// Each paint has its meshes. Else only the paint of the export has them.
    pub(super) is_for_every_paint: bool,
    /// No decal lost its host or its material. Else the pass stays open.
    pub(super) is_complete: bool,
}

impl SceneMaterials {
    /// `paints`: the number of paints that the table has. An error: the pass stays open.
    pub(super) fn make_foreign_meshes(
        &mut self, ptrs: &mut PtrAlloc, instances: &[LinkedMeshInstance], found: &ForeignHosts, paints: usize,
    ) -> Result<ForeignMeshes, String> {
        let mut objects: BTreeMap<usize, ObjectMeshes> = BTreeMap::new();
        let mut is_complete = self.add_paint(ptrs, instances, found, 0, &mut objects)? && found.lost.is_empty();
        let mut is_for_every_paint = found.paints.len() == paints;
        for paint in (1..paints).take_while(|_| found.paints.len() == paints) {
            match self.add_paint(ptrs, instances, found, paint, &mut objects) {
                Ok(has_all) => is_complete &= has_all,
                Err(reason) => {
                    log::warn!("[blend] the relief over other objects is not finished in every paint: {reason}");
                    is_for_every_paint = false;
                    break;
                }
            }
        }
        let mut objects: Vec<_> = objects.into_values().collect();
        if !is_for_every_paint {
            objects.retain(|object| object.paints[0].mesh.is_some());
            for object in &mut objects {
                object.meshes.truncate(1);
                object.paints.truncate(1);
            }
        }
        for object in &mut objects {
            object.paints.resize(if is_for_every_paint { paints } else { 1 }, ObjectInPaint::default());
        }
        Ok(ForeignMeshes { objects, is_for_every_paint, is_complete })
    }

    /// Give the objects what the pass found for this paint. `false`: an added slot has no finished material, and is empty.
    fn add_paint(
        &mut self, ptrs: &mut PtrAlloc, instances: &[LinkedMeshInstance], found: &ForeignHosts, paint: usize,
        objects: &mut BTreeMap<usize, ObjectMeshes>,
    ) -> Result<bool, String> {
        let PaintAnswer { keys, answer, starts } = &found.paints[paint];
        // The mesh that the split of the paint gives an object stays where the pass changes nothing.
        let mut changed: BTreeMap<u32, (&Arc<relief_hosts::Mesh>, &[Slot], &[u32])> =
            starts.iter().map(|(object, start, slots)| (*object, (&start.mesh, &**slots, &*start.added_slots))).collect();
        for ObjectAnswer { object, mesh, slots, added_slots, .. } in &answer.objects {
            changed.extend(mesh.as_ref().map(|mesh| (*object, (mesh, &**slots, &**added_slots))));
        }
        let mut has_all = true;
        let started: HashMap<u32, &Arc<StoredMesh>> = starts.iter().map(|(object, start, _)| (*object, &start.stored)).collect();
        for (object, (mesh, slots, added_slots)) in changed {
            let instance = found.instances[object as usize];
            let source = &instances[instance];
            let stored = *started.get(&object).unwrap_or(&&found.meshes[&(source.mesh_asset.clone(), source.mesh_name.clone())].1);
            let own = instances[instance].material_slots.len();
            let added = slots[own..].iter().map(|slot| self.material_of(ptrs, keys, slot)).collect::<Result<Vec<_>, _>>()?;
            if slots[own..].iter().zip(&added).any(|(slot, name)| *slot != Slot::Empty && name.is_none()) {
                log::warn!("[blend] relief over other objects: {}: a decal that a paint adds is not finished", source.name);
                has_all = false;
            }
            let added_slots: Vec<i32> = added_slots.iter().map(|&slot| slot as i32).collect();
            let of_object = objects.entry(instance).or_insert_with(|| ObjectMeshes { instance, meshes: Vec::new(), paints: Vec::new() });
            let is_same = |other: &ForeignMesh| Arc::ptr_eq(&other.stored, stored) && other.added_slots == added_slots && (Arc::ptr_eq(&other.mesh, mesh) || other.mesh == *mesh);
            let place = of_object.meshes.iter().position(is_same).unwrap_or_else(|| {
                of_object.meshes.push(ForeignMesh { stored: stored.clone(), mesh: mesh.clone(), added_slots });
                of_object.meshes.len() - 1
            });
            of_object.paints.resize(paint, ObjectInPaint::default());
            of_object.paints.push(ObjectInPaint { mesh: Some(place), added });
        }
        Ok(has_all)
    }

    /// The material that an added slot draws. `None`: the slot is empty, or its material is not finished.
    fn material_of(&mut self, ptrs: &mut PtrAlloc, keys: &[Option<usize>], slot: &Slot) -> Result<Option<String>, String> {
        let finished = |number: &u32| keys[*number as usize].and_then(|key| self.finished(key)).map(str::to_string);
        let name = |number: &u32| finished(number).ok_or("a slot of the relief pass has a material that is not finished");
        Ok(Some(match slot {
            Slot::Empty => return Ok(None),
            Slot::Material(material) => return Ok(finished(material)),
            Slot::Variant { decal, variant: Variant::Host(host) } => {
                let (decal, host) = (name(decal)?, name(host)?);
                self.host_copy(ptrs, &decal, &host).ok_or_else(|| format!("no copy of {host} can draw {decal}"))?
            }
            Slot::Variant { decal, variant: Variant::Clear } => {
                let decal = name(decal)?;
                self.clear_copy(ptrs, &decal)
            }
            Slot::Variant { variant: Variant::Other, .. } => return Err("the relief pass adds no other copy of a decal".into()),
        }))
    }
}

/// The linked mesh of an object in the scene file, and the library that has it.
#[derive(Clone, Copy)]
pub(super) struct LinkedMesh {
    pub(super) mesh: u64,
    pub(super) library: u64,
}

/// A new mesh with what it gets in `scene.blend`.
struct PlacedMesh<'a> {
    mesh: &'a ForeignMesh,
    /// The library of the mesh it came from. 0: the file does not have it.
    library: u64,
    ptr: u64,
    name: String,
    slots: Vec<u64>,
    properties: Properties,
}

/// The mesh blocks for `scene.blend`.
#[derive(Default)]
pub(super) struct MeshBlocks<'a> {
    meshes: Vec<PlacedMesh<'a>>,
    /// Library -> the address and the stub of each material that a mesh of it has in its slots.
    pub(super) linked_materials: HashMap<u64, Vec<(u64, Vec<u8>)>>,
    addresses: HashMap<(u64, String), u64>,
    names: HashSet<String>,
}

impl<'a> MeshBlocks<'a> {
    /// Give `new`, which came from `linked`, its place in the file; its address. `materials`: the address of the material in each
    /// added slot, 0 for none. `shape` is present when the package has a paint table or is a character.
    pub(super) fn add(
        &mut self, ptrs: &mut PtrAlloc, new: &'a ForeignMesh, linked: LinkedMesh, materials: &[u64],
        shape: Option<(String, IdPropValue)>,
    ) -> u64 {
        let mut slots: Vec<u64> =
            new.stored.materials.iter().map(|name| name.as_ref().map_or(0, |name| self.linked_material(ptrs, linked.library, name))).collect();
        slots.extend(materials);
        let mut properties = new.properties(slots.len());
        if let Some(shape) = shape {
            properties.push((SOURCE_PROPERTY.to_string(), IdPropValue::LinkedMesh(linked.mesh)));
            properties.push(shape);
        }
        self.place(ptrs, new, linked.library, slots, properties).ptr
    }

    /// Give `new` its place in the file of an item, which has no link to the mesh it came from; its name there.
    /// Its own slots are empty: the add-on has their materials, and that mesh, in the scene.
    pub(super) fn add_for_item(&mut self, ptrs: &mut PtrAlloc, new: &'a ForeignMesh, materials: &[u64]) -> String {
        let mut slots = vec![0; new.stored.materials.len()];
        slots.extend(materials);
        let mut properties = new.properties(slots.len());
        properties.push(new.shape());
        self.place(ptrs, new, 0, slots, properties).name.clone()
    }

    fn place(&mut self, ptrs: &mut PtrAlloc, mesh: &'a ForeignMesh, library: u64, slots: Vec<u64>, properties: Vec<(String, IdPropValue)>) -> &PlacedMesh<'a> {
        let (properties, ptr) = (Properties::new(ptrs, properties), ptrs.alloc());
        let name = self.free_name(&mesh.stored.name);
        self.meshes.push(PlacedMesh { mesh, library, ptr, name, slots, properties });
        self.meshes.last().expect("it was added now")
    }

    /// Write the meshes, those from one linked mesh next to each other.
    pub(super) fn write(&self, out: &mut dyn starbreaker_blend::BlendSink, ptrs: &mut PtrAlloc) -> Result<(), Error> {
        let mut order: Vec<&PlacedMesh> = self.meshes.iter().collect();
        order.sort_by_key(|placed| (placed.library, &placed.mesh.stored.name));
        for PlacedMesh { mesh, ptr, name, slots, properties, .. } in order {
            mesh.stored.write(out, ptrs, *ptr, name, &mesh.mesh, slots, properties).map_err(Error::Other)?;
        }
        Ok(())
    }

    fn linked_material(&mut self, ptrs: &mut PtrAlloc, library: u64, name: &str) -> u64 {
        *self.addresses.entry((library, name.to_string())).or_insert_with(|| {
            let ptr = ptrs.alloc();
            self.linked_materials.entry(library).or_default().push((ptr, build_id_stub("MA", name, library)));
            ptr
        })
    }

    /// As Blender names a copy: the name of the linked mesh, then with a number.
    fn free_name(&mut self, name: &str) -> String {
        let numbered = (1..).map(|number| format!("{name}.{number:03}"));
        let free = std::iter::once(name.to_string()).chain(numbered).find(|name| !self.names.contains(name)).expect("the numbers have no end");
        self.names.insert(free.clone());
        free
    }
}

/// Point the block of an object at its new mesh. The added slots show the materials of the mesh.
/// `slots`: the pointers and the link flags of its slots.
pub(super) fn point_at_mesh(object: &mut [u8], slots: (&mut Vec<u8>, &mut Vec<u8>), mesh: u64, own: &[u64], added: usize) {
    let field = |name: &str| layout("Object").offset(name);
    let mut pointers = own.to_vec();
    pointers.resize(own.len() + added, 0);
    write_ptr(object, field("data"), mesh);
    write_i32(object, field("totcol"), pointers.len() as i32);
    *slots.0 = build_mat_ptr_array_from_ptrs(&pointers);
    slots.1.resize(pointers.len(), 0);
}
