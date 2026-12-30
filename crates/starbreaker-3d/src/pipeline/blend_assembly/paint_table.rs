//! The paints of a ship in `scene.blend`: [`PaintTable`].
//!
//! The file has the finished materials of every paint of `paints.json`, and a table that says
//! which one goes in each slot. The add-on changes a paint with it and builds nothing
//! (`runtime/paint_table.py`, which has the format). The paint of the export is number 0.
//!
//! [`PaintLook`] is a paint as the materials need it: the sidecar and the palette of the hull and of
//! each part that it changes. [`SceneMaterials::paint_all`] makes the materials with the code of the
//! equipped paint. An object that no paint changes has no row.
//!
//! A slot that the exporter cannot finish has the number [`NOT_FINISHED`] in each paint: the add-on
//! then refuses the change to that paint. A slot with no material record in any paint has
//! [`NO_RECORD`]: there is nothing to build.
//!
//! [`PaintTable::add_hosts`] adds the meshes of the relief decals over other objects (`foreign_meshes.rs`)
//! and a number for each slot that they add. [`PaintTable::add_sheets`] adds the copies in the raised sheets
//! (`raised_sheets.rs`), and [`PaintTable::add_lifts`] the decal offset of each paint (`paint_lifts.rs`).
//! The projected decals of every paint are in `paint_table/decals.rs`, and the blockers of the lamps in
//! `paint_table/lamps.rs`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Map, Value};
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_nodes::to_python_json;

use super::foreign_hosts::ForeignHosts;
use super::foreign_meshes::ObjectMeshes;
use super::material_registry::{registry_property, MaterialRegistry};
use super::package_files::{text, Package};
use super::paint_lifts::{self, PaintLifts};
use super::paint_splits::{self, PaintSplits};
use super::raised_sheets::SheetSlots;
use super::scene_materials::{Counts, PaintedSlots, SceneMaterials};
use super::LinkedMeshInstance;
use crate::error::Error;

mod decals;
mod lamps;
pub(super) use decals::DecalRow;

const SCHEMA: u32 = 2;
/// The number of a slot that the exporter could not finish (`NOT_FINISHED` in the add-on).
const NOT_FINISHED: i32 = -2;
/// The number of an empty slot, and of a slot that no paint changes (`EMPTY_SLOT`, `NO_RECORD`).
const EMPTY_SLOT: i32 = -1;
const NO_RECORD: i32 = -3;
/// The place of an object in `scene.json`: its index in `children`, or [`HULL`].
const SCENE_CHILD: &str = "starbreaker_scene_child";
pub(super) const HULL: i32 = -1;
/// The copies in the raised sheets of an object, before the number of the paint.
const SHEETS: &str = "starbreaker_paint_sheets_";
/// The ID of the paint of the export, when the ship has no palette or a paint has its ID.
const AS_EXPORTED: &str = "as_exported";

/// The sidecar and the palette of an object. `None` in the sidecar: the one of `scene.json`.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    sidecar: Option<String>,
    palette: Option<String>,
}

/// One paint of `paints.json` that the ship does not have in the export.
#[derive(Debug)]
pub(super) struct PaintLook {
    id: String,
    name: String,
    /// The palette of the ship in this paint.
    pub(super) palette: Option<String>,
    hull: Look,
    parts: HashMap<usize, Look>,
    /// Instance of the scene -> its place.
    places: std::rc::Rc<Vec<Option<i32>>>,
}

impl PaintLook {
    /// The sidecar and the palette of an object that the paint changes. `None`: it stays as it is.
    pub(super) fn of<'s>(&'s self, instance: &'s LinkedMeshInstance) -> Option<(Option<&'s str>, Option<&'s str>)> {
        let look = match self.places.get(instance.scene_instance_id).copied().flatten()? {
            HULL => &self.hull,
            child => self.parts.get(&usize::try_from(child).ok()?)?,
        };
        Some((look.sidecar.as_deref().or(instance.material_sidecar.as_deref()), look.palette.as_deref()))
    }
}

