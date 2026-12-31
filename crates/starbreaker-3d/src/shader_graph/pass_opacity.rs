//! The opacity that a material's pass blends with, for exports that have no
//! shader graph (GLB): the same per-family pass rule as the graph
//! ([`Table::pass`]), from the binding tables built into
//! `starbreaker-shadergraph` (WOR-2133).
//!
//! - [`binding_tables`]: the parsed binding tables, read once.
//! - [`binding_table`]: that of a material.
//! - [`takes_cover`]: whether another material can cover a material.
//! - [`pass_opacity`]: the material opacity when its pass blends with it,
//!   else 1.
//! - [`decal_colour_opacity`]: the factor that the colour of a decal fades by.
//! - [`pass_blends`]: whether that pass blends with what is behind it.
//! - [`cuts_only_by_alpha_test`]: whether the family's shaders cut pixels
//!   out only for a material with an alpha test.

use std::sync::OnceLock;

use starbreaker_shadergraph::binding::{Blend, Table, table_of, tables};

use crate::mtl::{ShaderFamily, SubMaterial};
use crate::shader_graph::relief_decal::{draws_own_surface, is_relief_multiply};
use crate::stencil_decal::has_diffuse_map;

/// The binding tables built into `starbreaker-shadergraph`, parsed once.
pub(crate) fn binding_tables() -> &'static [Table] {
    static TABLES: OnceLock<Vec<Table>> = OnceLock::new();
    TABLES.get_or_init(|| tables().expect("the binding tables built into starbreaker-shadergraph parse"))
}

/// The binding table of `sub`.
pub(crate) fn binding_table(sub: &SubMaterial) -> Option<&'static Table> {
    table_of(binding_tables(), &sub.shader, &sub.string_gen_mask).map(|place| &binding_tables()[place])
}

/// Whether a second material can cover `sub` ([`SubMaterial::cover`], the rule `cover` of the table of its family).
pub(crate) fn takes_cover(sub: &SubMaterial) -> bool {
    takes_cover_with(&sub.shader, &sub.string_gen_mask)
}

/// [`takes_cover`] for a material of this shader family with these flags (`%NAME%NAME`).
pub(crate) fn takes_cover_with(family: &str, string_gen_mask: &str) -> bool {
    let table = table_of(binding_tables(), family, string_gen_mask).map(|place| &binding_tables()[place]);
    table.and_then(|table| table.cover.as_ref()).is_some_and(|rule| rule.applies(string_gen_mask))
}

/// The opacity that the pass of `sub` blends with ([`Table::pass`]): the
/// material opacity when the pass blends by a scalar alpha and the family's
/// shader reads the material `Opacity` (a binding-table leaf with
/// `"attribute": "Opacity"`), else 1.
///
/// - The G-buffer (no blend) and an `opaque` pass draw as with opacity 1
///   (DisplayScreen, HardSurface). An opacity below 1 can move a G-buffer
///   material to its transparent pass, or a `material_state` pass to an
///   alpha blend (Illum); then it blends with it.
/// - A forward pass with its own alpha-like blend multiplies its output by
///   the material opacity (UIMesh `ComputeAlpha`: `fBlendAlpha *
///   fMaterialOpacity`; Hologram, HologramCIG).
/// - A `dual_source` pass blends per colour (`1 - o.rgb`), which one glTF
///   alpha cannot carry. GlassPBR puts the opacity into that transmittance;
///   the GLB gives glass `KHR_materials_transmission` instead.
///
/// A family with no table keeps the material opacity. The flags are the
/// material's gen-mask tokens: the flags that the engine adds from the
/// textures need the shader cache, which a GLB export does not open.
pub(crate) fn pass_opacity(sub: &SubMaterial) -> f32 {
    let Some(table) = binding_table(sub) else {
        return sub.opacity;
    };
    let flags = sub.decoded_string_gen_mask().tokens;
    let blend = table.pass(&flags, sub.is_additive(), sub.opacity).and_then(|p| p.blend);
    let scalar_blend = matches!(
        blend,
        Some(Blend::Alpha | Blend::Additive | Blend::Premultiplied | Blend::Source1Alpha | Blend::OneSrcAlpha)
    );
    let reads_opacity = table.material_attributes.values().any(|rule| rule.attribute == "Opacity");
    if scalar_blend && reads_opacity { sub.opacity } else { 1.0 }
}

