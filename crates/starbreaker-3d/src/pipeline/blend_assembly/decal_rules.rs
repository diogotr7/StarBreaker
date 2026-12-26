//! How a material takes part in the relief decals, from its record in the material sidecar:
//! [`decal_surface`] and [`Role`].
//!
//! The port of `importer/relief_pom_kind.py`, `_is_painted_decal` (`importer/decals.py`) and
//! `_material_is_mesh_decal_host_candidate` (`importer/builders.py`) in the add-on, which have the
//! reasons. `shader_graph::relief_decal` and `decal_host::submaterial_role` are the same rules on
//! the game's material file, before the record is written.

use serde_json::{Map, Value};
use starbreaker_nodes::DecalSurface;

use super::material_template::{has_feature, FORWARD_TRANSPARENT_FAMILIES};
use super::package_files::text;

/// `MtlFlags` bit of a relief decal, and the one of an additive material.
const RELIEF_DECAL: u64 = 0x2000_0000;
const ADDITIVE: u64 = 0x4;
/// Tokens and texture roles with a colour, coverage or tint of their own.
const COLOUR_ART_TOKENS: [&str; 2] = ["STENCIL_MAP", "BLENDLAYER"];
const COLOUR_ART_ROLES: [&str; 6] = ["decal_sheet", "opacity", "stencil", "tint_mask", "tint_palette_decal", "render_to_texture"];
const COLOUR_ART_VIRTUAL_INPUTS: [&str; 2] = ["$tintpalettedecal", "$rendertotexture"];
/// Tokens and texture slots of a `MeshDecal` that shows more than a relief.
const VISIBLE_TOKENS: [&str; 4] = ["DECAL", "STENCIL_MAP", "DECAL_OPACITY_MAP", "DISABLE_ALPHA_BLEND"];
const VISIBLE_SLOTS: [&str; 4] = ["texslot5", "texslot6", "texslot7", "texslot8"];
/// The slot that a relief with the bit can use: a tint mask.
const TINT_MASK_SLOT: &str = "texslot6";

/// What a material built from its graph is to a slot of the decal host split (`decal_host.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// A relief decal: it draws in a copy of its host.
    Relief,
    /// A `MeshDecal` with parallax and its own surface. The add-on gives it the colour of its host.
    HostTinted,
    /// A surface that such a decal draws on.
    Host,
    Other,
}

impl Role {
    pub(super) fn of(record: &Map<String, Value>) -> Self {
        let family = text(record, "shader_family").unwrap_or_default();
        if matches!(decal_surface(record), Some(DecalSurface::Relief { .. })) {
            return Self::Relief;
        }
        match family {
            "MeshDecal" if has_feature(record, "has_parallax_occlusion_mapping") => Self::HostTinted,
            "MeshDecal" => Self::Other,
            "Illum" if draws_blended(record) => Self::Other,
            family if FORWARD_TRANSPARENT_FAMILIES.contains(&family) => Self::Other,
            _ => Self::Host,
        }
    }
}

/// How the material draws as a decal. `None`: as any other surface.
pub(super) fn decal_surface(record: &Map<String, Value>) -> Option<DecalSurface> {
    match text(record, "shader_family")? {
        "MeshDecal" if mesh_decal_is_relief(record) => Some(DecalSurface::Relief { is_illum: false }),
        "MeshDecal" => Some(DecalSurface::Painted),
        "Illum" if illum_is_relief(record) => Some(DecalSurface::Relief { is_illum: true }),
        "Illum" => {
            let is_card = has_feature(record, "has_decal")
                && !has_feature(record, "has_parallax_occlusion_mapping")
                && has_token(record, &["DECAL_OPACITY_MAP"]);
            is_card.then_some(DecalSurface::Painted)
        }
        _ => None,
    }
}

/// `mesh_decal_pom_payload_is_control_only`.
fn mesh_decal_is_relief(record: &Map<String, Value>) -> bool {
    let is_visible_slot = |texture: &Value| {
        let slot = texture.get("slot").and_then(Value::as_str).unwrap_or_default().trim().to_ascii_lowercase();
        VISIBLE_SLOTS.contains(&&*slot) && !(slot == TINT_MASK_SLOT && has_flag(record, RELIEF_DECAL))
    };
    has_feature(record, "has_parallax_occlusion_mapping")
        && !has_feature(record, "has_decal")
        && !has_feature(record, "has_stencil_map")
        && !has_token(record, &VISIBLE_TOKENS)
        && !has_colour_art(record)
        && !list(record, "texture_slots").any(is_visible_slot)
}

