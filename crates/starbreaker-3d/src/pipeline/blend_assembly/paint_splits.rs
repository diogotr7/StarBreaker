//! The decal host split of a ship in the paints that it does not wear in the export: [`PaintSplits`] (WOR-4081).
//!
//! A paint binds its own `.mtl`, so a surface under a relief decal can be a host in one paint and glass or a painted
//! marking in another. The mesh files have the cuts and the hosts of the export's own paint (`decal_host_split.rs`,
//! `decal_host.rs`). A paint whose materials are something else to the split gets the mesh cut and bound again, from the
//! mesh before the cuts. `scene.blend` has the result as one more mesh of the object (`foreign_meshes.rs`).
//!
//! - [`repainted`]: the objects of `scene.json` that a paint gives other materials. Their mesh is kept from before the cuts.
//! - [`PaintSplits::find`]: the splits. A paint that is the same for the split as the own one has none.
//! - [`PaintSplits::make_meshes`]: their meshes, as the mesh files have them.
//! - [`PaintSplits::of_object`]: the mesh of an object in each paint.
//! - [`log_paint`]: the log line of a paint that has a split of its own.
//! - [`Start`]: such a mesh with the slots of the object: the relief pass over other objects starts from it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::BlendFile;
use starbreaker_blend::relief_hosts;
use starbreaker_blend::IdPropValue;

use super::decal_host::{submaterial_role, SlotRole, HOST_SLOTS_PROPERTY};
use super::decal_paint::{is_cover, is_light};
use super::lamp_lift::{layer, Layer};
use super::mesh_cuts::{cut_batch, CutJob, MeshToCut, CUT_BATCH_SIZE};
use super::paint_lifts::{in_paint, PaintLifts, Worn};
use super::paint_table::HULL;
use super::{mesh_asset_blend, BlendAssetJob, LinkedMeshInstance, MeshDataEntry, VertexGroup, DECAL_OFFSET_GROUP_NAME};
use crate::decomposed::DecomposedInput;
use crate::error::Error;
use crate::mtl::{MtlFile, SubMaterial};
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::types::Mesh;

/// All of a material that the split, and the move of the glow cards before it (`lamp_raise.rs`), look at.
#[derive(PartialEq)]
struct SplitRule {
    role: SlotRole,
    layer: Layer,
    is_light: bool,
    is_cover: bool,
    is_relief: bool,
    is_decal: bool,
    reads_color: bool,
    /// The address of its alpha map. Materials with one texture share the map.
    alpha: Option<usize>,
}

impl SplitRule {
    fn of(sub: &SubMaterial) -> Self {
        Self {
            role: submaterial_role(sub),
            layer: layer(sub),
            is_light: is_light(sub),
            is_cover: is_cover(sub),
            is_relief: is_relief_multiply(sub),
            is_decal: sub.is_decal(),
            reads_color: sub.decoded_string_gen_mask().has_vertex_colors,
            alpha: sub.decal_alpha.as_ref().map(|alpha| Arc::as_ptr(alpha) as usize),
        }
    }

    /// One for each submesh. `None` for one with no material.
    fn all(mesh: &Mesh, materials: &MtlFile) -> Vec<Option<Self>> {
        mesh.submeshes.iter().map(|submesh| materials.materials.get(submesh.material_id as usize).map(Self::of)).collect()
    }
}

/// Whether these materials cut, bind or move a face at all.
fn changes_faces(rules: &[Option<SplitRule>]) -> bool {
    let has = |test: fn(&SplitRule) -> bool| rules.iter().flatten().any(test);
    has(|rule| rule.role == SlotRole::PomDecal) || has(|rule| rule.layer == Layer::Lamp) && has(|rule| matches!(rule.layer, Layer::Relief | Layer::Mark))
}

/// The objects of `scene.json` (the index in `children`, or [`HULL`]) that get a material file from another paint.
pub(super) fn repainted(input: &DecomposedInput) -> HashSet<i32> {
    let mut places = HashSet::new();
    for variant in input.paint_variants.iter().filter(|variant| !variant.is_equipped) {
        places.extend(variant.materials.as_ref().map(|_| HULL));
        places.extend(variant.parts.iter().filter(|part| part.materials.is_some()).map(|part| part.child as i32));
    }
    places
}

/// A mesh asset with the split of another paint, and its vertex groups.
struct Split {
    entry: MeshDataEntry,
    groups: Vec<VertexGroup>,
}

