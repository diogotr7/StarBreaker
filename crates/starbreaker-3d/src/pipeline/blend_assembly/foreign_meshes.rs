//! The result of the relief pass over other objects in `scene.blend`: [`SceneMaterials::make_foreign_meshes`]
//! gives each object that the pass (`foreign_hosts.rs`) changed its own mesh, and the materials of the slots
//! that the pass added. The pass runs for every paint of the ship: an object has one mesh for each different
//! result ([`ObjectMeshes`]), and the paint table says which one each paint shows.
//!
//! The file then holds what the add-on's `importer/relief_pom_host_foreign.py` leaves: a local copy of the
//! linked mesh with the new faces, slots and host values. The added slots belong to the mesh, the others to
//! the object. In a package with a paint table the mesh points to the one it came from
//! (`runtime/source_mesh.py`), so that a paint change can start again from there.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::relief_hosts::{self, ObjectAnswer, Slot, Variant};
use starbreaker_blend::{
    build_id_stub, build_mat_ptr_array_from_ptrs, write_i32, write_ptr, IdPropValue, Properties, PtrAlloc,
};
use starbreaker_nodes::Glows;

use super::decal_host::HOST_SLOTS_PROPERTY;
use super::foreign_hosts::{ForeignHosts, PaintAnswer};
use super::mesh_shape::mesh_shape;
use super::scene_materials::{PaintedSlots, SceneMaterials};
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
    /// The mesh of the library, for all but the arrays.
    pub(super) stored: Arc<StoredMesh>,
    pub(super) mesh: Arc<relief_hosts::Mesh>,
    /// The numbers of the slots that the pass added.
    added_slots: Vec<i32>,
}

/// The new meshes of a scene, and whether each glow in them is as it was.
pub(super) struct ForeignMeshes {
    pub(super) objects: Vec<ObjectMeshes>,
    /// Each paint has its meshes. Else only the paint of the export has them.
    pub(super) is_for_every_paint: bool,
    /// A copy of a glow draws in a mesh of the pass, and `sample_glows` did not see it.
    pub(super) has_new_glow: bool,
}

