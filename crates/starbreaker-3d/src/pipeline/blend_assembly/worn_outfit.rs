//! What the worn outfit and the face options of a character hide in `scene.blend`: [`WornOutfit`].
//!
//! The package keeps the whole body, each worn piece and each option, because a change of the outfit can
//! show them again (WOR-1500). So the file hides what the character does not show now, as the add-on does after a
//! change (`character/armour_scene.py`, `character/choices.py`):
//!
//! - The faces of the covered zones (`outfit`, `covered_zones`) leave each mesh of the item through a modifier
//!   ([`starbreaker_nodes::zones_group`]). The meshes of an item share its group. The name of the group is not the
//!   one that the add-on looks for (the name of the object): it makes a new group and does not change this one,
//!   which another character of the same file can use.
//! - `covered_objects` and the options that are not chosen are hidden in the render and in the view layer. They have
//!   the mark of the add-on, which shows only objects with the mark again.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use starbreaker_blend::dna::layout;
use starbreaker_blend::node_tree::NodeGroup;
use starbreaker_blend::reader::i16_at;
use starbreaker_blend::{build_base, write_block, write_i16, write_ptr, IdPropValue, NodesModifier, PtrAlloc, SDNA_IDX_BASE};
use starbreaker_nodes::{zones_group, HIDE_RENDER};

use super::LinkedMeshInstance;
use crate::error::Error;

/// The mark of an object that the add-on shows again when nothing hides it (`PROP_HIDDEN_BY_OUTFIT`).
const HIDDEN_PROPERTY: &str = "starbreaker_hidden_by_outfit";
/// `BASE_HIDDEN` of `DNA_layer_types.h`: the user hid the object in this view layer.
const BASE_HIDDEN: i16 = 1 << 8;

fn list<'v>(value: &'v Value, key: &str) -> impl Iterator<Item = &'v Value> {
    value[key].as_array().into_iter().flatten()
}

fn names<'v>(value: &'v Value, key: &str) -> impl Iterator<Item = &'v str> {
    list(value, key).filter_map(Value::as_str)
}

/// The default is that of a package with no character.
#[derive(Default)]
pub(super) struct WornOutfit {
    /// Item -> its covered zones, when it has one.
    zones: HashMap<String, Vec<u32>>,
    hidden: HashSet<String>,
    /// Item -> the group of its modifier.
    groups: BTreeMap<String, NodeGroup>,
}

impl WornOutfit {
    /// `scene`: `scene.json`.
    pub(super) fn read(scene: &Value) -> Self {
        let character = &scene["root_entity"]["character"];
        let outfit = &character["outfit"];
        let items = std::iter::once(&outfit["body"]).chain(list(outfit, "pieces"));
        let zones = items.filter_map(|item| {
            let zones: Vec<_> = list(item, "covered_zones").filter_map(|zone| u32::try_from(zone.as_u64()?).ok()).collect();
            Some((item["object"].as_str()?.to_string(), zones)).filter(|(_, zones)| !zones.is_empty())
        });
        let covered: HashSet<_> = names(outfit, "covered_objects").collect();
        let mut hidden = covered.clone();
        for slot in list(&character["choices"], "slots").filter(|slot| slot["kind"] == "item") {
            let chosen = list(slot, "options").find(|option| option["id"] == slot["current"]);
            let shown: HashSet<_> = chosen.into_iter().flat_map(|option| names(option, "objects")).collect();
            hidden.extend(list(slot, "options").flat_map(|option| names(option, "objects")).filter(|name| !shown.contains(name)));
        }
        Self { zones: zones.collect(), hidden: hidden.into_iter().map(str::to_string).collect(), groups: BTreeMap::new() }
    }

    /// The modifier that takes the covered zones out of a mesh object of this instance.
    pub(super) fn modifier(&mut self, ptrs: &mut PtrAlloc, instance: &LinkedMeshInstance) -> Option<NodesModifier> {
        let item = &instance.entity_name;
        let zones = self.zones.get(item)?;
        let group = self.groups.entry(item.clone()).or_insert_with(|| zones_group(ptrs, item, zones)).ptr();
        Some(NodesModifier::new(ptrs, group))
    }

    /// The groups of the modifiers.
    pub(super) fn write_groups(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        self.groups.values().try_for_each(|group| group.write(out)).map_err(|error| Error::Other(format!("covered zones of scene.blend: {error}")))
    }

    pub(super) fn hides(&self, instance: &LinkedMeshInstance) -> bool {
        self.hidden.contains(&instance.entity_name)
    }

    /// The mark, on an object that is hidden.
    pub(super) fn property(&self, instance: &LinkedMeshInstance) -> Option<(String, IdPropValue)> {
        self.hides(instance).then(|| (HIDDEN_PROPERTY.to_string(), IdPropValue::Bool(true)))
    }
}

/// Hide an object in the render. [`ListedBases`] hides it in the viewport.
pub(super) fn hide_in_render(object: &mut [u8]) {
    let flags = layout("Object").offset("restrictflag");
    let old = i16_at(object, flags);
    write_i16(object, flags, old | HIDE_RENDER);
}

/// The objects of the view layer that the file lists: the active one, then the hidden ones. Blender adds the others.
pub(super) struct ListedBases(Vec<(u64, Vec<u8>)>);

impl ListedBases {
    pub(super) fn new(ptrs: &mut PtrAlloc, (active, object): (u64, u64), hidden: impl Iterator<Item = u64>) -> Self {
        let base = layout("Base");
        let mut bases = vec![(active, build_base(object))];
        bases.extend(hidden.map(|object| {
            let mut data = build_base(object);
            let flags = base.offset("flag");
            let old = i16_at(&data, flags);
            write_i16(&mut data, flags, old | BASE_HIDDEN);
            (ptrs.alloc(), data)
        }));
        let addresses: Vec<_> = bases.iter().map(|(ptr, _)| *ptr).collect();
        for (place, (_, data)) in bases.iter_mut().enumerate() {
            write_ptr(data, base.offset("next"), addresses.get(place + 1).copied().unwrap_or(0));
            write_ptr(data, base.offset("prev"), place.checked_sub(1).map_or(0, |before| addresses[before]));
        }
        Self(bases)
    }

    /// The end of the list in the view layer: [`starbreaker_blend::build_view_layer`] has only its start.
    pub(super) fn link(&self, view_layer: &mut [u8]) {
        let last = self.0.last().expect("the active object").0;
        write_ptr(view_layer, layout("ViewLayer").offset("object_bases") + 8, last);
    }

    pub(super) fn write(&self, out: &mut dyn starbreaker_blend::BlendSink) {
        self.0.iter().for_each(|(ptr, data)| write_block(out, b"DATA", SDNA_IDX_BASE, *ptr, 1, data));
    }
}
