//! What a material is for the relief decals over another object, from its record: [`ReliefFacts`].
//!
//! The port of `cover_kind` and `alpha_map_path` (`importer/relief_pom_host_foreign_cover.py`),
//! `_light` (`importer/relief_pom_over_light.py`) and `_material_is_mesh_decal_host_candidate`
//! (`importer/builders.py`) of the add-on at the tag `last-material-builder`, which have the
//! reasons. The pass itself is `starbreaker_blend::relief_hosts`.

use serde_json::{Map, Value};
use starbreaker_blend::relief_hosts::{Cover, LightKind, Material};

use super::decal_rules::{draws_blended, has_token, illum_is_relief, Role};
use super::material_template::template;
use super::package_files::text;

/// The facts of one material.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ReliefFacts {
    /// All but the number of the alpha map.
    pub(super) material: Material,
    /// The file of its `TexSlot1` map in the export. `None`: it has none, it is virtual, or it moves.
    pub(super) alpha_map: Option<String>,
}

impl ReliefFacts {
    /// `is_relief` is what the record says: it holds only for a material that is built from its graph.
    pub(super) fn of(record: &Map<String, Value>) -> Self {
        let cover = cover(record);
        let light = (cover == Some(Cover::Light)).then(|| if draws_blended(record) { LightKind::Blended } else { LightKind::Opaque });
        let role = Role::of(record);
        // A record with no family is no surface of the game.
        let is_host = role == Role::Host && family(record).is_some() && template(record).is_some();
        let material = Material { is_host, light, is_relief: role == Role::Relief, cover, alpha_map: None };
        Self { material, alpha_map: alpha_map(record).map(str::to_string) }
    }
}

fn family(record: &Map<String, Value>) -> Option<&str> {
    text(record, "shader_family").map(str::trim)
}

