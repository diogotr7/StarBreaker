//! The values of one material for the binding table of its shader family.
//!
//! [`material_values`] reads a [`SubMaterial`] into
//! [`starbreaker_shadergraph::binding::MaterialValues`]: the public
//! parameters (the material's value, else the default of the shader,
//! [`ParamDefaults`]), and for each layer the sources `layer.<attribute>`,
//! `material.<attribute>` and `param.<public parameter>`; the tiling of each
//! texture slot and the static texture coordinate matrices of individual slots;
//! the engine-derived per-instance glow factor `$GlowFactor`; and the authored
//! `MtlFlags` bits (`MaterialValues::mtl_flags`); the parameters that the
//! add-on edits after import (`MaterialValues::live_params`, from
//! `SubMaterial::editable`). A value that no
//! file and no shader default has is left out. Malformed authored attributes,
//! parameters and tiling keep empty vectors so they cannot use absent defaults.
//! Nothing is invented: the variant is then not translated, and the report names the input;
//! [`layer_reason`] says why a layer gives no value.
//! [`fill_missing_layer_files`]: the engine's default block for a layer whose
//! file is not in the archive.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadergraph::binding::{LayerValues, MaterialValues, MissingLayerFile, Table};

use crate::mtl::{AuthoredAttribute, AuthoredTexture, MatLayer, PublicParam, SubMaterial};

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
        // Keep authored presence even when there is no numeric value. Neither
        // the shader default nor a packed field's if_missing can replace it.
        out.insert(p.name.clone(), numbers(&p.value).unwrap_or_default());
    }
    out
}

fn attributes(prefix: &str, attributes: &[AuthoredAttribute], out: &mut BTreeMap<String, Vec<f32>>) {
    for a in attributes {
        out.insert(format!("{prefix}.{}", a.name), numbers(&a.value).unwrap_or_default());
    }
}

/// The tiling U, V of a texture slot: its `TexMod` `TileU` and `TileV`. The
/// engine's tiling is 1 when the slot has no `TexMod` or the `TexMod` does
/// not set it. The engine gives a shader the tiling of a slot as a material
/// value (`DetailTiling`, `PM_DetailTiling` in the shader include
/// `FXConstantDefs`, is the tiling of the detail slot).
/// Authored tiling must be a finite scalar. An invalid axis leaves the
/// slot's tiling unavailable, rather than substituting the engine default.
fn tiling(texture: &AuthoredTexture) -> Option<[f32; 2]> {
    let modifier = texture.child_blocks.iter().find(|b| b.tag == "TexMod");
    let axis = |name| {
        let value = modifier.and_then(|m| m.attributes.iter().find(|a| a.name == name));
        match value {
            None => Some(1.0),
            Some(a) => a.value.trim().parse::<f32>().ok().filter(|v| v.is_finite()),
        }
    };
    Some([axis("TileU")?, axis("TileV")?])
}

