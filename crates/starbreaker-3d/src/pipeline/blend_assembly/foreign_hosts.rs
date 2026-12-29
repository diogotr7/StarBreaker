//! The relief decals of a ship that lie over another object: [`SceneMaterials::find_foreign_hosts`]
//! makes the input of `starbreaker_blend::relief_hosts` from the scene and runs it.
//!
//! The port of the start of `bind_relief_pom_foreign_hosts` in the add-on's
//! `importer/relief_pom_host_foreign.py` at the tag `last-material-builder`. The objects come from
//! [`ObjectBlocks`], the object blocks of `scene.blend` before the file is complete, so the matrices
//! and the order are those that Blender gives. What a material is comes from its record
//! (`relief_facts.rs`), also for one that is not finished.
//!
//! A decal whose material, host or map is not finished keeps what it has, and all others get their hosts:
//! [`ForeignHosts::lost`] has the reason. An error is one for which the pass can give nothing at all. In both cases
//! the pass stays open.
//!
//! The pass starts from the linked mesh. In a paint that gives the object another decal host split it starts from the mesh
//! of that split (`paint_splits.rs`), whose added slots count as slots of the pass.

mod kept_paints;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use kept_paints::KeptPaints;
use rayon::prelude::*;
use starbreaker_blend::blender_matrix::Mat4;
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{i16_at, ptr_at, BlendFile};
use starbreaker_blend::relief_hosts::{self, AlphaMap, Answer, HostLayer, Material, Object, Slot, Variant};
use starbreaker_blend::scene_matrices::{rest_bones, world_matrices};

use super::decal_host::{HOST_COLOR_LAYER, HOST_UV2_LAYER, HOST_UV_LAYER};
use super::decal_rules::Role;
use super::package_files::{Package, PackageFiles};
use super::paint_splits::{Start, Starts};
use super::scene_materials::{PaintedSlots, SceneMaterials, Unbound};
use super::{paint_lifts, LinkedMeshInstance};

/// The layers that the graphs of a host read, and the ones beside them (`HOST_LAYER_NAMES`).
const LAYERS: [HostLayer<'static>; 3] = [
    HostLayer { graph: "UVMap", host: HOST_UV_LAYER, is_color: false },
    HostLayer { graph: "UVMap.001", host: HOST_UV2_LAYER, is_color: false },
    HostLayer { graph: "Color", host: HOST_COLOR_LAYER, is_color: true },
];
const OB_MESH: i16 = 1;
const OB_HIDE_RENDER: i16 = 4;

/// The objects of the scene.
pub(super) struct ObjectBlocks {
    /// A `.blend` with only the object blocks, in the order of the scene file, and what they stand on.
    pub(super) file: Vec<u8>,
    pub(super) package_root: u64,
    /// Object -> its instance, and the strength of its decal offset modifier when it has one.
    pub(super) meshes: HashMap<u64, (usize, Option<f32>)>,
    /// Instance -> the group of the decal offset in each paint, when a paint changes it (`paint_lifts.rs`).
    pub(super) lifts: HashMap<usize, Vec<i32>>,
    /// Anchor of an item -> the number of the item.
    pub(super) items: HashMap<u64, u32>,
    /// The objects with a modifier that only Blender can apply: each one but the decal offset.
    pub(super) evaluated: HashSet<u64>,
    /// Those of `evaluated` with only an armature that no clip moves -> its object.
    pub(super) at_rest: HashMap<u64, u64>,
}

impl ObjectBlocks {
    /// The decal offset of an object in a paint: how far, and the number of its group in the mesh (`groups`: their names).
    /// `None`: it has none, or that paint turns it off.
    pub(super) fn lift(&self, object: u64, paint: usize, groups: &[String]) -> Option<(f32, Option<u32>)> {
        let (instance, strength) = self.meshes[&object];
        let name = paint_lifts::group_name(self.lifts.get(&instance).map_or(0, |numbers| numbers[paint]))?;
        Some((strength?, groups.iter().position(|group| *group == name).map(|group| group as u32)))
    }
}

