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
//! A slot that the exporter cannot finish has the number [`ADD_ON_BUILDS`] in each paint: the add-on
//! builds it at a paint change, as it does when it opens the file. So has a decal in the colour of its
//! host, which the add-on makes from both (`relief_hosts.rs`).

use std::collections::HashMap;

use serde_json::{json, Map, Value};
use starbreaker_blend::{build_material_with_node_tree_and_properties, IdPropValue, MaterialPointers, PtrAlloc};
use starbreaker_nodes::to_python_json;

use super::package_files::{text, Package};
use super::scene_materials::{Counts, PaintedSlots, SceneMaterials};
use super::LinkedMeshInstance;
use crate::error::Error;

const SCHEMA: u32 = 1;
/// The number of a slot that the add-on builds (`ADD_ON_BUILDS` in the add-on).
const ADD_ON_BUILDS: i32 = -2;
/// The place of an object in `scene.json`: its index in `children`, or [`HULL`].
const SCENE_CHILD: &str = "starbreaker_scene_child";
const HULL: i32 = -1;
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

/// The table of the paints. The default is that of a package with one look.
#[derive(Default)]
pub(super) struct PaintTable {
    /// The ID, the name and the material counts of each paint. Empty: no paint changes an object.
    paints: Vec<(String, String, Counts)>,
    /// The materials by their number.
    registry: Vec<String>,
    /// Instance -> the number of each slot, for each paint.
    rows: HashMap<usize, Vec<Vec<i32>>>,
}

impl PaintTable {
    /// Finish the materials of every paint, in `materials`, and list the slots of each object that
    /// a paint changes.
    pub(super) fn plan(ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let mut table = Self::default();
        let Some((authored, looks)) = read_paints(package).filter(|(_, looks)| !looks.is_empty()) else { return table };
        let others = materials.paint_all(ptrs, package, &looks, instances);
        let painted: Vec<_> = std::iter::once(materials.slots()).chain(&others).collect();
        let mut numbers = HashMap::new();
        let mut unfinished = 0;
        for (index, instance) in instances.iter().enumerate() {
            let slots = || (0..instance.material_slots.len()).map(move |slot| (index, slot));
            // The copy of a relief decal has another name when only its host changes.
            let look = |paint: &PaintedSlots, slot| (paint.keys.get(&slot).copied(), paint.names.get(&slot).cloned());
            if slots().all(|slot| painted.iter().all(|paint| look(paint, slot) == look(painted[0], slot))) {
                continue;
            }
            let mut number = |name: &String| {
                *numbers.entry(name.clone()).or_insert_with(|| {
                    table.registry.push(name.clone());
                    table.registry.len() as i32 - 1
                })
            };
            let row = |paint: &&PaintedSlots| {
                let finished = |slot| paint.names.get(&slot).filter(|_| !paint.host_tinted.contains(&slot));
                slots().map(|slot| finished(slot).map_or(ADD_ON_BUILDS, &mut number)).collect::<Vec<_>>()
            };
            let rows: Vec<_> = painted.iter().map(row).collect();
            unfinished += rows.iter().flatten().filter(|number| **number == ADD_ON_BUILDS).count();
            table.rows.insert(index, rows);
        }
        if !table.rows.is_empty() {
            let names = std::iter::once(authored).chain(looks.into_iter().map(|look| (look.id, look.name)));
            table.paints = names.zip(&painted).map(|((id, name), slots)| (id, name, materials.counts_of(slots))).collect();
        }
        log::info!(
            "[blend] {} paints change {} objects with {} materials; the add-on builds {unfinished} slots at a paint change",
            table.paints.len(), table.rows.len(), table.registry.len(),
        );
        table
    }

    /// The names of the materials that the table points at.
    pub(super) fn materials(&self) -> &[String] {
        &self.registry
    }

    /// The rows of an object: one for each paint.
    pub(super) fn object_properties(&self, instance: usize) -> Vec<(String, IdPropValue)> {
        let rows = self.rows.get(&instance).into_iter().flatten().enumerate();
        rows.map(|(paint, row)| (format!("starbreaker_paint_slots_{paint}"), IdPropValue::IntArray(row.clone()))).collect()
    }

    /// The paints and the pointers to their materials. `blocks`: the address and the name of each
    /// material of the file.
    pub(super) fn root_properties(&self, blocks: &[(u64, String)]) -> Result<Vec<(String, IdPropValue)>, Error> {
        let Some((active, ..)) = self.paints.first() else { return Ok(Vec::new()) };
        let error = |error| Error::Other(format!("the paint table of scene.blend: {error}"));
        let blocks: Vec<_> =
            blocks.iter().map(|(ptr, name)| (*ptr, build_material_with_node_tree_and_properties(name, 0, 0))).collect();
        let pointers = MaterialPointers::new(&blocks).map_err(error)?;
        let registry: Result<Vec<_>, _> =
            self.registry.iter().enumerate().map(|(number, name)| Ok((number.to_string(), pointers.value(name)?))).collect();
        let paint = |(number, (id, name, counts)): (usize, &(String, String, Counts))| {
            let counts = json!({"translated": counts.translated, "missing_data": counts.missing_data});
            json!({"id": id, "name": name, "authored": number == 0, "counts": counts})
        };
        let paints: Vec<_> = self.paints.iter().enumerate().map(paint).collect();
        let slots: usize = self.rows.values().filter_map(|rows| rows.first()).map(Vec::len).sum();
        let header = json!({"schema": SCHEMA, "paints": paints, "objects": self.rows.len(), "slots": slots});
        Ok(vec![
            ("starbreaker_paints".to_string(), IdPropValue::String(to_python_json(&header))),
            ("starbreaker_paint_registry".to_string(), IdPropValue::Group(registry.map_err(error)?)),
            ("starbreaker_active_paint".to_string(), IdPropValue::String(active.clone())),
        ])
    }
}
