//! The values of one material for the binding table of its shader family.
//!
//! [`material_values`] reads a [`SubMaterial`] into
//! [`starbreaker_shadergraph::binding::MaterialValues`]: the public
//! parameters (the material's value, else the default of the shader,
//! [`ParamDefaults`]), and for each layer the sources `layer.<attribute>`,
//! `material.<attribute>` and `param.<public parameter>`; the tiling of each
//! texture slot and the texture coordinate matrix (`TexCoordMatrix`, only
//! for a material with no `TexMod`). A value that no
//! file and no shader default has is left out. Nothing is invented: the
//! variant is then not translated, and the report names the input;
//! [`layer_reason`] says why a layer gives no value.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadergraph::binding::{LayerValues, MaterialValues};

use crate::mtl::{AuthoredAttribute, AuthoredTexture, PublicParam, SubMaterial};

/// The defaults of the public parameters of a shader family, for a material
/// with these generation flags. They come from the shader source in the
/// user's own game data.
pub(crate) trait ParamDefaults {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>>;
}

/// `"0.5"` or `"1,0.5,0"` to the numbers. `None` if a part is not a number.
pub(crate) fn numbers(text: &str) -> Option<Vec<f32>> {
    text.split(',').map(|part| part.trim().parse::<f32>().ok().filter(|v| v.is_finite())).collect()
}

fn flags(string_gen_mask: &str) -> BTreeSet<String> {
    string_gen_mask.split('%').filter(|t| !t.is_empty()).map(str::to_owned).collect()
}

fn with_defaults(
    family: &str,
    flags: &BTreeSet<String>,
    authored: &[PublicParam],
    defaults: &dyn ParamDefaults,
) -> BTreeMap<String, Vec<f32>> {
    let mut out = defaults.defaults(family, flags);
    for p in authored {
        match numbers(&p.value) {
            Some(v) => drop(out.insert(p.name.clone(), v)),
            // The material has the parameter, with a value that is not a
            // number: the default of the shader is not its value.
            None => drop(out.remove(&p.name)),
        }
    }
    out
}

fn attributes(prefix: &str, attributes: &[AuthoredAttribute], out: &mut BTreeMap<String, Vec<f32>>) {
    for a in attributes {
        if let Some(v) = numbers(&a.value) {
            out.insert(format!("{prefix}.{}", a.name), v);
        }
    }
}

/// The tiling U, V of a texture slot: its `TexMod` `TileU` and `TileV`. The
/// engine's tiling is 1 when the slot has no `TexMod` or the `TexMod` does
/// not set it. The engine gives a shader the tiling of a slot as a material
/// value (`DetailTiling`, `PM_DetailTiling` in the shader include
/// `FXConstantDefs`, is the tiling of the detail slot).
fn tiling(texture: &AuthoredTexture) -> [f32; 2] {
    let modifier = texture.child_blocks.iter().find(|b| b.tag == "TexMod");
    ["TileU", "TileV"].map(|name| {
        let value = modifier.and_then(|m| m.attributes.iter().find(|a| a.name == name));
        value.and_then(|a| numbers(&a.value)).and_then(|v| v.first().copied()).unwrap_or(1.0)
    })
}

/// The texture coordinate matrix of the slots, row by row (the engine gives it
/// to a shader as `MatDecalOverlayTCMatrix`): the identity when no slot of
/// the material has a `TexMod`. A `TexMod` can move the coordinates over time
/// (an oscillator), so a material that has one has no value.
fn texture_matrix(textures: &[AuthoredTexture]) -> Option<Vec<f32>> {
    let modified = textures.iter().any(|t| t.child_blocks.iter().any(|b| b.tag == "TexMod"));
    (!modified).then(|| (0..16).map(|i| if i % 5 == 0 { 1.0 } else { 0.0 }).collect())
}

/// The values of `sub`. `has_palette`: the object has a tint palette.
#[cfg(test)]
pub(crate) fn material_values(sub: &SubMaterial, defaults: &dyn ParamDefaults, has_palette: bool) -> MaterialValues {
    material_values_with_flags(sub, &flags(&sub.string_gen_mask), defaults, has_palette)
}

/// The values of `sub` with the generation flags `material_flags` (the
/// flags as the engine has them, `select::engine_flags`). `has_palette`: the
/// object has a tint palette.
pub(crate) fn material_values_with_flags(
    sub: &SubMaterial,
    material_flags: &BTreeSet<String>,
    defaults: &dyn ParamDefaults,
    has_palette: bool,
) -> MaterialValues {
    let params = with_defaults(&sub.shader, material_flags, &sub.public_params, defaults);
    let mut layers = BTreeMap::new();
    for layer in &sub.layers {
        let mut sources = BTreeMap::new();
        attributes("layer", &layer.authored_attributes, &mut sources);
        if let Some(material) = &layer.resolved_material {
            attributes("material", &material.authored_attributes, &mut sources);
            let mask = material.authored_attributes.iter().find(|a| a.name == "StringGenMask");
            let layer_flags = flags(mask.map_or("", |a| a.value.as_str()));
            for (name, v) in with_defaults(&material.shader, &layer_flags, &material.public_params, defaults) {
                sources.insert(format!("param.{name}"), v);
            }
        }
        layers.insert(layer.name.clone(), LayerValues { sources });
    }
    let mut own = BTreeMap::new();
    attributes("", &sub.authored_attributes, &mut own);
    let mut attributes: BTreeMap<String, Vec<f32>> =
        own.into_iter().map(|(name, v)| (name.trim_start_matches('.').to_owned(), v)).collect();
    for texture in &sub.authored_textures {
        attributes.insert(format!("{}.Tiling", texture.slot), tiling(texture).to_vec());
    }
    if let Some(matrix) = texture_matrix(&sub.authored_textures) {
        attributes.insert("TexCoordMatrix".to_owned(), matrix);
    }
    let virtual_inputs =
        sub.texture_slots.iter().filter(|slot| slot.is_virtual).map(|slot| slot.path.to_ascii_lowercase()).collect();
    MaterialValues { params, layers, attributes, has_palette, virtual_inputs, ..MaterialValues::default() }
}

/// Why the layer `layer` of `sub` gives no value: missing data (a file that
/// the game data does not have, `in_game_data`) or a missing rule (no layer,
/// a layer with no file). For the report of a refused material.
pub(crate) fn layer_reason(sub: &SubMaterial, layer: &str, in_game_data: &dyn Fn(&str) -> bool) -> String {
    let Some(entry) = sub.layers.iter().find(|l| l.name.eq_ignore_ascii_case(layer)) else {
        return format!("the material has no layer {layer}");
    };
    let path = &entry.path;
    match &entry.resolved_material {
        _ if path.is_empty() => format!("the layer {layer} has no file"),
        Some(_) => format!("the layer material {path} has no value for it"),
        None if in_game_data(path) => format!("the layer file {path} is not read"),
        None => format!("the layer file {path} is not in the game data"),
    }
}

/// `sub` with the public parameter `name` set to `value`. All other values
/// of the material are kept.
pub(crate) fn with_parameter(sub: &SubMaterial, name: &str, value: f32) -> SubMaterial {
    let mut out = sub.clone();
    out.public_params.retain(|p| p.name != name);
    out.public_params.push(PublicParam { name: name.to_owned(), value: value.to_string() });
    out
}