/// What the pass gives.
pub(super) struct ForeignHosts {
    /// The address and the instance of each object of the answers: the mesh objects that the render shows.
    pub(super) objects: Vec<u64>,
    pub(super) instances: Vec<usize>,
    /// The world matrix of each object of the scene, by its address.
    pub(super) worlds: HashMap<u64, Mat4>,
    /// The bones of each armature in [`ObjectBlocks::at_rest`].
    pub(super) rest_bones: HashMap<u64, HashMap<String, Mat4>>,
    /// The linked meshes by asset and name: the arrays, and the rest of the datablock.
    pub(super) meshes: HashMap<(String, String), (Arc<relief_hosts::Mesh>, Arc<StoredMesh>)>,
    /// For each paint. Only the one of the export when the pass cannot be done in another paint.
    pub(super) paints: Vec<PaintAnswer>,
    /// What the pass could not do for single decals, in any paint.
    pub(super) lost: BTreeSet<String>,
}

/// What the pass gives for one paint.
pub(super) struct PaintAnswer {
    /// The number of the material in the slots ([`PaintedSlots::keys`]) of each number in the answer.
    pub(super) keys: Vec<Option<usize>>,
    /// Paints with equal input share it.
    pub(super) answer: Arc<Answer>,
    /// The objects whose mesh before the pass is not the linked one (`paint_splits.rs`), with their slots then.
    pub(super) starts: Vec<(u32, Arc<Start>, Vec<Slot>)>,
}

/// An object of the pass in one paint.
struct Shown {
    instance: usize,
    /// The decal offset: how far, and the group.
    lift: Option<(f32, Option<u32>)>,
    /// `None`: the linked mesh.
    start: Option<Arc<Start>>,
}

/// All of the input that a paint can change.
#[derive(Clone, PartialEq)]
struct PaintInput {
    slots: Vec<Vec<Slot>>,
    /// The decal offset of each object: how far, and the group.
    lifts: Vec<Option<(f32, Option<u32>)>>,
    materials: Vec<Material>,
    refused: BTreeSet<(u32, u32)>,
    /// The address of the mesh of each object before the pass.
    meshes: Vec<usize>,
}

/// The runs of the pass so far.
#[derive(Default)]
struct Done {
    runs: Vec<(PaintInput, Arc<Answer>)>,
    /// What the next run can take from them.
    kept: KeptPaints,
    timing: relief_hosts::RunTiming,
}

impl Done {
    /// The answer for a paint, from an earlier run with the same input when there is one. `start`: when its work began, for the log.
    fn answer(&mut self, input: &PaintInput, objects: &mut [Object], maps: &AlphaMaps, start: Instant) -> Result<Arc<Answer>, String> {
        if let Some((_, answer)) = self.runs.iter().find(|(other, _)| other == input) {
            log_counts(answer, objects.len(), start, start.elapsed(), None, None);
            return Ok(answer.clone());
        }
        for (object, slots) in objects.iter_mut().zip(&input.slots) {
            object.slots.clone_from(slots);
        }
        for (object, lift) in objects.iter_mut().zip(&input.lifts) {
            (object.decal_lift, object.lift_group) = lift.unwrap_or((0.0, None));
        }
        let prepare = start.elapsed();
        let answer = self.kept.solve(&input.meshes, &relief_hosts::Scene {
            objects,
            materials: &input.materials,
            refused: &input.refused,
            alpha_map: &|number| maps.read(number),
            layers: &LAYERS,
        }, &mut self.timing)?;
        // Compare diagnostics with the last solver run, even after a whole-answer hit.
        let changes = self.runs.last().map(|(last, _)| relief_hosts::changed_objects(&last.meshes, &input.meshes));
        log_counts(&answer, objects.len(), start, prepare, Some(&self.timing), changes);
        Ok(self.add(input.clone(), answer))
    }