/// Rules seen for one asset. Reserve numbers as rules are found, even while
/// the corresponding cuts are waiting to run.
struct KnownSplits {
    rules: Vec<(Vec<Option<SplitRule>>, Option<usize>)>,
    next_number: usize,
}

/// The splits of the other paints, and who uses them. The default is that of an export with one paint.
#[derive(Default)]
pub(super) struct PaintSplits {
    /// Mesh asset -> its splits.
    splits: HashMap<String, Vec<Arc<Split>>>,
    /// The object of `scene.json` and the ID of the paint -> the place in the splits of its mesh asset.
    numbers: HashMap<(i32, String), usize>,
    /// Mesh asset and mesh -> the mesh in each split; `None`: that split has no such mesh.
    meshes: HashMap<(String, String), Vec<Option<StoredMesh>>>,
}

impl PaintSplits {
    /// `uncut`: the meshes from before the cuts. `load_alpha` reads the alpha maps of the materials of a mesh; its last
    /// argument is the material file of the paint.
    pub(super) fn find(
        uncut: &HashMap<String, Mesh>, meshes: &HashMap<String, Arc<MeshDataEntry>>, worn: &[Worn], lifts: &PaintLifts,
        mut load_alpha: impl FnMut(&Mesh, &mut Option<MtlFile>, &MtlFile),
    ) -> Self {
        let start = Instant::now();
        let mut found = Self::default();
        let mut done: HashMap<&str, KnownSplits> = HashMap::new();
        let mut batch = Vec::new();
        for Worn { asset, place, paint, materials } in worn {
            let Some((mesh, entry)) = uncut.get(*asset).zip(meshes.get(*asset)) else { continue };
            let Some(own) = &entry.materials else { continue };
            let mut painted = Some(in_paint(mesh, own, materials));
            load_alpha(mesh, &mut painted, materials);
            let rules = painted.as_ref().map(|painted| SplitRule::all(mesh, painted)).unwrap_or_default();
            let known = done.entry(*asset).or_insert_with(|| KnownSplits {
                rules: vec![(SplitRule::all(mesh, own), None)],
                next_number: 0,
            });
            let number = match known.rules.iter().find(|(other, _)| *other == rules) {
                Some((_, number)) => *number,
                None => {
                    let number = (changes_faces(&rules) || changes_faces(&known.rules[0].0)).then(|| {
                        let number = known.next_number;
                        known.next_number += 1;
                        batch.push((*asset, own, MeshToCut {
                            mesh: mesh.clone(),
                            materials: painted,
                            nmc: entry.nmc.clone(),
                            space: entry.space,
                        }));
                        number
                    });
                    known.rules.push((rules, number));
                    number
                }
            };
            found.numbers.extend(number.map(|number| ((*place, paint.to_string()), number)));
            if batch.len() == CUT_BATCH_SIZE {
                found.insert_cuts(std::mem::take(&mut batch), lifts);
            }
        }
        found.insert_cuts(batch, lifts);
        log::info!(
            "[blend] {} meshes are split again for other paints, {} splits, {:.2} s",
            found.splits.len(), found.splits.values().map(Vec::len).sum::<usize>(), start.elapsed().as_secs_f32(),
        );
        found
    }

    fn insert_cuts(&mut self, batch: Vec<CutJob<'_, &MtlFile>>, lifts: &PaintLifts) {
        let cuts = cut_batch(batch, |asset, own, entry| {
            let groups = lifts.groups_on(asset, &entry, own);
            (asset, Split { entry, groups })
        });
        for (asset, split) in cuts {
            self.splits.entry(asset.to_string()).or_default().push(Arc::new(split));
        }
    }

    /// `copy` is one more file of the mesh asset.
    pub(super) fn copy_asset(&mut self, asset: &str, copy: &str) {
        if let Some(splits) = self.splits.get(asset).cloned() {
            self.splits.insert(copy.to_string(), splits);
        }
    }