/// Which object of `scene.json` each scene instance is, in the order of `scene_manifest_instances`:
/// the root and the children that have a mesh, then the interiors (which have no place).
pub(super) fn scene_places(scene: &Value) -> Vec<Option<i32>> {
    let has_mesh = |object: &Value| object.get("mesh_asset").is_some_and(Value::is_string);
    let hull = scene.get("root_entity").filter(|root| has_mesh(root)).map(|_| Some(HULL));
    let children = scene.get("children").and_then(Value::as_array).into_iter().flatten().zip(0..);
    hull.into_iter().chain(children.filter(|(child, _)| has_mesh(child)).map(|(_, index)| Some(index))).collect()
}

/// The place of an object, for the add-on.
pub(super) fn place_property(places: &[Option<i32>], instance: &LinkedMeshInstance) -> Option<(String, IdPropValue)> {
    let place = places.get(instance.scene_instance_id).copied().flatten()?;
    Some((SCENE_CHILD.to_string(), IdPropValue::Int(place)))
}

/// The paint of the export (ID and name), and each other paint of `paints.json`.
fn read_paints(package: &Package) -> Option<((String, String), Vec<PaintLook>)> {
    let manifest = package.files.json(&format!("Packages/{}/paints.json", package.name))?;
    let rows: Vec<_> = manifest.get("paint_variants")?.as_array()?.iter().filter_map(Value::as_object).collect();
    let is_equipped = |row: &&&Map<String, Value>| row.get("equipped") == Some(&Value::Bool(true));
    let places = std::rc::Rc::new(scene_places(&package.scene));
    let children = package.scene.get("children").and_then(Value::as_array);
    let scene_sidecar = |object: Option<&Value>| Some(object?.get("material_sidecar")?.as_str()?.to_string());
    // As `scene_manifest_instances`: an object with no palette draws with the default of its file.
    let mut defaults: HashMap<String, Option<String>> = HashMap::new();
    let mut look = |sidecar: Option<&str>, palette: Option<&str>, object: Option<&Value>| {
        let palette = palette.map(str::to_string).or_else(|| {
            let file = sidecar.map(str::to_string).or_else(|| scene_sidecar(object))?;
            let default = || package.files.sidecar(&file)?.default_palette;
            defaults.entry(file.clone()).or_insert_with(default).clone()
        });
        Look { sidecar: sidecar.map(str::to_string), palette }
    };
    let paints: Vec<_> = rows
        .iter()
        .filter(|row| !is_equipped(row))
        .filter_map(|row| {
            let id = text(row, "palette_id")?;
            // An export with this paint has no palette on the ship when the paint has no record:
            // the search for a similar name must not give it one.
            let palette = package.palettes.get(id).map(|_| id.to_string());
            let mut parts = HashMap::new();
            for part in row.get("parts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
                for child in part.get("children").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64) {
                    let child = usize::try_from(child).ok()?;
                    let object = children.and_then(|children| children.get(child));
                    parts.insert(child, look(text(part, "material_sidecar"), text(part, "palette_id"), object));
                }
            }
            Some(PaintLook {
                id: id.to_string(),
                name: text(row, "display_name").unwrap_or(id).to_string(),
                hull: look(text(row, "exterior_material_sidecar"), palette.as_deref(), package.scene.get("root_entity")),
                palette,
                parts,
                places: places.clone(),
            })
        })
        .collect();
    let equipped = rows.iter().find(is_equipped);
    let own = package.palettes.equipped().or_else(|| text(equipped?, "palette_id"));
    let id = own.filter(|own| paints.iter().all(|paint| paint.id != *own)).unwrap_or(AS_EXPORTED).to_string();
    let name = equipped.and_then(|row| text(row, "display_name")).unwrap_or(&id).to_string();
    Some(((id, name), paints))
}

/// One paint of the table.
struct Paint {
    id: String,
    name: String,
    /// The palette of the package root. `None`: the one of `scene.json`.
    palette: Option<String>,
    counts: Counts,
}

