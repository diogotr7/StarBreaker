//! The live colour and amount controls of a character (WOR-1670): what the
//! game's character customizer lets the player edit on the head, the body,
//! the eyes and the hair, as controls that the Blender add-on changes after
//! import with no rebuild.
//!
//! [`customizer_controls`] reads the controls from DataCore: each
//! `SCharacterCustomizerShaderParamFloat` / `...Color` (`shaderParams`) of a
//! feature, or of one of its `subFeatures`, under the `flowSteps` of an
//! `EntityComponentCharacterCustomizerParams`. A control edits one shader
//! parameter of the item on one attachment port (its `materialParams`; with
//! `applyToCurrentFeatureMaterial` the item of each sub-feature, one control
//! each: the hair, beard and eyebrow dye). A float has its `min` and `max`.
//! A feature that the game shows only in its developer mode (`devModeOnly`)
//! gives no control.
//!
//! [`assign`] gives each CHF material slot's parameters their control
//! ([`ControlDef::id`]): the slot of the control, the slots that it links
//! (`linkedMaterials`: the hair dye reaches the scalp), and a slot that
//! stores the same CHF colour key and has no control of its own for that
//! parameter (the skin tone `BodyColor` of the body follows the head's).
//!
//! [`ControlSet`] collects, during the merge of the CHF into each material
//! (`super::package`), the materials and the values of each control, and the
//! pattern controls (a texture slot that the serialization presets export
//! and that the CHF fills: on or off). It writes the `character.controls`
//! block of `scene.json` (`docs/decomposed-export-contract.md`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::json;
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;

use super::catalogue::localized;
use super::customization::{CustomizableMaterial, CustomizedMaterial};

/// The base type of the customizer features. The `features` pointer array
/// must name the type it materializes, so [`customizer_controls`] queries each
/// subtype of it that the schema has ([`subtypes_of`]): a feature type that a
/// game patch adds is read too. Each feature's `subFeatures` materialize as
/// their own type.
const FEATURE_BASE: &str = "SCharacterCustomizerFeatureBase";

/// The names of the types that derive from `base`, directly or not, in
/// schema order. `types` gives each type's name and the index of its parent
/// (negative: none), as the DataCore struct table does.
fn subtypes_of<'a>(types: &[(&'a str, i32)], base: &str) -> Vec<&'a str> {
    let derives = |mut parent: i32| {
        // A parent chain is never longer than the table (a loop in bad data stops too).
        for _ in 0..types.len() {
            let Some(&(name, next)) = usize::try_from(parent).ok().and_then(|p| types.get(p)) else { return false };
            if name == base {
                return true;
            }
            parent = next;
        }
        false
    };
    types.iter().filter(|(_, parent)| derives(*parent)).map(|(name, _)| *name).collect()
}

/// One control of the character customizer.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlDef {
    /// `<feature idString>/<shader parameter>`: unique in the customizer.
    pub id: String,
    /// The feature that holds the control (its `idString`): the group of the panel.
    pub group: String,
    /// The localization key of the group's name, if it has one: the
    /// feature's own, else its parent's (not a DNA feature: that is the
    /// whole sculpting step).
    pub group_name_key: Option<String>,
    /// The feature's `debugName`: the group's name when it has no key.
    pub group_debug_name: String,
    /// The sub-feature whose item the control edits, for a control that
    /// edits each sub-feature's item (`HairColour_Beard`).
    pub item: Option<String>,
    /// CHF material slot (CRC32 of the lower-case attachment name).
    pub slot: u32,
    pub parameter: String,
    pub colour: bool,
    /// `min`, `max` of a float control.
    pub range: Option<[f32; 2]>,
}

pub(super) fn field<'v, 'a>(v: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    match v {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
        _ => None,
    }
}

pub(super) fn text<'a>(v: &Value<'a>, name: &str) -> Option<&'a str> {
    match field(v, name)? {
        Value::String(s) | Value::Locale(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

pub(super) fn flag(v: &Value, name: &str) -> bool {
    matches!(field(v, name), Some(Value::Bool(true)))
}

pub(super) fn items<'v, 'a>(v: &'v Value<'a>, name: &str) -> &'v [Value<'a>] {
    match field(v, name) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

pub(super) fn type_name<'a>(v: &Value<'a>) -> &'a str {
    match v {
        Value::Object { type_name, .. } => type_name,
        _ => "",
    }
}