    /// Make the meshes of the splits as the writer of the mesh files makes them.
    pub(super) fn make_meshes(&mut self, jobs: &[BlendAssetJob], clips: &[crate::clip::Clip]) -> Result<(), Error> {
        let splits: Vec<_> = jobs.iter().flat_map(|job| self.splits.get(&job.blend_key).into_iter().flatten().enumerate().map(move |split| (job, split))).collect();
        let made = splits.par_iter().map(|(job, (number, split))| {
            let bytes = mesh_asset_blend(&job.mesh_name, &split.entry, Some(&split.groups).filter(|groups| !groups.is_empty()), clips)?;
            let blend = BlendFile::parse(&bytes).map_err(Error::Other)?;
            let read = blend.ids(b"ME").map(|mesh| StoredMesh::read(&blend, mesh.id_name()).map_err(Error::Other));
            Ok((&*job.blend_key, *number, read.collect::<Result<Vec<_>, Error>>()?))
        });
        for (asset, number, meshes) in made.collect::<Result<Vec<_>, Error>>()? {
            for mesh in meshes {
                let of_mesh = self.meshes.entry((asset.to_string(), mesh.name.clone())).or_default();
                of_mesh.resize_with(self.splits[asset].len(), || None);
                of_mesh[number] = Some(mesh);
            }
        }
        Ok(())
    }

    /// The mesh of an object in each paint, the own one first; `None` where the paint has the mesh of the file.
    /// `place`: its place in `scene.json`. `None`: every paint has that one.
    pub(super) fn of_object<'p>(
        &self, instance: &LinkedMeshInstance, place: Option<i32>, paints: impl Iterator<Item = &'p str>,
    ) -> Option<Vec<Option<&StoredMesh>>> {
        let meshes = self.meshes.get(&(instance.mesh_asset.to_ascii_lowercase(), instance.mesh_name.clone()))?;
        let place = place?;
        let mesh = |paint: &str| self.numbers.get(&(place, paint.to_string())).and_then(|&number| meshes[number].as_ref());
        let of_paints: Vec<_> = std::iter::once(None).chain(paints.map(mesh)).collect();
        of_paints.iter().any(Option::is_some).then_some(of_paints)
    }
}

/// One line for a paint in which `objects` objects have a decal host split of their own. The compare of the fleet reads it, to
/// find the ships that this module changes.
pub(super) fn log_paint(id: &str, objects: usize) {
    log::info!("[blend] paint {id} has its own relief decal split: {objects} objects");
}

/// The mesh with the arrays apart, as `foreign_hosts.rs` reads the mesh files.
type Library = (Arc<relief_hosts::Mesh>, Arc<StoredMesh>);

/// The mesh of a split with the slots of the object. The object has the slots of the mesh file in every paint, so a pair of
/// a decal and a host that the file does not have gets a slot after those.
pub(super) struct Start {
    pub(super) mesh: Arc<relief_hosts::Mesh>,
    pub(super) stored: Arc<StoredMesh>,
    /// The slot of the decal and the slot of the host of each added slot.
    pub(super) added: Vec<(usize, usize)>,
    /// The numbers of the added slots.
    pub(super) added_slots: Vec<u32>,
    /// The slots that a face has.
    used: HashSet<i32>,
    library: Arc<StoredMesh>,
}

impl Start {
    /// `None`: the split gives the mesh of the file.
    fn new(split: &StoredMesh, (mesh, library): &Library) -> Result<Option<Self>, String> {
        // The group of a paint can be missing: there it is a repeat of the own one, and `PaintLifts::of_object` knows it.
        let has_own = |mesh: &StoredMesh| mesh.group_names.iter().any(|name| name == DECAL_OFFSET_GROUP_NAME);
        if has_own(library) && !has_own(split) {
            return Err(format!("mesh {}: the split of the paint has no vertex group {DECAL_OFFSET_GROUP_NAME}", split.name));
        }
        let ((plain, own), (plain_of_paint, pairs)) = (split_pairs(library)?, split_pairs(split)?);
        if plain != plain_of_paint {
            return Err(format!("mesh {} has {plain} slots before the split, and {plain_of_paint} in the paint", split.name));
        }
        let mut added = Vec::new();
        let place = |pair: &(usize, usize)| {
            plain + own.iter().position(|other| other == pair).unwrap_or_else(|| {
                added.push(*pair);
                own.len() + added.len() - 1
            })
        };
        let places: Vec<i32> = (0..plain).chain(pairs.iter().map(place)).map(|slot| slot as i32).collect();
        let mut arrays = split.mesh.clone();
        for slot in &mut arrays.arrays.material_index {
            let old = usize::try_from(*slot).ok().and_then(|slot| places.get(slot));
            *slot = *old.ok_or_else(|| format!("mesh {} has a face in slot {slot}, which it does not have", split.name))?;
        }
        if arrays == **mesh && split.group_names == library.group_names {
            return Ok(None);
        }
        let mut stored = split.clone();
        stored.mesh = relief_hosts::Mesh::default();
        stored.materials.clone_from(&library.materials);
        stored.int_properties = properties(split, library, &places);
        let first = library.materials.len() as u32;
        Ok(Some(Self {
            used: arrays.arrays.material_index.iter().copied().collect(),
            mesh: Arc::new(arrays),
            stored: Arc::new(stored),
            added_slots: (first..first + added.len() as u32).collect(),
            added,
            library: library.clone(),
        }))
    }

