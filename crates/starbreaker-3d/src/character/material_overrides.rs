//! A CHF's material overrides merged into the `.mtl` they customize, as the
//! game does before it draws the character.
//!
//! The game's character customizer names, for each customizable item
//! (`customizableMaterials` of `EntityComponentCharacterCustomizerParams` in
//! DataCore, [`super::customization::customizable_materials`]), the
//! submaterials that the CHF edits and the generation flags that it adds to
//! them. For the head and body skin the flags are
//! `%CUSTOMISATION_ADVANCED%MELANIN_CONTROLS%TONE_ADJUSTMENT`: the
//! `HumanSkin_V2` variant that reads the makeup and tattoo. The player head
//! `.mtl` files do not have these flags; without them the shader has no
//! makeup and no tattoo.
//!
//! The CHF overrides of a submaterial (matched by name) then set:
//! - texture slots (`TexSlotN`): the CHF texture replaces the slot's file,
//!   or adds the slot;
//! - shader parameters by name (the CHF stores the names of the shader's
//!   public parameters, `shaderParamsToExport` of the serialization presets);
//! - colours ([`shader_colour`]), each only if a serialization preset of
//!   the slot exports its shader parameter
//!   ([`super::customization::exported_parameters`]); another is a warning.
//!
//! [`customize_material`] does the merge. The shader graphs and the material
//! sidecar then read the material that the game draws.

use std::collections::BTreeSet;

use crate::mtl::{AuthoredAttribute, AuthoredTexture, MtlFile, PublicParam, SubMaterial, TextureSlotBinding};

use super::customization::{CustomizableMaterial, CustomizedMaterial, CustomizedSubmaterial};

/// The shader parameter and its material value (as the `.mtl` text) of the
/// CHF colour `name` with the value `rgba` (0..1, from bytes). The caller
/// applies it only if a serialization preset exports that parameter.
///
/// The CHF keys most colours by the CRC32C of the shader parameter's name
/// (`DyeColor`, `BaseTintColor`, the integer parameters): the parameter is
/// `name`. The skin, eye and makeup colours have other keys. They are not the
/// hash of any DataCore string (CRC32C and CRC32 of the 463,829 strings of
/// game build 4.10, as is and lower case; `cli/examples/crack_chf_hashes.rs`),
/// so DataCore cannot give their parameter. Their names are the labels of
/// those keys (`starbreaker_common::name_hash`), and their parameter is the
/// colour that the slot's presets export for them: `BodyColor` is
/// `FinalSkinTone` (the only colour of the head and body presets),
/// `EyeColor` is `IrisColor` (the only parameter of the eye preset), and the
/// makeup colours are the diffuse colours of the three makeup layers. A layer
/// is one makeup texture (`Makeup_1` eyes in TexSlot13, `Makeup_2` cheeks in
/// TexSlot14, `Makeup_3` lips in TexSlot15) and its colours 1, 2, 3 are the
/// colours of the mask's red, green and blue channels (`Makeup1DiffuseR`,
/// `G`, `B`). A colour is sRGB in the CHF and linear in a material.
///
/// The CHF stores the integer parameters (`*NumTilesU`, `*OffsetV`, …) as
/// colours: the red byte is the value.
pub(crate) fn shader_colour(name: &str, rgba: [f32; 4]) -> (String, String) {
    let linear = || rgba[..3].iter().map(|&c| srgb_to_linear(c).to_string()).collect::<Vec<_>>().join(",");
    for (region, layer) in [("Eye", 1), ("Cheek", 2), ("Lip", 3)] {
        if let Some(n) = name.strip_prefix(region).and_then(|rest| rest.strip_prefix("MakeupColor")) {
            let channel = match n {
                "1" => 'R',
                "2" => 'G',
                "3" => 'B',
                _ => continue,
            };
            return (format!("Makeup{layer}Diffuse{channel}"), linear());
        }
    }
    let integer = ["NumTilesU", "NumTilesV", "OffsetU", "OffsetV"].iter().any(|s| name.ends_with(s));
    if integer {
        return (name.to_owned(), ((rgba[0] * 255.0).round() as i32).to_string());
    }
    let parameter = match name {
        "BodyColor" => "FinalSkinTone",
        "EyeColor" => "IrisColor",
        _ => name,
    };
    (parameter.to_owned(), linear())
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Merge the CHF overrides `customized` into `mtl`. `editable`: what the
/// game's customizer edits for this item (the submaterials that get its
/// generation flags). `exported`: the shader parameters that the
/// serialization presets export for this slot. Returns the CHF colours whose
/// parameter is not exported; they are not applied.
pub fn customize_material(
    mtl: &mut MtlFile,
    customized: &CustomizedMaterial,
    editable: Option<&CustomizableMaterial>,
    exported: &BTreeSet<String>,
) -> Vec<String> {
    let mut unknown = Vec::new();
    if let Some(editable) = editable {
        for &index in &editable.submaterials {
            if let Some(sub) = mtl.materials.get_mut(index as usize) {
                add_flags(sub, &editable.additional_flags);
            }
        }
    }
    for overrides in &customized.submaterials {
        let Some(sub) = mtl.materials.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&overrides.name)) else {
            continue;
        };
        unknown.extend(customize_submaterial(sub, overrides, exported));
    }
    unknown
}

