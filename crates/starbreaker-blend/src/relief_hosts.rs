//! The hosts of the relief decals that lie over another object, bit for bit as the add-on's pass
//! finds them (`relief_pom_host_foreign.py`, WOR-2524 and later; the rules and their reasons are
//! in its files, this is a port of them).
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
//! - `cut_path`, `cut`: the cuts at host borders.
//! - `alpha_map`, `cover`, `hole`: the faces that must take no clone.
//! - `bind`: the slots and the host values of the corners, and the faces over a light; `srgb`: byte
//!   colours.

mod alpha_map;
pub(crate) mod arithmetic;
mod bind;
mod cover;
mod cut;
mod cut_path;
mod hole;
pub(crate) mod part;
mod rays;
mod scene;
pub(crate) mod srgb;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;

pub use alpha_map::AlphaMap;
pub use scene::{Cover, HostLayer, LightKind, Material, Mesh, Object, Scene, Slot, Variant};

use cover::Covers;
use part::Part;
use rays::HostTree;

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

/// Cut the decal faces at the borders of the hosts in other objects.
fn cut_all(
    parts: &mut [Part],
    relief: &[(u32, BTreeMap<u32, u32>)],
    hosts: &HostTree,
    lights: Option<&HostTree>,
    host_slots: &[Vec<bool>],
) -> Result<Vec<CutRound>, String> {
    // The rays of the first round see only uncut meshes, so all objects can go at once.
    let first: Vec<BTreeMap<u32, Across>> = relief
        .par_iter()
        .map(|(number, decals)| hosts.faces_across_others(&parts[*number as usize], *number, decals.keys().copied(), lights))
        .collect();
    let (mut rounds, mut borders) = (Vec::new(), BTreeMap::new());
    for ((number, decals), mut across) in relief.iter().zip(first) {
        let own = *number as usize;
        let mut faces: Vec<u32> = decals.keys().copied().collect();
        while !across.is_empty() {
            let corners = |part: &Part, face: u32| part.face_corners(face).len();
            let before: Vec<usize> = faces.iter().map(|&face| corners(&parts[own], face)).collect();
            let cuts = cut::cut_at_foreign_borders(parts, own, &across, host_slots, &mut borders)?;
            // A cut that ends on a shared edge gives the face beyond it a corner there, on the
            // border: that face can now show a host that no sample point met before (WOR-3760).
            let part = &parts[own];
            faces = faces
                .into_iter()
                .zip(before)
                .filter(|&(face, before)| cuts > 0 && !across.contains_key(&face) && corners(part, face) != before)
                .map(|(face, _)| face)
                .collect();
            rounds.push(CutRound { object: *number, across, cuts });
            across = hosts.faces_across_others(part, *number, faces.iter().copied(), lights);
        }
    }
    Ok(rounds)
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

/// Find the hosts of the relief decals of `scene` that lie on another object (see the module
/// text). Errors on a mesh that does not fit together.
pub fn find_foreign_hosts(scene: &Scene) -> Result<Answer, String> {
    let mut parts = Part::all(scene)?;
    let host_slots = slots_with(scene, &parts, |object, material| object.takes_decals && material.is_host);
    let mut relief = relief_faces(scene, &parts);
    if relief.is_empty() {
        return Ok(Answer::default());
    }
    let Some(mut hosts) = HostTree::new(&parts, &host_slots, false)? else { return Ok(Answer::default()) };
    let light_hosts = slots_with(scene, &parts, |object, m| object.takes_decals && m.is_host && m.light.is_some());
    let blended_slots = slots_with(scene, &parts, |_, material| material.light == Some(LightKind::Blended));
    let either: Vec<Vec<bool>> = light_hosts
        .iter()
        .zip(&blended_slots)
        .map(|(a, b)| a.iter().zip(b).map(|(a, b)| *a || *b).collect())
        .collect();
    let lights = HostTree::new(&parts, &either, false)?;

    let rounds = cut_all(&mut parts, &relief, &hosts, lights.as_ref(), &host_slots)?;
    if rounds.iter().any(|round| round.cuts > 0) {
        // The triangle numbers of a cut mesh are stale.
        relief = relief_faces(scene, &parts);
        hosts = HostTree::new(&parts, &host_slots, false)?.ok_or("relief hosts: no host after the cuts")?;
    }
    let blended = HostTree::new(&parts, &blended_slots, true)?;
    // From here on, an object changes only its own slots and host values, which no other object reads.
    let over: Vec<BTreeMap<u32, (u32, u32)>> = relief
        .par_iter()
        .map(|(number, decals)| hosts.faces_over_others(&parts, *number, decals.keys().copied()))
        .collect();
    let covers = if over.iter().all(BTreeMap::is_empty) { None } else { Some(Covers::new(scene, &parts)?) };
    let objects: Vec<ObjectAnswer> = relief
        .par_iter()
        .zip(over)
        .map(|((number, decals), over)| {
            let mut part = parts[*number as usize].clone();
            let mut hidden = BTreeSet::new();
            let mut bound = 0;
            if let Some(covers) = covers.as_ref().filter(|_| !over.is_empty()) {
                hidden = covers.hidden_faces(*number, decals, &over, &hosts);
                part.unbind(hidden.iter().copied(), decals);
                bound = part.bind(scene, &parts, over.iter().filter(|(face, _)| !hidden.contains(face)), decals)?;
            }
            let clear = part.clear_over_lights(decals, &hosts, &light_hosts, blended.as_ref());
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
    let is_plain = |o: &ObjectAnswer| o.mesh.is_none() && o.over.is_empty() && o.clear.is_empty();
    Ok(Answer { rounds, objects: objects.into_iter().filter(|o| !is_plain(o)).collect() })
}
