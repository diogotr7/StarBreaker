//! The hosts of the relief decals that lie over another object, bit for bit as the pass of the old
//! add-on found them (`relief_pom_host_foreign.py` at the tag `last-material-builder`, WOR-2524 and
//! later; the rules and their reasons are in its files, this is a port of them).
//!
//! The game blends a relief decal over the surface under it, whatever object that surface
//! belongs to. A face of such a decal draws a clone of the material of its host, and its corners
//! hold the values of the host. [`find_foreign_hosts`] cuts the decal faces at the borders of the
//! hosts in other objects, finds the host of each face, and leaves out the clones that would
//! hide a light or a marking, or close a hole. Last, a relief face without a clone that lies over
//! a light goes to a slot that draws nothing.
//!
//! The input ([`Scene`]) is plain data of one paint, with numbers in place of materials. Nothing
//! else is read, so two paints with an equal input have the same answer. The caller numbers the
//! materials in the order in which they first appear in the slots; then two paints that differ
//! only in their colours have the same numbers. Materials with other numbers are other materials.
//!
//! Ships only: the rules for the covered zones of a character are not here.
//!
//! - `arithmetic`: the rounding of `mathutils`, `numpy` and Python.
//! - `scene`: the input types; `part`: an object at work, its triangles and its slots.
//! - `rays`: the ray trees and the hosts under a face.
//! - `cut_path`, `cut`, `cut_all`: the cuts at host borders, of a face, an object and all objects;
//!   `object_cuts`: those that the next run can take.
//! - `alpha_map`, `cover`, `hole`: the faces that must take no clone.
//! - `bind`: the slots and the host values of the corners, and the faces over a light; `srgb`: byte
//!   colours.

mod alpha_map;
pub(crate) mod arithmetic;
mod bind;
mod cover;
mod cut;
mod cut_all;
mod cut_path;
mod hole;
mod object_cuts;
pub(crate) mod part;
mod rays;
mod scene;
pub(crate) mod srgb;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Instant;

mod timing;
pub use timing::{changed_objects, CutChanges, CutTiming, RunTiming};

use rayon::prelude::*;

pub use alpha_map::AlphaMap;
pub use scene::{Cover, HostLayer, LightKind, Material, Mesh, Object, Scene, Slot, Variant};

use cover::Covers;
use cut_all::cut_all;
use object_cuts::ObjectCuts;
use part::{Part, Shape};
use rays::HostTree;

/// The corner layer (`FLOAT`) with the size of the face that a relief face was cut from by the
/// exporter's own cut; 0 for a face that was not cut, or that has a host in its own mesh. How far a
/// host can be depends on the size of the face, and a cut must not take a host away: the small parts
/// beside a lamp lie over the same hull as the face did (WOR-4195).
pub const SOURCE_SIZE_LAYER: &str = "starbreaker_decal_source_size";

/// A decal face that lies over more than one host.
#[derive(Debug, Clone, PartialEq)]
pub struct Across {
    /// The other objects with a host under it.
    pub others: BTreeSet<u32>,
    /// How far its hosts are from it, in the space of its object.
    pub band: f64,
}

/// One call of the cut: the faces of one object that lie over more than one host.
#[derive(Debug, Clone, PartialEq)]
pub struct CutRound {
    pub object: u32,
    pub across: BTreeMap<u32, Across>,
    pub cuts: usize,
}

/// What the pass did to one object. Face numbers are those of the mesh after the cuts.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectAnswer {
    pub object: u32,
    /// The mesh, with its new faces, host values and slot numbers; `None` when nothing changed.
    pub mesh: Option<Arc<Mesh>>,
    /// The slots, with the added ones at the end.
    pub slots: Vec<Slot>,
    /// The slots that this pass added, here or in an earlier run.
    pub added_slots: Vec<u32>,
    /// Decal face -> (object, loop triangle) of its host, where that is another object.
    pub over: BTreeMap<u32, (u32, u32)>,
    /// The faces of `over`, and other faces of their stamps, that must take no clone.
    pub hidden: BTreeSet<u32>,
    /// Face -> slot, of the faces that moved to a slot that draws nothing, or back.
    pub clear: BTreeMap<u32, u32>,
    /// The number of faces that draw a clone of another object's host.
    pub bound: usize,
}

/// See [`find_foreign_hosts`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub rounds: Vec<CutRound>,
    /// The objects that the pass changed or looked at in detail, in order.
    pub objects: Vec<ObjectAnswer>,
}

/// Decal face -> number of its decal material, for each object with a relief face.
fn relief_faces(scene: &Scene, parts: &[Part]) -> Vec<(u32, BTreeMap<u32, u32>)> {
    (0..)
        .zip(parts)
        .filter_map(|(number, part)| {
            let decals: Vec<Option<u32>> = part.slots.iter().map(|slot| scene.relief_decal(slot)).collect();
            if decals.iter().all(Option::is_none) {
                return None;
            }
            let faces: BTreeMap<u32, u32> = (0..part.face_count())
                .filter_map(|face| Some((face, decals.get(part.slot_of(face) as usize).copied().flatten()?)))
                .collect();
            (!faces.is_empty()).then_some((number, faces))
        })
        .collect()
}