/// The table of the paints. The default is that of a package with one look.
#[derive(Default)]
pub(super) struct PaintTable {
    /// Empty: no paint changes an object.
    paints: Vec<Paint>,
    registry: MaterialRegistry,
    /// Instance -> the number of each slot, for each paint.
    rows: HashMap<usize, Vec<Vec<i32>>>,
    /// Instance -> for each paint the place in `mesh_addresses`, for an object with more than its linked mesh.
    meshes: HashMap<usize, Vec<i32>>,
    /// The table has the relief decals over other objects in every paint.
    has_hosts: bool,
    /// The file has the projected decals in every paint.
    has_decals: bool,
    /// Instance -> for each paint the number of the copy in each slot that is a raised sheet; none when no slot is one.
    sheets: HashMap<usize, Vec<Option<Vec<i32>>>>,
    /// Instance -> for each paint the group of its decal offset ([`PaintLifts::of_object`]), when it is not the same in all.
    lifts: HashMap<usize, Vec<i32>>,
    /// The table has the raised sheets in every paint.
    has_sheets: bool,
    /// The file has the blockers of the lamps in every paint.
    has_blockers: bool,
    /// The different sidecars and palettes of the objects.
    looks: Vec<(Option<String>, Option<String>)>,
    /// Instance -> for each paint the place in `looks`.
    look_places: HashMap<usize, Vec<i32>>,
    /// The slots of the ship in each paint that it does not have in the export.
    others: Vec<PaintedSlots>,
}

impl PaintTable {
    /// Finish the materials of every paint, in `materials`, and list the slots of each object that
    /// a paint changes.
    pub(super) fn plan(ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let mut table = Self::default();
        let Some((authored, looks)) = read_paints(package).filter(|(_, looks)| !looks.is_empty()) else { return table };
        let others = materials.paint_all(ptrs, package, &looks, instances);
        let painted: Vec<_> = std::iter::once(materials.slots()).chain(&others).collect();
        let with_record = materials.with_record();
        let mut unfinished = 0;
        for (index, instance) in instances.iter().enumerate() {
            let slots = || (0..instance.material_slots.len()).map(move |slot| (index, slot));
            // The copy of a relief decal has another name when only its host changes.
            let look = |paint: &PaintedSlots, slot| (paint.keys.get(&slot).copied(), paint.names.get(&slot).cloned());
            if slots().all(|slot| painted.iter().all(|paint| look(paint, slot) == look(painted[0], slot))) {
                continue;
            }
            let has_record = |paint: &PaintedSlots, slot| paint.keys.get(&slot).is_some_and(|key| with_record.contains(key));
            let plain: HashSet<_> = slots().filter(|slot| !painted.iter().any(|paint| has_record(paint, *slot))).collect();
            let row = |paint: &&PaintedSlots| {
                let number = |slot| match paint.names.get(&slot) {
                    Some(name) => table.registry.number(name),
                    None if plain.contains(&slot) => NO_RECORD,
                    None => NOT_FINISHED,
                };
                slots().map(number).collect::<Vec<_>>()
            };
            let rows: Vec<_> = painted.iter().map(row).collect();
            unfinished += rows.iter().flatten().filter(|number| **number == NOT_FINISHED).count();
            table.rows.insert(index, rows);
        }
        if !table.rows.is_empty() {
            // A paint with no palette in the package names none.
            let has_palette = package.scene.get("root_entity").and_then(|root| text(root.as_object()?, "palette_id")).is_some_and(|id| !id.is_empty());
            let palette = |look: &PaintLook| {
                let own = look.palette.clone();
                own.or_else(|| package.palettes.resolve_with_no_paint(None).filter(|_| has_palette).map(str::to_string))
            };
            let names: Vec<_> = looks.iter().map(|look| (look.id.clone(), look.name.clone(), palette(look))).collect();
            let names = std::iter::once((authored.0, authored.1, None)).chain(names);
            table.paints = names.zip(&painted).map(|((id, name, palette), slots)| Paint { id, name, palette, counts: materials.counts_of(slots) }).collect();
        }
        log::info!(
            "[blend] {} paints change {} objects with {} materials; {unfinished} slots are not finished",
            table.paints.len(), table.rows.len(), table.registry.names().len(),
        );
        let mut places = HashMap::new();
        for index in 0..instances.len() {
            let look_places = painted.iter().map(|paint| {
                let look = &paint.looks[&index];
                *places.entry(look).or_insert_with(|| {
                    table.looks.push(look.clone());
                    table.looks.len() as i32 - 1
                })
            });
            table.look_places.insert(index, look_places.collect());
        }
        table.others = others;
        table
    }