impl SceneMaterials {
    /// `paints`: the number of paints that the table has. An error: the add-on must do the pass, also when it opens the file.
    pub(super) fn make_foreign_meshes(
        &mut self, ptrs: &mut PtrAlloc, instances: &[LinkedMeshInstance], found: &ForeignHosts, paints: usize,
    ) -> Result<ForeignMeshes, String> {
        let mut objects: BTreeMap<usize, ObjectMeshes> = BTreeMap::new();
        self.add_paint(ptrs, instances, found, 0, &mut objects)?;
        let mut is_for_every_paint = found.paints.len() == paints;
        for paint in (1..paints).take_while(|_| found.paints.len() == paints) {
            if let Err(reason) = self.add_paint(ptrs, instances, found, paint, &mut objects) {
                log::info!("[blend] at a paint change the add-on binds relief over other objects: {reason}");
                is_for_every_paint = false;
                break;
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
        let has_new_glow = self.has_glow_in(self.slots(), &objects, instances);
        Ok(ForeignMeshes { objects, is_for_every_paint, has_new_glow })
    }

    /// Give the objects what the pass found for this paint.
    fn add_paint(
        &mut self, ptrs: &mut PtrAlloc, instances: &[LinkedMeshInstance], found: &ForeignHosts, paint: usize,
        objects: &mut BTreeMap<usize, ObjectMeshes>,
    ) -> Result<(), String> {
        let PaintAnswer { keys, answer } = &found.paints[paint];
        for object in &answer.objects {
            let ObjectAnswer { object, mesh: Some(mesh), slots, added_slots, .. } = object else { continue };
            let instance = found.instances[*object as usize];
            let own = instances[instance].material_slots.len();
            let added = slots[own..].iter().map(|slot| self.material_of(ptrs, keys, slot)).collect::<Result<_, _>>()?;
            let added_slots: Vec<i32> = added_slots.iter().map(|&slot| slot as i32).collect();
            let of_object = objects.entry(instance).or_insert_with(|| ObjectMeshes { instance, meshes: Vec::new(), paints: Vec::new() });
            let is_same = |other: &ForeignMesh| other.added_slots == added_slots && (Arc::ptr_eq(&other.mesh, mesh) || other.mesh == *mesh);
            let place = of_object.meshes.iter().position(is_same).unwrap_or_else(|| {
                let source = &instances[instance];
                let stored = found.meshes[&(source.mesh_asset.clone(), source.mesh_name.clone())].1.clone();
                of_object.meshes.push(ForeignMesh { stored, mesh: mesh.clone(), added_slots });
                of_object.meshes.len() - 1
            });
            of_object.paints.resize(paint, ObjectInPaint::default());
            of_object.paints.push(ObjectInPaint { mesh: Some(place), added });
        }
        Ok(())
    }

    /// The material that an added slot draws.
    fn material_of(&mut self, ptrs: &mut PtrAlloc, keys: &[Option<usize>], slot: &Slot) -> Result<Option<String>, String> {
        let name = |number: &u32| {
            let name = keys[*number as usize].and_then(|key| self.finished(key));
            name.map(str::to_string).ok_or("a slot of the relief pass has a material that the add-on builds")
        };
        Ok(Some(match slot {
            Slot::Empty => return Ok(None),
            Slot::Material(material) => name(material)?,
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

    /// A slot of these objects has a relief decal in a copy of a glow with a texture.
    fn has_glow_in(&self, slots: &PaintedSlots, objects: &[ObjectMeshes], instances: &[LinkedMeshInstance]) -> bool {
        let own = |instance: usize| (0..instances[instance].material_slots.len()).filter_map(move |slot| slots.names.get(&(instance, slot)));
        let shown = objects.iter().filter_map(|object| Some((object.instance, object.exported()?.1)));
        let names: HashSet<&String> = shown.flat_map(|(instance, added)| own(instance).chain(added.iter().flatten())).collect();
        let mut glows = Glows::new(&self.library);
        names.into_iter().any(|name| {
            let material = &self.materials[name];
            material.is_host_copy() && glows.of(&material.tree).is_some_and(|textures| !textures.is_empty())
        })
    }
}

/// The linked mesh of an object in the scene file, and the library that has it.
#[derive(Clone, Copy)]
pub(super) struct LinkedMesh {
    pub(super) mesh: u64,
    pub(super) library: u64,
}

/// The mesh blocks for `scene.blend`.
#[derive(Default)]
pub(super) struct MeshBlocks {
    pub(super) blocks: Vec<u8>,
    /// Library -> the address and the stub of each material that a mesh of it has in its slots.
    pub(super) linked_materials: HashMap<u64, Vec<(u64, Vec<u8>)>>,
    addresses: HashMap<(u64, String), u64>,
    names: HashSet<String>,
}

impl MeshBlocks {
    /// Write `new`, which came from `linked`; its address. `materials`: the address of the material in each
    /// added slot, 0 for none. `keep_source`: the package has a paint table.
    pub(super) fn add(
        &mut self, ptrs: &mut PtrAlloc, new: &ForeignMesh, linked: LinkedMesh, materials: &[u64], keep_source: bool,
    ) -> Result<u64, Error> {
        let mut slots: Vec<u64> =
            new.stored.materials.iter().map(|name| name.as_ref().map_or(0, |name| self.linked_material(ptrs, linked.library, name))).collect();
        slots.extend(materials);
        let mut properties = new.stored.int_properties.clone();
        if !new.added_slots.is_empty() {
            for (name, value) in &mut properties {
                if let (HOST_SLOTS_PROPERTY, IdPropValue::IntArray(hosts)) = (&**name, value) {
                    // An empty list has no slot of the decal host split.
                    if !hosts.is_empty() {
                        hosts.resize(slots.len(), -1);
                    }
                }
            }
            properties.push((ADDED_SLOTS_PROPERTY.to_string(), IdPropValue::IntArray(new.added_slots.clone())));
        }
        if keep_source {
            properties.push((SOURCE_PROPERTY.to_string(), IdPropValue::LinkedMesh(linked.mesh)));
            properties.push((SHAPE_PROPERTY.to_string(), IdPropValue::String(mesh_shape(&new.mesh))));
        }
        let (properties, ptr) = (Properties::new(ptrs, properties), ptrs.alloc());
        let name = self.free_name(&new.stored.name);
        new.stored.write(&mut self.blocks, ptrs, ptr, &name, &new.mesh, &slots, &properties).map_err(Error::Other)?;
        Ok(ptr)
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
