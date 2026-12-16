//! The opacity that a material's pass blends with, for exports that have no
//! shader graph (GLB): the same per-family pass rule as the graph
//! ([`Table::pass`]), from the binding tables built into
//! `starbreaker-shadergraph` (WOR-2133).
//!
//! - [`binding_tables`]: the parsed binding tables, read once.
//! - [`pass_opacity`]: the material opacity when its pass blends with it,
//!   else 1.

use std::sync::OnceLock;

use starbreaker_shadergraph::binding::{Blend, Table, tables};

use crate::mtl::SubMaterial;

/// The binding tables built into `starbreaker-shadergraph`, parsed once.
pub(crate) fn binding_tables() -> &'static [Table] {
    static TABLES: OnceLock<Vec<Table>> = OnceLock::new();
    TABLES.get_or_init(|| tables().expect("the binding tables built into starbreaker-shadergraph parse"))
}

/// The opacity that the pass of `sub` blends with. The engine applies the
/// material opacity only where it picks the pass: an opacity below 1 moves a
/// G-buffer material to its transparent pass, or a pass with
/// `material_state` to an alpha blend ([`Table::pass`]). Every other pass
/// (the G-buffer, a forward pass with its own blend) ignores it, so the
/// material draws as with opacity 1 (DisplayScreen, GlassPBR, HardSurface).
/// A family with no table keeps the material opacity.
///
/// The flags are the material's gen-mask tokens: the flags that the engine
/// adds from the textures need the shader cache, which a GLB export does
/// not open.
pub(crate) fn pass_opacity(sub: &SubMaterial) -> f32 {
    let Some(table) = binding_tables().iter().find(|t| t.family.eq_ignore_ascii_case(&sub.shader)) else {
        return sub.opacity;
    };
    let flags = sub.decoded_string_gen_mask().tokens;
    let blend = |opacity: f32| table.pass(&flags, sub.is_additive(), opacity).and_then(|p| p.blend);
    if blend(sub.opacity) == Some(Blend::Alpha) && blend(1.0) != Some(Blend::Alpha) { sub.opacity } else { 1.0 }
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
}
