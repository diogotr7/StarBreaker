//! CHF material customization resolved against DataCore.
//!
//! A CHF's `materials` section overrides the character's materials: each
//! entry names a material slot (`Head Material`, `BodyMaterial`,
//! `EyeMaterial`, `HairDyeMaterial`, …) and may carry a material GUID, and
//! each of its submaterials carries texture overrides (GUID per zero-based
//! shader texture slot: index 4 = `$TexSlot5` blemish mask, 9 = `$TexSlot10`
//! blemish ID, 12–14 makeup, 8 tattoo), float params (`FrecklesAmount`,
//! `BaseMelanin`, …) and colours (`BodyColor` → the skin tone, `EyeColor`,
//! `DyeColor` / `BaseTintColor` for hair, …).
//!
//! Each slot customizes the item on one attachment port: the slot hash is
//! `crc32(lowercase(port) + "_skinitemport")` ([`port_material_slot`]), and
//! it applies to the submaterials of that item that the customizer edits
//! ([`customizable_materials`]). The package records that target as
//! `applies_to` ([`MaterialTarget`]).
//!
//! GUIDs resolve through the `materialLookupTable` of the DataCore record of
//! type `SCharacterGenerationParams` (`DefaultCharacterGenerationParams`):
//! `materials[{guid, filePath}]` (every per-character head `.mtl`, the body
//! `.mtl`s, …) and `textures[{guid, filePath}]` ([`MaterialLookup`]).
//! [`resolve_chf_materials`] produces [`CustomizedMaterial`]s with names
//! de-hashed and paths resolved.
//!
//! The serialization presets (records of type
//! `CharacterSerializationSettingsPreset`) also decide which CHF parameters
//! and colours are applied: [`exported_parameters`] gives, for each slot, the
//! shader parameters the presets export, and [`with_linked_parameters`] adds
//! them to the slots that the customizer links (the universal scalp takes
//! the hair's). A CHF value whose parameter is not in that set is a warning
//! and is not applied. [`exported_texture_slots`] gives the texture slots
//! that the presets export (the pattern slots of makeup and tattoo).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use starbreaker_chf::MaterialDefinition;
use starbreaker_common::{CigGuid, NameHash};
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;
use serde::Serialize;

use super::CharacterError;

/// GUID → file path tables from `SCharacterGenerationParams.materialLookupTable`.
#[derive(Debug, Default, Clone)]
pub struct MaterialLookup {
    pub materials: HashMap<CigGuid, String>,
    pub textures: HashMap<CigGuid, String>,
}

impl MaterialLookup {
    /// Load the lookup table from the first `SCharacterGenerationParams`
    /// record carrying one.
    pub fn load(db: &Database) -> Result<Self, CharacterError> {
        let missing = |what: &str| CharacterError::Customization(format!("DataCore: {what}"));
        let sid = db
            .struct_id("SCharacterGenerationParams")
            .ok_or_else(|| missing("no SCharacterGenerationParams type"))?;
        let path = db
            .compile_path::<Value>(sid, "materialLookupTable")
            .map_err(|e| missing(&format!("materialLookupTable path: {e:?}")))?;
        for record in db.records_of_type(sid) {
            let Ok(values) = db.query::<Value>(&path, record) else { continue };
            for table in &values {
                let lookup = Self {
                    materials: entries(table, "materials"),
                    textures: entries(table, "textures"),
                };
                if !lookup.materials.is_empty() {
                    return Ok(lookup);
                }
            }
        }
        Err(missing("no populated materialLookupTable"))
    }
}

/// `{guid, filePath}` entries of one lookup-table array.
fn entries(table: &Value, field: &str) -> HashMap<CigGuid, String> {
    let Some(Value::Array(items)) = object_field(table, field) else { return HashMap::new() };
    items
        .iter()
        .filter_map(|e| match (object_field(e, "guid"), object_field(e, "filePath")) {
            (Some(Value::Guid(g)), Some(Value::String(p))) if !p.is_empty() => Some((*g, (*p).to_owned())),
            _ => None,
        })
        .collect()
}

/// What the game's character customizer edits on one item: the
/// submaterials (by index) and the generation flags that it adds to them
/// (`SCustomizableMaterialParams`), and the slots of its `linkedMaterials`:
/// the items that an edit of this one edits too (the hair edits the
/// universal scalp).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomizableMaterial {
    pub submaterials: Vec<u32>,
    pub additional_flags: String,
    pub linked: Vec<u32>,
}

