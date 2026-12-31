//! Container defaults and package texture path contract, independent of game data.
use super::*;
use crate::TextureContainer;
#[test]
fn png_container_is_the_unchanged_default() {
    let opts = ExportOptions::default();
    assert_eq!(opts.texture_container, TextureContainer::Png);
    assert!(
        serde_json::to_value(opts)
            .unwrap()
            .get("texture_container")
            .is_none()
    );
    for (flavor, expected) in [
        (TextureFlavor::Generic, "Data/Test/synthetic_TEX2.png"),
        (TextureFlavor::Normal, "Data/Test/synthetic_TEX2.png"),
        (
            TextureFlavor::Roughness,
            "Data/Test/synthetic_roughness_TEX2.png",
        ),
    ] {
        assert_eq!(
            texture_relative_path_from_normalized(
                "Data/Test/synthetic.dds",
                flavor,
                2,
                TextureContainer::Png
            ),
            expected
        );
    }
}
#[test]
fn dds_paths_cover_generic_normal_and_smoothness() {
    for (flavor, expected) in [
        (TextureFlavor::Generic, "Data/Test/synthetic_TEX0.dds"),
        (TextureFlavor::Normal, "Data/Test/synthetic_TEX0.dds"),
        (
            TextureFlavor::Roughness,
            "Data/Test/synthetic_smoothness_TEX0.dds",
        ),
    ] {
        assert_eq!(
            texture_relative_path_from_normalized(
                "Data/Test/synthetic.tif",
                flavor,
                0,
                TextureContainer::Dds
            ),
            expected
        );
    }
}

#[path = "decomposed_texture_fixture.rs"]
pub(crate) mod fixture;
use fixture::archive;

#[test]
fn generic_and_normal_emit_dds_reuse_dds_and_preserve_png_fallback() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    for flavor in [TextureFlavor::Generic, TextureFlavor::Normal] {
        let source = "Data/Test/synthetic_ddna.tif";
        let mut files = OutputFiles::new();
        let mut png = PngCache::new();
        let mut cache = HashMap::new();
        let path = export_texture_asset(
            &mut files,
            p4k,
            &mut png,
            &mut cache,
            source,
            flavor,
            0,
            None,
            TextureContainer::Dds,
        )
        .unwrap();
        assert!(path.ends_with("_TEX0.dds"));
        assert!(files.get(&path).unwrap().starts_with(b"DDS "));
        assert!(png.is_empty());
        let existing = ExistingAssetPaths::from([(path.to_ascii_lowercase(), path.clone())]);
        files = OutputFiles::new();
        cache.clear();
        assert_eq!(
            export_texture_asset(
                &mut files,
                p4k,
                &mut png,
                &mut cache,
                source,
                flavor,
                0,
                Some(&existing),
                TextureContainer::Dds
            ),
            Some(path)
        );
        assert_eq!(files.len(), 0);
        // A format without an sRGB variant must use precisely the existing PNG loader.
        let source = "Data/Test/fallback_ddna.tif";
        cache.clear();
        let path = export_texture_asset(
            &mut files,
            p4k,
            &mut png,
            &mut cache,
            source,
            flavor,
            0,
            None,
            TextureContainer::Dds,
        )
        .unwrap();
        let expected = if flavor == TextureFlavor::Normal {
            crate::pipeline::load_normal_texture(p4k, source, 0)
        } else {
            crate::pipeline::load_diffuse_texture(p4k, source, 0)
        }
        .unwrap();
        assert!(path.ends_with(".png"));
        assert_eq!(files.get(&path).unwrap(), expected);
        let existing = ExistingAssetPaths::from([(path.to_ascii_lowercase(), path.clone())]);
        files = OutputFiles::new();
        cache.clear();
        assert_eq!(
            export_texture_asset(
                &mut files,
                p4k,
                &mut png,
                &mut cache,
                source,
                flavor,
                0,
                Some(&existing),
                TextureContainer::Dds
            ),
            Some(path)
        );
        assert_eq!(files.len(), 0);
        // Default container produces the same PNG bytes as the original loader.
        files = OutputFiles::new();
        cache.clear();
        png.clear();
        let path = export_texture_asset(
            &mut files,
            p4k,
            &mut png,
            &mut cache,
            source,
            flavor,
            0,
            None,
            ExportOptions::default().texture_container,
        )
        .unwrap();
        assert_eq!(files.get(&path).unwrap(), expected);
    }
    assert!(load_texture_dds(p4k, "Data/Test/synthetic.tif", TextureFlavor::Normal, 0).is_none());
}
#[test]
fn smoothness_ref_and_prewarm_do_not_decode_or_encode_png() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let source = "Data/Test/synthetic_ddna.tif";
    let mut sub = super::tests::sample_submaterial();
    sub.diffuse_tex = Some(source.into());
    sub.normal_tex = Some(source.into());
    sub.layers.clear();
    sub.texture_slots.clear();
    let material = MtlFile {
        materials: vec![sub],
        source_path: None,
        merged: None,
        paint_override: None,
        material_set: Default::default(),
    };
    let assets = vec![(
        material,
        "Data/Test/synthetic.mtl".into(),
        "Data/Test/synthetic.cgf".into(),
    )];
    let (png, _, ddna_sources) =
        prewarm_decomposed_textures(p4k, &assets, 0, TextureContainer::Dds, None);
    assert!(png.is_empty());
    let mut rough = prewarm_decomposed_roughness(p4k, &ddna_sources, 0, TextureContainer::Dds);
    let loaded = rough.get(source).unwrap().as_ref().unwrap();
    assert!(loaded.png.is_empty());
    assert!(loaded.smoothness_mean.is_none());
    assert_eq!(loaded.container, TextureContainer::Dds);
    // The writer drains the roughness cache on consult, so keep the bytes.
    let package_bytes = loaded.package_bytes.clone();
    let mut files = OutputFiles::new();
    let mut tc = HashMap::new();
    let mut sc = HashMap::new();
    let (reference, status) = export_ddna_roughness_asset_with_status(
        &mut files,
        p4k,
        &mut tc,
        &mut sc,
        &mut rough,
        source,
        0,
        None,
        TextureContainer::Dds,
    );
    let reference = reference.unwrap();
    assert!(reference.export_path.ends_with("_smoothness_TEX0.dds"));
    assert_eq!(
        reference.packed_texture_format.as_deref(),
        Some("smoothness")
    );
    assert_eq!(reference.value_transform.as_deref(), Some("identity"));
    assert_eq!(reference.value_channel.as_deref(), Some("r"));
    assert!(reference.constant_channel_values.is_none());
    assert_eq!(
        reference.packed_channel_semantics,
        Some(BTreeMap::from([("r".into(), "smoothness".into())]))
    );
    assert_eq!(
        status.packed_texture_format,
        reference.packed_texture_format
    );
    assert_eq!(status.value_transform, reference.value_transform);
    assert!(status.smoothness_min.is_none());
    assert_eq!(
        files.get(&reference.export_path),
        Some(package_bytes)
    );
    let existing = ExistingAssetPaths::from([(reference.export_path.to_ascii_lowercase(), reference.export_path.clone())]);
    files = OutputFiles::new();
    tc.clear();
    sc.clear();
    let reused = export_ddna_roughness_asset_with_status(
        &mut files,
        p4k,
        &mut tc,
        &mut sc,
        &mut rough,
        source,
        0,
        Some(&existing),
        TextureContainer::Dds,
    );
    assert_eq!(reused, (Some(reference), status));
    assert_eq!(files.len(), 0);
}

