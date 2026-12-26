//! The face choices in a character package (WOR-1671): which options an
//! export writes, and the `character.choices` block of `scene.json`
//! (`docs/decomposed-export-contract.md`, "Character choices").
//!
//! [`plan_items`] gives, for each item feature of [`super::choices`], the
//! file's option and the options of the [`ChoiceSet`]. Each option that is
//! not the file's becomes extra head items ([`ItemSlot::extra_items`]) on the
//! feature's port, in the tag context of the file with that option in place
//! of the file's item: they are fitted to the face as the file's items are.
//! [`ItemSlot::linked`] finds the material that each linked port (the scalp)
//! takes with each option, by the linked item's `materialVariants`.
//!
//! [`item_block`] and [`pattern_block`] write the block: each slot with its
//! options, which is the file's (`current`), and for each written option its
//! package objects (items) or its image and tile values (patterns). An
//! option of DataCore that the set does not write is listed with
//! `exported: false`. [`place_in_groups`] gives each slot its panel group:
//! the control group of its feature or of a sub-feature. [`choices_block`]
//! makes the whole block; [`option_ports`] gives the ports of the options'
//! parts, and [`linked_materials`] what the linked ports can take. [`stamp_order`] gives each control and slot the customizer place of
//! its panel group (`order`), so the panel shows the game's order.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};
use starbreaker_chf::ItemPort;
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::material_variants::{item_tags, material_node, published_tags};
use starbreaker_datacore::types::Record;

use super::choices::{ChoiceSet, Choices, ItemFeature, ItemOption, ItemTypes, PatternFeature, class_name, item_options};
use super::customization::CustomizedMaterial;
use super::face_controls::ControlSet;
use super::items::{HeadItem, chf_items, head_item};
use super::part_source::geometry_path;
use super::shared::CharacterPart;

/// One option of an item slot in the package.
pub struct SlotOption<'d> {
    pub option: ItemOption<'d>,
    /// The option's head item (`None`: not written, or the file's own).
    pub item: Option<HeadItem>,
    /// For each linked port, the `.mtl` it takes with this option.
    pub linked: Vec<(String, String)>,
}

/// An item feature with the options the package writes.
pub struct ItemSlot<'d> {
    pub feature: ItemFeature,
    /// The class of the file's item on the port (empty: none).
    pub current: String,
    /// The geometry of the file's item and its head wear meshes (DataCore paths, lower case).
    pub current_geometry: Vec<String>,
    pub options: Vec<SlotOption<'d>>,
}

impl ItemSlot<'_> {
    /// The head items to export besides the file's.
    pub fn extra_items(&self) -> impl Iterator<Item = &HeadItem> {
        self.options.iter().filter_map(|o| o.item.as_ref())
    }
}

fn lower_path(p: &str) -> String {
    geometry_path(p).to_lowercase()
}

/// The geometry of a head item: its own and each head wear mesh, lower case.
pub fn item_geometry(item: &HeadItem) -> Vec<String> {
    std::iter::once(item.geometry.as_str())
        .chain(item.choices.iter().map(|c| c.geometry.as_str()))
        .filter(|g| !g.is_empty())
        .map(lower_path)
        .collect()
}

