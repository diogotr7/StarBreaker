//! The decal offset of a ship in the paints that it does not wear in the export: [`PaintLifts`] (WOR-4027).
//!
//! A paint binds its own `.mtl`, so a part can be a decal in one paint and hidden or opaque in another. The
//! `starbreaker_decal_offset` group of a mesh has the decals of the export's own paint. Each other set of decal
//! vertices is one more group of the mesh, `starbreaker_decal_offset_<number>` ([`group_name`]), and the paint table
//! says which one an object uses in each paint (`paint_table.rs`, property [`PROPERTY`]).
//!
//! - [`PaintLifts::find`]: the groups of the meshes. A paint whose materials lift as the own ones do has none.
//! - [`PaintLifts::of_object`]: the number of each paint for one object.
//! - [`rules_by_asset`]: what the paints add to the name of a mesh file (`decomposed::native_layout`), so that ships with
//!   other paints do not share its groups (WOR-4052).
//! - [`decal_vertex_groups`]: the decal group of a mesh with these materials, for the own paint too.
//!
//! A part with no decal in a paint is not lifted in it, as in an export with that paint: a lamp that stays up is over the
//! relief round it (WOR-4186). Its mesh has the group of that paint with no vertex. A mesh with no group of a paint has the
//! decals of the own one there ([`drop_repeats`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;
use starbreaker_blend::mesh_file::StoredMesh;

use super::lamp_lift::{layer, Layer};
use super::mesh_cuts::CUT_BATCH_SIZE;
use super::paint_splits::PaintSplits;
use super::paint_table::HULL;
use super::{
    decal_group, decal_host_split, decal_paint, identify_decal_material_flags,
    identify_meshes_with_decals, is_plain_mesh_decal, lamp_lift, writes_node_objects, AssetSpace, DecalLiftKind, DecalMaterialSource, LinkedMeshInstance,
    LinkedMeshRef, MeshDataEntry, MeshWithDecals, VertexGroup, DECAL_OFFSET_GROUP_NAME,
};
use crate::decomposed::DecomposedInput;
use crate::mtl::{MtlFile, SubMaterial};
use crate::nmc::NodeMeshCombo;
use crate::types::Mesh;

/// On an object: for each paint the number of its group, 0 for the one of the own paint, or [`NO_LIFT`].
pub(super) const PROPERTY: &str = "starbreaker_paint_lifts";
/// The paint has no decal on the object: its decal offset modifier is off.
pub(super) const NO_LIFT: i32 = -1;

/// The vertex group with this number. `None` for [`NO_LIFT`].
pub(super) fn group_name(number: i32) -> Option<String> {
    match number {
        ..0 => None,
        0 => Some(DECAL_OFFSET_GROUP_NAME.to_string()),
        _ => Some(format!("{DECAL_OFFSET_GROUP_NAME}_{number}")),
    }
}

/// The number of a group of another paint. `None`: another group.
fn group_number(name: &str) -> Option<i32> {
    name.strip_prefix(DECAL_OFFSET_GROUP_NAME)?.strip_prefix('_')?.parse().ok()
}

/// The groups of other paints in a mesh: the number of each, and whether it has a vertex.
pub(super) type PaintGroups = Vec<(i32, bool)>;

/// `names`: of all vertex groups of the mesh. `has_vertex`: whether the one in this place has a vertex.
pub(super) fn paint_groups<'n>(names: impl Iterator<Item = &'n str>, has_vertex: impl Fn(u32) -> bool) -> PaintGroups {
    (0..).zip(names).filter_map(|(place, name)| Some((group_number(name)?, has_vertex(place)))).collect()
}

/// [`paint_groups`] of a mesh as a file has it.
pub(super) fn paint_groups_of(stored: &StoredMesh) -> PaintGroups {
    let vertices = stored.mesh.arrays.vertex_groups.as_deref().unwrap_or_default();
    let has_vertex = |place| vertices.iter().flatten().any(|(group, _)| *group == place);
    paint_groups(stored.group_names.iter().map(String::as_str), has_vertex)
}

/// The material file that one paint binds to one object of `scene.json`.
pub(super) struct Worn<'a> {
    /// Its mesh asset, in lower case.
    pub(super) asset: &'a str,
    /// Its index in `children`, or [`HULL`].
    pub(super) place: i32,
    pub(super) paint: &'a str,
    pub(super) materials: &'a MtlFile,
}

