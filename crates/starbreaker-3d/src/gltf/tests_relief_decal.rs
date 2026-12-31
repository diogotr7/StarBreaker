//! The relief decals of a bundled GLB (`crate::relief_shade`), from a small
//! synthetic game archive to the written document: the picture and the factors.
use super::tests_stencil_decal::document;
use super::*;
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::mtl::MtlFile;
use crate::pipeline::{PngCache, load_material_textures};

const RGBA: u32 = 28;
const RGBA_SRGB: u32 = 29;
/// Columns: white, middle grey, black, and black with half cover.
const COLUMNS: [[u8; 4]; 4] = [[255, 255, 255, 255], [128, 128, 128, 255], [0, 0, 0, 255], [0, 0, 0, 128]];

fn game() -> SyntheticArchive {
    let sheet = |format| synthetic_dds(format, &COLUMNS.concat().repeat(4));
    archive_with_extra(vec![("Data\\Test\\vents_diff.dds", sheet(RGBA_SRGB)), ("Data\\Test\\linear_diff.dds", sheet(RGBA))])
}

/// A decal with the relief bit, bright, shiny and with a light of its own.
fn material(shader: &str, flags: &str, file: &str) -> MtlFile {
    let xml = format!(
        r#"<Material><SubMaterials><Material Name="vents" Shader="{shader}" MtlFlags="536870912" Diffuse="0.5,0.6,0.7" Opacity="1" Specular="1,1,1" Shininess="255" Emissive="0,1,0" StringGenMask="{flags}"><Textures><Texture Map="TexSlot1" File="{file}"/></Textures></Material></SubMaterials></Material>"#
    );
    crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap()
}

const RELIEFS: [(&str, &str); 2] =
    [("MeshDecal", "%DIFFUSE_MAP%PARALLAX_OCCLUSION_MAPPING"), ("Illum", "%DECAL%PARALLAX_OCCLUSION_MAPPING")];

/// The top row of the base colour texture.
fn row(game: &SyntheticArchive, materials: &MtlFile) -> Vec<[u8; 4]> {
    let textures = load_material_textures(&game.p4k, materials, None, 0, &mut PngCache::new(), false, false);
    let image = image::load_from_memory(textures.diffuse[0].as_ref().expect("a base colour texture")).unwrap().to_rgba8();
    (0..image.width()).map(|x| image.get_pixel(x, 0).0).collect()
}

#[test]
fn a_relief_sheet_is_black_where_it_is_dark_and_clear_where_it_is_white() {
    let game = game();
    for (shader, flags) in RELIEFS {
        // The sRGB byte 128 is 0.216 in linear light.
        assert_eq!(row(&game, &material(shader, flags, "Test/vents_diff.tif")), [[0, 0, 0, 0], [0, 0, 0, 200], [0, 0, 0, 255], [0, 0, 0, 128]]);
        assert_eq!(row(&game, &material(shader, flags, "Test/linear_diff.tif"))[1], [0, 0, 0, 127], "a linear sheet");
    }
}

#[test]
fn a_relief_decal_is_black_rough_and_no_metal_or_light() {
    let game = game();
    for (shader, flags) in RELIEFS {
        let document = document(&game, material(shader, flags, "Test/vents_diff.tif"), None);
        let material = &document["materials"][0];
        let pbr = &material["pbrMetallicRoughness"];
        assert_eq!(material["alphaMode"], "BLEND");
        assert_eq!(pbr["baseColorFactor"], serde_json::json!([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(pbr["metallicFactor"], 0.0);
        // glTF may leave out a roughness that has its default, 1.
        assert!(pbr["roughnessFactor"].is_null() || pbr["roughnessFactor"] == 1.0, "{pbr}");
        assert_eq!(material["emissiveFactor"], serde_json::json!([0.0, 0.0, 0.0]));
        assert!(material["emissiveTexture"].is_null());
        assert!(material["occlusionTexture"].is_null());
    }
}

#[test]
fn a_decal_that_is_no_relief_keeps_its_sheet() {
    let game = game();
    let logo = material("MeshDecal", "%DIFFUSE_MAP", "Test/vents_diff.tif");
    assert_eq!(row(&game, &logo), COLUMNS);
    let document = document(&game, logo, None);
    let factor = document["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"].clone();
    assert_ne!(factor, serde_json::json!([0.0, 0.0, 0.0, 1.0]));
}