    fn add(&mut self, input: PaintInput, mut answer: Answer) -> Arc<Answer> {
        // Most objects have the same mesh in all paints. One copy is enough: on a big ship it is more than a GB.
        let meshes = |answer: &Answer| answer.objects.iter().filter_map(|object| Some((object.object, object.mesh.clone()?))).collect::<HashMap<_, _>>();
        let earlier: Vec<_> = self.runs.iter().map(|(_, answer)| meshes(answer)).collect();
        answer.objects.par_iter_mut().for_each(|object| {
            let same = |other: &HashMap<u32, Arc<relief_hosts::Mesh>>| other.get(&object.object).filter(|other| object.mesh.as_ref() == Some(*other)).cloned();
            if let Some(mesh) = earlier.iter().find_map(same) {
                object.mesh = Some(mesh);
            }
        });
        let answer = Arc::new(answer);
        self.runs.push((input, answer.clone()));
        answer
    }
}

/// The number of each material in the pass, in the order of its first slot. Two paints of the same
/// surfaces give the same numbers.
#[derive(Default)]
struct Numbers {
    /// [`PaintedSlots::keys`]; `None`: a slot with no record.
    keys: Vec<Option<usize>>,
    of_key: HashMap<Option<usize>, u32>,
}

impl Numbers {
    fn of(&mut self, key: Option<usize>) -> u32 {
        *self.of_key.entry(key).or_insert_with(|| {
            self.keys.push(key);
            self.keys.len() as u32 - 1
        })
    }
}

impl SceneMaterials {
    /// `paints`: the materials of each paint, first the one of the export. An error is for that one.
    /// `splits`: instance -> its mesh in each paint, where that is not the linked one (`paint_splits.rs`).
    pub(super) fn find_foreign_hosts(
        &self, package: &Package, instances: &[LinkedMeshInstance], paints: &[&PaintedSlots], blocks: &ObjectBlocks,
        splits: &HashMap<usize, Vec<Option<&StoredMesh>>>,
    ) -> Result<ForeignHosts, String> {
        let scene = BlendFile::parse(&blocks.file)?;
        let drawn = drawn_meshes(&scene, blocks.package_root);
        if self.has_card_cover && drawn.iter().any(|object| !blocks.meshes.contains_key(object)) {
            return Err("a hologram card can cover a relief".into());
        }
        let drawn: Vec<_> = drawn.into_iter().filter(|object| blocks.meshes.contains_key(object)).collect();
        let worlds = world_matrices(&scene)?;
        let armatures: HashSet<u64> = blocks.at_rest.values().copied().collect();
        let rest_bones = armatures.into_iter().map(|armature| Ok((armature, rest_bones(&scene, armature)?))).collect::<Result<_, String>>()?;
        let meshes = read_meshes(package.files, drawn.iter().map(|object| &instances[blocks.meshes[object].0]))?;

        let mut objects = Vec::new();
        for object in &drawn {
            let instance = &instances[blocks.meshes[object].0];
            let (mesh, _) = &meshes[&(&*instance.mesh_asset, &*instance.mesh_name)];
            objects.push(Object {
                mesh: mesh.clone(),
                matrix: worlds[object],
                is_drawn: true,
                takes_decals: true,
                decal_lift: 0.0,
                lift_group: None,
                items: items(&scene, *object, &blocks.items),
                slots: Vec::new(),
                added_slots: Vec::new(),
            });
        }

        let shown: Vec<usize> = drawn.iter().map(|object| blocks.meshes[object].0).collect();
        let mut maps = AlphaMaps { files: package.files, maps: Vec::new() };
        let mut done = Done::default();
        let mut answers = Vec::new();
        let mut starts = Starts::default();
        let mut lost = BTreeSet::new();
        for (paint, slots) in paints.iter().enumerate() {
            let paint_start = Instant::now();
            let in_paint = |(object, &index): (&u64, &usize)| {
                let instance = &instances[index];
                let linked = &meshes[&(&*instance.mesh_asset, &*instance.mesh_name)];
                let start = match splits.get(&index).and_then(|splits| splits[paint]) {
                    Some(split) => starts.of(split, linked)?,
                    None => None,
                };
                let (mesh, stored) = start.as_ref().map_or((&linked.0, &linked.1), |start| (&start.mesh, &start.stored));
                Ok((mesh.clone(), Shown { instance: index, lift: blocks.lift(*object, paint, &stored.group_names), start }))
            };
            let in_paint = drawn.iter().zip(&shown).map(in_paint).collect::<Result<Vec<_>, String>>();
            let found = in_paint.and_then(|in_paint| {
                let place = |(object, (mesh, shown)): (&mut Object, (_, Shown))| {
                    object.mesh = mesh;
                    object.added_slots = shown.start.as_ref().map(|start| start.added_slots.clone()).unwrap_or_default();
                    shown
                };
                let shown: Vec<_> = objects.iter_mut().zip(in_paint).map(place).collect();
                self.hosts_in_paint(instances, &shown, slots, &mut objects, &mut maps, &mut done, &mut lost, paint_start)
            });
            match found {
                Ok(answer) => answers.push(answer),
                Err(reason) if answers.is_empty() => return Err(reason),
                Err(reason) => {
                    log::warn!("[blend] the hosts of relief over other objects are not finished in every paint: {reason}");
                    answers.truncate(1);
                    break;
                }
            }
        }
        lost.extend(maps.errors());
        lost.iter().for_each(|reason| log::warn!("[blend] relief over other objects: {reason}"));
        log::info!("[blend] relief over other objects: {} paints have {} different inputs", answers.len(), done.runs.len());
        drop(done);
        Ok(ForeignHosts {
            objects: drawn,
            instances: shown,
            worlds,
            rest_bones,
            meshes: meshes.into_iter().map(|((asset, name), mesh)| ((asset.to_string(), name.to_string()), mesh)).collect(),
            paints: answers,
            lost,
        })
    }

