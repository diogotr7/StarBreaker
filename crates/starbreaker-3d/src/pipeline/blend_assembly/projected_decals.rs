//! The projected decals of `scene.blend` in every paint: [`FoundDecals::find`], the port of the add-on's
//! `importer/projected_decals.py` at the tag `last-material-builder`, which has the rules and their
//! reasons.
//!
//! Each `interiors[].projectors[]` record of `scene.json` is a box that paints a decal on what is
//! inside it. The box becomes an empty. Each object that it reaches gets a decal mesh: the faces in
//! the box, just above the object, with a copy of its material that has the decal in it. The
//! geometry is `starbreaker_blend::projected_decals`, the nodes are `projector.rs` in
//! `starbreaker-nodes`, the decal is `projected_decal_material.rs`, and
//! `projected_decal_objects.rs` writes the datablocks.
//!
//! Each object is read after its modifiers, also those for the NoDraw faces and the glass panes (`decal_receiver.rs`).
//! An object in a box with a modifier that this module does not know takes no decal, and so does a slot whose material
//! is not finished. All others keep theirs, [`FoundDecals::lost`] has the reason, and the pass stays open. A slot of an
//! object that names no material file takes no decal either: that is no fault. An error is one for which there can be no
//! decal at all.
//!
//! A decal mesh does not have what no picture shows: a face under a higher decal with a solid material, which has
//! this decal in it too, and a mesh layer that no material of the mesh reads (WOR-4056).
//!
//! A paint changes the materials of a few objects, and the mesh of those with relief over other objects. Each
//! other object keeps its decals: an object with a look that it had in a paint before is not cut again.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use serde::Deserialize;
use serde_json::{json, Value};
use starbreaker_blend::blender_matrix::Mat4;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::projected_decals::{
    container_frame, decal_layers, frame_of, local_matrix, lower_overlaps, matrix_times, safe_bounds, Cut, Displace, Frame, Modifiers, Reach, Receiver, RestPose, SlotUse,
};
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_nodes::{SurfaceUses, TakesProjectors};

use super::decal_receiver::modifiers;
use super::foreign_hosts::{ForeignHosts, ObjectBlocks};
use super::foreign_meshes::ForeignMeshes;
use super::holo_volumes::free_name;
use super::package_files::Package;
use super::projected_decal_material::{decal_material, Decal};
use super::scene_materials::{PaintedSlots, SceneMaterial, SceneMaterials, Unbound};
use super::{interior_parent_empty_name, LinkedMeshInstance};

/// The most projectors in one decal material (`PROJECTOR_COMPOSE_LIMIT`).
const COMPOSE_LIMIT: usize = 16;
/// The height of a decal above the decal or the surface under it, in metres (`PROJECTOR_DECAL_LIFT`).
const LIFT: f64 = 0.001;
/// What each drawn decal assumes, and what one assumes whose box overlaps another.
const OPACITY_ASSUMED: &str = "projector_instance_opacity_assumed";
const ORDER_ASSUMED: &str = "projector_draw_order_assumed";

#[derive(Deserialize)]
struct Interior {
    #[serde(default)]
    name: String,
    parent_entity_name: Option<String>,
    projectors: Option<Vec<Record>>,
}

#[derive(Deserialize)]
struct Record {
    source_soc: String,
    source_chunk_id: i64,
    source_to_container_transform: Option<Frame>,
    projection_box: Option<ProjectionBox>,
    material_sidecar: Option<String>,
    #[serde(default)]
    refusals: Vec<String>,
    authored: Authored,
}

#[derive(Deserialize)]
struct Authored {
    record_offset: i64,
    position: [f64; 3],
    rotation_xyzw: [f64; 4],
    material_path: Option<String>,
}

#[derive(Deserialize)]
struct ProjectionBox {
    half_extent: f64,
    #[serde(default)]
    evidence: String,
}

/// One projector of the scene.
#[derive(Clone)]
pub(super) struct Projector {
    pub(super) key: String,
    /// The name of its empty, the address of the parent, and its matrix below that one.
    pub(super) name: String,
    pub(super) anchor: u64,
    pub(super) local: Mat4,
    /// The size of its box is known.
    pub(super) has_box: bool,
    /// The box in the world.
    pub(super) world: Frame,
    /// Where it comes from, and what the exporter could not prove.
    pub(super) source: Value,
    pub(super) source_refusals: Vec<String>,
    /// The decal, or why it is not drawn.
    pub(super) decal: Result<Decal, Vec<String>>,
    pub(super) assumptions: BTreeSet<&'static str>,
    /// The projectors in its material, this one last.
    pub(super) chain: Vec<usize>,
    /// 1: it draws on the object itself.
    depth: u32,
    pub(super) notes: Vec<Value>,
    /// Object -> its materials that it draws on.
    pub(super) receivers: BTreeMap<String, BTreeSet<String>>,
}