/// The material files of the other paints. `assets`: the mesh asset of each child.
pub(super) fn worn<'a>(input: &'a DecomposedInput, hull: &'a str, assets: &'a [String]) -> Vec<Worn<'a>> {
    let mut worn = Vec::new();
    for variant in input.paint_variants.iter().filter(|variant| !variant.is_equipped) {
        let Some(paint) = variant.palette_id.as_deref() else { continue };
        worn.extend(variant.materials.as_ref().map(|materials| Worn { asset: hull, place: HULL, paint, materials }));
        worn.extend(variant.parts.iter().filter_map(|part| {
            Some(Worn { asset: &assets[part.child], place: part.child as i32, paint, materials: part.materials.as_ref()? })
        }));
    }
    worn
}

/// The groups of the other paints, and who uses them. The default is that of an export with one paint.
#[derive(Default)]
pub(super) struct PaintLifts {
    /// Mesh asset -> its groups, number 1 first.
    groups: HashMap<String, Vec<VertexGroup>>,
    /// Mesh asset -> its materials in the paint of each group, number 1 first.
    materials: HashMap<String, Vec<MtlFile>>,
    /// The object of `scene.json` and the ID of the paint -> the number of the group in its mesh, or [`NO_LIFT`].
    pub(super) numbers: HashMap<(i32, String), i32>,
    /// Mesh asset and source object -> the groups in its mesh.
    pub(super) objects: HashMap<(String, String), PaintGroups>,
}

/// All of a material that decides which of its faces go up, and how far.
#[derive(PartialEq, serde::Serialize)]
pub(crate) struct LiftRule {
    is_decal: bool,
    is_plain: bool,
    is_sheet: bool,
    layer: Layer,
}

impl LiftRule {
    fn of(sub: &SubMaterial) -> Self {
        Self {
            is_decal: identify_decal_material_flags(&sub.shader, &sub.string_gen_mask, &[]).0,
            is_plain: is_plain_mesh_decal(&sub.shader, &sub.string_gen_mask),
            is_sheet: sub.is_decal(),
            layer: layer(sub),
        }
    }

    fn all(materials: &MtlFile) -> Vec<Self> {
        materials.materials.iter().map(Self::of).collect()
    }
}

/// The rules of each paint that needs a group, in the order of the paints and each one once: with the mesh and its own
/// materials, they decide the groups of [`PaintLifts::find`] and their numbers.
pub(crate) type PaintRules = Vec<Vec<LiftRule>>;

/// The rules for each mesh asset that has some. `hull`, `assets`: the mesh asset of the hull and of each child.
pub(crate) fn rules_by_asset(input: &DecomposedInput, hull: &str, assets: &[String]) -> HashMap<String, PaintRules> {
    let mut found: HashMap<String, PaintRules> = HashMap::new();
    for Worn { asset, place, materials, .. } in worn(input, hull, assets) {
        let (mesh, own) = match usize::try_from(place) {
            Ok(child) => (&input.children[child].mesh, input.children[child].materials.as_ref()),
            Err(_) => (&input.root_mesh, input.root_materials.as_ref()),
        };
        let Some(own) = own else { continue };
        let rules = LiftRule::all(&in_paint(mesh, own, materials));
        // Without a decal on the mesh the paint gets no group (`add_group`).
        let has_decal = mesh.submeshes.iter().any(|submesh| rules.get(submesh.material_id as usize).is_some_and(|rule| rule.is_decal));
        if !has_decal || rules == LiftRule::all(own) {
            continue;
        }
        let known = found.entry(asset.to_string()).or_default();
        if !known.contains(&rules) {
            known.push(rules);
        }
    }
    found
}

/// The rules of each asset in discovery order, with their group numbers once computed.
type KnownRules<'a> = HashMap<&'a str, Vec<(Vec<LiftRule>, Option<i32>)>>;

/// The first paint for a new rule. Its position in `KnownRules` identifies repeats.
struct GroupJob<'a> {
    asset: &'a str,
    rule: usize,
    entry: &'a MeshDataEntry,
    painted: MtlFile,
}

