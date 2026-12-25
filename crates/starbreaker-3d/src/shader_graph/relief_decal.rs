//! Which decals are relief-only, and the opacity of their graph (WOR-3465).
//!
//! A relief decal (vents, panel lines, rivets) has a light-grey relief sheet
//! that the add-on multiplies over the surface below. The material parameter
//! `DecalDiffuseOpacity` scales the opacity of the colour target alone; many
//! hull relief decals have it at 0. The multiply needs the decal's own
//! opacity, which the game writes to the normal target.
//!
//! - [`is_relief_multiply`]: the decals that the add-on draws as a multiply
//!   (the two rules of its `relief_pom_kind.py`), also for the decal host split.
//! - [`mesh_decal_is_relief`]: the `MeshDecal` rule, also for the sidecar's `decal.kind`.
//! - [`draws_own_surface`]: a `MeshDecal` that the game does not blend, so no relief.
//! - [`own_opacity`]: the `alpha` of the graph of such a decal.

use starbreaker_shadergraph::graph::NodeId;
use starbreaker_shadergraph::tidy::surface::Targets;

use crate::mtl::{ShaderFamily, SubMaterial, TextureSemanticRole};

/// `MtlFlags` bit of a relief decal (`MTL_FLAG_RELIEF_DECAL` in the add-on;
/// evidence in `relief_pom_kind.py`, WOR-3166).
const MTL_FLAG_RELIEF_DECAL: u64 = 0x2000_0000;

/// True if the add-on draws `sub` as a multiply over the surface below: its
/// `_relief_pom_multiplies_host`.
pub(crate) fn is_relief_multiply(sub: &SubMaterial) -> bool {
    match sub.shader_family() {
        ShaderFamily::Illum => has_relief_bit(sub) && illum_is_relief(sub),
        ShaderFamily::MeshDecal => mesh_decal_is_relief(sub),
        _ => false,
    }
}

fn has_relief_bit(sub: &SubMaterial) -> bool {
    sub.material_flags() & MTL_FLAG_RELIEF_DECAL != 0
}

/// True for a `MeshDecal` POM with no decal, stencil or tint signal: the
/// add-on's `mesh_decal_pom_payload_is_control_only`. A tint mask in `TexSlot6`
/// is no such signal with the relief bit (WOR-3325). One that [`draws_own_surface`]
/// is a visible decal (WOR-3826).
pub(crate) fn mesh_decal_is_relief(sub: &SubMaterial) -> bool {
    let colour_slots: &[&str] = if has_relief_bit(sub) {
        &["TexSlot5", "TexSlot7", "TexSlot8"]
    } else {
        &["TexSlot5", "TexSlot6", "TexSlot7", "TexSlot8"]
    };
    let mask = sub.decoded_string_gen_mask();
    sub.shader_family() == ShaderFamily::MeshDecal
        && mask.has_parallax_occlusion_mapping
        && !mask.has_decal
        && !mask.has_stencil_map
        && !mask.tokens.iter().any(|token| token.eq_ignore_ascii_case("DECAL_OPACITY_MAP"))
        && !draws_own_surface(sub)
        && !has_colour_art(sub)
        && !sub.texture_slots.iter().any(|texture| colour_slots.iter().any(|slot| texture.slot.eq_ignore_ascii_case(slot)))
}

/// True for a `MeshDecal` with `DISABLE_ALPHA_BLEND`: the game does not blend it into
/// the G-buffer of its host, it writes the decal's own surface (WOR-1400, WOR-3826).
pub(crate) fn draws_own_surface(sub: &SubMaterial) -> bool {
    sub.shader_family() == ShaderFamily::MeshDecal
        && sub.decoded_string_gen_mask().tokens.iter().any(|token| token.eq_ignore_ascii_case("DISABLE_ALPHA_BLEND"))
}

/// The add-on's `illum_pom_payload_is_relief_only`, without the flag bit.
fn illum_is_relief(sub: &SubMaterial) -> bool {
    let mask = sub.decoded_string_gen_mask();
    let has = |name: &str| mask.tokens.iter().any(|token| token.eq_ignore_ascii_case(name));
    // Without parallax, a decal with an emissive colour is a glow (WOR-3320).
    let glow = !mask.has_parallax_occlusion_mapping && sub.emissive.iter().any(|&c| c != 0.0);
    has("DECAL") && !glow && !mask.has_stencil_map && !has("BLENDLAYER") && !has_colour_art(sub)
}

/// True if a texture of `sub` carries colour, coverage or tint of its own.
fn has_colour_art(sub: &SubMaterial) -> bool {
    sub.semantic_texture_slots().iter().any(|texture| {
        matches!(
            texture.role,
            TextureSemanticRole::DecalSheet
                | TextureSemanticRole::Opacity
                | TextureSemanticRole::Stencil
                | TextureSemanticRole::TintPaletteDecal
                | TextureSemanticRole::RenderToTexture
        )
    })
}