/// The factor `DecalDiffuseOpacity` on the opacity of a decal's colour, else 1.
///
/// `Illum` applies it to a `%DECAL` material (`IlluminationZPassPS`), `MeshDecal`
/// to one with a colour sheet that it blends (`MeshDecalZPassPS`). A relief decal
/// is a multiply with the opacity of the normal target, which it does not scale
/// ([`is_relief_multiply`]). 1 is the default of the parameter in both shaders.
pub(crate) fn decal_colour_opacity(sub: &SubMaterial) -> f32 {
    let fades = match sub.shader_family() {
        ShaderFamily::Illum => sub.is_decal(),
        ShaderFamily::MeshDecal => has_diffuse_map(sub) && !draws_own_surface(sub),
        _ => false,
    };
    if !fades || is_relief_multiply(sub) {
        return 1.0;
    }
    // The render target and the glTF factor both hold 0 to 1.
    sub.public_param_f32(&["DecalDiffuseOpacity"]).unwrap_or(1.0).clamp(0.0, 1.0)
}

/// Whether the pass of `sub` ([`Table::pass`]) blends with what is behind
/// it: any blend state but [`Blend::Opaque`]. The G-buffer pass has none (an
/// alpha-tested surface still writes depth and covers what is behind). A
/// family with no table blends when the engine would move it to the
/// transparent pass: the additive flag or an opacity below 1.
pub(crate) fn pass_blends(sub: &SubMaterial) -> bool {
    let Some(table) = binding_table(sub) else {
        return sub.is_additive() || sub.opacity < 1.0;
    };
    let flags = sub.decoded_string_gen_mask().tokens;
    table.pass(&flags, sub.is_additive(), sub.opacity).and_then(|p| p.blend).is_some_and(|b| b != Blend::Opaque)
}

/// Whether the shaders of `sub`'s family cut pixels out only for a material
/// with an alpha test: the binding table names the runtime flag that the
/// game adds for one (`alpha_test_flag`). A family whose table names none
/// (HairPBR: its cards cut without the attribute), or with no table, may cut
/// pixels for any material.
pub(crate) fn cuts_only_by_alpha_test(sub: &SubMaterial) -> bool {
    binding_table(sub).is_some_and(|t| t.alpha_test_flag.is_some())
}

#[cfg(test)]
mod tests {
    use crate::mtl::{AlphaConfig, parse_mtl};

    fn parse(xml: &str) -> crate::mtl::SubMaterial {
        parse_mtl(&crate::test_xml::encode(xml)).unwrap().materials.remove(0)
    }

