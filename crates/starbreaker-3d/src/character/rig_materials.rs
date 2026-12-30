//! A CHF's material overrides merged into the materials of a character rig,
//! as the game draws the character. The package export
//! ([`super::package`]) and the app's textured preview
//! ([`super::preview_look`]) share it.
//!
//! - [`Customizer`]: what the game's customizer data says about the CHF
//!   material slots (editable submaterials, exported parameters and texture
//!   slots, controls).
//! - [`own_material`]: merge the overrides of some slots into one `.mtl`
//!   under the character's own path, and name that path in the slots' entries.
//! - [`customize_rig`]: the head (the `.mtl` the CHF selects for the head
//!   slot) and each part get the overrides of the CHF slot of their port.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use starbreaker_p4k::MappedP4k;

use super::CharacterError;
use super::customization::{CustomizableMaterial, CustomizedMaterial, MaterialTarget, port_material_slot};
use super::face_controls::ControlSet;
use super::items::HeadItemMesh;
use super::material_overrides::customize_material;
use super::package::character_geometry_path;
use super::part_source::{PartSource, geometry_path};
use super::shared::CharacterRig;
use crate::mtl::MtlFile;

/// What the game's customizer data says about the CHF material slots.
#[derive(Default)]
pub(crate) struct Customizer {
    /// What the customizer edits for each slot.
    pub editable: HashMap<u32, CustomizableMaterial>,
    /// The parameters that the serialization presets export for each slot.
    pub exported: HashMap<u32, BTreeSet<String>>,
    /// The texture slots that the presets export, with their names.
    pub textures: HashMap<u32, BTreeMap<String, String>>,
    /// The control of each parameter of each slot ([`super::face_controls::assign`]).
    pub controls: HashMap<u32, BTreeMap<String, String>>,
}

/// Merge the CHF overrides of the material slots `slots` into `mtl` (the
/// customizer's `editable` data says which submaterials each slot edits),
/// give the result the character's own path, and name that path in each
/// slot's entry: `applies_to` (with the edited submaterials), and `mtl_path`
/// when the CHF selects the `.mtl` (the head, the body). The add-on finds
/// the CHF overrides of a material by its path, so the two must stay equal.
///
/// Each submaterial that gets overrides is editable after import
/// ([`crate::mtl::EditableInputs`]): the parameters and texture slots that
/// the slot's serialization presets export stay inputs of its graph, so the
/// add-on's character controls reach them. `controls` gets each control of
/// those parameters, and a pattern control for each exported texture slot
/// that the CHF fills.
pub(crate) fn own_material(
    character: &str,
    mtl: &mut MtlFile,
    customization: &mut [CustomizedMaterial],
    slots: &[u32],
    data: &Customizer,
    controls: &mut ControlSet,
) {
    let own = mtl.source_path.as_deref().map(|source| character_geometry_path(character, source));
    let no_names = BTreeSet::new();
    let no_textures = BTreeMap::new();
    for &slot in slots {
        let Some(entry) = customization.iter_mut().find(|m| m.slot == slot) else { continue };
        let exported = data.exported.get(&slot).unwrap_or(&no_names);
        let textures = data.textures.get(&slot).unwrap_or(&no_textures);
        let merged = customize_material(mtl, entry, data.editable.get(&slot), exported);
        if !merged.unknown.is_empty() {
            log::warn!("CHF {}: values that no serialization preset exports, not applied: {:?}", entry.name, merged.unknown);
        }
        let material = own.clone().or_else(|| mtl.source_path.clone()).unwrap_or_default();
        for (k, &index) in merged.submaterials.iter().enumerate() {
            let sub = &mut mtl.materials[index as usize];
            sub.editable.params.extend(exported.iter().cloned());
            sub.editable.texture_slots.extend(textures.keys().cloned());
            for (parameter, id) in data.controls.get(&slot).into_iter().flatten() {
                if exported.contains(parameter) {
                    let value = sub.public_params.iter().find(|p| p.name == *parameter).map(|p| p.value.as_str());
                    controls.add(id, &material, index, value);
                }
            }
            let filled = entry.submaterials.get(k).map(|o| &o.textures);
            for (texture_slot, name) in textures {
                controls.add_texture(slot, texture_slot, &material, index);
                if filled.is_some_and(|t| t.contains_key(texture_slot)) {
                    controls.add_pattern(&entry.name, texture_slot, name, &material, index);
                }
            }
        }
        if let Some(own) = &own {
            if entry.mtl_path.is_some() {
                entry.mtl_path = Some(own.clone());
            }
            // The first is the file's item: the others are options of a choice.
            entry.applies_to.get_or_insert(MaterialTarget { mtl_path: own.clone(), submaterials: merged.submaterials });
        }
    }
    if own.is_some() {
        mtl.source_path = own;
    }
}