#[test]
fn png_gobo_and_dds_material_caches_do_not_alias() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let source = "Data/Test/synthetic_ddna.tif";
    let mut files = OutputFiles::new();
    let mut png = PngCache::new();
    let mut cache = HashMap::new();
    for container in [TextureContainer::Dds, TextureContainer::Png] {
        let path = export_texture_asset(
            &mut files,
            p4k,
            &mut png,
            &mut cache,
            source,
            TextureFlavor::Generic,
            0,
            None,
            container,
        )
        .unwrap();
        assert!(path.ends_with(if container == TextureContainer::Dds {
            ".dds"
        } else {
            ".png"
        }));
    }
}

#[test]
fn dds_normal_source_does_not_claim_an_alpha_channel() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let source = "Data/Test/synthetic_ddna.tif";
    let mut sub = super::tests::sample_submaterial();
    sub.layers.clear();
    sub.texture_slots.clear();
    sub.diffuse_tex = None;
    sub.normal_tex = Some(source.into());
    sub.texture_slots.push(crate::mtl::TextureSlotBinding {
        slot: "TexSlot2".into(),
        path: source.into(),
        is_virtual: false,
    });
    let extracted = extract_material_entry(
        &mut OutputFiles::new(),
        p4k,
        &mut PngCache::new(),
        &mut HashMap::new(),
        &mut HashMap::new(),
        &mut RoughnessCache::new(),
        &sub,
        0,
        None,
        &mut HashMap::new(),
        "Data/Test/synthetic.mtl",
        TextureContainer::Dds,
    );
    let normal = &extracted.direct_texture_exports[0];
    assert!(normal.export_path.ends_with(".dds"));
    assert_eq!(normal.alpha_channel, None);
    assert_eq!(normal.alpha_semantic, None);
    assert!(extracted.slot_exports[0].get("alpha_channel").is_none());
    assert!(extracted.slot_exports[0].get("alpha_semantic").is_none());
}

