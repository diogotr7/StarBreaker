//! The stencil decals of a bundled GLB (`crate::stencil_decal`), from a small
//! synthetic game archive to the written document: the picture, its colours, the
//! factor and the vertex colour.
use super::tests_rig::{opts, quad_mesh};
use super::*;
use crate::decomposed::texture_container_tests::fixture::{SyntheticArchive, archive_with_extra, synthetic_dds};
use crate::mtl::{MtlFile, TintPalette};
use crate::pipeline::{MaterialMode, PngCache, load_material_textures};
use crate::types::MaterialTextures;

const RGBA: u32 = 28;
const RGBA_SRGB: u32 = 29;
const MASK: &str = "Test/ring_stencil.tif";

/// A 4 x 4 image with these columns.
fn columns(format: u32, columns: [[u8; 3]; 4]) -> Vec<u8> {
    let row = columns.iter().flat_map(|[r, g, b]| [*r, *g, *b, 255]).collect::<Vec<_>>();
    synthetic_dds(format, &row.repeat(4))
}

/// Columns: red over green, green over blue, blue, and nothing (below the edge at 0.5).
fn game() -> SyntheticArchive {
    archive_with_extra(vec![
        ("Data\\Test\\ring_stencil.dds", columns(RGBA, [[255, 255, 0], [0, 255, 255], [0, 0, 140], [120, 120, 120]])),
        ("Data\\Test\\breakup_stencil.dds", columns(RGBA, [[191, 255, 255]; 4])),
        ("Data\\Test\\breakup_srgb.dds", columns(RGBA_SRGB, [[224, 255, 255]; 4])),
    ])
}