/// One decal mesh.
pub(super) struct Piece {
    pub(super) projector: usize,
    pub(super) instance: usize,
    /// The address of the object that it is on.
    pub(super) object: u64,
    pub(super) source: Arc<StoredMesh>,
    pub(super) cut: Cut,
    /// The material of the object for each slot of the mesh.
    pub(super) materials: Vec<String>,
}

/// The projected decals of the scene in one paint.
pub(super) struct FoundDecals {
    pub(super) projectors: Vec<Projector>,
    /// Paints in which an object looks the same share its pieces.
    pub(super) pieces: Vec<Arc<Piece>>,
    /// The decals that are not there because the exporter could not finish something.
    pub(super) lost: BTreeSet<String>,
}

/// The scene that the projectors draw on in one paint: the result of the relief pass over other objects.
pub(super) struct Scene<'a> {
    pub(super) package: &'a Package<'a>,
    pub(super) instances: &'a [LinkedMeshInstance],
    pub(super) blocks: &'a ObjectBlocks,
    pub(super) hosts: &'a ForeignHosts,
    pub(super) foreign: &'a ForeignMeshes,
    /// The number of the paint; 0: the one of the export.
    pub(super) paint: usize,
}

/// What the projectors do to one object.
#[derive(Default)]
struct OnObject {
    /// The projectors that reach it.
    reaching: Vec<usize>,
    /// Its materials that take no decal.
    notes: Vec<Value>,
    pieces: Vec<Arc<Piece>>,
    /// Why it does not have all of its decals.
    lost: Vec<String>,
}

/// The materials of the slots of an object in one paint.
#[derive(PartialEq)]
pub(super) struct ShownSlots {
    /// `None`: the slot is empty or keeps its placeholder.
    pub(super) names: Vec<Option<String>>,
    /// The names of the slots whose material, or whose host, should be finished and is not. They have no name above.
    pub(super) unfinished: Vec<String>,
}

/// All that a paint can change for the decals of an object.
#[derive(PartialEq)]
struct Look {
    /// Its address, which is one of the scene and so stays.
    mesh: usize,
    slots: ShownSlots,
    /// Its decal offset.
    displace: Option<Displace>,
}

/// Material -> what it shows of a mesh.
type Uses = HashMap<String, SlotUse>;
/// Instance -> each look that it had so far, and its decals.
type Done = HashMap<usize, Vec<(Look, Arc<OnObject>)>>;

/// The arrays of a mesh, the rest of its datablock, and the materials of the slots that the relief pass added.
pub(super) type MeshOf<'a> = (&'a Arc<Mesh>, &'a Arc<StoredMesh>, &'a [Option<String>]);

impl<'a> Scene<'a> {
    /// The new mesh of each instance that the relief pass over other objects changed.
    pub(super) fn changed_meshes(&self) -> HashMap<usize, MeshOf<'a>> {
        let changed = self.foreign.objects.iter().filter_map(|object| Some((object.instance, object.in_paint(self.paint)?)));
        changed.map(|(instance, (new, added))| (instance, (&new.mesh, &new.stored, added))).collect()
    }

    /// The mesh of an instance. `None`: the relief pass did not read it, as the render does not show the object.
    pub(super) fn mesh_of(&self, instance: usize, changed: &HashMap<usize, MeshOf<'a>>) -> Option<MeshOf<'a>> {
        let source = &self.instances[instance];
        let linked = || self.hosts.meshes.get(&(source.mesh_asset.clone(), source.mesh_name.clone())).map(|(mesh, stored)| (mesh, stored, &[][..]));
        changed.get(&instance).copied().or_else(linked)
    }

    /// The armature modifier of an object, if it has one. `None`: only Blender can apply its modifiers.
    pub(super) fn armature_of(&self, object: u64, stored: &StoredMesh) -> Option<Option<Arc<RestPose>>> {
        if !self.blocks.evaluated.contains(&object) {
            return Some(None);
        }
        let armature = self.blocks.at_rest.get(&object)?;
        let worlds = &self.hosts.worlds;
        Some(Some(Arc::new(RestPose::new(&worlds[&object], &worlds[armature], &self.hosts.rest_bones[armature], &stored.group_names))))
    }
}