#[test]
fn palette_decal_uses_selected_container() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let palette = TintPalette {
        decal_texture: Some("Data/Test/synthetic_ddna.tif".into()),
        ..Default::default()
    };
    let mut records = BTreeMap::new();
    register_palette_with_id(&mut records, "synthetic".into(), &palette);
    let mut files = OutputFiles::new();
    finalize_palette_records(
        &mut records,
        &mut files,
        p4k,
        &mut PngCache::new(),
        &mut HashMap::new(),
        0,
        None,
        TextureContainer::Dds,
    );
    let path = records["synthetic"]
        .decal_texture_export_path
        .as_ref()
        .unwrap();
    assert!(path.ends_with(".dds"));
    assert!(files.get(path).unwrap().starts_with(b"DDS "));
}

/// Green and blue are the masks of stencil colours 2 and 3: the sampler gives 0
/// for them when the file has red only (WOR-4855). A material slot that names the
/// same file keeps its grey image.
#[test]
fn a_one_channel_palette_decal_has_no_green_or_blue() {
    let r8 = fixture::synthetic_dds(61, &[200; 16]);
    let bc4 = fixture::synthetic_dds(80, &[200, 200, 0, 0, 0, 0, 0, 0]);
    let r8g8 = fixture::synthetic_dds(49, &[200, 100].repeat(8 * 2));
    let fixture = fixture::archive_with_extra(vec![
        ("Data\\Test\\r8_stencil.dds", r8),
        ("Data\\Test\\bc4_stencil.dds", bc4),
        ("Data\\Test\\r8g8_stencil.dds", r8g8),
    ]);
    let p4k = &fixture.p4k;
    for container in [TextureContainer::Png, TextureContainer::Dds] {
        let (mut files, mut png, mut cache) = (OutputFiles::new(), PngCache::new(), HashMap::new());
        let grey = export_texture_asset(
            &mut files, p4k, &mut png, &mut cache, "Data/Test/r8_stencil.tif", TextureFlavor::Generic, 0, None, TextureContainer::Png,
        );
        let mut records = BTreeMap::new();
        for name in ["r8", "bc4", "r8g8"] {
            let decal_texture = Some(format!("Data/Test/{name}_stencil.tif"));
            register_palette_with_id(&mut records, name.into(), &TintPalette { decal_texture, ..Default::default() });
        }
        finalize_palette_records(&mut records, &mut files, p4k, &mut png, &mut cache, 0, None, container);
        let texel = |path: &str| image::load_from_memory(&files.get(path).unwrap()).unwrap().to_rgba8().get_pixel(1, 1).0;
        let path = |name: &str| records[name].decal_texture_export_path.clone().unwrap();
        assert_eq!(texel(&path("r8")), [200, 0, 0, 255], "{container:?}");
        assert_eq!(texel(&path("bc4")), [200, 0, 0, 255], "{container:?}");
        if container == TextureContainer::Png {
            assert_eq!(texel(&path("r8g8")), [200, 100, 0, 255]);
        }
        assert_eq!(texel(&grey.unwrap()), [200, 200, 200, 255], "the slot image");
    }
}

#[test]
fn smoothness_size_mismatch_preserves_png_roughness_fallback() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let source = "Data/Test/fallback_ddna.tif";
    let expected =
        crate::pipeline::load_roughness_texture_status_result(p4k, source, 0, TextureContainer::Png)
            .unwrap();
    let mut files = OutputFiles::new();
    let mut tc = HashMap::new();
    let mut sc = HashMap::new();
    let (reference, status) = export_ddna_roughness_asset_with_status(
        &mut files,
        p4k,
        &mut tc,
        &mut sc,
        &mut RoughnessCache::new(),
        source,
        0,
        None,
        TextureContainer::Dds,
    );
    let reference = reference.unwrap();
    assert!(reference.export_path.ends_with("_roughness_TEX0.png"));
    assert_eq!(reference.value_transform.as_deref(), Some("sqrt_one_minus"));
    assert_eq!(
        reference.packed_texture_format.as_deref(),
        Some("roughness_grayscale")
    );
    assert_eq!(
        files.get(&reference.export_path).as_ref(),
        Some(&expected.package_bytes)
    );
    assert!(status.smoothness_mean.is_some());
    let existing = ExistingAssetPaths::from([(reference.export_path.to_ascii_lowercase(), reference.export_path.clone())]);
    files = OutputFiles::new();
    tc.clear();
    sc.clear();
    let reused = export_ddna_roughness_asset_with_status(
        &mut files,
        p4k,
        &mut tc,
        &mut sc,
        &mut RoughnessCache::new(),
        source,
        0,
        Some(&existing),
        TextureContainer::Dds,
    );
    assert_eq!(reused, (Some(reference), status));
    assert_eq!(files.len(), 0);
}

