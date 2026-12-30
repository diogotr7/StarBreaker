//! What a projected decal reads from its material, or why it is not drawn: [`decal_material`].
//!
//! The port of `projector_refusals` and `decal_material` in the add-on's
//! `runtime/projected_decal_utils.py` at the tag `last-material-builder`, which has the reasons. Each
//! refusal is a name that the empty of the projector and the report of the package keep.

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use starbreaker_nodes::{DecalMaterial, DecalTexture};

use super::holo_volumes::PngImage;
use super::package_files::{text, Package};
use super::scene_library_blend_path;

const SHADER: &str = "Decal";
/// The permutations with another clip, attenuation or layer.
const UNSUPPORTED_PERMUTATIONS: [&str; 4] = ["BIPLANAR_PROJECTION", "SPRITE_ANIMATION", "PARALLAX_OCCLUSION_MAPPING", "PLANET_DRIVEN_SHADING"];
/// The material attributes, and which of them are numbers.
const ATTRIBUTES: [(&str, bool); 5] = [("Diffuse", true), ("Specular", true), ("Opacity", true), ("Shininess", true), (GEN_MASK, false)];
const GEN_MASK: &str = "StringGenMask";
/// The public parameters, and the number of values that a list of choices has (from 0 on).
const PARAMETERS: [(&str, Option<u32>); 10] = [
    ("AlphaFalloff", None), ("AngleFadeThreshold", None), ("ColorBlendFactor", None), ("NormalBlendFactor", None),
    ("GlossySpecularBlendFactor", None), ("AlbedoBlendMode", Some(4)), ("NormalBlendMode", Some(2)), ("SpecGlossBlendMode", Some(2)),
    ("ObjectTypeCullMask", Some(3)), ("IndoorCull", Some(2)),
];
/// The bit of `ObjectTypeCullMask` that leaves static objects out: each object of an export is one.
const CULLS_STATIC: i64 = 2;
/// The role of each texture, and the flag without which the pass does not read it.
const TEXTURES: [(&str, Option<&str>); 4] =
    [("base_color", None), ("normal_gloss", Some(NORMAL_MAP)), ("specular_support", Some(SPECULAR_MAP)), ("opacity", Some(OPACITY_MAP))];
const NORMAL_MAP: &str = "NORMAL_MAP";
const SPECULAR_MAP: &str = "SPECULAR_MAP";
const OPACITY_MAP: &str = "OPACITY_MAP";
/// `MatSpecColor.w = Shininess / 255` (`crates/starbreaker-shadergraph/data/Layer.json`).
const SHININESS_DIVISOR: f64 = 255.0;
/// The gloss has no texture, so it does not blend, and the colour does.
const GLOSS_SLOT_EMPTY: &str = "projector_gloss_slot_empty";

/// A decal that is drawn, and what of it is refused.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Decal {
    pub(super) material: DecalMaterial,
    pub(super) channel_refusals: Vec<String>,
}

/// The paths of the textures, in the order of [`TEXTURES`].
type Paths = [Option<String>; 4];

/// `_named_values`: the last value of each name.
fn named<'r>(record: &'r Map<String, Value>, field: &str, name: &str) -> Option<&'r str> {
    let items = record.get(field)?.as_array()?;
    items.iter().rev().find(|item| item.get("name").and_then(Value::as_str) == Some(name))?.get("value")?.as_str()
}

/// `_floats`: numbers with commas between them.
fn numbers(text: &str) -> Option<Vec<f64>> {
    text.split(',').map(|part| part.trim().parse().ok()).collect()
}

/// The value of a public parameter: authored, resolved, or the default that the shader declares.
fn parameter(record: &Map<String, Value>, name: &str) -> Option<f64> {
    if let Some(authored) = named(record, "authored_public_params", name) {
        return one(numbers(authored)?);
    }
    match record.get("public_params").and_then(|params| params.get(name)).filter(|value| !value.is_null()) {
        Some(Value::String(text)) => one(numbers(text)?),
        Some(value) => value.as_f64(),
        None => one(record.get("declared_param_defaults")?.get(name)?.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?),
    }
}