impl FoundDecals {
    /// The decals in each of the `paints`, first the one of the export. `scene`: the scene in the paint with that number. `anchor` gives the address of the
    /// interior's empty by its name.
    pub(super) fn find<'a>(
        materials: &SceneMaterials, paints: &[&PaintedSlots], scene: impl Fn(usize) -> Scene<'a>, anchor: impl Fn(&str) -> Option<u64>,
    ) -> Result<Vec<Self>, String> {
        let (projectors, boxes) = place_projectors(&scene(0), anchor)?;
        let uses = uses_of(materials);
        let mut done = Done::new();
        let mut found = Vec::new();
        for (paint, slots) in paints.iter().enumerate() {
            found.push(Self::in_paint((materials, &uses), slots, &scene(paint), projectors.clone(), &boxes, &mut done));
        }
        let lost: BTreeSet<&String> = found.iter().flat_map(|decals| &decals.lost).collect();
        lost.iter().for_each(|reason| log::warn!("[blend] projected decals: {reason}"));
        let looks = done.values().map(Vec::len);
        log::info!("[blend] projected decals: {} paints, {} objects with {} different looks", found.len(), done.len(), looks.sum::<usize>());
        Ok(found)
    }

    fn in_paint(
        (materials, uses): (&SceneMaterials, &Uses), slots: &PaintedSlots, scene: &Scene, mut projectors: Vec<Projector>, boxes: &[(usize, Reach)], done: &mut Done,
    ) -> Self {
        let changed = scene.changed_meshes();
        let on_objects = scene.hosts.objects.par_iter().zip(&scene.hosts.instances).map(|(&object, &instance)| {
            let source = &scene.instances[instance];
            let (mesh, stored, added) = scene.mesh_of(instance, &changed).expect("the relief pass read the mesh of each host");
            let look = Look { mesh: Arc::as_ptr(mesh) as usize, slots: slots_of(materials, slots, source, instance, added), displace: displace(scene, object, stored) };
            if let Some((_, known)) = done.get(&instance).into_iter().flatten().find(|(other, _)| *other == look) {
                return (instance, None, known.clone());
            }
            let made = on_object((materials, uses), &projectors, boxes, scene, (object, instance), (mesh, stored), &look);
            let made = made.unwrap_or_else(|reason| OnObject { lost: vec![reason], ..OnObject::default() });
            (instance, Some(look), Arc::new(made))
        });
        let on_objects: Vec<_> = on_objects.collect();
        let (mut pieces, mut lost) = (Vec::new(), BTreeSet::new());
        for (instance, new_look, on_object) in on_objects {
            lost.extend(on_object.lost.iter().map(|reason| format!("{}: {reason}", scene.instances[instance].name)));
            for note in &on_object.notes {
                for &reaching in &on_object.reaching {
                    let notes = &mut projectors[reaching].notes;
                    if !notes.contains(note) {
                        notes.push(note.clone());
                    }
                }
            }
            for piece in &on_object.pieces {
                let receivers = &mut projectors[piece.projector].receivers;
                receivers.entry(scene.instances[piece.instance].name.clone()).or_default().extend(piece.materials.iter().cloned());
                pieces.push(piece.clone());
            }
            if let Some(look) = new_look {
                done.entry(instance).or_default().push((look, on_object));
            }
        }
        Self { projectors, pieces, lost }
    }
}

/// The projectors of the scene, which no paint changes, and the boxes of those that draw.
fn place_projectors(scene: &Scene, anchor: impl Fn(&str) -> Option<u64>) -> Result<(Vec<Projector>, Vec<(usize, Reach)>), String> {
    let mut projectors = read_projectors(scene, anchor)?;
    let drawn: Vec<usize> = (0..projectors.len()).filter(|&index| projectors[index].decal.is_ok()).collect();
    let boxes: Vec<Frame> = drawn.iter().map(|&index| projectors[index].world).collect();
    let lower = lower_overlaps(&boxes);
    let overlapping: HashSet<usize> = lower.iter().enumerate().filter(|(_, below)| !below.is_empty()).flat_map(|(own, below)| below.iter().copied().chain([own])).collect();
    for (place, layer) in decal_layers(&lower, COMPOSE_LIMIT).into_iter().enumerate() {
        let projector = &mut projectors[drawn[place]];
        projector.assumptions.insert(OPACITY_ASSUMED);
        if overlapping.contains(&place) {
            projector.assumptions.insert(ORDER_ASSUMED);
        }
        projector.chain = layer.chain.iter().map(|&place| drawn[place]).collect();
        projector.depth = layer.depth;
        if layer.dropped > 0 {
            projector.notes.push(json!({"reason": "projector_overlap_compose_limit", "dropped": layer.dropped.to_string()}));
        }
    }
    let boxes = drawn.iter().zip(&boxes).map(|(&index, world)| (index, Reach::new(world))).collect();
    Ok((projectors, boxes))
}