#[test]
fn unaligned_compressed_tops_use_identical_png_fallback() {
    let fixture = archive();
    for source in [
        "Data/Test/small1_ddna.tif",
        "Data/Test/small2_ddna.tif",
        "Data/Test/odd_ddna.tif",
    ] {
        for flavor in [TextureFlavor::Generic, TextureFlavor::Normal] {
            let mut files = OutputFiles::new();
            let mut png = PngCache::new();
            let mut cache = HashMap::new();
            let path = export_texture_asset(
                &mut files,
                &fixture.p4k,
                &mut png,
                &mut cache,
                source,
                flavor,
                0,
                None,
                TextureContainer::Dds,
            )
            .unwrap();
            let expected = if flavor == TextureFlavor::Normal {
                crate::pipeline::load_normal_texture(&fixture.p4k, source, 0)
            } else {
                crate::pipeline::load_diffuse_texture(&fixture.p4k, source, 0)
            }
            .unwrap();
            assert!(path.ends_with(".png"), "{source}");
            assert_eq!(files.get(&path).as_ref(), Some(&expected));
        }
    }
}

#[path = "decomposed_export_texture_tests.rs"]
mod export_tests;

#[path = "decomposed_normal_slot_tests.rs"]
mod normal_slot_tests;

#[path = "decomposed_reused_texture_tests.rs"]
mod reused_texture_tests;

/// A stencil is cut at a threshold, so it exports at full size whatever mip
/// the export asks for; another role of the same source keeps the asked mip,
/// in either order (WOR-3490).
#[test]
fn stencil_slot_exports_full_size_and_other_roles_keep_the_requested_mip() {
    let fixture = archive();
    let source = "Data/Test/synthetic_ddna.tif";
    let stencil = (TextureSemanticRole::Stencil, "_TEX0.png");
    let breakup = (TextureSemanticRole::Breakup, "_TEX1.png");
    for slots in [[stencil, breakup], [breakup, stencil]] {
        let mut files = OutputFiles::new();
        let mut png = PngCache::new();
        let mut cache = HashMap::new();
        for (role, suffix) in slots {
            let binding = SemanticTextureBinding {
                slot: "TexSlot7".into(),
                path: source.into(),
                is_virtual: false,
                role,
                authored_attributes: Vec::new(),
                authored_child_blocks: Vec::new(),
            };
            let slot = build_slot_export_value(
                &mut files,
                &fixture.p4k,
                &mut png,
                &mut cache,
                &binding,
                &super::tests::sample_submaterial(),
                "Data/Test/test.mtl",
                1,
                None,
                &HashSet::new(),
                TextureContainer::Png,
            );
            let path = slot["export_path"].as_str().unwrap();
            assert!(path.ends_with(suffix), "{role:?}: {path}");
            assert!(files.contains_key(path));
        }
    }
}

/// The game binds the file that a normal slot names, whatever its format. An
/// sRGB BC1 specular image there exports as the image that a specular slot
/// gets, with the same encoding tag, in either order (WOR-3984).
#[test]
fn a_normal_slot_exports_a_file_that_is_not_a_normal_map() {
    const BC1_UNORM_SRGB: u32 = 72;
    let bc1 = fixture::synthetic_dds(BC1_UNORM_SRGB, &[0x00, 0xf8, 0x1f, 0x00, 0, 0, 0, 0]);
    let fixture = fixture::archive_with_extra(vec![("Data\\Test\\trim_spec.dds", bc1)]);
    let source = "Data/Test/trim_spec.tif";
    let expected = crate::pipeline::load_diffuse_texture(&fixture.p4k, source, 0).unwrap();
    assert!(expected.windows(4).any(|kind| kind == b"sRGB"));
    for flavors in [
        [TextureFlavor::Normal, TextureFlavor::Generic],
        [TextureFlavor::Generic, TextureFlavor::Normal],
    ] {
        let mut files = OutputFiles::new();
        let mut png = PngCache::new();
        let mut cache = HashMap::new();
        for flavor in flavors {
            let path = export_texture_asset(
                &mut files,
                &fixture.p4k,
                &mut png,
                &mut cache,
                source,
                flavor,
                0,
                None,
                TextureContainer::Png,
            );
            assert_eq!(path.as_deref(), Some("Data/Test/trim_spec_TEX0.png"));
        }
        assert_eq!(files.len(), 1);
        assert_eq!(files.get("Data/Test/trim_spec_TEX0.png").as_ref(), Some(&expected));
    }
}
