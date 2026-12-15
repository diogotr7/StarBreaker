//! The face choices of a character (WOR-1671): hair, beard and brow styles,
//! and the makeup, tattoo and blemish patterns, as the game's character
//! customizer offers them.
//!
//! [`customizer_choices`] reads them from DataCore, from the same feature
//! tree as the colour controls ([`super::face_controls`]):
//!
//! - An **item feature** ([`ItemFeature`]) has an `itemType` and a
//!   `materialParams` (the CHF material slot of its port). Its options are the
//!   item records ([`item_options`]) whose `AttachDef.Type` is the `itemType`
//!   and whose `AttachDef.Tags` hold the feature's `requiredTags` and the
//!   customizer's `featureItemTags`, and that the sex wears wrap-deformed (a
//!   head item, [`super::items::head_item`]). The port is the attachment of
//!   `materialParams` less the `_SkinItemPort` that
//!   [`super::customization::port_material_slot`] adds. `linkedItemPortNames`
//!   are the ports whose material follows the choice (the scalp takes the
//!   hair style's `.mtl`). `addEmptyEntry` offers "none".
//! - A **pattern feature** ([`PatternFeature`]) has a `textures` list. Each
//!   entry is an option: an image, and the integer fields of its record
//!   (`numTilesU`, `offsetV`, …), which go to the shader parameters
//!   `<layer><Field>` (`Makeup2NumTilesV`). The texture slot is the feature's
//!   `textureSlot` (`SLOTn` = `TexSlotn`); with `SLOT_INVALID`, the
//!   serialization presets' texture of the material slot that the `slot` enum
//!   names ([`preset_texture`]: `MakeupSlot2` = `Makeup_2`, `TattooSlot1` =
//!   `Tattoo`). The layer is that texture's `debugName` with no `_`. Only the
//!   parameters that the presets export are kept: the others are not live in
//!   the graph.
//!
//! [`Choices::order`] is the customizer's order of the features: the
//! panel shows its fold-outs in that order.
//!
//! [`ChoiceSet`] is what an export writes into the package: the file's
//! options only (the default), named options, or all options of the sex.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;

use super::face_controls::{customizer_features, field, flag, items, name_key, slot_of, text};

/// Which options an export writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceSetKind {
    /// The options the file uses (no others).
    #[default]
    File,
    /// The file's, and the options named in [`ChoiceSet::styles`].
    Selected,
    /// Every option of the character's sex.
    All,
}

impl std::str::FromStr for ChoiceSetKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "file" => Ok(Self::File),
            "selected" => Ok(Self::Selected),
            "all" => Ok(Self::All),
            _ => Err(format!("{s:?}: use file, selected or all")),
        }
    }
}

/// The options an export writes into the package (`character build --choices`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceSet {
    pub set: ChoiceSetKind,
    /// The option ids of [`ChoiceSetKind::Selected`] (any case), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<String>,
}

impl ChoiceSet {
    /// The set of `--choices kind` and `--style` ids (trimmed, lower case,
    /// sorted, once each).
    pub fn of(kind: ChoiceSetKind, styles: &[String]) -> Self {
        let mut styles: Vec<String> = styles.iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
        styles.sort();
        styles.dedup();
        Self { set: kind, styles }
    }

    /// Whether the set writes option `id` (besides the file's own).
    pub fn wants(&self, id: &str) -> bool {
        match self.set {
            ChoiceSetKind::File => false,
            ChoiceSetKind::All => !id.is_empty(),
            ChoiceSetKind::Selected => self.styles.iter().any(|s| s.eq_ignore_ascii_case(id)),
        }
    }
}

/// A customizer feature that selects an item on a port.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemFeature {
    /// The feature's `idString`.
    pub id: String,
    pub label: String,
    /// `itemType`: the `AttachDef.Type` of its items.
    pub item_type: String,
    /// The tags each option must have (`requiredTags` and the customizer's `featureItemTags`).
    pub tags: Vec<String>,
    /// The CHF port of the items (`Hair_ItemPort`).
    pub port: String,
    /// The CHF material slot of the port.
    pub slot: u32,
    /// Ports whose material follows the choice (`linkedItemPortNames`).
    pub linked_ports: Vec<String>,
    /// "None" is an option (`addEmptyEntry`).
    pub empty: bool,
    /// The feature's id and its sub-features' ([`feature_parts`]).
    pub parts: Vec<String>,
}

/// A customizer feature that selects the image of a texture slot.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternFeature {
    pub id: String,
    pub label: String,
    /// The CHF material slot it edits.
    pub slot: u32,
    /// `TexSlotN`.
    pub texture_slot: String,
    /// `subMaterialsToEdit`.
    pub submaterials: Vec<u32>,
    /// Field name (`numTilesU`) to the shader parameter it sets (`Makeup2NumTilesU`).
    pub params: BTreeMap<String, String>,
    pub options: Vec<PatternOption>,
    /// The feature's id and its sub-features' ([`feature_parts`]).
    pub parts: Vec<String>,
}