    /// `shown`: each of the `objects` in the paint. They have their mesh, and get their slots here.
    #[allow(clippy::too_many_arguments)]
    fn hosts_in_paint(
        &self, instances: &[LinkedMeshInstance], shown: &[Shown], slots: &PaintedSlots, objects: &mut [Object], maps: &mut AlphaMaps, done: &mut Done,
        lost: &mut BTreeSet<String>, mut start: Instant,
    ) -> Result<PaintAnswer, String> {
        let mut numbers = Numbers::default();
        let slots_of = |Shown { instance: index, start, .. }: &Shown| {
            let instance = &instances[*index];
            // The pair of a split slot that the paint does not use can have no meaning in it.
            let is_unused = |slot: usize| instance.material_slots[slot].host_slot.is_some() && start.as_ref().is_some_and(|start| !start.uses(slot));
            let own = 0..instance.material_slots.len();
            let mut all = own.map(|slot| if is_unused(slot) { Ok(Slot::Empty) } else { self.slot(instance, slots, (*index, slot), &mut numbers, lost) }).collect::<Result<Vec<_>, _>>()?;
            for &(decal, host) in start.iter().flat_map(|start| &start.added) {
                all.push(self.added_slot(instance, slots, (*index, decal), (*index, host), &mut numbers, lost));
            }
            Ok(all)
        };
        let slots = shown.iter().map(slots_of).collect::<Result<Vec<Vec<Slot>>, String>>()?;
        let materials = self.materials_of(&numbers, maps, lost);
        let refused = self.refused(&numbers, &materials);
        let starts = (0..).zip(shown).zip(&slots).filter_map(|((object, shown), slots)| Some((object, shown.start.clone()?, slots.clone()))).collect();
        let meshes = objects.iter().map(|object| Arc::as_ptr(&object.mesh) as usize).collect();
        let mut input = PaintInput { slots, lifts: shown.iter().map(|shown| shown.lift).collect(), materials, refused, meshes };
        let answer = loop {
            let answer = done.answer(&input, objects, maps, start)?;
            let unfinished = self.unfinished_hosts(&numbers, &answer)?;
            if unfinished.is_empty() {
                break answer;
            }
            // Once more without these pairs: the decal over such a host then stays as it is.
            // Objects with the same materials have the same pair.
            let known = input.refused.len();
            for (object, pair, reason) in unfinished {
                lost.insert(format!("{}: {reason}", instances[shown[object as usize].instance].name));
                input.refused.insert(pair);
            }
            if input.refused.len() == known {
                return Err("a decal got a host that it cannot have".into());
            }
            start = Instant::now();
        };
        Ok(PaintAnswer { keys: numbers.keys, answer, starts })
    }