/// The item slots of `features` for the character `root` of `gender`, with
/// the options of `set`.
pub fn plan_items<'d>(
    db: &'d Database,
    features: &[ItemFeature],
    root: &ItemPort,
    gender: &str,
    set: &ChoiceSet,
    localization: &HashMap<String, String>,
) -> Vec<ItemSlot<'d>> {
    let types = ItemTypes::load(db);
    let index = EntityIndex::new(db);
    let (ports, _) = chf_items(db, root, gender);
    let on_port = |port: &str| ports.iter().find(|(p, _)| p.name.to_string().eq_ignore_ascii_case(port)).map(|(_, r)| *r);
    let mut out = Vec::new();
    for feature in features {
        let file_record = on_port(&feature.port);
        // The tag context with the option in place of the file's item.
        let others: Vec<String> = std::iter::once(gender.to_owned())
            .chain(
                ports
                    .iter()
                    .filter(|(p, _)| !p.name.to_string().eq_ignore_ascii_case(&feature.port))
                    .flat_map(|(_, r)| published_tags(&item_tags(db, r))),
            )
            .collect();
        let context = |record: &Record| -> Vec<String> {
            others.iter().cloned().chain(published_tags(&item_tags(db, record))).collect()
        };
        let current = file_record.map(|r| class_name(db, r).to_owned()).unwrap_or_default();
        let current_geometry = file_record
            .and_then(|r| head_item(db, &index, &feature.port, r, gender, &context(r)))
            .map(|i| item_geometry(&i))
            .unwrap_or_default();
        let mut list = item_options(db, &types, feature, gender, localization);
        // The file's item is an option even when the customizer would not offer it.
        if let Some(record) = file_record
            && !list.iter().any(|o| o.id.eq_ignore_ascii_case(&current))
        {
            list.insert(0, ItemOption { id: current.clone(), label: current.clone(), record });
        }
        let options = list
            .into_iter()
            .map(|option| {
                let is_file = option.id.eq_ignore_ascii_case(&current);
                let written = is_file || set.wants(&option.id);
                let tags = context(option.record);
                let item = (written && !is_file)
                    .then(|| head_item(db, &index, &feature.port, option.record, gender, &tags))
                    .flatten();
                let linked = if written {
                    feature
                        .linked_ports
                        .iter()
                        .filter_map(|port| {
                            let node = material_node(db, on_port(port)?)?;
                            Some((port.clone(), node.resolve(&tags)?.to_owned()))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                SlotOption { option, item, linked }
            })
            .collect();
        out.push(ItemSlot { feature: feature.clone(), current, current_geometry, options });
    }
    out
}

/// What [`item_block`] needs to know of the package's parts.
pub(crate) struct PartsView<'a> {
    pub parts: &'a [CharacterPart],
    /// Each part's `.mtl` before the CHF merge (the source path, lower case).
    pub source_mtl: &'a [Option<String>],
    /// The head items on each port: (port, geometry, lower case).
    pub port_geometry: &'a [(String, String)],
}

impl PartsView<'_> {
    fn names_of(&self, geometry: &[String]) -> Vec<String> {
        self.parts.iter().filter(|p| geometry.contains(&lower_path(&p.source.skin_path))).map(|p| p.name.clone()).collect()
    }

    fn port_objects(&self, port: &str) -> Vec<String> {
        let geometry: Vec<String> =
            self.port_geometry.iter().filter(|(p, _)| p.eq_ignore_ascii_case(port)).map(|(_, g)| g.clone()).collect();
        self.names_of(&geometry)
    }

    /// A part drawn with `mtl` (before the merge), not one of `except`.
    fn part_with_mtl(&self, mtl: &str, except: &[String]) -> Option<String> {
        let mtl = lower_path(mtl);
        self.parts
            .iter()
            .zip(self.source_mtl)
            .find(|(p, m)| !except.contains(&p.name) && m.as_deref().is_some_and(|m| lower_path(m) == mtl))
            .map(|(p, _)| p.name.clone())
    }
}