impl PaintLifts {
    pub(super) fn find(meshes: &HashMap<String, Arc<MeshDataEntry>>, worn: &[Worn]) -> Self {
        let start = Instant::now();
        let mut lifts = Self::default();
        let mut done = KnownRules::new();
        let mut batch = Vec::new();
        let mut assignments = Vec::new();
        for paint in worn {
            let Some((entry, own)) = meshes.get(paint.asset).and_then(|entry| Some((entry, entry.materials.as_ref()?))) else { continue };
            let painted = in_paint(&entry.mesh, own, paint.materials);
            let known = done.entry(paint.asset).or_insert_with(|| vec![(LiftRule::all(own), None)]);
            let rules = LiftRule::all(&painted);
            let rule = known.iter().position(|(other, _)| *other == rules).unwrap_or_else(|| {
                let rule = known.len();
                known.push((rules, None));
                batch.push(GroupJob { asset: paint.asset, rule, entry, painted });
                rule
            });
            assignments.push((paint, rule));
            if batch.len() == CUT_BATCH_SIZE {
                lifts.insert_groups(std::mem::take(&mut batch), &mut done);
            }
        }
        lifts.insert_groups(batch, &mut done);
        for (paint, rule) in assignments {
            let number = done[paint.asset][rule].1;
            lifts.numbers.extend(number.map(|number| ((paint.place, paint.paint.to_string()), number)));
        }
        log::info!(
            "[blend] {} meshes have {} more decal groups for other paints, {:.2} s",
            lifts.groups.len(), lifts.groups.values().map(Vec::len).sum::<usize>(), start.elapsed().as_secs_f32(),
        );
        lifts
    }

    /// Compute a bounded batch in parallel, then name and store its groups in discovery order.
    fn insert_groups<'a>(&mut self, batch: Vec<GroupJob<'a>>, done: &mut KnownRules<'a>) {
        let groups: Vec<_> = batch.into_par_iter().map(|job| {
            let group = painted_group(job.asset, job.entry, &job.painted);
            (job, group)
        }).collect();
        for (job, group) in groups {
            let GroupJob { asset, rule, painted, .. } = job;
            let number = group.map_or(NO_LIFT, |mut group| {
                let groups = self.groups.entry(asset.to_string()).or_default();
                let number = groups.len() as i32 + 1;
                group.name = group_name(number).expect("paint group numbers start at one");
                groups.push(group);
                self.materials.entry(asset.to_string()).or_default().push(painted);
                number
            });
            done.get_mut(asset).expect("rule was queued")[rule].1 = Some(number);
        }
    }

    /// All decal groups of a mesh asset on another cut of it, `entry`: that of its `own` materials, then those of the paints.
    pub(super) fn groups_on(&self, asset: &str, entry: &MeshDataEntry, own: &MtlFile) -> Vec<VertexGroup> {
        let decals = identify_meshes_with_decals(&[(asset.to_string(), decal_sources(own))]).ok().and_then(|mut decals| decals.pop());
        let own = decals.and_then(|decals| decal_vertex_groups(entry, &Some(own.clone()), &decals));
        let painted = (1..).zip(self.materials.get(asset).into_iter().flatten());
        let painted = painted.filter_map(|(number, painted)| {
            let mut group = painted_group(asset, entry, painted)?;
            group.name = group_name(number)?;
            Some(group)
        });
        own.into_iter().flatten().chain(painted).collect()
    }

    /// Give each mesh its groups, after the one of the own paint.
    pub(super) fn add_to(&mut self, groups: &mut HashMap<String, Vec<VertexGroup>>) {
        for (asset, more) in self.groups.drain() {
            groups.entry(asset).or_default().extend(more);
        }
    }

    /// Which source objects have which groups: a mesh asset can have an object for each node.
    pub(super) fn set_objects(&mut self, refs_by_asset: &HashMap<String, Vec<LinkedMeshRef>>) {
        let refs = refs_by_asset.iter().flat_map(|(asset, refs)| refs.iter().map(move |mesh_ref| (asset, mesh_ref)));
        let lifted = refs.filter(|(_, mesh_ref)| !mesh_ref.paint_lifts.is_empty());
        self.objects = lifted.map(|(asset, mesh_ref)| ((asset.to_ascii_lowercase(), mesh_ref.object_name.clone()), mesh_ref.paint_lifts.clone())).collect();
    }

    /// The number of the group of an object in each paint, the own one first. `place`: its place in `scene.json`.
    /// `splits`: the meshes that it shows in the paints; none when it shows the linked mesh in each. `None`: the same in
    /// every paint.
    pub(super) fn of_object<'p>(
        &self, instance: &LinkedMeshInstance, place: Option<i32>, has_own: bool, splits: &PaintSplits, paints: impl Iterator<Item = &'p str> + Clone,
    ) -> Option<Vec<i32>> {
        let place = place?;
        let linked = self.objects.get(&(instance.mesh_asset.to_ascii_lowercase(), instance.source_object_name.clone()));
        let of_paints = splits.of_object(instance, Some(place), paints.clone());
        let own = if has_own { 0 } else { NO_LIFT };
        // A mesh has no group that repeats the own one (`drop_repeats`). Another split can have a light at another height, so
        // the group can be a repeat in one mesh of the object and not in the other (WOR-4186).
        let number = |(paint, id): (usize, &str)| {
            let number = self.numbers.get(&(place, id.to_string())).copied()?;
            if number == NO_LIFT {
                return Some(NO_LIFT);
            }
            let has_vertex = |groups: &PaintGroups| groups.iter().find(|(other, _)| *other == number).map(|(_, has_vertex)| *has_vertex);
            let has_vertex = match of_paints.as_ref().and_then(|meshes| meshes[paint]) {
                Some(split) => has_vertex(&paint_groups_of(split)),
                None => linked.and_then(has_vertex),
            };
            has_vertex.map(|has_vertex| if has_vertex { number } else { NO_LIFT })
        };
        let numbers: Vec<i32> = std::iter::once(own).chain((1..).zip(paints).map(|paint| number(paint).unwrap_or(own))).collect();
        numbers.iter().any(|number| *number != own).then_some(numbers)
    }
}

