//! The template of a material: the port of `template_plan_for_submaterial` in the add-on's
//! `templates.py` at the tag `last-material-builder`. [`template`] gives the key, the blend mode
//! and the shadow.

use serde_json::{Map, Value};

/// Families that the engine draws in the forward transparent pass, blended over the scene.
pub(super) const FORWARD_TRANSPARENT_FAMILIES: [&str; 5] = ["GlassPBR", "Hologram", "HologramCIG", "Shield_Holo", "UIMesh"];
/// Effect families that keep the case of their `.mtl` file.
const EFFECT_FAMILIES_ANY_CASE: [&str; 2] = ["ping", "vfx_transparent"];
/// The lists of a record that name its textures.
const TEXTURE_LISTS: [&str; 4] = ["texture_slots", "direct_textures", "derived_textures", "virtual_inputs"];

/// What a material needs of its template.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Template {
    /// `starbreaker_template_key`.
    pub key: &'static str,
    /// Drawn over the scene (`BLEND`), not with the solid surfaces.
    pub blended: bool,
    /// Its picture is the UI of its object.
    pub is_screen: bool,
    /// A thin sheet over another surface (`_plan_casts_no_shadows`).
    pub casts_no_shadow: bool,
}

/// True when the shader of the record has this feature.
pub(super) fn has_feature(record: &Map<String, Value>, flag: &str) -> bool {
    record.get("decoded_feature_flags").and_then(|flags| flags.get(flag)) == Some(&Value::Bool(true))
}

/// The game draws only the front of its faces.
pub(super) fn culls_back(record: &Map<String, Value>) -> bool {
    record.get("alpha_config").and_then(|alpha| alpha.get("cull_back")) == Some(&Value::Bool(true))
}

/// True when the material draws in the state that the exporter gives it.
pub(super) fn is_active(record: &Map<String, Value>) -> bool {
    let state = record.get("activation_state").and_then(|state| state.get("state")).and_then(Value::as_str);
    state.is_none_or(|state| state == "active")
}

/// `None`: the game does not draw the surface (the template `nodraw`).
pub(super) fn template(record: &Map<String, Value>) -> Option<Template> {
    let family = record.get("shader_family").and_then(Value::as_str).unwrap_or_default();
    let has_stencil = has_feature(record, "has_stencil_map");
    let is_decal = family == "MeshDecal" || has_feature(record, "has_decal") || (has_stencil && family != "HardSurface");
    let is_active = is_active(record);

    // `stencil_only`: the pass only marks the stencil buffer.
    let is_hidden = family == "NoDraw" || record.contains_key("stencil_only") || is_empty_livery_decal(record);
    if is_hidden || (!is_active && !is_decal) {
        return None;
    }
    let template = |key, blended| Some(Template { key, blended, is_screen: false, casts_no_shadow: false });
    if ["Layer", "LayerBlend_V2"].contains(&family) {
        return template("layered_wear", false);
    }
    if is_decal {
        return Some(Template { key: "decal_stencil", blended: false, is_screen: false, casts_no_shadow: true });
    }
    if has_feature(record, "has_parallax_occlusion_mapping") {
        return Some(Template { key: "parallax_pom", blended: true, is_screen: false, casts_no_shadow: has_stencil });
    }
    match family {
        "DisplayScreen" | "Monitor" | "UIPlane" => Some(Template { key: "screen_hud", blended: true, is_screen: true, casts_no_shadow: false }),
        "HumanSkin_V2" | "Eye" | "Organic" => template("biological", false),
        "HairPBR" => template("hair", false),
        "GlassPBR" => template("physical_surface", true),
        _ if FORWARD_TRANSPARENT_FAMILIES.contains(&family) || EFFECT_FAMILIES_ANY_CASE.iter().any(|name| family.eq_ignore_ascii_case(name)) => {
            template("effects", true)
        }
        _ => template("physical_surface", false),
    }
}

/// `_is_empty_livery_decal`: a livery decal with no picture at all. One with `$TintPaletteDecal`
/// is not empty: the palette names its picture, or it draws nothing (WOR-3873).
fn is_empty_livery_decal(record: &Map<String, Value>) -> bool {
    let is_livery = record.get("submaterial_name").and_then(Value::as_str).is_some_and(|name| name.eq_ignore_ascii_case("livery_decal"));
    let has_texture = TEXTURE_LISTS.iter().any(|list| record.get(*list).and_then(Value::as_array).is_some_and(|items| !items.is_empty()));
    is_livery && !has_texture
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn of(record: Value) -> &'static str {
        template(record.as_object().unwrap()).map_or("nodraw", |template| template.key)
    }

    /// These rules come before the ones for layers and decals.
    #[test]
    fn a_surface_that_the_game_does_not_draw_is_nodraw() {
        for record in [
            json!({"shader_family": "NoDraw"}),
            json!({"shader_family": "MeshDecal", "stencil_only": {}}),
            json!({"shader_family": "LayerBlend_V2", "activation_state": {"state": "inactive"}}),
            json!({"shader_family": "MeshDecal", "submaterial_name": "Livery_Decal", "texture_slots": []}),
        ] {
            assert_eq!(of(record.clone()), "nodraw", "{record}");
        }
    }

    /// An inactive decal stays a decal: only its build knows if it has a source to draw.
    #[test]
    fn a_thin_sheet_casts_no_shadow() {
        let relief = |family: &str, has_stencil: bool| {
            json!({"shader_family": family, "decoded_feature_flags": {"has_stencil_map": has_stencil, "has_parallax_occlusion_mapping": true}})
        };
        for (record, key, casts_no_shadow) in [
            (json!({"shader_family": "MeshDecal", "activation_state": {"state": "inactive"}}), "decal_stencil", true),
            (json!({"shader_family": "Illum", "decoded_feature_flags": {"has_stencil_map": true}}), "decal_stencil", true),
            (relief("HardSurface", true), "parallax_pom", true),
            (relief("HardSurface", false), "parallax_pom", false),
        ] {
            let made = template(record.as_object().unwrap()).unwrap();
            assert_eq!((made.key, made.casts_no_shadow), (key, casts_no_shadow), "{record}");
        }
    }

    /// The order of the rules: a stencil map is a decal on each family but `HardSurface`.
    #[test]
    fn a_stencil_map_is_no_decal_on_a_hard_surface() {
        assert_eq!(of(json!({"shader_family": "HardSurface", "decoded_feature_flags": {"has_stencil_map": true}})), "physical_surface");
        assert_eq!(of(json!({"shader_family": "LayerBlend_V2", "decoded_feature_flags": {"has_stencil_map": true}})), "layered_wear");
        assert_eq!(of(json!({"shader_family": "Illum", "submaterial_name": "livery_decal", "virtual_inputs": ["x"]})), "physical_surface");
        assert_eq!(of(json!({"shader_family": "Monitor"})), "screen_hud");
    }

    /// The exporter calls it inactive, as its picture is no file: the palette names it (WOR-3873).
    #[test]
    fn a_livery_decal_with_the_palette_picture_is_not_empty() {
        let livery = |virtual_inputs: Value| {
            of(json!({
                "shader_family": "MeshDecal", "submaterial_name": "livery_decal", "virtual_inputs": virtual_inputs,
                "activation_state": {"state": "inactive", "reason": "missing_base_color_texture"},
            }))
        };
        assert_eq!(livery(json!([])), "nodraw");
        assert_eq!(livery(json!(["$TintPaletteDecal"])), "decal_stencil");
    }
}
