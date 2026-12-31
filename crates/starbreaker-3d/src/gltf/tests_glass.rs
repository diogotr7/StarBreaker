//! The glass of a bundled GLB (`crate::glass`), from a small synthetic game
//! archive to the written material.
use super::tests_stencil_decal::document;
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::mtl::TintPalette;

const NORMAL_MAP: &str = r#"<Texture Map="TexSlot2" File="Test/pane_ddna.tif"/>"#;

/// A gloss of 204 (0.8), a thickness of 51 (0.2) and a red tint texture.
fn game() -> SyntheticArchive {
    let flat = |texel: [u8; 4]| synthetic_dds(28, &texel.repeat(16));
    archive_with_extra(vec![
        ("Data\\Test\\pane_ddna.dds", flat([128, 128, 255, 255])),
        ("Data\\Test\\pane_ddna.dds.a", synthetic_dds(80, &[204, 0, 0, 0, 0, 0, 0, 0])),
        ("Data\\Test\\pane_displ.dds", flat([51, 51, 51, 255])),
        ("Data\\Test\\pane_tint.dds", flat([255, 0, 0, 255])),
    ])
}

fn material(flags: &str, attributes: &str, textures: &str, params: &str) -> serde_json::Value {
    let xml = format!(
        r#"<Material><SubMaterials><Material Name="pane" Shader="GlassPBR" StringGenMask="{flags}" {attributes}><Textures>{textures}</Textures><PublicParams {params}/></Material></SubMaterials></Material>"#
    );
    let materials = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    let palette = TintPalette { glass: [1.0, 0.2, 0.0], ..Default::default() };
    document(&game(), materials, Some(palette))["materials"][0].clone()
}

fn assert_colour(material: &serde_json::Value, expected: [f32; 3]) {
    let colour = &material["pbrMetallicRoughness"]["baseColorFactor"];
    for (i, value) in expected.into_iter().enumerate() {
        assert!((colour[i].as_f64().unwrap() as f32 - value).abs() < 1e-4, "{colour} is not {expected:?}");
    }
}

fn roughness(material: &serde_json::Value) -> f64 {
    material["pbrMetallicRoughness"]["roughnessFactor"].as_f64().unwrap()
}

/// exp(-0.1 * (1 / colour - 1)), where the colour is 0.01 or more.
#[test]
fn the_palette_tints_only_glass_with_the_flag() {
    let attributes = r#"Diffuse="0.5,0.5,0.5" Specular="0.04,0.04,0.04" Shininess="255""#;
    assert_colour(&material("", attributes, "", ""), [0.90484; 3]);
    assert_colour(&material("%USE_TINT_PALETTE", attributes, "", ""), [1.0, 0.67032, 0.00005]);
    let half = material("%USE_TINT_PALETTE", attributes, "", r#"GlassTintStrength="0.5""#);
    assert_colour(&half, [0.96722, 0.83046, 0.74082]);
}

#[test]
fn clean_glass_passes_all_light_and_has_no_volume() {
    let glass = material("", r#"Diffuse="1,1,1" Specular="0.04,0.04,0.04" Shininess="255" Opacity="0.84""#, "", r#"Thickness="0.05""#);
    let extensions = &glass["extensions"];
    assert_eq!(extensions["KHR_materials_transmission"]["transmissionFactor"], 1.0);
    assert_eq!(extensions["KHR_materials_ior"]["ior"], 1.0, "the view is not bent");
    assert!(extensions.get("KHR_materials_volume").is_none(), "{extensions}");
    assert_eq!(roughness(&glass), 0.0, "a Shininess of 255 is a mirror");
}

/// glTF gives a full coat a reflectance of 0.04.
#[test]
fn a_coat_reflects_as_much_as_the_glass() {
    for (specular, expected) in [("0", 0.0), ("0.01", 0.25), ("0.04", 1.0), ("0.2", 1.0)] {
        let attributes = format!(r#"Diffuse="1,1,1" Specular="{specular},{specular},{specular}" Shininess="204""#);
        let coat = material("", &attributes, "", "")["extensions"]["KHR_materials_clearcoat"].clone();
        assert!((coat["clearcoatFactor"].as_f64().unwrap() - expected).abs() < 1e-5, "{specular}: {coat}");
        assert!((coat["clearcoatRoughnessFactor"].as_f64().unwrap() - 0.2).abs() < 1e-5, "{coat}");
    }
}

/// Smoothness: 0.5 from `Shininess`, times the 0.8 of the gloss texture.
#[test]
fn the_gloss_texture_counts_only_with_its_flag() {
    let attributes = r#"Diffuse="1,1,1" Specular="0.04,0.04,0.04" Shininess="127.5""#;
    assert!((roughness(&material("%NORMAL_MAP", attributes, NORMAL_MAP, "")) - 0.6).abs() < 0.01);
    assert!((roughness(&material("", attributes, NORMAL_MAP, "")) - 0.5).abs() < 0.01);
}

#[test]
fn the_thickness_and_tint_textures_change_the_colour() {
    let attributes = r#"Diffuse="0.5,0.5,0.5" Specular="0.04,0.04,0.04" Shininess="255""#;
    let thickness = r#"<Texture Map="TexSlot8" File="Test/pane_displ.tif"/>"#;
    assert_colour(&material("%HEIGHT_MAP", attributes, thickness, ""), [0.98020; 3]);
    let tint = r#"<Texture Map="TexSlot4" File="Test/pane_tint.tif"/>"#;
    assert_colour(&material("%TINT_MAP", attributes, tint, ""), [0.90484, 0.00005, 0.00005]);
}