    /// The slots of the ship in each other paint; none when no paint changes an object.
    pub(super) fn other_paints(&self) -> &[PaintedSlots] {
        if self.is_empty() { &[] } else { &self.others }
    }

    /// The result of the relief pass over other objects in every paint. Each object that has a new mesh gets
    /// rows, also when no paint changes it: the add-on must know that the mesh is of the exporter.
    pub(super) fn add_hosts(&mut self, objects: &[ObjectMeshes], instances: &[LinkedMeshInstance]) {
        if self.is_empty() {
            return;
        }
        self.has_hosts = true;
        for object in objects {
            let as_it_is = || vec![vec![NO_RECORD; instances[object.instance].material_slots.len()]; object.paints.len()];
            let mut rows = self.rows.remove(&object.instance).unwrap_or_else(as_it_is);
            for (row, paint) in rows.iter_mut().zip(&object.paints) {
                row.extend(paint.added.iter().map(|name| name.as_ref().map_or(EMPTY_SLOT, |name| self.registry.number(name))));
            }
            self.rows.insert(object.instance, rows);
            // The linked mesh comes after the new ones.
            let place = |mesh: Option<usize>| mesh.unwrap_or(object.meshes.len()) as i32;
            self.meshes.insert(object.instance, object.paints.iter().map(|paint| place(paint.mesh)).collect());
        }
        let shared = objects.iter().filter(|object| object.paints.iter().all(|paint| paint.mesh == object.paints[0].mesh)).count();
        log::info!(
            "[blend] the paint table has {} meshes of {} objects with relief over other objects; {shared} objects have one mesh in all paints",
            objects.iter().map(|object| object.meshes.len()).sum::<usize>(), objects.len(),
        );
    }

    /// The decal offset of the objects in each paint. `places`: [`scene_places`]. `splits`: those that the paints show, as in
    /// [`PaintLifts::of_object`]. `has_own`: the own paint has a decal on it.
    pub(super) fn add_lifts(
        &mut self, instances: &[LinkedMeshInstance], places: &[Option<i32>], lifts: &PaintLifts, splits: &PaintSplits,
        has_own: impl Fn(&LinkedMeshInstance) -> bool,
    ) {
        self.lifts.clear();
        for (index, instance) in instances.iter().enumerate().filter(|(index, _)| self.rows.contains_key(index)) {
            let place = places.get(instance.scene_instance_id).copied().flatten();
            let others = self.paints.iter().skip(1).map(|paint| &*paint.id);
            self.lifts.extend(lifts.of_object(instance, place, has_own(instance), splits, others).map(|numbers| (index, numbers)));
        }
        let gained = |numbers: &&Vec<i32>| numbers[0] == paint_lifts::NO_LIFT;
        log::info!(
            "[blend] other paints give {} objects other decal offsets; {} of them have no decal in the own paint",
            self.lifts.len(), self.lifts.values().filter(gained).count(),
        );
    }

