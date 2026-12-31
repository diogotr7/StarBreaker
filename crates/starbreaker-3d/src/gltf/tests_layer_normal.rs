//! The normal map and the colour of a layered paint in a bundled GLB, from a small synthetic
//! game archive to the written document: which map, and how often it repeats.
use super::tests_stencil_decal::document;
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::pipeline::{PngCache, load_material_textures, try_load_mtl};
use crate::types::MaterialTextures;

const RGBA: u32 = 28;
const LAYER_NORMAL: [u8; 4] = [100, 140, 255, 255];
const MACRO_NORMAL: [u8; 4] = [60, 200, 255, 255];
const HULL: &str = "Data\\Test\\hull.mtl";

/// The first layer is the material `paint` (`LayerTiling` 3) of a file with two.
const PAINT: &str = r#"Submtl="paint" UVTiling="2""#;

fn game(shader: &str, flags: &str, textures: &str, params: &str, layer: &str) -> SyntheticArchive {
    let image = |pixel: [u8; 4]| synthetic_dds(RGBA, &pixel.repeat(16));
    let layers = r#"<Material><SubMaterials>
        <Material Name="other" Shader="Layer"><Textures><Texture Map="TexSlot2" File="Test/other_ddna.tif"/></Textures></Material>
        <Material Name="paint" Shader="Layer"><Textures><Texture Map="TexSlot2" File="Test/paint_ddna.tif"/></Textures><PublicParams LayerTiling="3"/></Material>
        </SubMaterials></Material>"#;
    let hull = format!(
        r#"<Material><SubMaterials><Material Name="hull" Shader="{shader}" StringGenMask="{flags}"><Textures>{textures}</Textures><PublicParams {params}/><MatLayers><Layer Name="Primary" Path="Test/layers.mtl" {layer}/></MatLayers></Material></SubMaterials></Material>"#
    );
    archive_with_extra(vec![
        ("Data\\Test\\paint_ddna.dds", image(LAYER_NORMAL)),
        ("Data\\Test\\other_ddna.dds", image([1, 2, 3, 255])),
        ("Data\\Test\\large_ddna.dds", image(MACRO_NORMAL)),
        ("Data\\Test\\large_diff.dds", image([9, 9, 9, 255])),
        ("Data\\Test\\layers.mtl", crate::test_xml::encode(layers)),
        (HULL, crate::test_xml::encode(&hull)),
    ])
}

fn load(game: &SyntheticArchive) -> MaterialTextures {
    let materials = try_load_mtl(&game.p4k, HULL).expect("the hull material");
    load_material_textures(&game.p4k, &materials, None, 0, &mut PngCache::new(), true, false)
}

/// The first pixel of the normal map, back in the game's channel order.
fn normal(textures: &MaterialTextures) -> [u8; 2] {
    let image = image::load_from_memory(textures.normal[0].as_ref().expect("a normal map")).unwrap().to_rgba8();
    let [red, green, ..] = image.get_pixel(0, 0).0;
    [255 - green, red]
}

/// Scale and UV set of the normal map.
fn repeat(textures: &MaterialTextures) -> ([f32; 2], u32) {
    textures.normal_transform[0].map_or(([1.0; 2], 0), |t| (t.scale, t.tex_coord))
}

const LARGE_DIFFUSE: &str = r#"<Texture Map="TexSlot1" File="Test/large_diff.tif"/>"#;
const LARGE_NORMAL: &str = r#"<Texture Map="TexSlot3" File="Test/large_ddna.tif"/>"#;

#[test]
fn a_paint_has_the_normal_map_of_its_layer_at_the_repeat_of_the_layer() {
    // The tiling of a stencil or of the large maps is not that of the layer, and
    // the diffuse map of the material is not the picture of the layer.
    for (shader, flags, textures, params) in [
        ("HardSurface", "", "", r#"StencilTiling="1" MacroTiling="5" UseUV2ForStencil="1""#),
        ("HardSurface", "%MACRO_AO_MAP", LARGE_DIFFUSE, r#"MacroTiling="5""#),
        ("LayerBlend_V2", "", "", ""),
        // The shader does not read a large normal map without its flag.
        ("HardSurface", "", LARGE_NORMAL, ""),
        ("LayerBlend_V2", "", LARGE_NORMAL, ""),
    ] {
        let textures = load(&game(shader, flags, textures, params, PAINT));
        assert_eq!(normal(&textures), LAYER_NORMAL[..2], "{shader} {flags} {params}");
        assert_eq!(repeat(&textures), ([6.0; 2], 0), "{shader} {flags} {params}");
        assert_eq!(textures.diffuse_transform[0], textures.normal_transform[0], "the colour lies on the bumps");
    }
}

/// glTF has one normal map: the large one, which holds the shape of the part.
/// The shader maps it over the mesh with no layer tiling.
#[test]
fn a_large_normal_map_repeats_as_the_shader_maps_it() {
    for (shader, flags, params, expected) in [
        ("LayerBlend_V2", "%NORMAL_MAP", "", ([1.0; 2], 0)),
        ("HardSurface", "%MACRO_NORMAL_MAP", "", ([1.0; 2], 0)),
        ("HardSurface", "%MACRO_NORMAL_MAP", r#"MacroTiling="5" StencilTiling="7""#, ([5.0; 2], 0)),
        ("HardSurface", "%MACRO_NORMAL_MAP%USE_UV2_FOR_MACRO_MAPS", r#"MacroTiling="5""#, ([5.0; 2], 1)),
    ] {
        let textures = load(&game(shader, flags, LARGE_NORMAL, params, PAINT));
        assert_eq!(normal(&textures), MACRO_NORMAL[..2], "{shader} {flags}");
        assert_eq!(repeat(&textures), expected, "{shader} {flags} {params}");
    }
}

/// The colour does not repeat here, so only the normal map names the extension.
#[test]
fn the_document_holds_the_normal_map_and_its_repeat() {
    let params = r#"MacroTiling="5" StencilTiling="1""#;
    let game = game("HardSurface", "%MACRO_NORMAL_MAP", LARGE_NORMAL, params, r#"Submtl="other""#);
    let document = document(&game, try_load_mtl(&game.p4k, HULL).unwrap(), None);
    let material = &document["materials"][0];
    let normal = &material["normalTexture"];
    assert_eq!(normal["extensions"]["KHR_texture_transform"]["scale"], serde_json::json!([5.0, 5.0]), "{document}");
    assert!(normal["scale"].is_null() || normal["scale"] == 1.0, "the shader has no strength for it");
    assert!(material["pbrMetallicRoughness"]["baseColorTexture"]["index"].is_u64());
    assert!(material["pbrMetallicRoughness"]["baseColorTexture"]["extensions"].is_null());
    assert!(document["extensionsUsed"].as_array().unwrap().contains(&"KHR_texture_transform".into()));
}