pub(super) fn number(v: Option<&Value>) -> Option<f32> {
    match v? {
        Value::Float(f) => Some(*f),
        Value::Double(d) => Some(*d as f32),
        _ => None,
    }
}

/// The CHF material slot of a `materialParams` (`SCustomizableMaterialParams`).
pub(super) fn slot_of(material: Option<&Value>) -> Option<u32> {
    let attachment = text(material?, "attachmentName")?;
    Some(crc32fast::hash(attachment.to_lowercase().as_bytes()))
}

pub(super) fn id_of(feature: &Value) -> String {
    text(feature, "idString").or_else(|| text(feature, "debugName")).unwrap_or_default().to_owned()
}

/// A name key that names something (`@LOC_EMPTY` names nothing).
pub(super) fn name_key(feature: &Value) -> Option<String> {
    text(feature, "displayNameLocId").filter(|k| !k.eq_ignore_ascii_case("@LOC_EMPTY")).map(str::to_owned)
}

/// The parent of a feature in the walk: its name key, and whether it is a
/// DNA feature (the sculpting step, whose name is not a group's name).
struct Parent {
    name_key: Option<String>,
    dna: bool,
}

fn walk(feature: &Value, parent: Option<&Parent>, out: &mut Vec<ControlDef>) {
    if flag(feature, "devModeOnly") {
        return;
    }
    let own_key = name_key(feature);
    let group_name_key = own_key.clone().or_else(|| parent.filter(|p| !p.dna).and_then(|p| p.name_key.clone()));
    let sub_features = items(feature, "subFeatures");
    for param in items(feature, "shaderParams") {
        let Some(parameter) = text(param, "shaderParamName") else { continue };
        let colour = type_name(param).ends_with("ShaderParamColor");
        let range = match (number(field(param, "min")), number(field(param, "max"))) {
            (Some(min), Some(max)) if !colour => Some([min, max]),
            _ => None,
        };
        let def = |id: String, item: Option<String>, slot: u32| ControlDef {
            id: format!("{id}/{parameter}"),
            group: id_of(feature),
            group_name_key: group_name_key.clone(),
            group_debug_name: text(feature, "debugName").unwrap_or_default().to_owned(),
            item,
            slot,
            parameter: parameter.to_owned(),
            colour,
            range,
        };
        if !flag(param, "applyToCurrentFeatureMaterial") {
            if let Some(slot) = slot_of(field(param, "materialParams")) {
                out.push(def(id_of(feature), None, slot));
            }
            continue;
        }
        // The item of the feature being edited: each sub-feature's, else the feature's own.
        let mut any = false;
        for sub in sub_features.iter().filter(|s| !flag(s, "devModeOnly")) {
            let Some(slot) = slot_of(field(sub, "materialParams")) else { continue };
            out.push(def(id_of(sub), text(sub, "debugName").map(str::to_owned), slot));
            any = true;
        }
        if !any {
            if let Some(slot) = slot_of(field(feature, "materialParams")) {
                out.push(def(id_of(feature), None, slot));
            }
        }
    }
    let me = Parent { name_key: own_key, dna: type_name(feature).ends_with("FeatureDNA") };
    for sub in sub_features {
        walk(sub, Some(&me), out);
    }
}

/// The controls of the features `features` (`Value` trees of customizer
/// features), in order; a control met twice is kept once.
pub fn controls_of<'v, 'a: 'v>(features: impl IntoIterator<Item = &'v Value<'a>>) -> Vec<ControlDef> {
    let mut out: Vec<ControlDef> = Vec::new();
    for feature in features {
        let mut found = Vec::new();
        walk(feature, None, &mut found);
        for def in found {
            if !out.iter().any(|d| d.id == def.id && d.slot == def.slot) {
                out.push(def);
            }
        }
    }
    out
}

/// The controls of the game's character customizer (each entity class that
/// has the component, whatever its name), in the customizer's order.
pub fn customizer_controls(db: &Database) -> Vec<ControlDef> {
    controls_of(customizer_features(db).iter())
}