/// One image of a pattern feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternOption {
    /// The image's file stem in lower case; empty for "none".
    pub id: String,
    /// DataCore path of the image; empty for "none".
    pub texture: String,
    /// The record's integer fields (`numTilesU` = 8).
    pub values: BTreeMap<String, i32>,
}

/// The choices of the game's character customizer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    pub items: Vec<ItemFeature>,
    pub patterns: Vec<PatternFeature>,
    /// Each feature id (top features and sub-features, depth first, not the
    /// dev-mode ones) to its place in the customizer: the `order` of a panel
    /// group (WOR-1703).
    pub order: HashMap<String, usize>,
}

fn enum_text<'a>(v: &Value<'a>, name: &str) -> Option<&'a str> {
    match field(v, name)? {
        Value::Enum(s) | Value::String(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn int(v: &Value) -> Option<i32> {
    match v {
        Value::Int8(n) => Some((*n).into()),
        Value::Int16(n) => Some((*n).into()),
        Value::Int32(n) => Some(*n),
        Value::UInt8(n) => Some((*n).into()),
        Value::UInt16(n) => Some((*n).into()),
        _ => None,
    }
}

fn strings(v: &Value, name: &str) -> Vec<String> {
    items(v, name).iter().filter_map(|s| if let Value::String(s) = s { Some((*s).to_owned()) } else { None }).collect()
}

/// `MakeupSlot2` → `Makeup_2`, `TattooSlot1` → `Tattoo`: the presets'
/// texture slot (`TexSlotN`) whose `debugName`, with no `_`, is the slot's
/// name with no `Slot` (a name with no number is the first). `textures`: the
/// material slot's exported texture slots, to their `debugName`.
pub fn preset_texture<'t>(slot: &str, textures: &'t BTreeMap<String, String>) -> Option<(&'t str, &'t str)> {
    let wanted = slot.replacen("Slot", "", 1).to_ascii_lowercase();
    textures.iter().map(|(t, n)| (t.as_str(), n.as_str())).find(|(_, name)| {
        let key = name.replace('_', "").to_ascii_lowercase();
        !key.is_empty() && (key == wanted || format!("{key}1") == wanted)
    })
}

/// `field` (`numTilesU`) as the suffix of its shader parameter (`NumTilesU`).
fn param_suffix(field: &str) -> String {
    let mut chars = field.chars();
    chars.next().map(|c| c.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
}

/// The label of a feature: its localized name, else its `debugName`.
fn label(feature: &Value, localization: &HashMap<String, String>) -> String {
    name_key(feature)
        .and_then(|k| super::catalogue::localized(&k, localization))
        .or_else(|| text(feature, "debugName").map(str::to_owned))
        .unwrap_or_else(|| super::face_controls::id_of(feature))
}

/// The item feature of `feature`, if it is one.
fn item_feature(feature: &Value, feature_tags: &[String], localization: &HashMap<String, String>) -> Option<ItemFeature> {
    let item_type = enum_text(feature, "itemType")?;
    let material = field(feature, "materialParams")?;
    let attachment = text(material, "attachmentName")?;
    const SKIN_PORT: &str = "_skinitemport";
    let lower = attachment.to_ascii_lowercase();
    let Some(cut) = lower.strip_suffix(SKIN_PORT).map(str::len) else {
        log::warn!("customizer item feature {}: attachment {attachment} is not a skin item port", super::face_controls::id_of(feature));
        return None;
    };
    let mut tags: Vec<String> = text(feature, "requiredTags").unwrap_or_default().split_whitespace().map(str::to_owned).collect();
    tags.extend(feature_tags.iter().cloned());
    Some(ItemFeature {
        id: super::face_controls::id_of(feature),
        label: label(feature, localization),
        item_type: item_type.to_owned(),
        tags,
        port: attachment[..cut].to_owned(),
        slot: slot_of(Some(material))?,
        linked_ports: strings(feature, "linkedItemPortNames"),
        empty: flag(feature, "addEmptyEntry"),
        parts: feature_parts(feature),
    })
}

/// The pattern feature of `feature`, if it is one whose texture slot the
/// presets export (`textures`, `exported`: [`super::customization`]).
fn pattern_feature(
    feature: &Value,
    textures: &HashMap<u32, BTreeMap<String, String>>,
    exported: &HashMap<u32, BTreeSet<String>>,
    localization: &HashMap<String, String>,
) -> Option<PatternFeature> {
    let list = field(feature, "textures")?;
    let id = super::face_controls::id_of(feature);
    let slot = slot_of(field(feature, "materialParams"))?;
    let slot_textures = textures.get(&slot)?;
    let (texture_slot, name) = match enum_text(feature, "textureSlot").and_then(|s| s.strip_prefix("SLOT")?.parse::<u32>().ok()) {
        Some(n) => {
            let t = format!("TexSlot{n}");
            let name = slot_textures.get(&t)?.clone();
            (t, name)
        }
        None => {
            let (t, n) = preset_texture(enum_text(feature, "slot")?, slot_textures)?;
            (t.to_owned(), n.to_owned())
        }
    };
    let layer = name.replace('_', "");
    let options: Vec<PatternOption> = items(list, "textures")
        .iter()
        .map(|t| {
            let texture = text(t, "texturePath").unwrap_or_default().replace('\\', "/");
            let id = texture.rsplit('/').next().unwrap_or_default().split('.').next().unwrap_or_default().to_ascii_lowercase();
            let values = match t {
                Value::Object { fields, .. } => fields.iter().filter_map(|(k, v)| Some(((*k).to_owned(), int(v)?))).collect(),
                _ => BTreeMap::new(),
            };
            PatternOption { id, texture, values }
        })
        .collect();
    if options.iter().all(|o| o.texture.is_empty()) {
        return None;
    }
    let names = exported.get(&slot);
    let params = options
        .iter()
        .flat_map(|o| o.values.keys())
        .map(|f| (f.clone(), format!("{layer}{}", param_suffix(f))))
        .filter(|(_, p)| names.is_some_and(|n| n.contains(p)))
        .collect();
    Some(PatternFeature {
        id,
        label: label(feature, localization),
        slot,
        texture_slot,
        submaterials: items(feature, "subMaterialsToEdit").iter().filter_map(int).filter_map(|n| u32::try_from(n).ok()).collect(),
        params,
        options,
        parts: feature_parts(feature),
    })
}

/// The id of `feature` and of each of its sub-features (depth first, not
/// the dev-mode ones): a choice's row goes in the panel group of the first
/// of them that holds controls (a makeup select's `..._shaderEdit`).
fn feature_parts(feature: &Value) -> Vec<String> {
    let mut out = vec![super::face_controls::id_of(feature)];
    for sub in items(feature, "subFeatures").iter().filter(|s| !flag(s, "devModeOnly")) {
        out.extend(feature_parts(sub));
    }
    out
}

fn walk(
    feature: &Value,
    cx: &(&[String], &HashMap<u32, BTreeMap<String, String>>, &HashMap<u32, BTreeSet<String>>, &HashMap<String, String>),
    out: &mut Choices,
) {
    if flag(feature, "devModeOnly") {
        return;
    }
    let (tags, textures, exported, localization) = *cx;
    if let Some(item) = item_feature(feature, tags, localization) {
        if !out.items.iter().any(|i| i.id == item.id) {
            out.items.push(item);
        }
    } else if let Some(pattern) = pattern_feature(feature, textures, exported, localization)
        && !out.patterns.iter().any(|p| p.id == pattern.id)
    {
        out.patterns.push(pattern);
    }
    for sub in items(feature, "subFeatures") {
        walk(sub, cx, out);
    }
}

/// The `featureItemTags` of the customizer components.
fn feature_item_tags(db: &Database) -> Vec<String> {
    let Some(sid) = db.struct_id("EntityClassDefinition") else { return Vec::new() };
    let Ok(path) = db.compile_path::<Value>(sid, "Components[EntityComponentCharacterCustomizerParams].featureItemTags") else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for record in db.records_of_type(sid) {
        for v in db.query::<Value>(&path, record).unwrap_or_default() {
            let list = match &v {
                Value::Array(items) => items.iter().collect::<Vec<_>>(),
                other => vec![other],
            };
            for tag in list {
                if let Value::String(t) = tag
                    && !out.iter().any(|o| o == t)
                {
                    out.push((*t).to_owned());
                }
            }
        }
    }
    out
}

/// The choices of the game's character customizer, in its order.
/// `textures` and `exported`: the texture slots and parameters that the
/// serialization presets export for each CHF material slot.
pub fn customizer_choices(
    db: &Database,
    textures: &HashMap<u32, BTreeMap<String, String>>,
    exported: &HashMap<u32, BTreeSet<String>>,
    localization: &HashMap<String, String>,
) -> Choices {
    let tags = feature_item_tags(db);
    let mut out = Choices::default();
    let cx = (tags.as_slice(), textures, exported, localization);
    for feature in customizer_features(db) {
        walk(&feature, &cx, &mut out);
        if !flag(&feature, "devModeOnly") {
            for id in feature_parts(&feature) {
                let next = out.order.len();
                out.order.entry(id).or_insert(next);
            }
        }
    }
    out
}

/// The item records of each `AttachDef.Type`, with their `AttachDef.Tags`.
pub struct ItemTypes<'d> {
    by_type: HashMap<String, Vec<(&'d Record, Vec<String>)>>,
}

impl<'d> ItemTypes<'d> {
    /// Each entity's `AttachDef` `Type` and `Tags`, read as the two fields.
    /// Not the whole `AttachDef` of every entity (WOR-1984): that took
    /// seconds, and dropped each entity whose `AttachDef` did not
    /// materialize (some armour).
    pub fn load(db: &'d Database) -> Self {
        let mut by_type: HashMap<String, Vec<(&'d Record, Vec<String>)>> = HashMap::new();
        let def = "Components[SAttachableComponentParams].AttachDef";
        if let Some(sid) = db.struct_id("EntityClassDefinition")
            && let Ok(type_path) = db.compile_path::<Value>(sid, &format!("{def}.Type"))
            && let Ok(tags_path) = db.compile_path::<Value>(sid, &format!("{def}.Tags"))
        {
            let scalar = |v: &Value<'d>| match v {
                Value::Enum(s) | Value::String(s) if !s.is_empty() => Some(*s),
                _ => None,
            };
            for record in db.records_of_type(sid) {
                let types = db.query::<Value>(&type_path, record).unwrap_or_default();
                let tags = db.query::<Value>(&tags_path, record).unwrap_or_default();
                for (i, t) in types.iter().enumerate() {
                    let Some(t) = scalar(t) else { continue };
                    let tags = tags.get(i).and_then(scalar).unwrap_or_default().split_whitespace().map(str::to_owned).collect();
                    by_type.entry(t.to_ascii_lowercase()).or_default().push((record, tags));
                }
            }
        }
        Self { by_type }
    }
}

/// One option of an item feature.
#[derive(Debug, Clone)]
pub struct ItemOption<'d> {
    /// The record's class name (`hair_33`).
    pub id: String,
    /// Its display name, else the class name.
    pub label: String,
    pub record: &'d Record,
}

/// The class name of `record`.
pub fn class_name<'d>(db: &'d Database, record: &Record) -> &'d str {
    let name = db.resolve_string2(record.name_offset);
    name.rsplit('.').next().unwrap_or(name)
}