    /// The mesh of the split of each paint, for the objects that have one ([`PaintSplits::of_object`]).
    pub(super) fn splits<'s>(
        &self, instances: &[LinkedMeshInstance], places: &[Option<i32>], splits: &'s PaintSplits,
    ) -> HashMap<usize, Vec<Option<&'s StoredMesh>>> {
        let of_object = |(index, instance): (usize, &LinkedMeshInstance)| {
            let place = places.get(instance.scene_instance_id).copied().flatten();
            Some((index, splits.of_object(instance, place, self.paints.iter().skip(1).map(|paint| &*paint.id))?))
        };
        instances.iter().enumerate().filter_map(of_object).collect()
    }

    /// Log the paints in which an object starts the relief pass from a split of its own.
    pub(super) fn log_splits(&self, found: &ForeignHosts) {
        for (paint, answer) in self.paints.iter().zip(&found.paints).filter(|(_, answer)| !answer.starts.is_empty()) {
            paint_splits::log_paint(&paint.id, answer.starts.len());
        }
    }

    pub(super) fn lifts(&self) -> &HashMap<usize, Vec<i32>> {
        &self.lifts
    }

    /// The raised sheets of the objects in each paint. Their rows keep the materials from before the pass. An object
    /// with no row has the same sheets in every paint.
    pub(super) fn add_sheets(&mut self, paints: &[SheetSlots]) {
        self.has_sheets = !self.is_empty() && paints.len() == self.paints.len();
        if !self.has_sheets {
            return;
        }
        // In the order of the objects: two exports give the same numbers.
        for (instance, rows) in self.rows.iter().collect::<BTreeMap<_, _>>() {
            let sheets: Vec<_> = paints.iter().zip(rows).map(|(paint, row)| {
                let copies = paint.get(instance)?;
                let mut numbers = vec![EMPTY_SLOT; row.len()];
                for (slot, _, copy) in copies {
                    numbers[*slot] = self.registry.number(copy);
                }
                Some(numbers)
            }).collect();
            if sheets.iter().any(Option::is_some) {
                self.sheets.insert(*instance, sheets);
            }
        }
    }

    /// The package has one look: no paint changes an object.
    pub(super) fn is_empty(&self) -> bool {
        self.paints.is_empty()
    }

    /// The names of the materials that the table points at.
    pub(super) fn materials(&self) -> &[String] {
        self.registry.names()
    }

    /// The rows of an object: one for each paint. `meshes`: the addresses of its new meshes, then of the linked one.
    pub(super) fn object_properties(&self, instance: usize, meshes: &[u64]) -> Vec<(String, IdPropValue)> {
        let Some(rows) = self.rows.get(&instance) else { return Vec::new() };
        let row = |(paint, row): (usize, &Vec<i32>)| (format!("starbreaker_paint_slots_{paint}"), IdPropValue::IntArray(row.clone()));
        let mut properties: Vec<_> = rows.iter().enumerate().map(row).collect();
        let sheets = self.sheets.get(&instance).into_iter().flatten().enumerate();
        properties.extend(sheets.filter_map(|(paint, row)| Some((format!("{SHEETS}{paint}"), IdPropValue::IntArray(row.clone()?)))));
        properties.push(("starbreaker_paint_looks".to_string(), IdPropValue::IntArray(self.look_places[&instance].clone())));
        properties.extend(self.lifts.get(&instance).map(|numbers| (paint_lifts::PROPERTY.to_string(), IdPropValue::IntArray(numbers.clone()))));
        if let Some(places) = self.meshes.get(&instance) {
            properties.push(("starbreaker_paint_meshes".to_string(), IdPropValue::IntArray(places.clone())));
            let used = meshes.iter().enumerate().filter(|(place, _)| places.contains(&(*place as i32)));
            properties.extend(used.map(|(place, mesh)| (format!("starbreaker_paint_mesh_{place}"), IdPropValue::LinkedMesh(*mesh))));
        }
        properties
    }

    /// The paints and the pointers to their materials, whose text goes to `texts`. `blocks`: the address and
    /// the name of each material of the file.
    pub(super) fn root_properties(
        &self, ptrs: &mut PtrAlloc, texts: &mut Vec<u8>, blocks: &[(u64, String)],
    ) -> Result<Vec<(String, IdPropValue)>, Error> {
        let Some(Paint { id: active, .. }) = self.paints.first() else { return Ok(Vec::new()) };
        let paint = |(number, Paint { id, name, palette, counts }): (usize, &Paint)| {
            let counts = json!({"translated": counts.translated, "fallbacks": counts.fallbacks, "missing_data": counts.missing_data});
            json!({"id": id, "name": name, "authored": number == 0, "palette": palette, "counts": counts})
        };
        let paints: Vec<_> = self.paints.iter().enumerate().map(paint).collect();
        let slots: usize = self.rows.values().filter_map(|rows| rows.first()).map(Vec::len).sum();
        let header = json!({"schema": SCHEMA, "paints": paints, "looks": self.looks, "hosts": self.has_hosts, "sheets": self.has_sheets, "blockers": self.has_blockers, "objects": self.rows.len(), "slots": slots});
        let mut properties = vec![
            ("starbreaker_paints".to_string(), IdPropValue::String(to_python_json(&header))),
            registry_property(ptrs, texts, ("starbreaker_paint_registry", "SB Paint Materials"), self.registry.names(), blocks)?,
            ("starbreaker_active_paint".to_string(), IdPropValue::String(active.clone())),
        ];
        properties.extend(self.has_decals.then(|| (decals::HAS_DECALS.to_string(), IdPropValue::Int(1))));
        Ok(properties)
    }
}