/// The top features of the game's character customizer (each entity class
/// that has the component, whatever its name), as `Value` trees, in the
/// customizer's order. Their `subFeatures` are in the trees.
pub(crate) fn customizer_features<'a>(db: &'a Database<'a>) -> Vec<Value<'a>> {
    let Some(sid) = db.struct_id("EntityClassDefinition") else { return Vec::new() };
    let types: Vec<_> = db.struct_defs().iter().map(|d| (db.resolve_string2(d.name_offset), d.parent_type_index)).collect();
    let feature_types = subtypes_of(&types, FEATURE_BASE);
    if feature_types.is_empty() {
        log::warn!("character customizer: the schema has no subtype of {FEATURE_BASE}");
    }
    let paths: Vec<_> = feature_types
        .iter()
        .filter_map(|t| {
            let path = format!("Components[EntityComponentCharacterCustomizerParams].flowSteps.features[{t}]");
            db.compile_path::<Value>(sid, &path).map_err(|e| log::warn!("character customizer features {t}: {e:?}")).ok()
        })
        .collect();
    let mut values = Vec::new();
    for record in db.records_of_type(sid) {
        for path in &paths {
            let Ok(found) = db.query::<Value>(path, record) else { continue };
            for v in found {
                match v {
                    Value::Array(items) => values.extend(items),
                    other => values.push(other),
                }
            }
        }
    }
    values
}

/// For each CHF material slot, its parameters' controls (parameter to
/// [`ControlDef::id`]). See the module doc for the three rules.
pub fn assign(
    defs: &[ControlDef],
    editable: &HashMap<u32, CustomizableMaterial>,
    customization: &[CustomizedMaterial],
) -> HashMap<u32, BTreeMap<String, String>> {
    let mut out: HashMap<u32, BTreeMap<String, String>> = HashMap::new();
    for def in defs {
        out.entry(def.slot).or_default().entry(def.parameter.clone()).or_insert_with(|| def.id.clone());
    }
    // Linked slots: an edit of the item edits each item that it links.
    for def in defs {
        for linked in editable.get(&def.slot).map(|m| m.linked.as_slice()).unwrap_or_default() {
            out.entry(*linked).or_default().entry(def.parameter.clone()).or_insert_with(|| def.id.clone());
        }
    }
    // One CHF colour key is one value of the customizer: a slot that stores
    // it and has no control for its parameter takes the control of the key.
    let keys = |m: &CustomizedMaterial| -> BTreeSet<(String, &'static str)> {
        m.submaterials
            .iter()
            .flat_map(|s| s.colors.keys())
            .filter_map(|k| Some((k.clone(), starbreaker_common::name_hash::colour_parameter(k)?)))
            .collect()
    };
    let mut by_key: BTreeMap<String, String> = BTreeMap::new();
    for m in customization {
        for (key, parameter) in keys(m) {
            if let Some(id) = out.get(&m.slot).and_then(|p| p.get(parameter)) {
                by_key.entry(key).or_insert_with(|| id.clone());
            }
        }
    }
    for m in customization {
        for (key, parameter) in keys(m) {
            if let Some(id) = by_key.get(&key) {
                out.entry(m.slot).or_default().entry(parameter.to_owned()).or_insert_with(|| id.clone());
            }
        }
    }
    out
}

/// One material that a control edits.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
struct Target {
    /// The material's path (as `applies_to.mtl_path` of `character.customization`).
    material: String,
    submaterials: Vec<u32>,
}

#[derive(Debug, Default)]
struct Collected {
    targets: Vec<Target>,
    value: Option<serde_json::Value>,
}

/// A pattern control: the texture slot `slot` (`TexSlot9`) of a CHF material
/// slot (`material_slot`: `Head Material`), named `name` by the presets.
#[derive(Debug, Clone)]
struct Pattern {
    material_slot: String,
    slot: String,
    name: String,
}

/// The controls of one character, as the merge finds them.
#[derive(Debug, Default)]
pub struct ControlSet {
    found: BTreeMap<String, Collected>,
    patterns: BTreeMap<String, Pattern>,
    /// The submaterials of each (CHF material slot, texture slot) that the
    /// presets export ([`Self::add_texture`]).
    textures: BTreeMap<(u32, String), Vec<Target>>,
}

impl ControlSet {
    /// Control `id` edits the submaterial `index` of `material`; its value
    /// there (as the `.mtl` text) is `value`. The first value found is the
    /// control's value.
    pub fn add(&mut self, id: &str, material: &str, index: u32, value: Option<&str>) {
        let entry = self.found.entry(id.to_owned()).or_default();
        if entry.value.is_none() {
            entry.value = value.and_then(parse_value);
        }
        match entry.targets.iter_mut().find(|t| t.material == material) {
            Some(t) if !t.submaterials.contains(&index) => t.submaterials.push(index),
            Some(_) => {}
            None => entry.targets.push(Target { material: material.to_owned(), submaterials: vec![index] }),
        }
    }