    /// WOR-2133: a DisplayScreen with no `Opacity` (opacity 0) draws in its
    /// G-buffer pass, which ignores material opacity: opaque, alpha 1.
    #[test]
    fn absent_opacity_display_screen_stays_opaque() {
        let screen = parse(r#"<Material Shader="DisplayScreen"/>"#);
        assert_eq!(screen.opacity, 0.0);
        assert_eq!(super::pass_opacity(&screen), 1.0);
        assert!(matches!(screen.alpha_config(), AlphaConfig::Opaque));
        for shader in ["GlassPBR", "HardSurface"] {
            let sub = parse(&format!(r#"<Material Shader="{shader}"/>"#));
            assert_eq!(super::pass_opacity(&sub), 1.0, "{shader}");
            assert!(matches!(sub.alpha_config(), AlphaConfig::Opaque), "{shader}");
        }
    }

    /// WOR-2133: an Illum with no `Opacity` draws in its transparent pass
    /// with the material state's alpha blend at 0 (`fx_transparent_material`).
    #[test]
    fn absent_opacity_illum_blends_at_zero() {
        let illum = parse(r#"<Material Shader="Illum"/>"#);
        assert_eq!(super::pass_opacity(&illum), 0.0);
        assert!(matches!(illum.alpha_config(), AlphaConfig::Blend));
        let opaque = parse(r#"<Material Shader="Illum" Opacity="1"/>"#);
        assert!(matches!(opaque.alpha_config(), AlphaConfig::Opaque));
        // A DECAL Illum is not drawn in the transparent pass: the G-buffer.
        let decal = parse(r#"<Material Shader="Illum" StringGenMask="%DECAL" Opacity="0.5"/>"#);
        assert_eq!(super::pass_opacity(&decal), 1.0);
    }

    /// WOR-2133 review: a forward pass with its own alpha-like blend whose
    /// shader reads the material `Opacity` keeps it (UIMesh `ComputeAlpha`
    /// ends with `fBlendAlpha * fMaterialOpacity`).
    #[test]
    fn forward_blend_keeps_material_opacity() {
        let half = parse(r#"<Material Shader="UIMesh" Opacity="0.5"/>"#);
        assert_eq!(super::pass_opacity(&half), 0.5);
        assert!(matches!(half.alpha_config(), AlphaConfig::Blend));
        for shader in ["UIMesh", "Hologram", "HologramCIG"] {
            let absent = parse(&format!(r#"<Material Shader="{shader}"/>"#));
            assert_eq!(super::pass_opacity(&absent), 0.0, "{shader}");
            assert!(matches!(absent.alpha_config(), AlphaConfig::Blend), "{shader}");
        }
    }

    /// GlassPBR's `dual_source` pass reads `Opacity`, but only to scale the
    /// transmittance per colour (`glassOpacity = (1 - fresnel) *
    /// (1 - Opacity) * transmittance`), which one glTF alpha cannot carry:
    /// the glass look comes from `KHR_materials_transmission`, so it stays
    /// opaque.
    #[test]
    fn dual_source_glass_stays_opaque() {
        let glass = parse(r#"<Material Shader="GlassPBR" Opacity="0.5"/>"#);
        assert_eq!(super::pass_opacity(&glass), 1.0);
        assert!(matches!(glass.alpha_config(), AlphaConfig::Opaque));
    }

    /// WOR-2305: hair cards (`%HAIR_CARDS`) draw in the HairPBR G-buffer
    /// pass; the hair cap (`%HAIR_CAP`) in its alpha-blended forward pass.
    /// Opaque skin and an Illum at opacity 1 draw opaque; an Illum below 1, a
    /// decal and a family with no table below opacity 1 blend.
    #[test]
    fn draws_blended_follows_the_pass_blend_state() {
        let blended = |xml: &str| parse(xml).draws_blended();
        assert!(!blended(r#"<Material Shader="HairPBR" Opacity="1" StringGenMask="%DIRECTION_MAP%HAIR_CARDS"/>"#));
        assert!(blended(r#"<Material Shader="HairPBR" Opacity="1" StringGenMask="%HAIR_CAP"/>"#));
        assert!(!blended(r#"<Material Shader="HumanSkin_V2" Opacity="1"/>"#));
        assert!(!blended(r#"<Material Shader="Illum" Opacity="1"/>"#));
        assert!(blended(r#"<Material Shader="Illum" Opacity="0.5"/>"#));
        assert!(blended(r#"<Material Shader="Illum" StringGenMask="%DECAL" Opacity="1"/>"#));
        assert!(blended(r#"<Material Shader="NoSuchFamily" Opacity="0.5"/>"#));
        assert!(!blended(r#"<Material Shader="NoSuchFamily" Opacity="1"/>"#));
    }
}