/// The decal group for a paint with these materials, before assigning its paint-specific name. `None`: the mesh has no decal with them.
fn painted_group(asset: &str, entry: &MeshDataEntry, painted: &MtlFile) -> Option<VertexGroup> {
    let decals = identify_meshes_with_decals(&[(asset.to_string(), decal_sources(painted))]).ok()?.pop()?;
    decal_vertex_groups(entry, &Some(painted.clone()), &decals)?.pop().filter(|group| !group.vertex_indices.is_empty())
}

/// Take out each group of another paint that is the same as the one of the own paint: an object with no group for a
/// paint keeps the own one. So one with no vertex stays only where the own one has some.
pub(super) fn drop_repeats(groups: &mut Vec<VertexGroup>) {
    let own = groups.iter().find(|group| group.name == DECAL_OFFSET_GROUP_NAME).map(|own| (own.vertex_indices.clone(), own.weights.clone())).unwrap_or_default();
    groups.retain(|group| match group_number(&group.name) {
        Some(_) => (&group.vertex_indices, &group.weights) != (&own.0, &own.1),
        None => !group.vertex_indices.is_empty(),
    });
}

/// The materials of a mesh in another paint. The mesh has numbers of its own, and each submesh has the number in
/// the file. A paint has a material for each number of the mesh (`ship_paints::cover_mesh_slots`).
pub(super) fn in_paint(mesh: &Mesh, own: &MtlFile, paint: &MtlFile) -> MtlFile {
    let mut painted = own.clone();
    for submesh in &mesh.submeshes {
        let source = submesh.source_material_id.unwrap_or(submesh.material_id) as usize;
        if let Some((slot, sub)) = painted.materials.get_mut(submesh.material_id as usize).zip(paint.materials.get(source)) {
            slot.clone_from(sub);
        }
    }
    painted
}

/// The materials as `identify_meshes_with_decals` takes them.
pub(super) fn decal_sources(materials: &MtlFile) -> Vec<DecalMaterialSource> {
    let source = |sub: &SubMaterial| {
        let params = sub.public_params.iter().map(|param| param.name.clone()).collect();
        (sub.name.clone(), sub.shader.clone(), sub.string_gen_mask.clone(), params)
    };
    materials.materials.iter().map(source).collect()
}

/// The decal group of a mesh asset with these materials.
pub(super) fn decal_vertex_groups(entry: &MeshDataEntry, materials: &Option<MtlFile>, decals: &MeshWithDecals) -> Option<Vec<VertexGroup>> {
    Some(vec![mesh_decal_group(&entry.mesh, entry.nmc.as_ref(), entry.space, materials, decals)?])
}

/// [`decal_vertex_groups`] of a mesh that is no asset of a package (`glb_decal_lift`).
pub(super) fn mesh_decal_group(
    mesh: &Mesh,
    nmc: Option<&NodeMeshCombo>,
    space: AssetSpace,
    materials: &Option<MtlFile>,
    decals: &MeshWithDecals,
) -> Option<VertexGroup> {
    let node_objects = writes_node_objects(space, nmc);
    let nodes = if node_objects { decal_host_split::face_nodes(mesh) } else { vec![0; mesh.indices.len() / 3] };
    let places = nmc.filter(|_| node_objects).map(decal_paint::node_places);
    let lamps = lamp_lift::lifted_lamps(mesh, materials, &nodes, places.as_deref());
    let kind = materials.as_ref().map(|mtl| move |index: usize| DecalLiftKind {
        plain: mtl.materials.get(index).is_some_and(|sub| is_plain_mesh_decal(&sub.shader, &sub.string_gen_mask)),
        sheet: mtl.materials.get(index).is_some_and(SubMaterial::is_decal),
    });
    decal_group(mesh, decals, kind, &nodes, &lamps)
}