/// Add the generation flags `flags` (`%A%B`) that `sub` does not have.
fn add_flags(sub: &mut SubMaterial, flags: &str) {
    for flag in flags.split('%').filter(|f| !f.is_empty()) {
        if !sub.string_gen_mask.split('%').any(|f| f == flag) {
            sub.string_gen_mask.push('%');
            sub.string_gen_mask.push_str(flag);
        }
    }
    set_attribute(&mut sub.authored_attributes, "StringGenMask", &sub.string_gen_mask.clone());
}

fn set_attribute(attributes: &mut Vec<AuthoredAttribute>, name: &str, value: &str) {
    match attributes.iter_mut().find(|a| a.name == name) {
        Some(a) => a.value = value.to_owned(),
        None => attributes.push(AuthoredAttribute { name: name.to_owned(), value: value.to_owned() }),
    }
}

fn set_param(sub: &mut SubMaterial, name: &str, value: String) {
    match sub.public_params.iter_mut().find(|p| p.name == name) {
        Some(p) => p.value = value,
        None => sub.public_params.push(PublicParam { name: name.to_owned(), value }),
    }
}

/// Apply one submaterial's overrides. Returns the colours whose parameter is
/// not in `exported`.
fn customize_submaterial(sub: &mut SubMaterial, overrides: &CustomizedSubmaterial, exported: &BTreeSet<String>) -> Vec<String> {
    for (slot, path) in &overrides.textures {
        match sub.authored_textures.iter_mut().find(|t| t.slot == *slot) {
            Some(t) => {
                t.path = path.clone();
                t.is_virtual = false;
                set_attribute(&mut t.attributes, "File", path);
            }
            None => sub.authored_textures.push(AuthoredTexture {
                slot: slot.clone(),
                path: path.clone(),
                is_virtual: false,
                attributes: vec![
                    AuthoredAttribute { name: "Map".into(), value: slot.clone() },
                    AuthoredAttribute { name: "File".into(), value: path.clone() },
                ],
                child_blocks: Vec::new(),
            }),
        }
        sub.texture_slots.retain(|t| t.slot != *slot);
        sub.texture_slots.push(TextureSlotBinding { slot: slot.clone(), path: path.clone(), is_virtual: false });
        match slot.as_str() {
            "TexSlot1" => sub.diffuse_tex = Some(path.clone()),
            "TexSlot2" => sub.normal_tex = Some(path.clone()),
            _ => {}
        }
    }
    for (name, value) in &overrides.params {
        set_param(sub, name, value.to_string());
    }
    let mut unknown = Vec::new();
    for (name, rgba) in &overrides.colors {
        let (parameter, value) = shader_colour(name, *rgba);
        if exported.contains(&parameter) {
            set_param(sub, &parameter, value);
        } else {
            unknown.push(name.clone());
        }
    }
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn head() -> MtlFile {
        let xml = r#"<Material MtlFlags="524544"><SubMaterials>
            <Material Name="shader_head" Shader="HumanSkin_V2" StringGenMask="%NORMAL_MAP%TONE_ADJUSTMENT">
              <Textures>
                <Texture Map="TexSlot1" File="objects/head_diff.tif"><TexMod TileU="2"/></Texture>
                <Texture Map="TexSlot2" File="objects/head_ddna.tif"/>
              </Textures>
              <PublicParams FinalSkinTone="0.1,0.05,0.03" FrecklesAmount="0.5"/>
            </Material>
            <Material Name="teeth" Shader="HumanSkin_V2" StringGenMask="%NORMAL_MAP"/>
        </SubMaterials></Material>"#;
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    fn overrides() -> CustomizedMaterial {
        CustomizedMaterial {
            name: "Head Material".into(),
            slot: 0xa98beb34,
            mtl_path: Some("objects/head.mtl".into()),
            applies_to: None,
            submaterials: vec![CustomizedSubmaterial {
                name: "Shader_Head".into(),
                textures: BTreeMap::from([
                    ("TexSlot1".to_owned(), "objects/other_diff.tif".to_owned()),
                    ("TexSlot9".to_owned(), "objects/tattoo_4x8_decal.tif".to_owned()),
                ]),
                params: BTreeMap::from([("FrecklesAmount".to_owned(), 0.25), ("Makeup2OpacityR".to_owned(), 0.4)]),
                colors: BTreeMap::from([
                    ("BodyColor".to_owned(), [1.0, 0.5, 0.0, 1.0]),
                    ("CheekMakeupColor3".to_owned(), [0.0, 0.0, 1.0, 1.0]),
                    ("Makeup2NumTilesV".to_owned(), [4.0 / 255.0, 0.0, 0.0, 0.0]),
                    ("Unlabelled".to_owned(), [0.0; 4]),
                ]),
            }],
        }
    }

    /// Part of what the head presets export (`head_itemport_skinitemport`).
    fn exported() -> BTreeSet<String> {
        ["FrecklesAmount", "FinalSkinTone", "Makeup2DiffuseB", "Makeup2NumTilesV"].map(String::from).into()
    }

    fn param<'a>(sub: &'a SubMaterial, name: &str) -> Option<&'a str> {
        sub.public_params.iter().find(|p| p.name == name).map(|p| p.value.as_str())
    }

    #[test]
    fn customizer_flags_go_to_the_submaterials_it_edits() {
        let mut mtl = head();
        let editable = CustomizableMaterial {
            submaterials: vec![0],
            additional_flags: "%CUSTOMISATION_ADVANCED%MELANIN_CONTROLS%TONE_ADJUSTMENT".into(),
        };
        customize_material(&mut mtl, &overrides(), Some(&editable), &exported());
        let sub = &mtl.materials[0];
        assert_eq!(sub.string_gen_mask, "%NORMAL_MAP%TONE_ADJUSTMENT%CUSTOMISATION_ADVANCED%MELANIN_CONTROLS");
        let authored = sub.authored_attributes.iter().find(|a| a.name == "StringGenMask").unwrap();
        assert_eq!(authored.value, sub.string_gen_mask);
        assert_eq!(mtl.materials[1].string_gen_mask, "%NORMAL_MAP", "not edited by the customizer");
    }

    #[test]
    fn chf_textures_replace_or_add_slots() {
        let mut mtl = head();
        customize_material(&mut mtl, &overrides(), None, &exported());
        let sub = &mtl.materials[0];
        let diffuse = sub.authored_textures.iter().find(|t| t.slot == "TexSlot1").unwrap();
        assert_eq!(diffuse.path, "objects/other_diff.tif");
        assert_eq!(diffuse.child_blocks.len(), 1, "the slot keeps its TexMod");
        assert_eq!(sub.diffuse_tex.as_deref(), Some("objects/other_diff.tif"));
        let tattoo = sub.authored_textures.iter().find(|t| t.slot == "TexSlot9").unwrap();
        assert_eq!(tattoo.path, "objects/tattoo_4x8_decal.tif");
        let slots: Vec<_> = sub.texture_slots.iter().filter(|t| t.slot == "TexSlot1").collect();
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].path, "objects/other_diff.tif");
        assert!(sub.texture_slots.iter().any(|t| t.slot == "TexSlot9"));
    }

    #[test]
    fn chf_params_and_colours_become_shader_parameters() {
        let mut mtl = head();
        let unknown = customize_material(&mut mtl, &overrides(), None, &exported());
        let sub = &mtl.materials[0];
        assert_eq!(param(sub, "FrecklesAmount"), Some("0.25"));
        assert_eq!(param(sub, "Makeup2OpacityR"), Some("0.4"));
        // sRGB (1, 0.5, 0) is linear (1, 0.214, 0).
        let tone: Vec<f32> = param(sub, "FinalSkinTone").unwrap().split(',').map(|v| v.parse().unwrap()).collect();
        assert_eq!(tone[0], 1.0);
        assert!((tone[1] - 0.21404).abs() < 1e-4);
        assert_eq!(tone[2], 0.0);
        assert_eq!(param(sub, "Makeup2DiffuseB"), Some("0,0,1"));
        assert_eq!(param(sub, "Makeup2NumTilesV"), Some("4"));
        assert_eq!(unknown, vec!["Unlabelled".to_owned()]);
    }

    /// A colour whose parameter the slot's presets do not export is a
    /// warning, and the material keeps its own value.
    #[test]
    fn a_colour_that_the_presets_do_not_export_is_not_applied() {
        let mut mtl = head();
        let skin_only = BTreeSet::from(["FinalSkinTone".to_owned()]);
        let mut unknown = customize_material(&mut mtl, &overrides(), None, &skin_only);
        unknown.sort();
        assert_eq!(unknown, ["CheekMakeupColor3", "Makeup2NumTilesV", "Unlabelled"]);
        let sub = &mtl.materials[0];
        assert_eq!(param(sub, "Makeup2DiffuseB"), None);
        assert!(param(sub, "FinalSkinTone").is_some_and(|t| t.starts_with("1,")));
        // No preset for the slot: nothing is applied.
        let mut mtl = head();
        assert_eq!(customize_material(&mut mtl, &overrides(), None, &BTreeSet::new()).len(), 4);
        assert_eq!(param(&mtl.materials[0], "FinalSkinTone"), Some("0.1,0.05,0.03"));
    }

    #[test]
    fn makeup_colours_are_the_layer_diffuse_of_their_channel() {
        let c = [0.0, 0.0, 0.0, 1.0];
        assert_eq!(shader_colour("EyeMakeupColor1", c).0, "Makeup1DiffuseR");
        assert_eq!(shader_colour("CheekMakeupColor2", c).0, "Makeup2DiffuseG");
        assert_eq!(shader_colour("LipMakeupColor3", c).0, "Makeup3DiffuseB");
        assert_eq!(shader_colour("EyeColor", c).0, "IrisColor");
        assert_eq!(shader_colour("DyeColor", c).0, "DyeColor");
        assert_eq!(shader_colour("TattooOffsetU", [2.0 / 255.0, 0.0, 0.0, 0.0]), ("TattooOffsetU".into(), "2".into()));
    }
}