/// The slots of each object that `is_wanted` for its material; generated variants never are.
fn slots_with(scene: &Scene, parts: &[Part], is_wanted: impl Fn(&Object, &Material) -> bool) -> Vec<Vec<bool>> {
    parts
        .iter()
        .map(|part| {
            let of_slot = |slot: &Slot| match slot {
                Slot::Material(number) => is_wanted(part.object, &scene.materials[*number as usize]),
                Slot::Empty | Slot::Variant { .. } => false,
            };
            part.slots.iter().map(of_slot).collect()
        })
        .collect()
}

/// Cut the relief decals of `parts`. `None` without a decal or without a host. `old`: the cuts of each
/// object in the run before; the second result is for the next run.
fn cut_objects(
    scene: &Scene,
    parts: &mut [Part],
    input: &CutInput,
    old: &ObjectCuts,
    timing: &mut RunTiming,
) -> Result<Option<(CutObjects, ObjectCuts)>, String> {
    let start = Instant::now();
    let relief = relief_faces(scene, parts);
    timing.prepare += start.elapsed();
    if relief.is_empty() {
        return Ok(None);
    }
    let start = Instant::now();
    let hosts = HostTree::new(parts, &input.hosts, false)?;
    timing.trees += start.elapsed();
    let Some(mut hosts) = hosts else { return Ok(None) };
    let start = Instant::now();
    let lights = HostTree::new(parts, &input.lights, false)?;
    timing.trees += start.elapsed();
    let (rounds, object_cuts, cut_timing) = cut_all(parts, &relief, &hosts, lights.as_ref(), &input.hosts, old)?;
    timing.cut = cut_timing;
    if rounds.iter().any(|round| round.cuts > 0) {
        // The triangle numbers of a cut mesh are stale.
        let start = Instant::now();
        hosts = HostTree::new(parts, &input.hosts, false)?.ok_or("relief hosts: no host after the cuts")?;
        timing.trees += start.elapsed();
    }
    let shapes = parts.iter().map(|part| part.shape.clone()).collect();
    Ok(Some((CutObjects { rounds, shapes, hosts }, object_cuts)))
}

/// All that the cuts depend on: for each slot of each object, and how far each object lifts its decals.
#[derive(PartialEq)]
struct CutInput {
    hosts: Vec<Vec<bool>>,
    /// The lights near which a face is looked at more closely.
    lights: Vec<Vec<bool>>,
    relief: Vec<Vec<bool>>,
    /// `Object::decal_lift`. The cuts do not read the group: only the trees of the later steps have lifted lights.
    lifts: Vec<f32>,
}

/// The objects after the cuts.
struct CutObjects {
    rounds: Vec<CutRound>,
    shapes: Vec<Shape>,
    hosts: HostTree,
}

/// What a run of the pass leaves for the next paint of the same objects: the cuts, which are most of
/// the work, are the same in all paints with the same hosts, lights, relief decals and decal offsets.
/// In other paints an object can still take its own cut again.
#[derive(Default)]
pub struct Kept {
    /// The objects before the cuts.
    shapes: Vec<Shape>,
    cut: Option<(Arc<CutInput>, CutObjects)>,
    /// From the last run that cut.
    object_cuts: ObjectCuts,
}

impl Kept {
    /// For the same objects with other meshes for some of them: an object that has its mesh still can
    /// take its cut from here.
    pub fn for_other_meshes(&self) -> Self {
        Self { object_cuts: self.object_cuts.clone(), ..Self::default() }
    }

    /// Bytes in the retained shape vectors and their distinct triangulations, before and after cuts.
    /// Mesh payloads are shared through Arcs. This count also excludes the host tree, the cut
    /// records, and what the cuts of single objects keep beside these shapes (borders, a replaced cut).
    pub fn shape_bytes(&self) -> usize {
        let mut seen = HashSet::new();
        let shape_bytes = |shapes: &Vec<Shape>| {
            shapes.capacity() * size_of::<Shape>()
                + shapes
                    .iter()
                    .filter(|shape| seen.insert(Arc::as_ptr(&shape.triangles)))
                    .map(|shape| {
                        size_of_val(&*shape.triangles)
                            + shape.triangles.corners.capacity() * size_of::<[u32; 3]>()
                            + shape.triangles.face.capacity() * size_of::<u32>()
                    })
                    .sum::<usize>()
        };
        std::iter::once(&self.shapes)
            .chain(self.cut.iter().map(|(_, cut)| &cut.shapes))
            .map(shape_bytes)
            .sum()
    }
}

/// [`find_foreign_hosts_in_paint`] for one paint alone.
pub fn find_foreign_hosts(scene: &Scene) -> Result<Answer, String> {
    find_foreign_hosts_in_paint(scene, &mut Kept::default())
}

