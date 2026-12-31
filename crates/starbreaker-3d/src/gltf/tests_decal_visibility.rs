//! Decals of a bundled GLB that draw nothing, or draw faint, in the game: from
//! a small synthetic game archive to the written document.
use super::tests_stencil_decal::document;
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::mtl::MtlFile;

const RGBA_SRGB: u32 = 29;
const SHEET: &str = "Test/logo_diff.tif";

fn game() -> SyntheticArchive {
    archive_with_extra(vec![("Data\\Test\\logo_diff.dds", synthetic_dds(RGBA_SRGB, &[200, 100, 50, 255].repeat(16)))])
}

fn material(shader: &str, flags: &str, file: &str, params: &str) -> MtlFile {
    let xml = format!(
        r#"<Material><SubMaterials><Material Name="mark" Shader="{shader}" Diffuse="1,1,1" Opacity="1" StringGenMask="{flags}"><Textures><Texture Map="TexSlot1" File="{file}"/></Textures><PublicParams {params}/></Material></SubMaterials></Material>"#
    );
    crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap()
}

/// How many surfaces the document draws.
fn drawn(document: &serde_json::Value) -> usize {
    let meshes = document["meshes"].as_array().map(Vec::as_slice).unwrap_or_default();
    meshes.iter().map(|mesh| mesh["primitives"].as_array().map_or(0, Vec::len)).sum()
}

#[test]
fn a_decal_with_a_screen_image_draws_nothing_and_a_screen_keeps_its_placeholder() {
    let game = game();
    for (shader, flags) in
        [("MeshDecal", "%DIFFUSE_MAP%USE_RTT_UV_FOR_DIFFUSE"), ("MeshDecal", "%DIFFUSE_MAP%DISABLE_ALPHA_BLEND"), ("Illum", "%DECAL")]
    {
        let document = document(&game, material(shader, flags, "$RenderToTexture", ""), None);
        assert_eq!(drawn(&document), 0, "{shader} {flags}");
    }
    for shader in ["DisplayScreen", "Illum"] {
        let document = document(&game, material(shader, "", "$RenderToTexture", ""), None);
        assert_eq!(drawn(&document), 1, "{shader}");
        assert!(document["materials"][0]["emissiveTexture"].is_object(), "{shader}");
    }
}