/// The options of `feature` for `gender` (`Male` / `Female`), by class name.
pub fn item_options<'d>(
    db: &'d Database,
    types: &ItemTypes<'d>,
    feature: &ItemFeature,
    gender: &str,
    localization: &HashMap<String, String>,
) -> Vec<ItemOption<'d>> {
    let index = EntityIndex::new(db);
    let mut out: Vec<ItemOption<'d>> = types
        .by_type
        .get(&feature.item_type.to_ascii_lowercase())
        .into_iter()
        .flatten()
        .filter(|(_, tags)| feature.tags.iter().all(|t| tags.iter().any(|o| o.eq_ignore_ascii_case(t))))
        .filter(|(record, _)| super::items::head_item(db, &index, &feature.port, record, gender, &[gender.to_owned()]).is_some())
        .map(|(record, _)| {
            let id = class_name(db, record).to_owned();
            let label = super::catalogue::display_name(db, record, localization).unwrap_or_else(|| id.clone());
            ItemOption { id, label, record }
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id.eq_ignore_ascii_case(&b.id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_set_parses_and_selects() {
        assert_eq!("ALL".parse::<ChoiceSetKind>(), Ok(ChoiceSetKind::All));
        assert!("some".parse::<ChoiceSetKind>().is_err());
        let file = ChoiceSet::default();
        assert!(!file.wants("test_a"));
        let all = ChoiceSet { set: ChoiceSetKind::All, styles: Vec::new() };
        assert!(all.wants("test_a") && !all.wants(""));
        let some = ChoiceSet { set: ChoiceSetKind::Selected, styles: vec!["Test_A".into()] };
        assert!(some.wants("test_a") && !some.wants("test_b"));
        // The default set is not written: old build records read as the default.
        assert_eq!(serde_json::to_value(&file).unwrap(), serde_json::json!({"set": "file"}));
    }

    #[test]
    fn a_select_slot_names_its_preset_texture() {
        // Synthetic preset names and slot numbers.
        let textures: BTreeMap<String, String> =
            [("TexSlot3", "Layer_1"), ("TexSlot4", "Layer_2"), ("TexSlot7", "Mark")].map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        assert_eq!(preset_texture("LayerSlot2", &textures), Some(("TexSlot4", "Layer_2")));
        assert_eq!(preset_texture("MarkSlot1", &textures), Some(("TexSlot7", "Mark")));
        assert_eq!(preset_texture("MarkSlot2", &textures), None);
        assert_eq!(param_suffix("numTilesU"), "NumTilesU");
    }
}
