//! What a file in `TexSlot2` exports: as a normal map only if the slot has that
//! role or the file is a normal map, and which file each container gets (WOR-3984).
use super::*;

const BC1_UNORM_SRGB: u32 = 72;
const BC5_SNORM: u32 = 84;
const SPECULAR: &str = "Data/Test/trim_spec.tif";
/// A BC5 file with no normal-map token in its name.
const UNMARKED_NORMAL: &str = "Data/Test/weave.tif";

fn specular_dds() -> Vec<u8> {
    fixture::synthetic_dds(BC1_UNORM_SRGB, &[0x00, 0xf8, 0x1f, 0x00, 0, 0, 0, 0])
}

fn material_xml(shader: &str, slot2: &str) -> String {
    format!(
        r#"<Material Name="part" Shader="{shader}"><Textures><Texture Map="TexSlot2" File="{slot2}"/><Texture Map="TexSlot3" File="Data/Test/synthetic_ddna.tif"/></Textures></Material>"#
    )
}

/// The slot of a `MeshDecal` is its specular slot, so a specular image there is
/// no normal map, neither for the material nor for a layer that uses it, and
/// the prewarm does not decode it as one. A slot with the normal role keeps
/// what it names, and a BC5 file is a normal map in any slot.
#[test]
fn a_specular_image_is_a_normal_map_only_in_a_slot_with_that_role() {
    for (shader, slot2, is_normal) in [
        ("MeshDecal", SPECULAR, false),
        ("MeshDecal", UNMARKED_NORMAL, true),
        ("Illum", SPECULAR, true),
    ] {
        let case = format!("{shader} {slot2}");
        let xml = crate::test_xml::encode(&material_xml(shader, slot2));
        let fixture = fixture::archive_with_extra(vec![
            ("Data\\Test\\trim_spec.dds", specular_dds()),
            ("Data\\Test\\weave.dds", fixture::synthetic_dds(BC5_SNORM, &[0; 16])),
            ("Data\\Test\\part.mtl", xml.clone()),
        ]);
        let material = crate::mtl::parse_mtl(&xml).unwrap().materials.remove(0);
        let mut layered = super::super::tests::sample_submaterial();
        layered.layers[0].path = "Data/Test/part.mtl".into();
        layered.normal_tex = None;
        layered.texture_slots.clear();

        let extract = |material: &SubMaterial| {
            extract_material_entry(
                &mut OutputFiles::new(),
                &fixture.p4k,
                &mut PngCache::new(),
                &mut HashMap::new(),
                &mut HashMap::new(),
                &mut RoughnessCache::new(),
                material,
                0,
                None,
                &mut HashMap::new(),
                "Data/Test/part.mtl",
                TextureContainer::Png,
            )
        };
        let direct = extract(&material).direct_texture_exports;
        assert_eq!(direct.iter().any(|texture| texture.role == "normal_gloss"), is_normal, "{case}");
        let layer = &extract(&layered).layer_exports[0];
        assert_eq!(layer.normal_export_path.is_some(), is_normal, "layer: {case}");

        for material in [material, layered] {
            let materials = MtlFile {
                materials: vec![material],
                source_path: None,
                merged: None,
                paint_override: None,
                material_set: Default::default(),
            };
            let assets = vec![(materials, "Data/Test/other.mtl".into(), "Data/Test/other.cgf".into())];
            let (png, _, _) =
                prewarm_decomposed_textures(&fixture.p4k, &assets, 0, TextureContainer::Png, None);
            let key = crate::pipeline::png_cache_key(slot2, 0, "@n");
            assert_eq!(png.contains_key(&key), is_normal, "prewarm: {case}");
        }
    }
}

/// With the DDS container a normal slot passes only BC5 through, so a specular
/// image is a PNG there and a DDS in a slot with another role.
#[test]
fn a_specular_image_in_a_normal_slot_is_a_png_in_a_dds_export() {
    let fixture = fixture::archive_with_extra(vec![("Data\\Test\\trim_spec.dds", specular_dds())]);
    for (flavor, expected) in [
        (TextureFlavor::Normal, "Data/Test/trim_spec_TEX0.png"),
        (TextureFlavor::Generic, "Data/Test/trim_spec_TEX0.dds"),
    ] {
        let path = export_texture_asset(
            &mut OutputFiles::new(),
            &fixture.p4k,
            &mut PngCache::new(),
            &mut HashMap::new(),
            SPECULAR,
            flavor,
            0,
            None,
            TextureContainer::Dds,
        );
        assert_eq!(path.as_deref(), Some(expected));
    }
}