    /// `lost`: gets the reason when the decal of the slot stays a multiply.
    fn slot(
        &self, instance: &LinkedMeshInstance, slots: &PaintedSlots, place: (usize, usize), numbers: &mut Numbers, lost: &mut BTreeSet<String>,
    ) -> Result<Slot, String> {
        let key = slots.keys.get(&place).copied();
        let number = numbers.of(key);
        if slots.unbound.get(&place) == Some(&Unbound::HostNotWritten) {
            lost.insert(host_not_finished(instance, place.1, instance.material_slots[place.1].host_slot));
        }
        let own = key.and_then(|key| self.finished(key));
        if slots.names.get(&place).map(String::as_str) == own {
            return Ok(Slot::Material(number));
        }
        // Its name is that of a copy of its host (`relief_hosts.rs`).
        let host = instance.material_slots[place.1].host_slot.ok_or("a copy of a host with no host slot")?;
        let host = numbers.of(slots.keys.get(&(place.0, host)).copied());
        Ok(Slot::Variant { decal: number, variant: Variant::Host(host) })
    }

    /// A slot that the split of the paint adds, as `bind_relief_hosts` binds one of the mesh file.
    fn added_slot(
        &self, instance: &LinkedMeshInstance, slots: &PaintedSlots, decal: (usize, usize), host: (usize, usize), numbers: &mut Numbers, lost: &mut BTreeSet<String>,
    ) -> Slot {
        let number = numbers.of(slots.keys.get(&decal).copied());
        let Some(name) = slots.names.get(&decal).filter(|name| self.materials[*name].role == Role::Relief) else { return Slot::Material(number) };
        let Some(host_name) = slots.names.get(&host) else {
            lost.insert(host_not_finished(instance, decal.1, Some(host.1)));
            return Slot::Material(number);
        };
        if !self.can_host(host_name) || !self.library.has_relief(&self.materials[name].tree) {
            return Slot::Material(number);
        }
        Slot::Variant { decal: number, variant: Variant::Host(numbers.of(slots.keys.get(&host).copied())) }
    }

    fn materials_of(&self, numbers: &Numbers, maps: &mut AlphaMaps, lost: &mut BTreeSet<String>) -> Vec<Material> {
        let material = |key: &Option<usize>| {
            let Some(planned) = key.and_then(|key| self.planned(key)) else { return Material::default() };
            let mut material = planned.facts.material;
            // A decal whose graph the game does not have draws no relief.
            material.is_relief &= match &planned.made {
                Ok(name) => self.materials[name].role == Role::Relief,
                Err(reason) => {
                    if material.is_relief {
                        lost.insert(format!("the relief is not finished: {}): {reason}", planned.about));
                    }
                    false
                }
            };
            material.alpha_map = planned.facts.alpha_map.as_ref().map(|path| maps.number(path));
            material
        };
        numbers.keys.iter().map(material).collect()
    }

    /// The pairs of which no copy can be made: one of the two is not made from a graph that lights it.
    fn refused(&self, numbers: &Numbers, materials: &[Material]) -> BTreeSet<(u32, u32)> {
        let takes = |number: u32, is_taken: &dyn Fn(&str) -> bool| numbers.keys[number as usize].and_then(|key| self.finished(key)).is_none_or(is_taken);
        let all = |is: fn(&Material) -> bool| (0..).zip(materials).filter(move |(_, material)| is(material)).map(|(number, _)| number);
        let hosts: Vec<(u32, bool)> = all(|material| material.is_host).map(|host| (host, takes(host, &|name| self.can_host(name)))).collect();
        let mut refused = BTreeSet::new();
        for decal in all(|material| material.is_relief) {
            let shows = takes(decal, &|name| self.library.has_relief(&self.materials[name].tree));
            refused.extend(hosts.iter().filter(|(_, takes)| !(shows && *takes)).map(|(host, _)| (decal, *host)));
        }
        refused
    }

