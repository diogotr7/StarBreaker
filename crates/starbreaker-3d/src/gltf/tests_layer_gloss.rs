//! The roughness of a layered paint in a bundled GLB, from a small synthetic game
//! archive to the written texture: the gloss of each texel, its repeat and the palette.
use super::tests_stencil_decal::{glb, json};
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::mtl::{TintPalette, TintPaletteFinish, TintPaletteFinishEntry};
use crate::pipeline::{PngCache, load_material_textures, try_load_mtl};

const HULL: &str = "Data\\Test\\hull.mtl";
/// The smoothness of the first texel of the layer, and of the others.
const LAYER_GLOSS: [u8; 2] = [100, 200];
const LARGE_GLOSS: u8 = 128;

/// A layer with a `Shininess` of 255, a `GlossMult` of 0.9 and a repeat of 6.
/// `flags` can switch on the large normal map.
fn game(flags: &str) -> SyntheticArchive {
    let normal = || synthetic_dds(28, &[128, 128, 255, 255].repeat(16));
    // BC4: two end values, then three bits for each texel (0 the first value, 1 the second).
    let gloss = |values: [u8; 2], first: u8| synthetic_dds(80, &[values[0], values[1], first, 0, 0, 0, 0, 0]);
    let layers = r#"<Material Name="paint" Shader="Layer" Diffuse="0.5,0.5,0.5" Specular="0.04,0.04,0.04" Shininess="255"><Textures><Texture Map="TexSlot2" File="Test/paint_ddna.tif"/></Textures><PublicParams LayerTiling="3"/></Material>"#;
    let hull = format!(
        r#"<Material><SubMaterials><Material Name="hull" Shader="HardSurface" StringGenMask="{flags}"><Textures><Texture Map="TexSlot3" File="Test/large_ddna.tif"/></Textures><PublicParams MacroTiling="5"/><MatLayers><Layer Name="Primary" Path="Test/layer.mtl" UVTiling="2" GlossMult="0.9" PaletteTint="1"/></MatLayers></Material></SubMaterials></Material>"#
    );
    archive_with_extra(vec![
        ("Data\\Test\\paint_ddna.dds", normal()),
        ("Data\\Test\\paint_ddna.dds.a", gloss([LAYER_GLOSS[1], LAYER_GLOSS[0]], 1)),
        ("Data\\Test\\large_ddna.dds", normal()),
        ("Data\\Test\\large_ddna.dds.a", gloss([LARGE_GLOSS, 0], 0)),
        ("Data\\Test\\layer.mtl", crate::test_xml::encode(layers)),
        (HULL, crate::test_xml::encode(&hull)),
    ])
}

/// The GLB of the hull. The live preview asks for no normal maps.
fn hull_glb(game: &SyntheticArchive, palette_gloss: Option<f32>, include_normals: bool) -> Vec<u8> {
    let entry = TintPaletteFinishEntry { specular: None, glossiness: palette_gloss };
    let palette = TintPalette {
        primary: [1.0; 3],
        finish: TintPaletteFinish { primary: entry, ..Default::default() },
        ..Default::default()
    };
    let materials = try_load_mtl(&game.p4k, HULL).expect("the hull material");
    // The loader does not know the palette of every instance.
    let textures = load_material_textures(&game.p4k, &materials, None, 0, &mut PngCache::new(), include_normals, false);
    glb(materials, textures, Some(palette))
}

/// The material of the document, and the first two texels of its roughness texture.
fn written(game: &SyntheticArchive, palette_gloss: Option<f32>) -> (serde_json::Value, [[u8; 4]; 2]) {
    let glb = hull_glb(game, palette_gloss, true);
    let document = json(&glb);
    let material = document["materials"][0].clone();
    let texture = &material["pbrMetallicRoughness"]["metallicRoughnessTexture"];
    let index = |value: &serde_json::Value| value.as_u64().unwrap_or_else(|| panic!("no index in {material}")) as usize;
    let image = index(&document["textures"][index(&texture["index"])]["source"]);
    let view = &document["bufferViews"][index(&document["images"][image]["bufferView"])];
    let binary = 20 + u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize + 8;
    let start = binary + view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let picture = image::load_from_memory(&glb[start..start + index(&view["byteLength"])]).unwrap().to_rgba8();
    (material, [picture.get_pixel(0, 0).0, picture.get_pixel(1, 0).0])
}

/// The root of 1 - smoothness, where the smoothness is the product of all glosses.
fn assert_roughness(texels: [[u8; 4]; 2], factor: f32) {
    for (texel, gloss) in texels.iter().zip(LAYER_GLOSS) {
        let expected = (1.0 - f32::from(gloss) / 255.0 * factor).sqrt() * 255.0;
        assert!((f32::from(texel[1]) - expected).abs() <= 1.0, "{texel:?} is not {expected}");
        assert_eq!(texel[2], 255, "the metal factor stays as it is");
    }
}

#[test]
fn each_texel_has_the_gloss_of_the_layer_and_of_the_palette() {
    let game = game("");
    for (palette_gloss, factor) in [(None, 0.9), (Some(1.0), 0.9), (Some(0.5), 0.45)] {
        let (material, texels) = written(&game, palette_gloss);
        assert_roughness(texels, factor);
        let pbr = &material["pbrMetallicRoughness"];
        assert_eq!(pbr["roughnessFactor"].as_f64(), Some(1.0), "the texture holds all of it");
        assert_eq!(pbr["metallicFactor"].as_f64(), Some(0.0));
        let repeat = &pbr["metallicRoughnessTexture"]["extensions"]["KHR_texture_transform"]["scale"];
        assert_eq!(*repeat, serde_json::json!([6.0, 6.0]));
    }
}

/// The normal map is then the large one, but the gloss picture is still that of the layer.
#[test]
fn a_large_normal_map_lowers_the_gloss_of_the_layer() {
    let (material, texels) = written(&game("%MACRO_NORMAL_MAP"), None);
    assert_roughness(texels, 0.9 * f32::from(LARGE_GLOSS) / 255.0);
    let scale = |texture: &serde_json::Value| texture["extensions"]["KHR_texture_transform"]["scale"].clone();
    assert_eq!(scale(&material["pbrMetallicRoughness"]["metallicRoughnessTexture"]), serde_json::json!([6.0, 6.0]));
    assert_eq!(scale(&material["normalTexture"]), serde_json::json!([5.0, 5.0]));
}

/// The live preview is sent again for each frame: it has the mean gloss and no picture.
#[test]
fn a_layered_paint_with_no_normal_maps_has_one_roughness_and_no_picture() {
    let mean = (f32::from(LAYER_GLOSS[0]) + 15.0 * f32::from(LAYER_GLOSS[1])) / 16.0 / 255.0;
    let large = f32::from(LARGE_GLOSS) / 255.0;
    for (flags, palette_gloss, factor) in
        [("", None, 0.9), ("", Some(0.5), 0.45), ("%MACRO_NORMAL_MAP", None, 0.9 * large)]
    {
        let document = json(&hull_glb(&game(flags), palette_gloss, false));
        let pbr = &document["materials"][0]["pbrMetallicRoughness"];
        assert!(pbr["metallicRoughnessTexture"].is_null(), "{pbr}");
        assert_eq!(document["images"].as_array().map(Vec::len), Some(1), "the base colour only");
        let roughness = pbr["roughnessFactor"].as_f64().unwrap() as f32;
        let expected = (1.0 - mean * factor).sqrt();
        assert!((roughness - expected).abs() < 0.005, "{flags} {palette_gloss:?}: {roughness} is not {expected}");
    }
}