/// `illum_pom_payload_is_relief_only`.
fn illum_is_relief(record: &Map<String, Value>) -> bool {
    // Without parallax, a decal with an emissive colour is a glow (WOR-3320).
    let is_glow = !has_token(record, &["PARALLAX_OCCLUSION_MAPPING"]) && emits(record);
    has_flag(record, RELIEF_DECAL)
        && has_token(record, &["DECAL"])
        && !is_glow
        && !has_feature(record, "has_stencil_map")
        && !has_token(record, &COLOUR_ART_TOKENS)
        && !has_colour_art(record)
}

/// `illum_payload_draws_blended`: a decal, an additive card, or an opacity below 1. No `Opacity` is 0.
fn draws_blended(record: &Map<String, Value>) -> bool {
    let opacity = authored(record, "Opacity").and_then(|opacity| opacity.trim().parse::<f64>().ok());
    has_token(record, &["DECAL"]) || has_flag(record, ADDITIVE) || opacity.is_none_or(|opacity| opacity < 1.0)
}

fn emits(record: &Map<String, Value>) -> bool {
    let parts: Option<Vec<f64>> = authored(record, "Emissive").and_then(|colour| colour.split(',').take(3).map(|part| part.trim().parse().ok()).collect());
    parts.is_some_and(|parts| parts.len() == 3 && parts.iter().any(|part| *part != 0.0))
}

fn has_colour_art(record: &Map<String, Value>) -> bool {
    let is_one_of = |value: Option<&str>, names: &[&str]| value.is_some_and(|value| names.iter().any(|name| value.trim().eq_ignore_ascii_case(name)));
    list(record, "texture_slots").any(|texture| is_one_of(texture.get("role").and_then(Value::as_str), &COLOUR_ART_ROLES))
        || list(record, "virtual_inputs").any(|input| is_one_of(input.as_str(), &COLOUR_ART_VIRTUAL_INPUTS))
}

fn list<'r>(record: &'r Map<String, Value>, field: &str) -> impl Iterator<Item = &'r Value> {
    record.get(field).and_then(Value::as_array).into_iter().flatten()
}

/// The value of an attribute of the game's material. The record has each one as a text.
fn authored<'r>(record: &'r Map<String, Value>, name: &str) -> Option<&'r str> {
    list(record, "authored_attributes").find(|attribute| attribute.get("name").and_then(Value::as_str) == Some(name))?.get("value")?.as_str()
}

fn has_flag(record: &Map<String, Value>, flag: u64) -> bool {
    authored(record, "MtlFlags").and_then(|flags| flags.trim().parse::<u64>().ok()).is_some_and(|flags| flags & flag != 0)
}