    /// The hosts that a decal got and that the exporter does not have: the object, the pair (decal, host) and the reason.
    fn unfinished_hosts(&self, numbers: &Numbers, answer: &Answer) -> Result<BTreeSet<(u32, (u32, u32), String)>, String> {
        let mut found = BTreeSet::new();
        for (object, slot) in answer.objects.iter().flat_map(|object| object.slots.iter().map(|slot| (object.object, slot))) {
            let Slot::Variant { decal, variant: Variant::Host(host) } = slot else { continue };
            let planned = numbers.keys[*host as usize].and_then(|key| self.planned(key)).ok_or("a decal lies over a material with no record")?;
            if let Err(reason) = &planned.made {
                found.insert((object, (*decal, *host), format!("the host of a decal is not finished: {}): {reason}", planned.about)));
            }
        }
        Ok(found)
    }
}

/// The reason for a decal that keeps its multiply. `host`: the slot of its host.
fn host_not_finished(instance: &LinkedMeshInstance, decal: usize, host: Option<usize>) -> String {
    let name = |slot: usize| instance.material_slots.get(slot).map_or("no slot", |slot| &slot.name);
    format!("{}: the decal {} has no copy of its host {}, which is not finished", instance.name, name(decal), host.map_or("no slot", name))
}

fn log_counts(
    answer: &Answer, objects: usize, start: Instant, prepare: std::time::Duration,
    timing: Option<&relief_hosts::RunTiming>, mesh_changes: Option<usize>,
) {
    if !log::log_enabled!(log::Level::Info) {
        return;
    }
    let whole_reused = timing.is_none();
    let unused = relief_hosts::RunTiming::default();
    let timing = timing.unwrap_or(&unused);
    let cut_reused = if whole_reused { "skipped" } else if timing.cut_reused { "yes" } else { "no" };
    let changes = match (mesh_changes, &timing.changes) {
        (Some(meshes), Some(changes)) => format!(
            "meshes={meshes} hosts={} lights={} relief={} lift={}",
            changes.hosts, changes.lights, changes.relief, changes.lifts,
        ),
        _ if whole_reused || timing.cut_reused => "skipped".to_string(),
        _ => "first_solver_run".to_string(),
    };
    let sum = |count: fn(&relief_hosts::ObjectAnswer) -> usize| answer.objects.iter().map(count).sum::<usize>();
    log::info!(
        "[blend] relief over other objects: {} cuts, {} faces over others, {} hidden, {} clear, {} bound; {objects} objects, {:.1} s; \
         prepare={:.3}s trees={:.3}s first_border_query_worker_sum={:.3}s cut_worker_sum={:.3}s \
         cut_parallel_wall={:.3}s cut_reconcile_wall={:.3}s cut_objects={} cut_objects_reused={} \
         post_cut_rays={:.3}s bind={:.3}s whole_reused={whole_reused} cut_reused={cut_reused} changed_objects={changes}",
        answer.rounds.iter().map(|round| round.cuts).sum::<usize>(),
        sum(|object| object.over.len()), sum(|object| object.hidden.len()), sum(|object| object.clear.len()), sum(|object| object.bound),
        start.elapsed().as_secs_f64(),
        (prepare + timing.prepare).as_secs_f64(), timing.trees.as_secs_f64(),
        timing.cut.first_query.as_secs_f64(), timing.cut.worker_cut.as_secs_f64(),
        timing.cut.parallel.as_secs_f64(), timing.cut.reconcile.as_secs_f64(), timing.cut.objects, timing.cut.reused,
        timing.rays.as_secs_f64(), timing.bind.as_secs_f64(),
    );
}