    /// The texture slot `slot` (named `name` by the presets) of the CHF
    /// material slot `material_slot` has a pattern on the submaterial
    /// `index` of `material`.
    pub fn add_pattern(&mut self, material_slot: &str, slot: &str, name: &str, material: &str, index: u32) {
        let id = format!("{material_slot}/{slot}");
        self.patterns.insert(
            id.clone(),
            Pattern { material_slot: material_slot.to_owned(), slot: slot.to_owned(), name: name.to_owned() },
        );
        self.add(&id, material, index, None);
    }

    /// The texture slot `slot` (`TexSlot9`) of the submaterial `index` of
    /// `material` is an exported texture of the CHF material slot `material_slot`.
    pub fn add_texture(&mut self, material_slot: u32, slot: &str, material: &str, index: u32) {
        let targets = self.textures.entry((material_slot, slot.to_owned())).or_default();
        match targets.iter_mut().find(|t| t.material == material) {
            Some(t) if !t.submaterials.contains(&index) => t.submaterials.push(index),
            Some(_) => {}
            None => targets.push(Target { material: material.to_owned(), submaterials: vec![index] }),
        }
    }

    /// The materials (as `targets` of the block) whose texture slot `slot`
    /// [`Self::add_texture`] gave for `material_slot`, limited to the
    /// submaterials `only`.
    pub fn texture_targets(&self, material_slot: u32, slot: &str, only: &[u32]) -> serde_json::Value {
        let targets: Vec<Target> = self
            .textures
            .get(&(material_slot, slot.to_owned()))
            .into_iter()
            .flatten()
            .map(|t| Target { material: t.material.clone(), submaterials: t.submaterials.iter().copied().filter(|i| only.contains(i)).collect() })
            .filter(|t| !t.submaterials.is_empty())
            .collect();
        json!(targets)
    }

    /// The `character.controls` block: the controls that the merge found, in
    /// the order of `defs`, then the pattern controls.
    pub fn scene_block(&self, defs: &[ControlDef], localization: &HashMap<String, String>) -> serde_json::Value {
        let mut out = Vec::new();
        let mut done = BTreeSet::new();
        for def in defs {
            let Some(found) = self.found.get(&def.id) else { continue };
            if !done.insert(def.id.as_str()) {
                continue;
            }
            let group_name = def
                .group_name_key
                .as_deref()
                .and_then(|k| localized(k, localization))
                .unwrap_or_else(|| def.group_debug_name.clone());
            let mut control = json!({
                "id": def.id,
                "group": def.group,
                "group_name": group_name,
                "input": def.parameter,
                "type": if def.colour { "colour" } else { "float" },
                "value": found.value,
                "targets": found.targets,
            });
            if let Some(item) = &def.item {
                control["item"] = json!(item);
            }
            if let Some(range) = def.range {
                control["range"] = json!(range);
            }
            out.push(control);
        }
        for (id, pattern) in &self.patterns {
            let Some(found) = self.found.get(id) else { continue };
            let name = if pattern.name.is_empty() { pattern.slot.clone() } else { pattern.name.clone() };
            out.push(json!({
                "id": id,
                "group": format!("pattern/{}", pattern.material_slot),
                "group_name": pattern.material_slot,
                "label": name,
                "input": pattern.slot,
                "type": "pattern",
                "value": true,
                "targets": found.targets,
            }));
        }
        serde_json::Value::Array(out)
    }
}

/// A material value as the `.mtl` text: `"0.5"` to 0.5, `"1,0.5,0"` to
/// `[1, 0.5, 0]`; text that is not numbers to `None`.
fn parse_value(text: &str) -> Option<serde_json::Value> {
    let numbers: Option<Vec<f32>> = text.split(',').map(|p| p.trim().parse::<f32>().ok()).collect();
    match numbers?.as_slice() {
        [v] => Some(json!(v)),
        [r, g, b, ..] => Some(json!([r, g, b])),
        _ => None,
    }
}

#[cfg(test)]
#[path = "face_controls_tests.rs"]
mod tests;