/// The engine's per-instance glow factor of a material
/// (`PM_TintOverWrite_Opacity_fAlphaRef_GlowFactor.w`, read by
/// `GetPerInstanceGlowFactor`). The game sets it on the CPU (LIVE
/// `StarCitizen.exe`, `SRenderShaderResources::MT_UpdateConstants`, WOR-1466):
/// 0 without the linked-glow flag `MtlFlags` 0x8000, else 1, or 2 when
/// `TexSlot1` names a texture. GPU frames of two stars agree (WOR-4670): the
/// one with no texture has 1, the one with a `TexSlot1` image has 2.
pub(crate) fn glow_factor(sub: &SubMaterial) -> f32 {
    if sub.material_flags() & 0x8000 == 0 {
        0.0
    } else if sub.texture_slots.iter().any(|t| t.slot == "TexSlot1" && !t.path.is_empty()) {
        2.0
    } else {
        1.0
    }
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
        layers.insert(layer.name.clone(), LayerValues { sources, has_material: layer.resolved_material.is_some() });
    }
    let mut own = BTreeMap::new();
    attributes("", &sub.authored_attributes, &mut own);
    let mut attributes: BTreeMap<String, Vec<f32>> =
        own.into_iter().map(|(name, v)| (name.trim_start_matches('.').to_owned(), v)).collect();
    for texture in &sub.authored_textures {
        let value = match tiling(texture) {
            Some(value) => value.to_vec(),
            None => Vec::new(),
        };
        attributes.insert(format!("{}.Tiling", texture.slot), value);
    }
    attributes.insert("$GlowFactor".to_owned(), vec![glow_factor(sub)]);
    // These are the slots of the engine's three PER_MATERIAL TC matrices.
    // A matrix that moves with time keeps each cell that does not under its
    // own name, and each that does as an expression of the time (`moving`);
    // the reason stays for a graph that cannot read the moving cells.
    let mut unavailable = BTreeMap::new();
    let mut moving = BTreeMap::new();
    for slot in ["TexSlot1", "TexSlot2", "TexSlot9"] {
        let texture = sub.authored_textures.iter().find(|t| t.slot == slot);
        let name = format!("{slot}.TexCoordMatrix");
        match super::texmod::texture_matrix_in_time(texture) {
            Ok((matrix, None)) => {
                attributes.insert(name, matrix.iter().map(|c| c.constant().expect("static")).collect());
            }
            Ok((matrix, Some(why))) => {
                for (i, cell) in matrix.into_iter().enumerate() {
                    match cell.constant() {
                        Some(v) => { attributes.insert(format!("{name}.{i}"), vec![v]); }
                        None => { moving.insert(format!("{name}.{i}"), cell); }
                    }
                }
                unavailable.insert(name, why);
            }
            Err(why) => { unavailable.insert(name, why); }
        };
    }
    let virtual_inputs =
        sub.texture_slots.iter().filter(|slot| slot.is_virtual).map(|slot| slot.path.to_ascii_lowercase()).collect();
    let mtl_flags = sub.material_flags();
    let live_params = sub.editable.params.clone();
    MaterialValues {
        params,
        layers,
        attributes,
        has_palette,
        virtual_inputs,
        mtl_flags,
        unavailable,
        moving,
        live_params,
        ..MaterialValues::default()
    }
}

/// The layers of `sub` that the engine draws with its default block: those
/// whose file is not in the archive, and with [`MissingLayerFile::no_path`]
/// the entries that name no file.
pub(crate) fn default_block_layers<'a>(sub: &'a SubMaterial, rule: &MissingLayerFile) -> impl Iterator<Item = &'a MatLayer> {
    let no_path = if rule.no_path { &sub.layers_without_file[..] } else { &[] };
    sub.layers.iter().filter(|l| l.file_missing).chain(no_path)
}

/// Give each of the [`default_block_layers`] of `sub` the engine's default
/// block ([`Table::missing_layer_file`]), under its own attributes.
pub(crate) fn fill_missing_layer_files(values: &mut MaterialValues, sub: &SubMaterial, table: &Table) {
    let Some(rule) = &table.missing_layer_file else { return };
    for layer in default_block_layers(sub, rule) {
        // Another entry of the same name can have a file.
        if values.layers.get(&layer.name).is_some_and(|known| known.has_material) {
            continue;
        }
        let mut sources = rule.sources.clone();
        attributes("layer", &layer.authored_attributes, &mut sources);
        values.layers.insert(layer.name.clone(), LayerValues { sources, has_material: false });
    }
}

/// Why the layer `layer` of `sub` gives no value: missing data (a file that
/// the game data does not have, `in_game_data`; a layer file whose shader
/// does not have the parameters `no_param`, which the word reads, one or
/// more; a texture of the layer material, `no_file`, whose average the word
/// reads and which the game data does not have) or a missing
/// rule (no layer, a layer with no file). For the report of a refused material.
pub(crate) fn layer_reason(
    sub: &SubMaterial,
    layer: &str,
    in_game_data: &dyn Fn(&str) -> bool,
    no_param: &[String],
    no_file: Option<&str>,
) -> String {
    let Some(entry) = sub.layers.iter().find(|l| l.name.eq_ignore_ascii_case(layer)) else {
        return format!("the material has no layer {layer}");
    };
    let path = &entry.path;
    match &entry.resolved_material {
        _ if path.is_empty() => format!("the layer {layer} has no file"),
        Some(material) if !no_param.is_empty() => {
            format!("the shader {} of the layer material {path} has no parameter {}", material.shader, no_param.join(", "))
        }
        Some(_) => match no_file {
            Some(texture) => format!("the layer texture {texture} of the layer material {path} is not in the game data"),
            None => format!("the layer material {path} has no value for it"),
        },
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