/// One of `tokens` is in the shader mask.
pub(super) fn has_token(record: &Map<String, Value>, tokens: &[&str]) -> bool {
    let mask = record.get("decoded_feature_flags").and_then(|flags| flags.get("tokens")).and_then(Value::as_array);
    mask.into_iter().flatten().filter_map(Value::as_str).any(|token| tokens.iter().any(|wanted| token.trim().eq_ignore_ascii_case(wanted)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const POM: &str = "PARALLAX_OCCLUSION_MAPPING";

    fn record(family: &str, flags: u64, tokens: &[&str], change: Value) -> Map<String, Value> {
        let has = |token: &str| tokens.contains(&token);
        let mut record = json!({
            "shader_family": family,
            "decoded_feature_flags": {
                "tokens": tokens, "has_decal": has("DECAL"), "has_stencil_map": has("STENCIL_MAP"), "has_parallax_occlusion_mapping": has(POM),
            },
            "authored_attributes": [{"name": "MtlFlags", "value": flags.to_string()}, {"name": "Opacity", "value": "1"}],
            "texture_slots": [{"slot": "TexSlot1", "role": "base_color"}],
        });
        for (field, value) in change.as_object().into_iter().flatten() {
            record[field] = value.clone();
        }
        let Value::Object(record) = record else { unreachable!() };
        record
    }

    fn role(family: &str, flags: u64, tokens: &[&str]) -> Role {
        Role::of(&record(family, flags, tokens, Value::Null))
    }

    #[test]
    fn the_relief_decals_are_those_of_the_add_on() {
        for (family, flags, tokens, wanted) in [
            ("Illum", RELIEF_DECAL, &["DECAL", POM][..], Role::Relief),
            ("Illum", RELIEF_DECAL, &["DECAL"], Role::Relief),
            ("Illum", 0, &["DECAL", POM], Role::Other),
            ("Illum", RELIEF_DECAL, &["DECAL", "BLENDLAYER"], Role::Other),
            ("Illum", RELIEF_DECAL, &["DECAL", "STENCIL_MAP"], Role::Other),
            ("MeshDecal", 0, &[POM], Role::Relief),
            ("MeshDecal", 0, &[], Role::Other),
            ("MeshDecal", 0, &[POM, "DISABLE_ALPHA_BLEND"], Role::HostTinted),
            ("MeshDecal", 0, &[POM, "DECAL_OPACITY_MAP"], Role::HostTinted),
        ] {
            assert_eq!(role(family, flags, tokens), wanted, "{family} {flags:x} {tokens:?}");
        }
    }

    /// WOR-3320: `GlowLink_INT` is a glow. WOR-3325: the gun gimbals have a tint mask.
    #[test]
    fn a_glow_is_no_relief_and_a_tint_mask_needs_the_bit() {
        let glow = json!({"authored_attributes": [{"name": "MtlFlags", "value": RELIEF_DECAL.to_string()}, {"name": "Emissive", "value": "0,1,0"}]});
        assert_eq!(Role::of(&record("Illum", 0, &["DECAL"], glow.clone())), Role::Other);
        assert_eq!(Role::of(&record("Illum", 0, &["DECAL", POM], glow)), Role::Relief, "with parallax the colour says nothing");

        let slot = |slot: &str| json!({"texture_slots": [{"slot": slot, "role": "pattern"}]});
        assert_eq!(Role::of(&record("MeshDecal", RELIEF_DECAL, &[POM], slot("TexSlot6"))), Role::Relief);
        assert_eq!(Role::of(&record("MeshDecal", 0, &[POM], slot("TexSlot6"))), Role::HostTinted);
        assert_eq!(Role::of(&record("MeshDecal", RELIEF_DECAL, &[POM], slot("TexSlot7"))), Role::HostTinted);
        let palette = json!({"virtual_inputs": ["$TintPaletteDecal"]});
        assert_eq!(Role::of(&record("MeshDecal", 0, &[POM], palette)), Role::HostTinted);
    }

    #[test]
    fn a_host_writes_the_solid_surface() {
        for (family, wanted) in [("HardSurface", Role::Host), ("Layer", Role::Host), ("Illum", Role::Host), ("GlassPBR", Role::Other), ("UIMesh", Role::Other)] {
            assert_eq!(role(family, 0, &[]), wanted, "{family}");
        }
        assert_eq!(role("Illum", ADDITIVE, &[]), Role::Other);
        for attributes in [json!([]), json!([{"name": "Opacity", "value": "0.5"}])] {
            assert_eq!(Role::of(&record("Illum", 0, &[], json!({"authored_attributes": attributes}))), Role::Other, "{attributes}");
        }
    }

    #[test]
    fn a_painted_decal_is_a_mesh_decal_or_an_illum_with_an_opacity_map() {
        let surface = |family: &str, tokens: &[&str]| decal_surface(&record(family, 0, tokens, Value::Null));
        assert_eq!(surface("MeshDecal", &[]), Some(DecalSurface::Painted));
        assert_eq!(surface("Illum", &["DECAL", "DECAL_OPACITY_MAP"]), Some(DecalSurface::Painted));
        assert_eq!(surface("Illum", &["DECAL"]), None);
        assert_eq!(surface("Illum", &["DECAL", "DECAL_OPACITY_MAP", POM]), None);
        assert_eq!(surface("HardSurface", &["DECAL"]), None);
        assert_eq!(surface("MeshDecal", &[POM]), Some(DecalSurface::Relief { is_illum: false }));
    }
}