/// The parts with one `.mtl` (by index), and the CHF slots whose overrides it gets.
type MaterialGroup = (String, Vec<usize>, Vec<u32>);

/// The item of a linked port (the scalp) wears the `.mtl` of the chosen hair. So each `.mtl` that it
/// can take gets the overrides of its slot too, and all parts with that `.mtl` share the merged copy:
/// a choice then gives the material that an export with that hair has. `linked`: (port, `.mtl`);
/// `paths`: the `.mtl` of each part; `slot_of`: the slot of a port that the CHF customizes.
fn share_linked(groups: &mut Vec<MaterialGroup>, paths: &[Option<&str>], linked: &[(String, String)], slot_of: impl Fn(&str) -> Option<u32>) {
    let same = |a: &str, b: &str| geometry_path(a).eq_ignore_ascii_case(&geometry_path(b));
    for (port, mtl) in linked {
        let slot = slot_of(port);
        let parts: Vec<usize> = (0..paths.len()).filter(|&part| paths[part].is_some_and(|path| same(path, mtl))).collect();
        let found = groups.iter().position(|(path, ..)| same(path, mtl));
        let index = match found {
            Some(index) => index,
            None if slot.is_some() && !parts.is_empty() => {
                groups.push((mtl.clone(), Vec::new(), Vec::new()));
                groups.len() - 1
            }
            None => continue,
        };
        let (_, group_parts, slots) = &mut groups[index];
        *group_parts = parts;
        if let Some(slot) = slot.filter(|slot| !slots.contains(slot)) {
            slots.push(slot);
        }
    }
}