/// The projectors in the order of the scene.
fn read_projectors(scene: &Scene, anchor: impl Fn(&str) -> Option<u64>) -> Result<Vec<Projector>, String> {
    let Some(interiors) = scene.package.scene.get("interiors") else { return Ok(Vec::new()) };
    let interiors = Vec::<Interior>::deserialize(interiors).map_err(|error| format!("the projectors of scene.json: {error}"))?;
    let (mut projectors, mut names) = (Vec::new(), HashSet::new());
    // Many projectors have the same material.
    let mut decals: HashMap<String, Result<Decal, Vec<String>>> = HashMap::new();
    for (index, interior) in interiors.iter().enumerate() {
        let records = interior.projectors.as_deref().unwrap_or_default();
        if records.is_empty() {
            continue;
        }
        let Some(anchor) = anchor(&interior_parent_empty_name(&interior.name, interior.parent_entity_name.as_deref(), Some(index))) else {
            log::warn!("[blend] interior {index} ({}) has no empty: its {} projectors are not drawn", interior.name, records.len());
            continue;
        };
        let world = scene.hosts.worlds.get(&anchor).ok_or("the empty of an interior is not in the scene")?;
        for record in records {
            let transform = record.source_to_container_transform.as_ref();
            let half_extent = record.projection_box.as_ref().filter(|_| transform.is_some()).map(|cube| cube.half_extent);
            let local = local_matrix(&container_frame(record.authored.position, record.authored.rotation_xyzw, half_extent, transform));
            let stem = Path::new(&record.source_soc).file_stem().map_or("".into(), |stem| stem.to_string_lossy());
            let name = format!("projector_{stem}_c{}_o{}", record.source_chunk_id, record.authored.record_offset);
            projectors.push(Projector {
                key: format!("{index}.{:08x}.{}.{}", crc32fast::hash(record.source_soc.as_bytes()), record.source_chunk_id, record.authored.record_offset),
                name: free_name(&mut names, &name),
                anchor,
                has_box: half_extent.is_some(),
                world: frame_of(&matrix_times(world, &local)),
                local,
                source: record.source(),
                source_refusals: record.refusals.clone(),
                decal: record.decal(|path| decals.entry(path.to_string()).or_insert_with(|| decal_material(scene.package, path)).clone()),
                assumptions: BTreeSet::new(),
                chain: Vec::new(),
                depth: 0,
                notes: Vec::new(),
                receivers: BTreeMap::new(),
            });
        }
    }
    Ok(projectors)
}

impl Record {
    fn source(&self) -> Value {
        json!({
            "source_soc": self.source_soc,
            "source_chunk_id": self.source_chunk_id,
            "record_offset": self.authored.record_offset,
            "material_path": self.authored.material_path,
            "material_sidecar": self.material_sidecar,
            "projection_box": self.projection_box.as_ref().map(|cube| json!({"half_extent": cube.half_extent, "evidence": cube.evidence})),
        })
    }

    /// The decal, or why it is not drawn. `read`: the decal of a sidecar.
    fn decal(&self, read: impl FnOnce(&str) -> Result<Decal, Vec<String>>) -> Result<Decal, Vec<String>> {
        let refused = |reason: &str| Err(vec![reason.to_string()]);
        let Some(sidecar) = &self.material_sidecar else { return refused("projector_material_sidecar_missing") };
        if self.projection_box.is_none() {
            return refused("projector_box_unproved");
        }
        if self.source_to_container_transform.is_none() {
            return refused("projector_transform_missing");
        }
        read(sidecar)
    }
}

/// The material of each slot of an object in the scene. `added`: those of the slots that the relief pass over other
/// objects added.
pub(super) fn slots_of(
    materials: &SceneMaterials, slots: &PaintedSlots, instance: &LinkedMeshInstance, index: usize, added: &[Option<String>],
) -> ShownSlots {
    let mut unfinished = Vec::new();
    let has_no_file = slots.looks.get(&index).is_some_and(|(sidecar, _)| sidecar.is_none());
    let own = instance.material_slots.iter().enumerate().map(|(slot, placeholder)| {
        let place = (index, slot);
        // The decal over another object has its host now.
        let is_unbound = slots.unbound.get(&place).is_some_and(|unbound| *unbound != Unbound::OtherObject);
        match slots.names.get(&place).filter(|name| materials.materials.contains_key(*name)) {
            Some(name) if !is_unbound => Some(name.clone()),
            None if has_no_file => None,
            _ => {
                unfinished.push(placeholder.name.clone());
                None
            }
        }
    });
    let names = own.chain(added.iter().cloned()).collect();
    ShownSlots { names, unfinished }
}