    pub(super) fn uses(&self, slot: usize) -> bool {
        self.used.contains(&(slot as i32))
    }
}

/// The number of slots before the split, and the slot of the decal and of the host of each split slot.
fn split_pairs(mesh: &StoredMesh) -> Result<(usize, Vec<(usize, usize)>), String> {
    let hosts = mesh.int_properties.iter().find_map(|(name, value)| match value {
        IdPropValue::IntArray(hosts) if name == HOST_SLOTS_PROPERTY => Some(&**hosts),
        _ => None,
    });
    let hosts = hosts.unwrap_or_default();
    let plain = hosts.iter().position(|host| *host >= 0).unwrap_or(mesh.materials.len());
    // A split slot has the material of its decal.
    let pair = |(material, host): (&Option<String>, &i32)| {
        let decal = mesh.materials[..plain].iter().position(|other| other == material)?;
        Some((decal, usize::try_from(*host).ok()?))
    };
    let pairs = mesh.materials.iter().zip(hosts).skip(plain).map(pair).collect::<Option<Vec<_>>>();
    pairs.filter(|pairs| plain + pairs.len() == mesh.materials.len()).map(|pairs| (plain, pairs)).ok_or_else(|| format!("mesh {} has a damaged list of hosts", mesh.name))
}

/// The custom properties of both meshes. `places`: the slot of the object for each slot of the `split`. A list has a number for
/// each slot: those of the file, then those that the split adds.
fn properties(split: &StoredMesh, library: &StoredMesh, places: &[i32]) -> Vec<(String, IdPropValue)> {
    let slots = places.iter().map(|place| *place as usize + 1).max().unwrap_or(0).max(library.materials.len());
    let mut properties = library.int_properties.clone();
    for (name, value) in &split.int_properties {
        let known = properties.iter().position(|(own, _)| own == name);
        let value = match value {
            IdPropValue::IntArray(values) => {
                let mut all = match known.map(|known| &properties[known].1) {
                    Some(IdPropValue::IntArray(own)) => own.clone(),
                    _ => Vec::new(),
                };
                all.resize(slots, -1);
                for (place, value) in places.iter().zip(values) {
                    all[*place as usize] = *value;
                }
                IdPropValue::IntArray(all)
            }
            other => other.clone(),
        };
        match known {
            Some(known) => properties[known].1 = value,
            None => properties.push((name.clone(), value)),
        }
    }
    properties
}

/// The starts made so far. Splits with the same result share one.
#[derive(Default)]
pub(super) struct Starts {
    /// The address of the mesh of the split -> its start.
    made: HashMap<*const StoredMesh, Option<Arc<Start>>>,
}

