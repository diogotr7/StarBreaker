//! The hair, beard and brow options of a character in `scene.blend`: [`ChoiceTable`].
//!
//! Each option is already an object of the file with its finished materials. Only an object that is
//! linked to the choice (`character.choices`, `linked`: the scalp) takes other materials: those of the
//! material file of the option's object. The file has these materials too, and a table that says which
//! one goes in each slot. So a choice builds nothing. `docs/decomposed-export-contract.md` ("Choice
//! Table") has the format.
//!
//! The option of the export has a row as the others: the way back is a choice too. An option with a
//! slot that the exporter cannot finish has no row, and the add-on cannot change to it.
//! The export can show what no option gives (no hair), so also one option alone can change an object (WOR-4285).

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_nodes::to_python_json;

use super::material_registry::{registry_property, MaterialRegistry};
use super::package_files::Package;
use super::scene_materials::{PaintedSlots, SceneMaterials};
use super::LinkedMeshInstance;
use crate::error::Error;

const SCHEMA: u32 = 1;

/// The slots of each mesh of an object: instance -> the number of each slot.
type Row = BTreeMap<usize, Vec<i32>>;

/// An option that gives other objects its material file.
struct Choice<'a> {
    slot: &'a str,
    option: &'a str,
    /// (the object that changes, the object whose material file it takes).
    linked: Vec<(&'a str, &'a str)>,
}

/// The options of the package with a linked object.
fn read_choices(scene: &Value) -> Vec<Choice<'_>> {
    fn list<'v>(value: &'v Value, key: &str) -> std::slice::Iter<'v, Value> {
        value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default().iter()
    }
    fn text<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
        value.get(key)?.as_str()
    }
    let Some(choices) = scene.pointer("/root_entity/character/choices") else { return Vec::new() };
    let mut found = Vec::new();
    for slot in list(choices, "slots") {
        for option in list(slot, "options") {
            let linked: Vec<_> = list(option, "linked")
                .flat_map(|link| list(link, "objects").filter_map(move |object| object.as_str().zip(text(link, "material_from"))))
                .collect();
            if let Some((slot, option)) = text(slot, "id").zip(text(option, "id")).filter(|_| !linked.is_empty()) {
                found.push(Choice { slot, option, linked });
            }
        }
    }
    found
}

/// The table of the options. The default is that of a package where no option changes an object.
#[derive(Default)]
pub(super) struct ChoiceTable {
    /// (slot, option, object, the number of its row).
    choices: Vec<(String, String, String, usize)>,
    /// Object -> its different rows.
    rows: HashMap<String, Vec<Row>>,
    registry: MaterialRegistry,
    /// A row has another material than the export shows in that slot.
    changes_an_object: bool,
}

impl ChoiceTable {
    /// Finish the materials that each linked object takes, in `materials`, and list its slots.
    pub(super) fn plan(ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, package: &Package, instances: &[LinkedMeshInstance]) -> Self {
        let mut table = Self::default();
        let choices = read_choices(&package.scene);
        let painted = materials.wear_all(ptrs, package, choices.iter().map(|choice| wear(choice, instances)));
        for (choice, slots) in choices.iter().zip(&painted) {
            table.add(choice, slots, materials.slots(), instances);
        }
        if !table.changes_an_object {
            return Self::default();
        }
        log::info!("[blend] {} choices change linked objects with {} materials", table.choices.len(), table.registry.names().len());
        table
    }

    /// The rows of an option, or none when a slot of it is not finished. `exported`: the slots as the export shows them.
    fn add(&mut self, choice: &Choice, slots: &PaintedSlots, exported: &PaintedSlots, instances: &[LinkedMeshInstance]) {
        let of_object = |object: &str| -> Option<Vec<(usize, Vec<&String>)>> {
            let own = instances.iter().enumerate().filter(|(_, instance)| instance.entity_name == object);
            let names = own.map(|(index, instance)| {
                let finished = |slot| slots.names.get(&(index, slot)).filter(|_| !slots.unbound.contains_key(&(index, slot)));
                Some((index, (0..instance.material_slots.len()).map(finished).collect::<Option<Vec<_>>>()?))
            });
            names.collect::<Option<Vec<_>>>().filter(|meshes| !meshes.is_empty())
        };
        let Some(objects) = choice.linked.iter().map(|(object, _)| Some((*object, of_object(object)?))).collect::<Option<Vec<_>>>() else {
            log::warn!("[blend] the linked materials of choice {} {} are not finished", choice.slot, choice.option);
            return;
        };
        for (object, meshes) in objects {
            let is_changed = |(index, names): &(usize, Vec<&String>)| (0..).zip(names).any(|(slot, name)| exported.names.get(&(*index, slot)) != Some(*name));
            self.changes_an_object |= meshes.iter().any(is_changed);
            let row: Row =
                meshes.into_iter().map(|(index, names)| (index, names.into_iter().map(|name| self.registry.number(name)).collect())).collect();
            let rows = self.rows.entry(object.to_string()).or_default();
            let number = rows.iter().position(|other| *other == row).unwrap_or_else(|| {
                rows.push(row);
                rows.len() - 1
            });
            self.choices.push((choice.slot.to_string(), choice.option.to_string(), object.to_string(), number));
        }
    }

    /// The names of the materials that the table points at.
    pub(super) fn materials(&self) -> &[String] {
        self.registry.names()
    }

    /// The rows of an object of the scene.
    pub(super) fn object_properties(&self, index: usize, instance: &LinkedMeshInstance) -> Vec<(String, IdPropValue)> {
        let rows = self.rows.get(&instance.entity_name).into_iter().flatten().enumerate();
        rows.map(|(number, row)| (format!("starbreaker_choice_slots_{number}"), IdPropValue::IntArray(row[&index].clone()))).collect()
    }

    /// The options and the pointers to their materials, whose text goes to `texts`. `blocks`: the address and
    /// the name of each material of the file.
    pub(super) fn root_properties(
        &self, ptrs: &mut PtrAlloc, texts: &mut Vec<u8>, blocks: &[(u64, String)],
    ) -> Result<Vec<(String, IdPropValue)>, Error> {
        if self.choices.is_empty() {
            return Ok(Vec::new());
        }
        let row = |(slot, option, object, row): &(String, String, String, usize)| json!({"slot": slot, "option": option, "object": object, "row": row});
        let list = json!({"schema": SCHEMA, "rows": self.choices.iter().map(row).collect::<Vec<_>>()});
        Ok(vec![
            ("starbreaker_choice_materials".to_string(), IdPropValue::String(to_python_json(&list))),
            registry_property(ptrs, texts, ("starbreaker_choice_registry", "SB Hair Materials"), self.registry.names(), blocks)?,
        ])
    }
}

/// The objects of the scene with this option chosen. A linked object keeps its palette.
fn wear(choice: &Choice, instances: &[LinkedMeshInstance]) -> Vec<LinkedMeshInstance> {
    let mut worn = instances.to_vec();
    for (object, from) in &choice.linked {
        let sidecar = instances.iter().find(|instance| instance.entity_name == *from).and_then(|instance| instance.material_sidecar.clone());
        for instance in worn.iter_mut().filter(|instance| instance.entity_name == *object) {
            instance.material_sidecar.clone_from(&sidecar);
        }
    }
    worn
}