fn cover(record: &Map<String, Value>) -> Option<Cover> {
    let is_illum = family(record) == Some("Illum");
    if !has_token(record, &["DECAL"]) && family(record) != Some("MeshDecal") {
        return (is_illum && glows(record)).then_some(Cover::Light);
    }
    if has_token(record, &["PARALLAX_OCCLUSION_MAPPING"]) || (is_illum && illum_is_relief(record)) {
        return None;
    }
    let inputs = record.get("virtual_inputs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let takes_palette_decal = inputs.into_iter().any(|input| input.trim().eq_ignore_ascii_case("$tintpalettedecal"));
    if has_token(record, &["STENCIL_MAP"]) && takes_palette_decal {
        return Some(Cover::Marking);
    }
    Some(Cover::Decal { glows: is_illum && glows(record) })
}

/// The colour times the strength is above 0.
fn glows(record: &Map<String, Value>) -> bool {
    let Some(emissive) = record.get("emissive") else { return false };
    let is_lit = |value: &Value| value.as_f64().is_some_and(|value| value > 0.0);
    emissive.get("strength").is_some_and(is_lit) && emissive.get("color").and_then(Value::as_array).is_some_and(|colour| colour.iter().any(is_lit))
}

fn alpha_map(record: &Map<String, Value>) -> Option<&str> {
    let slots = record.get("texture_slots").and_then(Value::as_array)?;
    let is_virtual = |slot: &Value| slot.get("is_virtual").and_then(Value::as_bool) == Some(true);
    let map = slots.iter().find(|slot| slot.get("slot").and_then(Value::as_str) == Some("TexSlot1") && !is_virtual(slot))?;
    let blocks = map.get("authored_child_blocks").and_then(Value::as_array);
    let moves = blocks.into_iter().flatten().any(|block| block.get("tag").and_then(Value::as_str) == Some("TexMod"));
    map.get("export_path").and_then(Value::as_str).filter(|_| !moves)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const POM: &str = "PARALLAX_OCCLUSION_MAPPING";
    const RELIEF_DECAL: &str = "536870912";

    fn facts(family: &str, tokens: &[&str], change: Value) -> ReliefFacts {
        let mut record = json!({
            "shader_family": family,
            "decoded_feature_flags": {"tokens": tokens, "has_parallax_occlusion_mapping": tokens.contains(&POM)},
            "authored_attributes": [{"name": "Opacity", "value": "1"}],
        });
        for (field, value) in change.as_object().into_iter().flatten() {
            record[field] = value.clone();
        }
        ReliefFacts::of(record.as_object().unwrap())
    }

    fn glow() -> Value {
        json!({"color": [0.0, 0.5, 0.0], "strength": 2.0})
    }

    #[test]
    fn a_host_is_a_solid_surface_that_the_game_draws() {
        let is_host = |family: &str, change| facts(family, &[], change).material.is_host;
        assert!(is_host("HardSurface", Value::Null) && is_host("Illum", Value::Null));
        for family in ["MeshDecal", "GlassPBR", "NoDraw"] {
            assert!(!is_host(family, Value::Null), "{family}");
        }
        assert!(!is_host("HardSurface", json!({"activation_state": {"state": "inactive"}})), "WOR-3705");
        assert!(!is_host("Illum", json!({"authored_attributes": [{"name": "Opacity", "value": "0.5"}]})), "WOR-3174");
        assert!(!is_host("HardSurface", json!({"shader_family": null})), "WOR-3710");
    }

    #[test]
    fn a_light_is_an_illum_that_glows() {
        let light = |family: &str, tokens: &[&str], change| facts(family, tokens, change).material.light;
        assert_eq!(light("Illum", &[], json!({"emissive": glow()})), Some(LightKind::Opaque));
        assert_eq!(light("Illum", &[], json!({"emissive": glow(), "authored_attributes": []})), Some(LightKind::Blended));
        assert_eq!(light("HardSurface", &[], json!({"emissive": glow()})), None);
        assert_eq!(light("Illum", &["DECAL"], json!({"emissive": glow()})), None, "a decal");
        for dark in [json!({"color": [1.0, 1.0, 1.0], "strength": 0.0}), json!({"color": [0.0, 0.0, 0.0], "strength": 1.0})] {
            assert_eq!(light("Illum", &[], json!({"emissive": dark})), None, "{dark}");
        }
    }

    #[test]
    fn a_cover_is_a_light_a_marking_or_a_colour_decal() {
        let cover = |family: &str, tokens: &[&str], change| facts(family, tokens, change).material.cover;
        assert_eq!(cover("Illum", &[], json!({"emissive": glow()})), Some(Cover::Light));
        assert_eq!(cover("HardSurface", &[], Value::Null), None);
        assert_eq!(cover("MeshDecal", &[], json!({"emissive": glow()})), Some(Cover::Decal { glows: false }), "only an Illum glows");
        assert_eq!(cover("Illum", &["DECAL"], json!({"emissive": glow()})), Some(Cover::Decal { glows: true }));
        assert_eq!(cover("MeshDecal", &[POM], Value::Null), None, "a relief is no cover");
        let relief = json!({"authored_attributes": [{"name": "MtlFlags", "value": RELIEF_DECAL}]});
        assert_eq!(cover("Illum", &["DECAL"], relief.clone()), None);
        assert_eq!(cover("HardSurface", &["DECAL"], relief), Some(Cover::Decal { glows: false }), "only an Illum is such a relief");
        let palette = json!({"virtual_inputs": ["$TintPaletteDecal"]});
        assert_eq!(cover("MeshDecal", &["STENCIL_MAP"], palette.clone()), Some(Cover::Marking));
        assert_eq!(cover("MeshDecal", &[], palette), Some(Cover::Decal { glows: false }));
    }

    #[test]
    fn a_moving_or_virtual_map_has_no_alpha() {
        let map = |slots: Value| facts("MeshDecal", &[], json!({"texture_slots": slots})).alpha_map;
        let file = |virtual_: bool, tag: &str| json!({"slot": "TexSlot1", "is_virtual": virtual_, "export_path": "a.png", "authored_child_blocks": [{"tag": tag}]});
        assert_eq!(map(json!([{"slot": "TexSlot2", "export_path": "b.png"}, file(false, "Other")])).as_deref(), Some("a.png"));
        assert_eq!(map(json!([file(false, "TexMod")])), None);
        assert_eq!(map(json!([file(true, "Other")])), None);
        assert_eq!(map(json!([])), None);
    }
}