/// `flags`: added to `%STENCIL_MAP`. `params`: more `PublicParams` attributes.
fn decal(flags: &str, slots: &[(&str, &str)], params: &str) -> MtlFile {
    let slots = slots.iter().map(|(slot, file)| format!(r#"<Texture Map="{slot}" File="{file}"/>"#)).collect::<String>();
    let xml = format!(
        r#"<Material><SubMaterials><Material Name="card" Shader="MeshDecal" Diffuse="0.02,0.02,0.02" StringGenMask="%STENCIL_MAP{flags}"><Textures>{slots}</Textures><PublicParams StencilDiffuseColor="0.5,0.5,0.5" StencilDiffuseColor2="0,1,0" StencilDiffuseColor3="0,0,1" StencilTiling="1" {params}/></Material></SubMaterials></Material>"#
    );
    crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap()
}

fn palette_decal(flags: &str) -> MtlFile {
    decal(flags, &[("TexSlot7", "$TintPaletteDecal")], "")
}

fn palette(picture: &str) -> TintPalette {
    TintPalette {
        primary: [1.0, 0.0, 0.0],
        secondary: [1.0, 1.0, 0.0],
        tertiary: [1.0, 0.0, 1.0],
        decal_color_r: Some([0.2, 0.2, 0.2]),
        decal_color_g: Some([0.0, 0.4, 0.0]),
        decal_color_b: Some([0.0, 0.0, 0.6]),
        decal_texture: Some(picture.into()),
        ..Default::default()
    }
}

fn load(game: &SyntheticArchive, materials: &MtlFile, palette: Option<&TintPalette>) -> MaterialTextures {
    load_material_textures(&game.p4k, materials, palette, 0, &mut PngCache::new(), true, false)
}

/// The top row of the base colour texture.
fn row(textures: &MaterialTextures) -> Vec<[u8; 4]> {
    let image = image::load_from_memory(textures.diffuse[0].as_ref().expect("a base colour texture")).unwrap().to_rgba8();
    (0..image.width()).map(|x| image.get_pixel(x, 0).0).collect()
}

fn srgb(linear: f32) -> u8 {
    (starbreaker_gfx::uimesh_look::linear_to_srgb(linear) * 255.0).round() as u8
}

pub(super) fn document(game: &SyntheticArchive, materials: MtlFile, palette: Option<TintPalette>) -> serde_json::Value {
    let textures = load(game, &materials, palette.as_ref());
    json(&glb(materials, textures, palette))
}

/// The document in the bytes of a GLB.
pub(super) fn json(glb: &[u8]) -> serde_json::Value {
    let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&glb[20..20 + length]).unwrap()
}

pub(super) fn glb(materials: MtlFile, textures: MaterialTextures, palette: Option<TintPalette>) -> Vec<u8> {
    write_glb(
        GlbInput {
            root_mesh: Some(quad_mesh()),
            root_materials: Some(materials),
            root_textures: Some(textures),
            root_nmc: None,
            root_palette: palette,
            skeleton_bones: Vec::new(),
            children: Vec::new(),
            interiors: crate::pipeline::LoadedInteriors::default(),
            animations: Vec::new(),
        },
        &mut GlbLoaders { load_textures: &mut |_, _| None, load_interior_mesh: &mut |_| None },
        &opts(MaterialMode::Textures),
    )
    .unwrap()
}

#[test]
fn the_palette_gives_the_picture_and_its_colours() {
    let game = game();
    let row = row(&load(&game, &palette_decal(""), Some(&palette(MASK))));
    assert_eq!(row[0], [srgb(0.2), srgb(0.2), srgb(0.2), 255], "red covers green");
    assert_eq!(row[1], [0, srgb(0.4), 0, 255], "green covers blue");
    assert_eq!(row[2], [0, 0, srgb(0.6), 255], "above the edge the decal covers in full");
    assert_eq!(row[3][3], 0, "below the edge it draws nothing");
}

#[test]
fn a_palette_with_no_picture_draws_no_card() {
    let game = game();
    for palette in [None, Some(palette("")), Some(TintPalette::default())] {
        assert!(load(&game, &palette_decal(""), palette.as_ref()).diffuse[0].is_none());
        let document = document(&game, palette_decal(""), palette);
        assert!(document["meshes"][0]["primitives"].as_array().is_none_or(Vec::is_empty));
    }
    // With a sheet of its own the decal shows that sheet only.
    let sheet = decal("%DIFFUSE_MAP", &[("TexSlot1", "Test/ring_stencil.tif")], "");
    assert_eq!(row(&load(&game, &sheet, None))[2], [0, 0, 140, 255]);
}

#[test]
fn a_decal_with_its_own_mask_takes_the_colours_that_the_override_names() {
    let game = game();
    let first = |mode: u8| {
        let materials = decal("", &[("TexSlot7", MASK)], &format!(r#"StencilTintOverride="{mode}""#));
        row(&load(&game, &materials, Some(&palette("Test/other.tif"))))[..2].to_vec()
    };
    let grey = |v: f32| [srgb(v), srgb(v), srgb(v), 255];
    assert_eq!(first(0), [grey(0.5), [0, 255, 0, 255]], "of the material");
    assert_eq!(first(1), [[255, 0, 0, 255], [255, 255, 0, 255]], "the paint of the palette");
    assert_eq!(first(2), [grey(0.2), [0, srgb(0.4), 0, 255]], "the decal colours of the palette");
}

#[test]
fn the_breakup_map_scales_the_colour_and_the_opacity_the_alpha() {
    let game = game();
    let shown = |breakup: &str| {
        let materials = decal(
            "",
            &[("TexSlot7", "$TintPaletteDecal"), ("TexSlot8", breakup)],
            r#"StencilDiffuseBreakup="0.8" StencilBreakupTiling="3" StencilOpacity="0.5""#,
        );
        row(&load(&game, &materials, Some(&palette(MASK))))[0]
    };
    let grey = srgb(0.2 * (1.0 + (2.0 * 191.0 / 255.0 - 1.0) * 0.8));
    assert_eq!(shown("Test/breakup_stencil.tif"), [grey, grey, grey, 128]);
    // The sRGB byte 224 is 0.745 in linear light, as 190 is in the linear map.
    assert!(shown("Test/breakup_srgb.tif")[0].abs_diff(grey) <= 1);
}

#[test]
fn the_factor_is_white_and_the_vertex_data_is_no_paint() {
    let game = game();
    let document = document(&game, palette_decal("%VERTCOLORS%VERTDATA"), Some(palette(MASK)));
    let factor = &document["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"];
    // glTF leaves out a factor that has its default of 1.
    assert!(factor.is_null() || *factor == serde_json::json!([1.0, 1.0, 1.0, 1.0]), "{factor}");
    let attributes = &document["meshes"][0]["primitives"][0]["attributes"];
    assert!(attributes["_COLOR_0"].is_u64() && attributes["COLOR_0"].is_null(), "{attributes}");
}