impl Starts {
    /// The start for the mesh of a split. `None`: the mesh of the file, `library`.
    pub(super) fn of(&mut self, split: &StoredMesh, library: &Library) -> Result<Option<Arc<Start>>, String> {
        if let Some(known) = self.made.get(&std::ptr::from_ref(split)) {
            return Ok(known.clone());
        }
        let start = Start::new(split, library)?.map(|start| {
            let is_same = |other: &&Arc<Start>| {
                Arc::ptr_eq(&other.library, &start.library) && other.added == start.added
                    && other.stored.group_names == start.stored.group_names && other.mesh == start.mesh
            };
            self.made.values().flatten().find(is_same).cloned().unwrap_or_else(|| Arc::new(start))
        });
        self.made.insert(split, start.clone());
        Ok(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::blend_assembly::{
        decal_paint::DecalAlpha,
        tests_decal_host::{mtl, scene, POM},
        AssetSpace,
    };

    fn mesh_job(name: &str) -> BlendAssetJob {
        let path = format!("{name}.blend");
        BlendAssetJob { blend_path: path.clone(), mesh_name: name.into(), blend_key: path }
    }

    fn other_paints(job: &BlendAssetJob, meshes: impl IntoIterator<Item = Mesh>) -> PaintSplits {
        let splits = meshes.into_iter().map(|mesh| Arc::new(Split {
            entry: MeshDataEntry::new(mesh, None, None, AssetSpace::Entity),
            groups: Vec::new(),
        })).collect();
        PaintSplits {
            splits: HashMap::from([(job.blend_key.clone(), splits)]),
            ..PaintSplits::default()
        }
    }

    #[test]
    fn mesh_files_and_paint_splits_match_with_one_or_many_threads() {
        use super::super::build_native_blend_meshes;

        let jobs = [mesh_job("second"), mesh_job("first")];
        let meshes = jobs.iter().map(|job| (
            job.blend_key.clone(),
            Arc::new(MeshDataEntry::new(scene(), None, None, AssetSpace::Entity)),
        )).collect();
        let mut moved = scene();
        moved.positions[0][0] += 1.0;
        for jobs in [&jobs[..1], &jobs[..]] {
            let export = |threads| {
                let mut paints = other_paints(&jobs[0], [scene(), moved.clone()]);
                let files = build_native_blend_meshes(
                    jobs, &meshes, &HashMap::new(), &[], &mut paints, threads, None, 0.0..1.0, None,
                ).unwrap().into_iter().map(|asset| {
                    let file = asset.file.unwrap();
                    (file.relative_path, file.bytes)
                }).collect::<Vec<_>>();
                (files, paints.meshes)
            };
            let serial = export(1);
            assert_eq!(serial.0.iter().map(|(path, _)| path).collect::<Vec<_>>(),
                jobs.iter().map(|job| &job.blend_path).collect::<Vec<_>>());
            let splits = &serial.1[&(jobs[0].blend_key.clone(), jobs[0].mesh_name.clone())];
            assert_eq!(splits.len(), 2);
            assert_ne!(splits[0].as_ref().unwrap(), splits[1].as_ref().unwrap());
            assert_eq!(serial, export(4));
        }
    }

    #[test]
    fn mesh_file_error_wins_when_both_writers_fail() {
        use super::super::build_native_blend_meshes;

        let jobs = [mesh_job("missing")];
        let mut invalid = scene();
        invalid.normals = Some(Vec::new());
        let mut paints = other_paints(&jobs[0], [invalid]);
        assert!(paints.make_meshes(&jobs, &[]).is_err());
        for threads in [1, 4] {
            let Err(error) = build_native_blend_meshes(
                &jobs, &HashMap::new(), &HashMap::new(), &[], &mut paints,
                threads, None, 0.0..1.0, None,
            ) else {
                panic!("both mesh writers should fail");
            };
            assert!(error.to_string().contains("no mesh payload"), "{error}");
        }
    }

    #[test]
    fn paint_splits_keep_first_seen_numbers_across_batches() {
        let asset = "test.blend";
        let mesh = scene();
        let own = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", "")]).unwrap();
        let paints: Vec<_> = (0..=CUT_BATCH_SIZE).map(|_| {
            let mut paint = own.clone();
            paint.materials[1].decal_alpha = Some(Arc::new(DecalAlpha::new(1, 1, vec![255])));
            paint
        }).collect();
        let mut worn = Vec::new();
        for (place, materials) in (0..).zip(&paints) {
            worn.push(Worn { asset, place, paint: "new", materials });
            if place == 0 {
                worn.push(Worn { asset, place, paint: "reuse_pending", materials });
            }
        }
        worn.push(Worn { asset, place: 0, paint: "reuse_finished", materials: &paints[0] });
        let meshes = HashMap::from([(
            asset.to_string(),
            Arc::new(MeshDataEntry::new(mesh.clone(), Some(own), None, AssetSpace::Entity)),
        )]);
        let uncut = HashMap::from([(asset.to_string(), mesh)]);
        let mut loaded = Vec::new();
        let found = PaintSplits::find(&uncut, &meshes, &worn, &PaintLifts::default(), |_, _, paint| {
            loaded.push(std::ptr::from_ref(paint));
        });

        assert_eq!(loaded, worn.iter().map(|wear| std::ptr::from_ref(wear.materials)).collect::<Vec<_>>());
        assert_eq!(found.splits[asset].len(), paints.len());
        for (number, paint) in paints.iter().enumerate() {
            assert_eq!(found.numbers[&(number as i32, "new".into())], number);
            let split = found.splits[asset][number].entry.materials.as_ref().unwrap();
            assert!(Arc::ptr_eq(
                split.materials[1].decal_alpha.as_ref().unwrap(),
                paint.materials[1].decal_alpha.as_ref().unwrap(),
            ));
        }
        assert_eq!(found.numbers[&(0, "reuse_pending".into())], 0);
        assert_eq!(found.numbers[&(0, "reuse_finished".into())], 0);
    }
}