fn one(values: Vec<f64>) -> Option<f64> {
    if let [value] = values[..] { Some(value) } else { None }
}

/// The texture slot of that role with a file.
fn texture_slot<'r>(record: &'r Map<String, Value>, role: &str) -> Option<&'r Map<String, Value>> {
    let slots = record.get("texture_slots")?.as_array()?.iter().filter_map(Value::as_object);
    slots.into_iter().find(|slot| text(slot, "role") == Some(role) && text(slot, "export_path").is_some_and(|path| !path.is_empty()))
}

/// The number as Python writes it, in the name of a refusal.
fn shown(value: f64) -> String {
    if value.fract() == 0.0 { format!("{value:.0}") } else { value.to_string() }
}

/// Python's truth of a JSON value.
fn is_set(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// The decal of a material record and the paths of its textures, or every reason against it.
/// The textures of the decal have only their paths.
fn read(record: &Map<String, Value>) -> Result<(Decal, Paths), Vec<String>> {
    let shader = text(record, "shader").unwrap_or_default();
    if shader != SHADER {
        return Err(vec![format!("projector_shader_unsupported:{shader}")]);
    }
    let mut refusals = Vec::new();
    let mask: BTreeSet<&str> =
        named(record, "authored_attributes", GEN_MASK).unwrap_or_default().split('%').map(str::trim).filter(|token| !token.is_empty()).collect();
    refusals.extend(UNSUPPORTED_PERMUTATIONS.iter().filter(|flag| mask.contains(*flag)).map(|flag| format!("projector_permutation_unsupported:{flag}")));

    let mut attributes = Vec::new();
    for (name, is_number) in ATTRIBUTES {
        let value = named(record, "authored_attributes", name);
        match value.map(|value| if is_number { numbers(value).filter(|values| matches!(values.len(), 1 | 3)) } else { Some(Vec::new()) }) {
            Some(Some(values)) => attributes.push(values),
            _ => refusals.push(format!("projector_param_missing:{name}")),
        }
    }
    let mut parameters = Vec::new();
    for (name, choices) in PARAMETERS {
        let Some(value) = parameter(record, name) else {
            refusals.push(format!("projector_param_missing:{name}"));
            continue;
        };
        if choices.is_some_and(|choices| !(0..choices).any(|choice| value == f64::from(choice))) {
            refusals.push(format!("projector_blend_mode_unknown:{name}={}", shown(value)));
        }
        parameters.push((name, value));
    }
    let value_of = |name: &str| parameters.iter().find(|(own, _)| *own == name).map(|(_, value)| *value);
    if value_of("ObjectTypeCullMask").is_some_and(|mask| mask as i64 & CULLS_STATIC != 0) {
        refusals.push("projector_static_receivers_excluded".into());
    }
    // It needs the visibility areas of the running game.
    if value_of("IndoorCull") == Some(1.0) {
        refusals.push("projector_indoor_cull_unavailable".into());
    }
    let paths: Paths = TEXTURES.map(|(role, flag)| {
        let slot = texture_slot(record, role);
        if slot.and_then(|slot| slot.get("texture_transform")).is_some_and(is_set) {
            refusals.push(format!("projector_texture_transform_unsupported:{role}"));
        }
        if slot.is_none() && flag.is_none_or(|flag| mask.contains(flag)) {
            refusals.push(format!("projector_texture_missing:{role}"));
        }
        slot.and_then(|slot| text(slot, "export_path")).map(str::to_string)
    });
    if !refusals.is_empty() {
        return Err(refusals);
    }

    // Each attribute and parameter is there: a missing one is a refusal.
    let [alpha_falloff, angle_fade_threshold, color_blend_factor, normal, glossy_specular, albedo_mode, normal_mode, spec_gloss_mode, _, _] =
        std::array::from_fn(|i| parameters[i].1);
    let triplet = |values: &[f64]| if let [r, g, b] = *values { [r, g, b] } else { [values[0]; 3] };
    let path = |index: usize, flag: &str| paths[index].clone().filter(|_| mask.contains(flag));
    let has_gloss = paths[1].is_some();
    let paths = [paths[0].clone(), paths[1].clone(), path(2, SPECULAR_MAP), path(3, OPACITY_MAP)];
    let bare = |path: &Option<String>| path.clone().map(|path| (path, ""));
    let material = DecalMaterial {
        alpha_falloff,
        angle_fade_threshold,
        color_blend_factor,
        normal_blend_factor: if mask.contains(NORMAL_MAP) { normal } else { 0.0 },
        glossy_specular_blend_factor: if has_gloss { glossy_specular } else { 0.0 },
        albedo_blend_mode: albedo_mode,
        normal_blend_mode: normal_mode,
        spec_gloss_blend_mode: spec_gloss_mode,
        diffuse: triplet(&attributes[0]),
        specular: triplet(&attributes[1]),
        opacity: attributes[2][0],
        gloss: attributes[3][0] / SHININESS_DIVISOR,
        base_color: bare(&paths[0]).expect("a missing base colour is a refusal"),
        normal_gloss: bare(&paths[1]),
        specular_map: bare(&paths[2]),
        opacity_map: bare(&paths[3]),
    };
    let channel_refusals = if has_gloss { Vec::new() } else { vec![GLOSS_SLOT_EMPTY.to_string()] };
    Ok((Decal { material, channel_refusals }, paths))
}

/// The decal of the sidecar at `path`, with its textures as `scene.blend` names them, or every
/// reason against it.
pub(super) fn decal_material(package: &Package, path: &str) -> Result<Decal, Vec<String>> {
    let sidecar = package.files.sidecar(path).ok_or_else(|| vec!["projector_material_sidecar_unreadable".to_string()])?;
    let [record] = &sidecar.records[..] else { return Err(vec!["projector_submaterial_ambiguous".into()]) };
    let (mut decal, paths) = read(record)?;
    let missing: Vec<String> = TEXTURES
        .iter()
        .zip(&paths)
        .filter(|(_, path)| path.as_ref().is_some_and(|path| !package.files.has(path)))
        .map(|((role, _), _)| format!("projector_texture_file_missing:{role}"))
        .collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    let in_scene = |texture: &mut DecalTexture, is_color: bool| {
        let image = package.files.bytes(&texture.0).filter(|_| is_color).and_then(|png| PngImage::read(&png));
        let color_space = if is_color { image.map_or("sRGB", |image| image.color_space) } else { "Non-Color" };
        *texture = (scene_library_blend_path(package.name, &texture.0), color_space);
    };
    let DecalMaterial { base_color, normal_gloss, specular_map, opacity_map, .. } = &mut decal.material;
    in_scene(base_color, true);
    normal_gloss.iter_mut().for_each(|texture| in_scene(texture, false));
    specular_map.iter_mut().for_each(|texture| in_scene(texture, true));
    opacity_map.iter_mut().for_each(|texture| in_scene(texture, false));
    Ok(decal)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A decal with a normal map, and `change` in its fields.
    fn record(change: Value) -> Map<String, Value> {
        let mut record = json!({
            "shader": "Decal",
            "authored_attributes": [
                {"name": "StringGenMask", "value": "%NORMAL_MAP"}, {"name": "Diffuse", "value": "0.5,0.25,1"},
                {"name": "Specular", "value": "0.04"}, {"name": "Opacity", "value": "0.60000002"}, {"name": "Shininess", "value": "51"}],
            "authored_public_params": [{"name": "AlbedoBlendMode", "value": "1"}, {"name": "ColorBlendFactor", "value": "0.75"}],
            "public_params": {"ColorBlendFactor": 0.5, "AlphaFalloff": 2, "NormalBlendFactor": 0.5},
            "declared_param_defaults": {
                "AlphaFalloff": [4.0], "AngleFadeThreshold": [0.55], "GlossySpecularBlendFactor": [1.0], "NormalBlendMode": [0.0],
                "SpecGlossBlendMode": [1.0], "ObjectTypeCullMask": [0.0], "IndoorCull": [0.0]},
            "texture_slots": [
                {"role": "base_color", "export_path": "Data/paint.png"}, {"role": "normal_gloss", "export_path": "Data/paint_ddna.png"},
                {"role": "opacity", "export_path": "Data/opacity.png"}],
        });
        for (field, value) in change.as_object().into_iter().flatten() {
            record[field] = value.clone();
        }
        let Value::Object(record) = record else { unreachable!() };
        record
    }

    #[test]
    fn a_parameter_is_authored_then_resolved_then_declared() {
        let (Decal { material, channel_refusals }, _) = read(&record(Value::Null)).unwrap();
        assert_eq!((material.color_blend_factor, material.alpha_falloff, material.angle_fade_threshold), (0.75, 2.0, 0.55));
        assert_eq!((material.albedo_blend_mode, material.spec_gloss_blend_mode, material.normal_blend_factor), (1.0, 1.0, 0.5));
        assert_eq!((material.diffuse, material.specular, material.opacity, material.gloss), ([0.5, 0.25, 1.0], [0.04; 3], 0.60000002, 0.2));
        assert!(material.opacity_map.is_none(), "its flag is not set");
        assert!(channel_refusals.is_empty());
    }

    #[test]
    fn a_decal_with_no_gloss_texture_keeps_its_colour() {
        let mask = json!([{"name": "StringGenMask", "value": ""}, {"name": "Diffuse", "value": "1"}, {"name": "Specular", "value": "1"},
            {"name": "Opacity", "value": "1"}, {"name": "Shininess", "value": "255"}]);
        let slots = json!([{"role": "base_color", "export_path": "Data/paint.png"}]);
        let (Decal { material, channel_refusals }, _) = read(&record(json!({"authored_attributes": mask, "texture_slots": slots}))).unwrap();
        assert_eq!(channel_refusals, ["projector_gloss_slot_empty"]);
        assert_eq!((material.glossy_specular_blend_factor, material.normal_blend_factor), (0.0, 0.0));
    }

    #[test]
    fn each_reason_against_a_decal_has_its_name() {
        let refusals = |change: Value| read(&record(change)).unwrap_err();
        assert_eq!(refusals(json!({"shader": "Illum"})), ["projector_shader_unsupported:Illum"]);
        let params = json!([{"name": "AlbedoBlendMode", "value": "7"}, {"name": "NormalBlendMode", "value": "0.5"},
            {"name": "ObjectTypeCullMask", "value": "2"}, {"name": "IndoorCull", "value": "1"}, {"name": "AlphaFalloff", "value": "1,2"}]);
        assert_eq!(refusals(json!({"authored_public_params": params})), [
            "projector_param_missing:AlphaFalloff", "projector_blend_mode_unknown:AlbedoBlendMode=7", "projector_blend_mode_unknown:NormalBlendMode=0.5",
            "projector_static_receivers_excluded", "projector_indoor_cull_unavailable",
        ]);
        let attributes = json!([{"name": "StringGenMask", "value": "%NORMAL_MAP%SPRITE_ANIMATION"}, {"name": "Diffuse", "value": "1,2"}]);
        let slots = json!([{"role": "base_color", "export_path": "Data/paint.png", "texture_transform": {"scale": [2, 2]}}]);
        assert_eq!(refusals(json!({"authored_attributes": attributes, "texture_slots": slots})), [
            "projector_permutation_unsupported:SPRITE_ANIMATION", "projector_param_missing:Diffuse", "projector_param_missing:Specular",
            "projector_param_missing:Opacity", "projector_param_missing:Shininess", "projector_texture_transform_unsupported:base_color",
            "projector_texture_missing:normal_gloss",
        ]);
    }
}