/// Merge the CHF overrides into the materials of `rig` (character `name`):
/// the head takes the `.mtl` that the CHF selects for its slot, and the head
/// and each part get the overrides of the CHF slot of the port whose item has
/// their geometry (`ports`: [`super::items::port_geometries`]). Parts that
/// share a `.mtl` (a hair and the universal scalp) share the merged copy,
/// with the overrides of each part's slot. A head wear variant with a `.mtl`
/// of its own (the hair's cap) is not the slot's material: the slot names its
/// base item's, so it keeps its own. `linked`: the ports whose item takes the `.mtl`
/// of a hair or beard, the file's or an option's ([`share_linked`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn customize_rig(
    p4k: &MappedP4k,
    name: &str,
    rig: &mut CharacterRig,
    head_skin_path: &str,
    items: &[HeadItemMesh],
    ports: &[(String, Vec<String>)],
    linked: &[(String, String)],
    customization: &mut [CustomizedMaterial],
    data: &Customizer,
    controls: &mut ControlSet,
) -> Result<(), CharacterError> {
    let slot_of = |skin_path: &str| {
        let geometry = geometry_path(skin_path).to_lowercase();
        ports.iter().find(|(_, g)| g.contains(&geometry)).map(|(port, _)| port_material_slot(port))
    };
    let head_slot = slot_of(head_skin_path);
    let head_mtl = customization
        .iter()
        .find(|m| Some(m.slot) == head_slot)
        .and_then(|m| m.mtl_path.clone())
        .unwrap_or_default();
    if !head_mtl.is_empty() {
        rig.head_source = Arc::new(PartSource::load(p4k, head_skin_path, &head_mtl)?);
    }
    let chf_slots: BTreeSet<u32> = customization.iter().map(|m| m.slot).collect();
    let customized = |slot: &Option<u32>| slot.filter(|s| chf_slots.contains(s));
    if let (Some(mut mtl), Some(slot)) = (rig.head_materials(), customized(&head_slot)) {
        own_material(name, &mut mtl, customization, &[slot], data, controls);
        let mut source = (*rig.head_source).clone();
        source.materials = Some(mtl);
        rig.head_source = Arc::new(source);
    }
    let mtl_of = |i: &HeadItemMesh| i.source.materials.as_ref().and_then(|m| m.source_path.clone()).map(|p| p.to_lowercase());
    let own_mtl: BTreeSet<String> = items
        .iter()
        .filter(|v| !v.item.geometry.eq_ignore_ascii_case(&v.item.base))
        .filter(|v| {
            items.iter().find(|b| b.item.port == v.item.port && b.item.geometry.eq_ignore_ascii_case(&v.item.base)).map(mtl_of) != Some(mtl_of(v))
        })
        .map(|v| v.source.skin_path.to_lowercase())
        .collect();
    let mut groups: Vec<MaterialGroup> = Vec::new();
    for (i, part) in rig.parts.iter().enumerate() {
        if own_mtl.contains(&part.source.skin_path.to_lowercase()) {
            continue;
        }
        let Some(slot) = customized(&slot_of(&part.source.skin_path)) else { continue };
        let Some(path) = part.source.materials.as_ref().and_then(|m| m.source_path.clone()) else { continue };
        match groups.iter_mut().find(|(p, ..)| p.eq_ignore_ascii_case(&path)) {
            Some((_, parts, slots)) => {
                parts.push(i);
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            None => groups.push((path, vec![i], vec![slot])),
        }
    }
    let paths: Vec<Option<&str>> =
        rig.parts.iter().map(|part| part.source.materials.as_ref().and_then(|m| m.source_path.as_deref())).collect();
    share_linked(&mut groups, &paths, linked, |port| customized(&Some(port_material_slot(port))));
    for (_, parts, slots) in groups {
        let Some(mut mtl) = rig.parts[parts[0]].source.materials.clone() else { continue };
        own_material(name, &mut mtl, customization, &slots, data, controls);
        for i in parts {
            let mut source = (*rig.parts[i].source).clone();
            source.materials = Some(mtl.clone());
            rig.parts[i].source = Arc::new(source);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::face_controls;
    use serde_json::json;

    #[test]
    fn the_head_material_and_its_customization_entry_name_one_path() {
        let mut mtl = crate::mtl::MtlFile {
            materials: Vec::new(),
            source_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        };
        let head = CustomizedMaterial {
            name: "Head Material".into(),
            slot: 0,
            mtl_path: Some(r"Data\Objects\Heads\head.mtl".into()),
            applies_to: None,
            submaterials: Vec::new(),
        };
        let mut customization = [head];
        own_material("Mascu Line", &mut mtl, &mut customization, &[0], &Customizer::default(), &mut ControlSet::default());
        assert_eq!(mtl.source_path.as_deref(), Some("Characters/mascu_line/head.mtl"));
        assert_eq!(customization[0].mtl_path, mtl.source_path);
        assert_eq!(customization[0].applies_to.as_ref().map(|t| t.mtl_path.as_str()), mtl.source_path.as_deref());
    }

    /// Synthetic paths: a hair of the file (0) and of an option (2), and the scalp (1) in the file's hair material.
    #[test]
    fn a_linked_part_shares_the_material_of_each_option_with_its_own_overrides() {
        let (hair, scalp) = (3, 4);
        let paths = [Some(r"Data\Objects\hair_a.mtl"), Some("Data/Objects/Hair_A.mtl"), Some("Data/Objects/hair_b.mtl"), None];
        let linked = ["hair_a", "hair_b", "not in the package"].map(|name| ("scalp".to_owned(), format!("Objects/{name}.mtl")));
        let groups = |scalp_slot: Option<u32>, mut groups: Vec<MaterialGroup>| {
            share_linked(&mut groups, &paths, &linked, |_| scalp_slot);
            groups.into_iter().map(|(_, parts, slots)| (parts, slots)).collect::<Vec<_>>()
        };
        let hairs = || vec![(paths[0].unwrap().to_owned(), vec![0], vec![hair]), (paths[2].unwrap().to_owned(), vec![2], vec![hair])];
        assert_eq!(groups(Some(scalp), hairs()), [(vec![0, 1], vec![hair, scalp]), (vec![2], vec![hair, scalp])]);
        assert_eq!(groups(None, hairs()), [(vec![0, 1], vec![hair]), (vec![2], vec![hair])], "the CHF has no values for the scalp");
        assert_eq!(groups(Some(scalp), Vec::new()), [(vec![0, 1], vec![scalp]), (vec![2], vec![scalp])], "no values for the hair");
        assert!(groups(None, Vec::new()).is_empty());
    }

    #[test]
    fn exported_inputs_stay_editable_and_name_their_controls() {
        // Synthetic material and names, not game values.
        let xml = r#"<Material><SubMaterials>
            <Material Name="test_skin" Shader="HumanSkin_V2"><PublicParams TestAmount="0.5"/></Material>
            <Material Name="test_other" Shader="HumanSkin_V2"/>
        </SubMaterials></Material>"#;
        let mut mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
        mtl.source_path = Some(r"Data\Objects\test.mtl".into());
        let entry = CustomizedMaterial {
            name: "Test Material".into(),
            slot: 7,
            mtl_path: None,
            applies_to: None,
            submaterials: vec![super::super::customization::CustomizedSubmaterial {
                name: "test_skin".into(),
                textures: [("TexSlot9".to_owned(), "objects/test_pattern.tif".to_owned())].into(),
                params: [("TestAmount".to_owned(), 0.25)].into(),
                colors: Default::default(),
            }],
        };
        let data = Customizer {
            editable: HashMap::new(),
            exported: [(7, ["TestAmount".to_owned(), "TestUnset".to_owned()].into())].into(),
            textures: [(7, [("TexSlot9".to_owned(), "TestPattern".to_owned()), ("TexSlot8".to_owned(), String::new())].into())].into(),
            controls: [(7, [("TestAmount".to_owned(), "TestGroup/amount".to_owned())].into())].into(),
        };
        let mut controls = ControlSet::default();
        let mut customization = [entry];
        own_material("Test", &mut mtl, &mut customization, &[7], &data, &mut controls);
        let sub = &mtl.materials[0];
        assert!(sub.editable.params.contains("TestAmount") && sub.editable.params.contains("TestUnset"));
        assert_eq!(sub.editable.texture_slots, ["TexSlot8".to_owned(), "TexSlot9".to_owned()].into());
        assert_eq!(mtl.materials[1].editable, Default::default());
        let defs = [face_controls::ControlDef {
            id: "TestGroup/amount".into(),
            group: "TestGroup".into(),
            group_name_key: None,
            group_debug_name: "TestGroup".into(),
            item: None,
            slot: 7,
            parameter: "TestAmount".into(),
            colour: false,
            range: None,
        }];
        let block = controls.scene_block(&defs, &HashMap::new());
        let target = json!([{"material": "Characters/test/test.mtl", "submaterials": [0]}]);
        // The control's value is the merged (CHF) value.
        assert_eq!(block[0]["value"], json!(0.25));
        assert_eq!(block[0]["targets"], target);
        // Only the filled texture slot is a pattern control.
        assert_eq!(block.as_array().unwrap().len(), 2);
        assert_eq!(block[1]["input"], "TexSlot9");
        assert_eq!(block[1]["label"], "TestPattern");
        assert_eq!(block[1]["targets"], target);
    }
}