/// The `alpha` of a relief decal: the opacity of the normal target, which
/// `DecalDiffuseOpacity` does not scale. `None` where the opacity of the
/// colour target stays: not a relief decal, or the two are the same.
pub(super) fn own_opacity(sub: &SubMaterial, targets: &Targets) -> Option<NodeId> {
    (targets.normal[3] != targets.albedo[3] && is_relief_multiply(sub)).then_some(targets.normal[3])
}

#[cfg(test)]
mod tests {
    use starbreaker_shadergraph::graph::{Graph, ScalarOp};

    use super::*;

    fn material(attributes: &str, textures: &str) -> SubMaterial {
        let xml = format!("<Material {attributes}><Textures>{textures}</Textures></Material>");
        crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap().materials.remove(0)
    }

    const SHEET: &str = r#"<Texture Map="TexSlot1" File="relief_diff.tif"/>"#;
    const TINT: &str = r#"<Texture Map="TexSlot6" File="tint_mask.tif"/>"#;
    /// 0x20000000, the relief bit.
    const BIT: &str = r#"MtlFlags="536870912""#;

    #[test]
    fn the_relief_rules_are_those_of_the_add_on() {
        let illum = |flags: &str, mask: &str| material(&format!(r#"Shader="Illum" {flags} StringGenMask="{mask}""#), SHEET);
        assert!(is_relief_multiply(&illum(BIT, "%DECAL%PARALLAX_OCCLUSION_MAPPING")));
        assert!(is_relief_multiply(&illum(BIT, "%DECAL")), "parallax is not needed");
        assert!(!is_relief_multiply(&illum("", "%DECAL%PARALLAX_OCCLUSION_MAPPING")), "no relief bit: a logo");
        assert!(!is_relief_multiply(&illum(BIT, "%PARALLAX_OCCLUSION_MAPPING")), "no decal");
        assert!(!is_relief_multiply(&illum(BIT, "%DECAL%STENCIL_MAP")));
        let glow = format!(r#"{BIT} Emissive="0,1,0""#);
        assert!(!is_relief_multiply(&illum(&glow, "%DECAL")), "a glow");
        assert!(is_relief_multiply(&illum(&glow, "%DECAL%PARALLAX_OCCLUSION_MAPPING")));

        let mesh = |flags: &str, mask: &str, more: &str| {
            material(&format!(r#"Shader="MeshDecal" {flags} StringGenMask="{mask}""#), &format!("{SHEET}{more}"))
        };
        const POM: &str = "%DIFFUSE_MAP%PARALLAX_OCCLUSION_MAPPING";
        assert!(is_relief_multiply(&mesh("", POM, "")));
        assert!(!is_relief_multiply(&mesh("", "%DIFFUSE_MAP", "")), "no parallax");
        assert!(!is_relief_multiply(&mesh("", POM, TINT)), "a tint mask");
        assert!(is_relief_multiply(&mesh(BIT, POM, TINT)), "a tint mask with the relief bit");
        assert!(!is_relief_multiply(&mesh("", &format!("{POM}%DISABLE_ALPHA_BLEND"), "")), "its own surface (WOR-3826)");
        assert!(!is_relief_multiply(&material(r#"Shader="HardSurface""#, SHEET)));
    }

    /// WOR-3465: with `DecalDiffuseOpacity` 0 the colour target's opacity is 0,
    /// and the relief must still show.
    #[test]
    fn a_relief_decal_takes_the_opacity_of_its_normal() {
        let mut g = Graph::new();
        let zero = g.float(0.0);
        let opacity = g.float(0.75); // synthetic
        let half = g.float(0.5);
        let colour = g.op(ScalarOp::Mul, &[opacity, half]);
        let targets = |colour| Targets {
            normal: [zero, zero, zero, opacity],
            albedo: [zero, zero, zero, colour],
            ..Targets::from_roots(&[zero; 13]).unwrap()
        };
        let relief = material(&format!(r#"Shader="Illum" {BIT} StringGenMask="%DECAL""#), SHEET);
        let logo = material(r#"Shader="Illum" StringGenMask="%DECAL""#, SHEET);
        assert_eq!(own_opacity(&relief, &targets(zero)), Some(opacity));
        assert_eq!(own_opacity(&relief, &targets(colour)), Some(opacity));
        assert_eq!(own_opacity(&relief, &targets(opacity)), None, "the same opacity: the graph stays");
        assert_eq!(own_opacity(&logo, &targets(zero)), None, "a colour decal keeps its colour opacity");
    }
}