/// The `slots` entries of the item features.
pub(crate) fn item_block(slots: &[ItemSlot<'_>], view: &PartsView<'_>) -> Vec<Value> {
    slots
        .iter()
        .filter(|slot| !slot.options.is_empty())
        .map(|slot| {
            let mut options = Vec::new();
            if slot.feature.empty {
                options.push(json!({"id": "", "label": "", "exported": true, "objects": []}));
            }
            for o in &slot.options {
                let is_file = o.option.id.eq_ignore_ascii_case(&slot.current);
                let geometry = match (&o.item, is_file) {
                    (_, true) => slot.current_geometry.clone(),
                    (Some(item), false) => item_geometry(item),
                    (None, false) => Vec::new(),
                };
                let objects = view.names_of(&geometry);
                let exported = !objects.is_empty();
                let mut entry = json!({"id": o.option.id, "label": o.option.label, "exported": exported});
                if exported {
                    entry["objects"] = json!(objects);
                    let linked: Vec<Value> = o
                        .linked
                        .iter()
                        .filter_map(|(port, mtl)| {
                            let targets = view.port_objects(port);
                            let from = view.part_with_mtl(mtl, &targets);
                            if from.is_none() {
                                log::warn!("choice {}: no part of the package has {mtl} for {port}", o.option.id);
                            }
                            Some(json!({"port": port, "objects": targets, "material_from": from?}))
                        })
                        .collect();
                    if !linked.is_empty() {
                        entry["linked"] = json!(linked);
                    }
                }
                options.push(entry);
            }
            json!({
                "id": slot.feature.id,
                "kind": "item",
                "label": slot.feature.label,
                "port": slot.feature.port,
                "current": slot.current,
                "options": options,
            })
        })
        .collect()
}

/// A path for comparing texture paths: lower case, `/`, no `Data/`, no extension.
fn texture_key(path: &str) -> String {
    let p = path.replace('\\', "/").to_lowercase();
    let p = p.strip_prefix("data/").unwrap_or(&p);
    p.rsplit_once('.').map(|(a, _)| a.to_owned()).unwrap_or_else(|| p.to_owned())
}

/// The file's image in a pattern feature's texture slot, if it has one.
pub fn file_texture(feature: &PatternFeature, customization: &[CustomizedMaterial]) -> Option<String> {
    customization
        .iter()
        .filter(|m| m.slot == feature.slot)
        .flat_map(|m| m.submaterials.iter())
        .find_map(|s| s.textures.get(&feature.texture_slot).cloned())
}

/// The tile values (`numTilesU`, `offsetV`, …) are integers, which the
/// translated graph folds: a pattern choice cannot change them after export.
/// A slot with no image in the file draws nothing whatever they are, so its
/// material takes the values that the slot's images share: then each of them
/// is an image swap. The CHF stores such an integer as a colour (its value in
/// the red byte, [`super::material_overrides::shader_colour`]); so does this.
/// Images whose values differ (none in the game data today) keep the file's,
/// and [`pattern_block`] does not offer them.
pub fn fill_empty_pattern_tiles(features: &[PatternFeature], customization: &mut [CustomizedMaterial]) {
    for feature in features.iter().filter(|f| !f.params.is_empty()) {
        if file_texture(feature, customization).is_some() {
            continue;
        }
        let images: Vec<&BTreeMap<String, i32>> = feature.options.iter().filter(|o| !o.texture.is_empty()).map(|o| &o.values).collect();
        for (field, parameter) in &feature.params {
            let values: BTreeSet<i32> = images.iter().filter_map(|v| v.get(field).copied()).collect();
            let [value] = values.into_iter().collect::<Vec<_>>()[..] else {
                log::warn!("pattern {}: its images do not share {field}; the file's value stays", feature.id);
                continue;
            };
            for sub in customization.iter_mut().filter(|m| m.slot == feature.slot).flat_map(|m| m.submaterials.iter_mut()) {
                sub.colors.insert(parameter.clone(), [value as f32 / 255.0, 0.0, 0.0, 0.0]);
            }
        }
    }
}

/// The tile values of a pattern feature's material slot in the file (after
/// [`fill_empty_pattern_tiles`]), by shader parameter.
pub fn slot_tiles(feature: &PatternFeature, customization: &[CustomizedMaterial]) -> BTreeMap<String, i32> {
    customization
        .iter()
        .filter(|m| m.slot == feature.slot)
        .flat_map(|m| m.submaterials.iter())
        .flat_map(|s| s.colors.iter())
        .filter(|(k, _)| feature.params.values().any(|p| p == *k))
        .map(|(k, c)| (k.clone(), (c[0] * 255.0).round() as i32))
        .collect()
}

/// The `slots` entry of a pattern feature. `targets`: the materials whose
/// texture slot it fills (as `character.controls` targets); `image`: the
/// package PNG of a DataCore image, if it was written; `file`: the file's
/// image in the slot; `tiles`: the material's tile values ([`slot_tiles`]).
pub fn pattern_block(
    feature: &PatternFeature,
    set: &ChoiceSet,
    targets: Value,
    file: Option<&str>,
    tiles: &BTreeMap<String, i32>,
    image: &mut dyn FnMut(&str) -> Option<String>,
) -> Value {
    let file_key = file.map(texture_key);
    let current = match &file_key {
        Some(key) => feature.options.iter().find(|o| !o.texture.is_empty() && texture_key(&o.texture) == *key).map(|o| o.id.clone()),
        None => feature.options.iter().find(|o| o.texture.is_empty()).map(|o| o.id.clone()),
    };
    let mut options = Vec::new();
    for o in &feature.options {
        let is_file = current.as_deref() == Some(o.id.as_str());
        let values: BTreeMap<String, i32> = feature.params.iter().filter_map(|(f, p)| Some((p.clone(), *o.values.get(f)?))).collect();
        let fits = o.texture.is_empty() || is_file || values.iter().all(|(p, v)| tiles.get(p).is_none_or(|t| t == v));
        let wanted = is_file || o.texture.is_empty() || set.wants(&o.id);
        let png = if wanted && fits && !o.texture.is_empty() { image(&o.texture) } else { None };
        let exported = o.texture.is_empty() || png.is_some();
        let mut entry = json!({"id": o.id, "label": o.id, "exported": exported, "values": values});
        if exported {
            entry["image"] = json!(png);
        } else if !fits {
            entry["reason"] = json!("its tile values are not the material's");
        }
        options.push(entry);
    }
    // A file image that is not in the list: its own option, with the file's tile values.
    let current = match (current, file) {
        (Some(id), _) => id,
        (None, Some(path)) => {
            let id = texture_key(path).rsplit('/').next().unwrap_or_default().to_owned();
            let png = image(path);
            options.push(json!({"id": id, "label": id, "exported": png.is_some(), "image": png, "values": {}}));
            id
        }
        (None, None) => String::new(),
    };
    json!({
        "id": feature.id,
        "kind": "pattern",
        "label": feature.label,
        "input": feature.texture_slot,
        "targets": targets,
        "current": current,
        "options": options,
    })
}

/// The port and geometry of each extra option of `slots`: a part with that
/// geometry takes the port's CHF material slot.
pub(crate) fn option_ports(slots: &[ItemSlot<'_>]) -> Vec<(String, Vec<String>)> {
    slots
        .iter()
        .map(|slot| (slot.feature.port.clone(), slot.extra_items().flat_map(item_geometry).collect::<Vec<_>>()))
        .filter(|(_, geometry)| !geometry.is_empty())
        .collect()
}

/// The `.mtl` that each linked port takes with an option of `slots` that the package has.
pub(crate) fn linked_materials(slots: &[ItemSlot<'_>]) -> Vec<(String, String)> {
    slots.iter().flat_map(|slot| &slot.options).flat_map(|option| option.linked.iter().cloned()).collect()
}

/// The `character.choices` block: the choice set, the item slots
/// (`item_slots`, [`item_block`]), then a pattern slot for each pattern
/// feature that edits a material of the package ([`pattern_block`];
/// `image` writes an option's image and gives its package path), each slot
/// in its panel group ([`place_in_groups`], by the `controls` block).
#[allow(clippy::too_many_arguments)]
pub(crate) fn choices_block(
    defs: &Choices,
    set: &ChoiceSet,
    mut slots: Vec<Value>,
    controls: &ControlSet,
    controls_json: &Value,
    customization: &[CustomizedMaterial],
    image: &mut dyn FnMut(&str) -> Option<String>,
) -> Value {
    for feature in &defs.patterns {
        let targets = controls.texture_targets(feature.slot, &feature.texture_slot, &feature.submaterials);
        if targets.as_array().is_none_or(|t| t.is_empty()) {
            continue;
        }
        let file = file_texture(feature, customization);
        let tiles = slot_tiles(feature, customization);
        slots.push(pattern_block(feature, set, targets, file.as_deref(), &tiles, image));
    }
    let groups: Vec<&str> = controls_json.as_array().into_iter().flatten().filter_map(|c| c["group"].as_str()).collect();
    place_in_groups(&mut slots, defs, &groups);
    let mut block = serde_json::to_value(set).expect("serialize choice set");
    block["slots"] = json!(slots);
    block
}

/// Set the panel group of each choice slot (`group`): the first control
/// group (`groups`, the `controls` block's) that is the slot's feature or one
/// of its sub-features, else the slot's own id (its own fold-out).
pub(crate) fn place_in_groups(slots: &mut [Value], choices: &Choices, groups: &[&str]) {
    for slot in slots {
        let id = slot["id"].as_str().unwrap_or_default().to_owned();
        let parts = choices
            .items
            .iter()
            .find(|f| f.id == id)
            .map(|f| &f.parts)
            .or_else(|| choices.patterns.iter().find(|f| f.id == id).map(|f| &f.parts));
        let group = parts.and_then(|parts| parts.iter().find(|p| groups.contains(&p.as_str()))).cloned().unwrap_or(id);
        slot["group"] = json!(group);
    }
}

/// Set `order` on each entry of `entries` (the `controls` block or the
/// choices' `slots`) whose `group` is a customizer feature ([`Choices::order`]).
/// A group that is not a feature (a pattern control's `pattern/<slot>`) has none.
pub(crate) fn stamp_order(entries: &mut Value, choices: &Choices) {
    for entry in entries.as_array_mut().into_iter().flatten() {
        if let Some(&order) = entry["group"].as_str().and_then(|g| choices.order.get(g)) {
            entry["order"] = json!(order);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::choices::{ChoiceSetKind, PatternOption};

    fn feature() -> PatternFeature {
        // Synthetic ids, paths and values, not game data.
        let option = |id: &str, tex: &str, v: i32| PatternOption {
            id: id.into(),
            texture: tex.into(),
            values: [("numTilesV".to_owned(), v)].into(),
        };
        PatternFeature {
            id: "TestLayer".into(),
            label: "Test layer".into(),
            slot: 7,
            texture_slot: "TexSlot3".into(),
            submaterials: vec![0],
            params: [("numTilesV".to_owned(), "Test1NumTilesV".to_owned())].into(),
            options: vec![option("", "", 8), option("test_a", "Objects/test/test_a.tif", 4), option("test_b", "Objects/test/test_b.tif", 2)],
            parts: vec!["TestLayer".into(), "TestLayer_edit".into()],
        }
    }

    #[test]
    fn a_slot_goes_in_the_control_group_of_its_feature_or_a_sub_feature() {
        let choices = Choices { items: Vec::new(), patterns: vec![feature()], order: HashMap::new() };
        let mut slots = vec![json!({"id": "TestLayer"}), json!({"id": "TestOther"})];
        place_in_groups(&mut slots, &choices, &["TestGroup", "TestLayer_edit"]);
        assert_eq!(slots[0]["group"], "TestLayer_edit", "the group of its sub-feature");
        assert_eq!(slots[1]["group"], "TestOther", "no control group: its own");
    }

    #[test]
    fn each_entry_takes_the_customizer_place_of_its_group() {
        let choices = Choices { order: [("TestHair".to_owned(), 0), ("TestDye".to_owned(), 3)].into(), ..Default::default() };
        let mut entries = json!([{"group": "TestDye"}, {"group": "TestHair"}, {"group": "pattern/Test"}]);
        stamp_order(&mut entries, &choices);
        assert_eq!(entries[0]["order"], 3);
        assert_eq!(entries[1]["order"], 0);
        assert!(entries[2].get("order").is_none(), "not a feature: no place");
    }

    #[test]
    fn a_pattern_slot_writes_the_file_option_and_the_set() {
        let f = feature();
        let mut asked = Vec::new();
        let mut image = |p: &str| {
            asked.push(p.to_owned());
            Some(format!("Data/{p}.png"))
        };
        let file = ChoiceSet::default();
        let none = BTreeMap::new();
        let block = pattern_block(&f, &file, json!([]), Some(r"Data\Objects\test\TEST_A.dds"), &none, &mut image);
        assert_eq!(block["current"], "test_a", "the file's image, matched with no case, prefix or extension");
        assert_eq!(block["options"][1]["values"], json!({"Test1NumTilesV": 4}));
        assert_eq!(block["options"][2]["exported"], false, "the file set writes no other image");
        assert_eq!(asked, ["Objects/test/test_a.tif"]);
        let all = ChoiceSet { set: ChoiceSetKind::All, styles: Vec::new() };
        let block = pattern_block(&f, &all, json!([]), None, &none, &mut |p: &str| Some(p.to_owned()));
        assert_eq!(block["current"], "", "no image in the file: the empty option");
        assert_eq!(block["options"][2]["exported"], true);
        // An image whose tile values the material does not have is not offered.
        let tiles: BTreeMap<String, i32> = [("Test1NumTilesV".to_owned(), 4)].into();
        let block = pattern_block(&f, &all, json!([]), None, &tiles, &mut |p: &str| Some(p.to_owned()));
        assert_eq!((block["options"][1]["exported"].clone(), block["options"][2]["exported"].clone()), (json!(true), json!(false)));
        assert!(block["options"][2]["reason"].is_string());
        let block = pattern_block(&f, &file, json!([]), Some("Objects/test/other.tif"), &none, &mut |p: &str| Some(p.to_owned()));
        assert_eq!(block["current"], "other", "an image that is not in the list is its own option");
    }

    #[test]
    fn an_empty_slot_takes_the_tile_values_its_images_share() {
        let f = feature();
        let material = |textures: &[(&str, &str)]| CustomizedMaterial {
            name: "Test".into(),
            slot: 7,
            mtl_path: None,
            applies_to: None,
            submaterials: vec![super::super::customization::CustomizedSubmaterial {
                name: "test".into(),
                textures: textures.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect(),
                params: Default::default(),
                colors: [("Test1NumTilesV".to_owned(), [8.0 / 255.0, 0.0, 0.0, 0.0])].into(),
            }],
        };
        // The two images differ (4, 2): the file's value stays.
        let mut c = [material(&[])];
        fill_empty_pattern_tiles(std::slice::from_ref(&f), &mut c);
        assert_eq!(slot_tiles(&f, &c)["Test1NumTilesV"], 8);
        // Images that share a value: the empty slot takes it.
        let mut same = f.clone();
        same.options[2].values.insert("numTilesV".into(), 4);
        fill_empty_pattern_tiles(std::slice::from_ref(&same), &mut c);
        assert_eq!(slot_tiles(&same, &c)["Test1NumTilesV"], 4);
        // A slot with an image keeps the file's values.
        let mut filled = [material(&[("TexSlot3", "Objects/test/test_b.tif")])];
        fill_empty_pattern_tiles(std::slice::from_ref(&same), &mut filled);
        assert_eq!(slot_tiles(&same, &filled)["Test1NumTilesV"], 8);
    }
}