/// The `customizableMaterials` of the character customizer
/// (`EntityComponentCharacterCustomizerParams` of an entity class), by CHF
/// material slot: the slot is the CRC32 of the item's `attachmentName`
/// ([`port_material_slot`]). Each entity class that has the component
/// counts, whatever its name. A slot that two customizers edit in different
/// ways has no single answer: it is left out, with a warning.
pub fn customizable_materials(db: &Database) -> HashMap<u32, CustomizableMaterial> {
    let mut out = HashMap::new();
    let mut by_slot: HashMap<u32, Vec<(String, CustomizableMaterial)>> = HashMap::new();
    let Some(sid) = db.struct_id("EntityClassDefinition") else { return out };
    // `customizableMaterials` holds pointers: the path must name their type.
    let path = match db.compile_path::<Value>(
        sid,
        "Components[EntityComponentCharacterCustomizerParams].customizableMaterials[SCustomizableMaterialParams]",
    ) {
        Ok(path) => path,
        Err(e) => {
            log::warn!("character customizer materials: {e:?}");
            return out;
        }
    };
    for record in db.records_of_type(sid) {
        let Ok(values) = db.query::<Value>(&path, record) else { continue };
        let items = values.iter().flat_map(|v| match v {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        });
        for item in items {
            let Some(Value::String(attachment)) = object_field(item, "attachmentName") else { continue };
            let submaterials = match object_field(item, "submaterialsToEdit") {
                Some(Value::Array(indices)) => indices
                    .iter()
                    .filter_map(|i| match i {
                        Value::Int32(i) => u32::try_from(*i).ok(),
                        Value::UInt32(i) => Some(*i),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let additional_flags = match object_field(item, "additionalFlags") {
                Some(Value::String(flags)) => (*flags).to_owned(),
                _ => String::new(),
            };
            let linked = match object_field(item, "linkedMaterials") {
                Some(Value::Array(links)) => links
                    .iter()
                    .filter_map(|l| match object_field(l, "attachmentName") {
                        Some(Value::String(a)) if !a.is_empty() => Some(crc32fast::hash(a.to_lowercase().as_bytes())),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let slot = crc32fast::hash(attachment.to_lowercase().as_bytes());
            let name = db.resolve_string2(record.name_offset).to_owned();
            by_slot.entry(slot).or_default().push((name, CustomizableMaterial { submaterials, additional_flags, linked }));
        }
    }
    for (slot, found) in by_slot {
        match agreed(&found) {
            Some(material) => {
                out.insert(slot, material.clone());
            }
            None => log::warn!("character customizer materials: slot {slot:#010x} differs between {found:?}; left out"),
        }
    }
    out
}

/// The shader parameters that the game's serialization presets export, by
/// CHF material slot: for each record of type
/// `CharacterSerializationSettingsPreset`, each `materialSettings` item
/// (`SCharacterSerializationMaterialsSettingsPreset`) adds its
/// `shaderParamsToExport` to the slot of its `attachmentName` (the CRC32 of
/// the lower-case name, as in [`customizable_materials`]). A preset exports
/// a part of a character (only the makeup, only the eye colour); the union
/// is what a CHF can carry. A CHF colour whose parameter is not here is not
/// applied (`super::material_overrides::customize_material`).
pub fn exported_parameters(db: &Database) -> HashMap<u32, BTreeSet<String>> {
    preset_lists(db, "shaderParamsToExport", |v| match v {
        Value::String(n) => Some(((*n).to_owned(), String::new())),
        _ => None,
    })
    .into_iter()
    .map(|(slot, names)| (slot, names.into_keys().collect()))
    .collect()
}

/// The texture slots (`TexSlotN`) that the game's serialization presets
/// export, by CHF material slot, each with the preset's name for it: each
/// `textureSlotsToExport` item (`SCharacterSerializationTexture`) of a
/// preset's `materialSettings` names one shader slot by its number and gives
/// its `debugName` (`Tattoo`). These are the slots that the customizer fills
/// with a pattern (the blemishes, the 3 makeup layers, the tattoo).
pub fn exported_texture_slots(db: &Database) -> HashMap<u32, BTreeMap<String, String>> {
    preset_lists(db, "textureSlotsToExport", |v| {
        let n: i64 = match object_field(v, "slot")? {
            Value::Int8(n) => (*n).into(),
            Value::Int16(n) => (*n).into(),
            Value::Int32(n) => (*n).into(),
            Value::UInt8(n) => (*n).into(),
            Value::UInt16(n) => (*n).into(),
            Value::UInt32(n) => (*n).into(),
            _ => return None,
        };
        let name = match object_field(v, "debugName") {
            Some(Value::String(name)) => (*name).to_owned(),
            _ => String::new(),
        };
        Some((format!("TexSlot{n}"), name))
    })
}

/// For each record of type `CharacterSerializationSettingsPreset`, each
/// `materialSettings` item adds what `item` makes of each element of its list
/// `field` (a key and a name; the first non-empty name of a key is kept) to
/// the slot of its `attachmentName` (the CRC32 of the lower-case name, as in
/// [`customizable_materials`]).
fn preset_lists(
    db: &Database,
    field: &str,
    item: impl Fn(&Value) -> Option<(String, String)>,
) -> HashMap<u32, BTreeMap<String, String>> {
    let mut out: HashMap<u32, BTreeMap<String, String>> = HashMap::new();
    let Some(sid) = db.struct_id("CharacterSerializationSettingsPreset") else { return out };
    let path = match db.compile_path::<Value>(sid, "materialSettings") {
        Ok(path) => path,
        Err(e) => {
            log::warn!("character serialization presets: {e:?}");
            return out;
        }
    };
    for record in db.records_of_type(sid) {
        let Ok(values) = db.query::<Value>(&path, record) else { continue };
        let settings = values.iter().flat_map(|v| match v {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        });
        for setting in settings {
            let Some(Value::String(attachment)) = object_field(setting, "attachmentName") else { continue };
            let Some(Value::Array(list)) = object_field(setting, field) else { continue };
            let slot = crc32fast::hash(attachment.to_lowercase().as_bytes());
            let names = out.entry(slot).or_default();
            for (key, name) in list.iter().filter_map(&item) {
                let known = names.entry(key).or_default();
                if known.is_empty() {
                    *known = name;
                }
            }
        }
    }
    out
}

/// `exported` with, for each slot that a customizable item links
/// (`linkedMaterials`), the parameters of the slots that link it: an edit of
/// the hair dye edits the universal scalp too, and no serialization preset
/// names the scalp's slot, yet a player CHF stores the scalp's values.
pub fn with_linked_parameters(
    mut exported: HashMap<u32, BTreeSet<String>>,
    editable: &HashMap<u32, CustomizableMaterial>,
) -> HashMap<u32, BTreeSet<String>> {
    let inherited: Vec<(u32, BTreeSet<String>)> = editable
        .iter()
        .flat_map(|(slot, m)| m.linked.iter().map(move |linked| (*linked, *slot)))
        .filter_map(|(linked, from)| Some((linked, exported.get(&from)?.clone())))
        .collect();
    for (linked, names) in inherited {
        exported.entry(linked).or_default().extend(names);
    }
    exported
}

/// The one value that all customizers give, if they agree.
fn agreed(found: &[(String, CustomizableMaterial)]) -> Option<&CustomizableMaterial> {
    let (_, first) = found.first()?;
    found.iter().all(|(_, m)| m == first).then_some(first)
}

fn object_field<'v, 'a>(v: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    match v {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
        _ => None,
    }
}

/// One CHF material slot with its overrides resolved.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomizedMaterial {
    /// Slot name (`Head Material`, `BodyMaterial`, …) or `0x…` if unknown.
    pub name: String,
    /// Raw slot hash (see [`port_material_slot`]).
    #[serde(skip)]
    pub slot: u32,
    /// The `.mtl` the CHF selects for this slot, when it selects one. In a
    /// package, the head's is the character's own merged material
    /// (`super::package`).
    pub mtl_path: Option<String>,
    /// The item material these overrides apply to (set by the package
    /// export, `super::package`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applies_to: Option<MaterialTarget>,
    pub submaterials: Vec<CustomizedSubmaterial>,
}

/// The submaterials of an item's `.mtl` that got a slot's overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MaterialTarget {
    pub mtl_path: String,
    /// Submaterial indices, in the order of the slot's CHF entries.
    pub submaterials: Vec<u32>,
}

/// CHF material slot hash of the item on `port`.
pub fn port_material_slot(port: &str) -> u32 {
    crc32fast::hash(format!("{}_skinitemport", port.to_lowercase()).as_bytes())
}

/// One submaterial's overrides.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomizedSubmaterial {
    pub name: String,
    /// `TexSlotN` → texture path (shader slot = CHF index + 1).
    pub textures: BTreeMap<String, String>,
    pub params: BTreeMap<String, f32>,
    /// Colours as sRGB RGBA in 0..1.
    pub colors: BTreeMap<String, [f32; 4]>,
}

fn name_of(h: NameHash) -> String {
    h.name().map(str::to_owned).unwrap_or_else(|| format!("0x{:08X}", h.value()))
}

/// Resolve the CHF's material overrides. Texture GUIDs the table does not
/// know are dropped (and reported on stderr).
pub fn resolve_chf_materials(lookup: &MaterialLookup, materials: &[MaterialDefinition]) -> Vec<CustomizedMaterial> {
    materials
        .iter()
        .map(|m| CustomizedMaterial {
            name: name_of(m.name),
            slot: m.name.value(),
            applies_to: None,
            mtl_path: (!m.guid.is_empty()).then(|| lookup.materials.get(&m.guid).cloned()).flatten(),
            submaterials: m
                .sub_materials
                .iter()
                .map(|s| CustomizedSubmaterial {
                    name: name_of(s.name),
                    textures: s
                        .textures
                        .iter()
                        .filter_map(|t| match lookup.textures.get(&t.guid) {
                            Some(p) => Some((format!("TexSlot{}", t.index as u32 + 1), p.clone())),
                            None => {
                                eprintln!("CHF texture {} (slot index {}) not in the lookup table", t.guid, t.index);
                                None
                            }
                        })
                        .collect(),
                    params: s.material_params.iter().map(|p| (name_of(p.name), p.value)).collect(),
                    colors: s
                        .material_colors
                        .iter()
                        .map(|c| (name_of(c.name), [c.value.r, c.value.g, c.value.b, c.value.a].map(|x| x as f32 / 255.0)))
                        .collect(),
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_chf::{MaterialParam, SubMaterial, Texture};
    use starbreaker_common::ColorRgba;

    #[test]
    fn customizers_that_disagree_on_a_slot_give_no_value() {
        let m = |flags: &str| CustomizableMaterial { submaterials: vec![0], additional_flags: flags.into(), linked: vec![] };
        let same = [("a".to_owned(), m("%X")), ("b".to_owned(), m("%X"))];
        assert_eq!(agreed(&same), Some(&m("%X")));
        let differ = [("a".to_owned(), m("%X")), ("b".to_owned(), m("%Y"))];
        assert_eq!(agreed(&differ), None);
        assert_eq!(agreed(&[]), None);
    }

    fn guid(b: u8) -> CigGuid {
        CigGuid::from_bytes([b; 16])
    }

    #[test]
    fn resolves_material_and_texture_guids_and_names() {
        let lookup = MaterialLookup {
            materials: [(guid(1), "Objects/x/head.mtl".to_owned())].into(),
            textures: [(guid(2), "Objects/x/blemish_mask.tif".to_owned())].into(),
        };
        let chf = vec![MaterialDefinition {
            name: NameHash(0xa98beb34), // "Head Material" (stored hash != crc32c of the display name)
            guid: guid(1),
            mtl_flags: 0,
            sub_materials: vec![SubMaterial {
                name: NameHash::from_string("shader_head"),
                textures: vec![Texture { index: 4, guid: guid(2) }, Texture { index: 9, guid: guid(9) }],
                material_params: vec![MaterialParam { name: NameHash::from_string("FrecklesAmount"), value: 0.5 }],
                material_colors: vec![MaterialParam { name: NameHash(0xbd530797), value: ColorRgba::new(255, 0, 51, 255) }],
            }],
        }];
        let r = resolve_chf_materials(&lookup, &chf);
        assert_eq!(r[0].name, "Head Material");
        assert_eq!(r[0].mtl_path.as_deref(), Some("Objects/x/head.mtl"));
        let s = &r[0].submaterials[0];
        assert_eq!(s.name, "shader_head");
        assert_eq!(s.textures.get("TexSlot5").map(String::as_str), Some("Objects/x/blemish_mask.tif"));
        assert!(!s.textures.contains_key("TexSlot10"), "unknown GUID must be dropped");
        assert_eq!(s.params["FrecklesAmount"], 0.5);
        assert_eq!(s.colors["BodyColor"], [1.0, 0.0, 0.2, 1.0]);
    }

    /// CHF material slots are `crc32(lowercase(port) + "_skinitemport")`.
    #[test]
    fn port_material_slots_match_chf_slot_hashes() {
        assert_eq!(port_material_slot("hair_itemport"), 0x6c836947); // HairDyeMaterial
        assert_eq!(port_material_slot("Eyebrow_ItemPort"), 0x078ac8bd); // EyebrowDyeMaterial
        assert_eq!(port_material_slot("head_itemport"), 0xa98beb34); // Head Material
    }

    /// A linked slot (the universal scalp) takes the parameters of the slot
    /// that links it (the hair); its own presets stay.
    #[test]
    fn linked_slots_take_the_parameters_of_their_parent() {
        let set = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<BTreeSet<_>>();
        let exported = HashMap::from([(1, set(&["DyeColor"])), (3, set(&["IrisColor"]))]);
        let editable = HashMap::from([(1, CustomizableMaterial { linked: vec![2, 3], ..Default::default() })]);
        let out = with_linked_parameters(exported, &editable);
        assert_eq!(out[&2], set(&["DyeColor"]));
        assert_eq!(out[&3], set(&["DyeColor", "IrisColor"]));
        assert_eq!(out[&1], set(&["DyeColor"]));
    }

    #[test]
    fn empty_guid_selects_no_material() {
        let lookup = MaterialLookup::default();
        let chf = vec![MaterialDefinition {
            name: NameHash(0xa047885e),
            guid: CigGuid::EMPTY,
            mtl_flags: 0,
            sub_materials: vec![],
        }];
        assert_eq!(resolve_chf_materials(&lookup, &chf)[0].mtl_path, None);
    }
}