/// Find the hosts of the relief decals of `scene` that lie on another object (see the module
/// text). Errors on a mesh that does not fit together. `kept`: from the paints before this one, whose
/// objects differ from these in their slots and their decal offset only.
pub fn find_foreign_hosts_in_paint(scene: &Scene, kept: &mut Kept) -> Result<Answer, String> {
    find_foreign_hosts_timed(scene, kept, &mut RunTiming::default())
}

/// Run the same pass with diagnostics. Reuse `timing` across calls to compare their inputs,
/// including runs with no cut and runs for which the caller replaces `kept`.
pub fn find_foreign_hosts_timed(scene: &Scene, kept: &mut Kept, timing: &mut RunTiming) -> Result<Answer, String> {
    let previous = timing.previous.take();
    *timing = RunTiming::default();
    let start = Instant::now();
    if kept.shapes.is_empty() {
        kept.shapes = Shape::all(scene.objects)?;
    }
    let mut parts = Part::of(scene.objects, &kept.shapes);
    let is_relief = |slot: &Slot| scene.relief_decal(slot).is_some();
    let light_hosts = slots_with(scene, &parts, |object, m| object.takes_decals && m.is_host && m.light.is_some());
    let blended_slots = slots_with(scene, &parts, |_, material| material.light == Some(LightKind::Blended));
    let either = |(a, b): (&Vec<bool>, &Vec<bool>)| a.iter().zip(b).map(|(a, b)| *a || *b).collect();
    let input = Arc::new(CutInput {
        hosts: slots_with(scene, &parts, |object, material| object.takes_decals && material.is_host),
        lights: light_hosts.iter().zip(&blended_slots).map(either).collect(),
        relief: parts.iter().map(|part| part.slots.iter().map(is_relief).collect()).collect(),
        lifts: scene.objects.iter().map(|object| object.decal_lift).collect(),
    });
    timing.prepare = start.elapsed();
    timing.cut_reused = kept.cut.as_ref().is_some_and(|(other, _)| other == &input);
    if !timing.cut_reused {
        timing.changes = previous.as_deref().map(|other| CutChanges::between(other, &input));
    }
    timing.previous = Some(input.clone());
    if !timing.cut_reused {
        kept.cut = None; // of the old one, only the cuts of single objects are of use
        let Some((cut, object_cuts)) = cut_objects(scene, &mut parts, &input, &kept.object_cuts, timing)? else {
            return Ok(Answer::default());
        };
        kept.object_cuts = object_cuts;
        kept.cut = Some((input, cut));
    }
    let CutObjects { rounds, shapes, hosts } = &kept.cut.as_ref().expect("made above").1;
    let start = Instant::now();
    let parts = Part::of(scene.objects, shapes);
    let relief = relief_faces(scene, &parts);
    timing.prepare += start.elapsed();
    let start = Instant::now();
    let blended = HostTree::new(&parts, &blended_slots, true)?;
    timing.trees += start.elapsed();
    let start = Instant::now();
    // From here on, an object changes only its own slots and host values, which no other object reads.
    let over: Vec<BTreeMap<u32, (u32, u32)>> = relief
        .par_iter()
        .map(|(number, decals)| hosts.faces_over_others(&parts, *number, decals.keys().copied()))
        .collect();
    timing.rays = start.elapsed();
    let start = Instant::now();
    let covers = if over.iter().all(BTreeMap::is_empty) { None } else { Some(Covers::new(scene, &parts)?) };
    let objects: Vec<ObjectAnswer> = relief
        .par_iter()
        .zip(over)
        .map(|((number, decals), over)| {
            let mut part = parts[*number as usize].clone();
            let mut hidden = BTreeSet::new();
            let mut bound = 0;
            if let Some(covers) = covers.as_ref().filter(|_| !over.is_empty()) {
                hidden = covers.hidden_faces(*number, decals, &over, hosts);
                part.unbind(hidden.iter().copied(), decals);
                bound = part.bind(scene, &parts, over.iter().filter(|(face, _)| !hidden.contains(face)), decals)?;
            }
            let clear = part.clear_over_lights(decals, hosts, &light_hosts, blended.as_ref());
            let changed = !Arc::ptr_eq(&part.shape.mesh, &part.object.mesh);
            Ok(ObjectAnswer {
                object: *number,
                mesh: changed.then(|| part.shape.mesh.clone()),
                slots: part.slots,
                added_slots: part.added_slots,
                over,
                hidden,
                clear,
                bound,
            })
        })
        .collect::<Result<_, String>>()?;
    timing.bind = start.elapsed();
    let is_plain = |o: &ObjectAnswer| o.mesh.is_none() && o.over.is_empty() && o.clear.is_empty();
    Ok(Answer { rounds: rounds.clone(), objects: objects.into_iter().filter(|o| !is_plain(o)).collect() })
}