/// The decal offset of an object in the paint of the scene.
pub(super) fn displace(scene: &Scene, object: u64, stored: &StoredMesh) -> Option<Displace> {
    scene.blocks.lift(object, scene.paint, &stored.group_names).map(|(strength, group)| Displace { strength, group })
}

fn uses_of(materials: &SceneMaterials) -> Uses {
    let surfaces = SurfaceUses::new(&materials.library);
    let of = |(name, material): (&String, &SceneMaterial)| {
        let surface = surfaces.of(&material.tree);
        (name.clone(), SlotUse { is_solid: surface.is_solid, layers: Some(Arc::new(surface.layers)) })
    };
    materials.materials.iter().map(of).collect()
}

/// `boxes`: the projectors that draw.
fn on_object(
    (materials, uses): (&SceneMaterials, &Uses), projectors: &[Projector], boxes: &[(usize, Reach)], scene: &Scene, (object, instance): (u64, usize),
    (mesh, stored): (&Arc<Mesh>, &Arc<StoredMesh>), look: &Look,
) -> Result<OnObject, String> {
    let world = &scene.hosts.worlds[&object];
    let displace = look.displace;
    let is_near = |bounds: Option<_>| bounds.is_some_and(|bounds| boxes.iter().any(|(_, cube)| cube.touches(bounds)));
    // Most objects are in no box, and then their materials do not matter. Any slot can be a pane, and the room for
    // that is far more than what an armature at rest moves.
    let any_slot = Modifiers { removed: Vec::new(), panes: vec![0], armature: None, displace };
    if !is_near(safe_bounds(mesh, world, &any_slot)) {
        return Ok(OnObject::default());
    }
    let armature = scene.armature_of(object, stored).ok_or("a projected decal reaches it, and only Blender can apply its modifiers")?;
    let slots = &look.slots.names;
    let of_slots: Vec<_> = slots.iter().map(|name| Some(&materials.materials[name.as_ref()?])).collect();
    let receiver = Receiver::new(mesh.clone(), stored.face_names(), world, &modifiers(&of_slots, armature, displace))?;
    let Some(bounds) = receiver.bounds() else { return Ok(OnObject::default()) };
    let reaching: Vec<usize> = boxes.iter().filter(|(_, cube)| cube.touches(bounds)).map(|(index, _)| *index).collect();
    let mut made = OnObject { reaching, ..OnObject::default() };
    if made.reaching.is_empty() {
        return Ok(made);
    }
    made.lost.extend(look.slots.unfinished.iter().map(|slot| format!("none on slot {slot}, whose material is not finished")));
    let mut allowed = Vec::new();
    for (slot, name) in slots.iter().enumerate() {
        let Some(name) = name else { continue };
        let reason = match materials.library.takes_projectors(&materials.materials[name].tree) {
            TakesProjectors::Yes => {
                allowed.push(slot as u32);
                continue;
            }
            TakesProjectors::HandPort => "projector_receiver_hand_port",
            TakesProjectors::Forward => "projector_receiver_forward",
        };
        made.notes.push(json!({"reason": reason, "material": name}));
    }
    if allowed.is_empty() {
        return Ok(made);
    }
    let of_slots = slots.iter().map(|name| name.as_ref().map(|name| uses[name].clone()).unwrap_or_default()).collect();
    let receiver = receiver.with_uses(of_slots, stored.shown_layers(mesh).into_iter().flatten().collect());
    let boxes: Vec<_> = made.reaching.iter().map(|&projector| (&projectors[projector].world, projectors[projector].depth)).collect();
    for (&projector, cut) in made.reaching.iter().zip(receiver.cuts(&boxes, &allowed, LIFT)?) {
        let Some(cut) = cut else { continue };
        let materials = cut.slots.iter().map(|&slot| slots[slot as usize].clone().expect("a slot that takes a decal has a material")).collect();
        made.pieces.push(Arc::new(Piece { projector, instance, object, source: stored.clone(), cut, materials }));
    }
    Ok(made)
}
