//! Whether a material's vertex colour is paint: [`is_paint`].
//!
//! The rules are those of the game's shader source. With `%VERTCOLORS`, `Illum`,
//! `Cloth` and `Hair` multiply the albedo by it, `MeshDecal` its colour sheet
//! (`%DIFFUSE_MAP`), and the screen and hologram shaders their light; `CityBuilding` does so with no flag. `HardSurface` reads damage, glow, AO and wear from
//! the four channels. The other shaders have no `%VERTCOLORS` code.
use crate::mtl::{ShaderFamily, SubMaterial};
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::stencil_decal::has_diffuse_map;

/// `Illum` flags with which the channels hold wind bend, occlusion or damage.
const ILLUM_DATA_FLAGS: [&str; 5] =
    ["WIND_BENDING_MAIN", "WIND_BENDING_DETAIL", "TRANSMITTANCE_LIGHTING", "OCEAN_SWAY", "USE_DAMAGE_MAP"];

/// True if the shader multiplies its colour by the RGB of the vertex colour.
pub(super) fn is_paint(sub: &SubMaterial) -> bool {
    if sub.shader.eq_ignore_ascii_case("CityBuilding") {
        return true;
    }
    let mask = sub.decoded_string_gen_mask();
    let has_any = |flags: &[&str]| mask.tokens.iter().any(|token| flags.iter().any(|flag| token.eq_ignore_ascii_case(flag)));
    mask.has_vertex_colors
        && match sub.shader_family() {
            // The RGB of a relief decal is a mask (docs/shader-graph-contract.md, WOR-3260).
            ShaderFamily::Illum => !has_any(&ILLUM_DATA_FLAGS) && !is_relief_multiply(sub),
            // With no sheet the channels are damage, glow, AO and wear only.
            ShaderFamily::MeshDecal => has_diffuse_map(sub) && !is_relief_multiply(sub),
            ShaderFamily::UiPlane => !has_any(&["USE_DAMAGE_MAP"]),
            ShaderFamily::Monitor | ShaderFamily::UiMesh | ShaderFamily::Hologram | ShaderFamily::HologramCig => true,
            ShaderFamily::Unknown => ["Cloth", "Hair"].iter().any(|name| sub.shader.eq_ignore_ascii_case(name)),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(shader: &str, flags: &str) -> bool {
        let xml = format!(r#"<Material Shader="{shader}" {flags}><Textures/></Material>"#);
        is_paint(&crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap().materials[0])
    }

    #[test]
    fn the_shader_and_its_flags_decide() {
        for shader in ["Illum", "Cloth", "Hair", "UIPlane", "UIMesh", "Monitor", "Hologram", "HologramCIG"] {
            assert!(paint(shader, r#"StringGenMask="%VERTCOLORS""#), "{shader}");
            assert!(!paint(shader, ""), "{shader} without the flag");
        }
        for shader in ["HardSurface", "Layer", "LayerBlend_V2", "HumanSkin_V2", "Organic", "GlassPBR"] {
            assert!(!paint(shader, r#"StringGenMask="%VERTCOLORS""#), "{shader}");
        }
        assert!(paint("CityBuilding", ""), "it has no flag");
        assert!(paint("MeshDecal", r#"StringGenMask="%VERTCOLORS%DIFFUSE_MAP""#));
        assert!(!paint("MeshDecal", r#"StringGenMask="%VERTCOLORS%STENCIL_MAP""#), "it has no colour sheet to multiply");
    }

    #[test]
    fn channels_that_hold_data_are_no_paint() {
        for flag in ILLUM_DATA_FLAGS {
            assert!(!paint("Illum", &format!(r#"StringGenMask="%VERTCOLORS%{flag}""#)), "{flag}");
        }
        assert!(!paint("UIPlane", r#"StringGenMask="%VERTCOLORS%USE_DAMAGE_MAP""#));
        assert!(!paint("Illum", r#"MtlFlags="536870912" StringGenMask="%VERTCOLORS%DECAL%PARALLAX_OCCLUSION_MAPPING""#), "relief");
    }
}