/// The mesh objects below `root` that the render shows, in the order of `Object.children_recursive`.
fn drawn_meshes(scene: &BlendFile, root: u64) -> Vec<u64> {
    let [kind, parent, visibility] = ["type", "parent", "restrictflag"].map(|field| layout("Object").offset(field));
    let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut is_drawn = BTreeSet::new();
    for object in scene.ids(b"OB") {
        children.entry(ptr_at(object.data, parent)).or_default().push(object.old_ptr);
        if i16_at(object.data, kind) == OB_MESH && i16_at(object.data, visibility) & OB_HIDE_RENDER == 0 {
            is_drawn.insert(object.old_ptr);
        }
    }
    let (mut out, mut open) = (Vec::new(), vec![root]);
    while let Some(object) = open.pop() {
        if is_drawn.contains(&object) {
            out.push(object);
        }
        open.extend(children.remove(&object).into_iter().flatten().rev());
    }
    out
}

/// The item that the object belongs to, then the item that one is mounted on, and so on.
fn items(scene: &BlendFile, object: u64, items: &HashMap<u64, u32>) -> Vec<u32> {
    let parent = layout("Object").offset("parent");
    let mut out = Vec::new();
    let mut next = scene.block(object);
    while let Some(object) = next {
        out.extend(items.get(&object.old_ptr).copied().filter(|item| !out.contains(item)));
        next = scene.block(ptr_at(object.data, parent));
    }
    out
}

pub(super) type Meshes<'a> = HashMap<(&'a str, &'a str), (Arc<relief_hosts::Mesh>, Arc<StoredMesh>)>;

/// The arrays of the mesh of each instance and the rest of its datablock, by asset and name.
pub(super) fn read_meshes<'a>(files: &PackageFiles, instances: impl Iterator<Item = &'a LinkedMeshInstance>) -> Result<Meshes<'a>, String> {
    let mut wanted: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for instance in instances {
        wanted.entry(&instance.mesh_asset).or_default().insert(&instance.mesh_name);
    }
    let wanted: Vec<_> = wanted.into_iter().collect();
    let read = wanted.par_iter().map(|(path, names)| {
        let bytes = files.bytes(path).ok_or_else(|| format!("{path} is not in the export"))?;
        let blend = BlendFile::parse(&bytes).map_err(|error| format!("{path}: {error}"))?;
        let mesh = |name: &&'a str| {
            let mut stored = StoredMesh::read(&blend, name).map_err(|error| format!("{path}: {error}"))?;
            let arrays = std::mem::take(&mut stored.mesh);
            Ok(((*path, *name), (Arc::new(arrays), Arc::new(stored))))
        };
        names.iter().map(mesh).collect::<Result<Vec<_>, String>>()
    });
    Ok(read.collect::<Result<Vec<_>, String>>()?.into_iter().flatten().collect())
}

type ReadMap = Result<Option<Arc<AlphaMap>>, String>;

/// The alpha maps by number. Each is read once, when the pass asks for it.
struct AlphaMaps<'a> {
    files: &'a PackageFiles<'a>,
    maps: Vec<(String, OnceLock<ReadMap>)>,
}

impl AlphaMaps<'_> {
    fn number(&mut self, path: &str) -> u32 {
        let number = self.maps.iter().position(|(own, _)| own == path).unwrap_or_else(|| {
            self.maps.push((path.to_string(), OnceLock::new()));
            self.maps.len() - 1
        });
        number as u32
    }

    fn read(&self, number: u32) -> Option<Arc<AlphaMap>> {
        let (path, map) = &self.maps[number as usize];
        map.get_or_init(|| alpha_map(self.files, path)).as_ref().ok()?.clone()
    }

    /// The maps that cannot be read. The pass then has no map for that decal, as when the file is missing.
    fn errors(&self) -> impl Iterator<Item = String> + '_ {
        self.maps.iter().filter_map(|(_, map)| map.get()?.as_ref().err().cloned())
    }
}

/// `_read_map`. `None`: the file is not in the export, or it is empty.
fn alpha_map(files: &PackageFiles, path: &str) -> ReadMap {
    let Some(png) = files.bytes(path) else { return Ok(None) };
    let picture = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|error| format!("the decal map {path}: {error}"))?;
    let colour = picture.color();
    if colour.bytes_per_pixel() != colour.channel_count() {
        return Err(format!("the decal map {path} has not 8 bits per channel"));
    }
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let alpha = colour.has_alpha().then(|| {
        let pixels = picture.into_rgba8();
        // Blender has the bottom row first.
        let rows = pixels.rows().rev().flat_map(|row| row.map(|pixel| f32::from(pixel.0[3]) * (1.0 / 255.0)));
        rows.collect()
    });
    Ok(AlphaMap::new(width, height, alpha).map(Arc::new))
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::{build_empty_object, build_object, write_block, write_i16, write_ptr, BLEND_MAGIC, SDNA_IDX_OBJECT};

    use super::super::package_files::PackageFiles;
    use super::super::tests_scene_materials::file;
    use super::*;

    const ROOT: u64 = 0x10;

    /// (address, parent, is a mesh, is hidden), in the order of the file.
    fn scene(objects: &[(u64, u64, bool, bool)]) -> BlendFile {
        let mut bytes = BLEND_MAGIC.to_vec();
        for &(ptr, parent, is_mesh, is_hidden) in objects {
            let name = format!("object {ptr:x}");
            let mut data = if is_mesh { build_object(&name, 0, 0, 0, 0, 0) } else { build_empty_object(&name, [0.0; 3], [1.0, 0.0, 0.0, 0.0], [1.0; 3], parent) };
            write_ptr(&mut data, layout("Object").offset("parent"), parent);
            write_i16(&mut data, layout("Object").offset("restrictflag"), if is_hidden { 5 } else { 0 });
            write_block(&mut bytes, b"OB\0\0", SDNA_IDX_OBJECT, ptr, 1, &data);
        }
        BlendFile::parse(&bytes).unwrap()
    }

    /// `Object.children_recursive`: each child, then all below it, in the order of the file.
    #[test]
    fn the_drawn_meshes_come_depth_first() {
        let scene = scene(&[
            (ROOT, 0, false, false),
            (0x20, ROOT, false, false),
            (0x30, ROOT, true, false),
            (0x40, 0x20, true, false),
            (0x50, 0x20, true, true),
            (0x60, 0x50, true, false), // below a hidden object, and drawn itself
            (0x70, 0, true, false),    // not below the root
            (0x80, 0x40, true, false),
        ]);
        assert_eq!(drawn_meshes(&scene, ROOT), [0x40, 0x80, 0x60, 0x30]);
    }

    #[test]
    fn an_object_belongs_to_its_item_and_to_what_that_one_is_mounted_on() {
        let scene = scene(&[(ROOT, 0, false, false), (0x20, ROOT, false, false), (0x30, 0x20, false, false), (0x40, 0x30, false, false), (0x50, 0x40, true, false)]);
        // One item can have more than one anchor in the chain.
        let anchors = HashMap::from([(0x20, 7), (0x30, 9), (0x40, 9)]);
        assert_eq!(items(&scene, 0x50, &anchors), [9, 7]);
        assert_eq!(items(&scene, ROOT, &anchors), [0u32; 0]);
    }

    fn png(picture: image::DynamicImage) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_map_is_read_as_blender_reads_it() {
        let rows = image::RgbaImage::from_fn(1, 2, |_, y| image::Rgba([0, 0, 0, if y == 0 { 255 } else { 51 }]));
        let files = [
            file("alpha.png", png(rows.into())),
            file("opaque.png", png(image::RgbImage::new(1, 1).into())),
            file("deep.png", png(image::DynamicImage::new_rgba16(1, 1))),
        ];
        let files = PackageFiles::new(&files, None, None, None);
        let same = |path: &str, wanted: Option<AlphaMap>| assert_eq!(format!("{:?}", alpha_map(&files, path).unwrap()), format!("{:?}", wanted.map(Arc::new)), "{path}");
        same("alpha.png", AlphaMap::new(1, 2, Some(vec![51.0 * (1.0 / 255.0), 255.0 * (1.0 / 255.0)])));
        same("opaque.png", AlphaMap::new(1, 1, None));
        same("missing.png", None);
        assert!(alpha_map(&files, "deep.png").unwrap_err().contains("8 bits"));
    }
}
