//! A manifest names each file by the case it has on disk (WOR-3245): screen
//! and lamp images stored under an earlier folder's case, and files reused
//! from an export folder that already has them. The sidecar cases also check
//! reuse eligibility, precedence, and source registration.
use super::texture_container_tests::fixture::archive_with_extra;
use super::*;

const SOURCE: &str = "Data/Test/fallback_ddna.dds";

/// An output that already has a file in the folder `data/test`.
fn files_with_lower_case_folder() -> OutputFiles<'static> {
    let mut files = OutputFiles::new();
    insert_binary_file(&mut files, "Data/test/first.bin".into(), vec![1]);
    files
}

fn on_disk(path: &str) -> ExistingAssetPaths {
    ExistingAssetPaths::from([(path.to_ascii_lowercase(), path.to_string())])
}

#[test]
fn a_screen_binding_names_the_stored_image() {
    let mut files = OutputFiles::new();
    insert_binary_file(&mut files, "Data/ui/first.png".into(), vec![1]);
    let requested = "Data/UI/Generated/screen.png".to_string();
    let binding = UiBinding { generated_image_path: Some(requested.clone()), ..Default::default() };
    for image in [vec![2], vec![3]] {
        let mut bindings = [binding.clone(), UiBinding::default()];
        store_ui_images(&mut files, &mut bindings, vec![(requested.clone(), image)]);
        assert_eq!(bindings[0].generated_image_path.as_deref(), Some("Data/ui/Generated/screen.png"));
        assert_eq!(bindings[1].generated_image_path, None);
    }
    assert_eq!(files.get("Data/ui/Generated/screen.png"), Some(vec![2]), "the first image of a path wins");
    assert_eq!(files.len(), 2);
}

#[test]
fn a_projector_light_names_the_stored_image() {
    let fixture = archive_with_extra(Vec::new());
    let mut files = files_with_lower_case_folder();
    let path = projector_texture::export(
        &mut files, &fixture.p4k, &mut PngCache::new(), &mut HashMap::new(), "Data/Test/synthetic_ddna.dds", 0, None,
    )
    .unwrap();
    assert_eq!(path, "Data/test/synthetic_ddna_TEX0.png");
    assert!(files.contains_key(&path));
}

#[test]
fn a_reused_image_is_named_as_it_is_on_disk() {
    let fixture = archive_with_extra(Vec::new());
    let p4k = &fixture.p4k;
    for (flavor, container) in [
        (TextureFlavor::Generic, TextureContainer::Png),
        (TextureFlavor::Generic, TextureContainer::Dds),
    ] {
        let source = "Data/Test/synthetic_ddna.dds";
        let requested = texture_relative_path(p4k, source, flavor, 0, container);
        let existing = on_disk(&requested.replace("Data/Test", "Data/TEST"));
        let mut files = OutputFiles::new();
        let path = export_texture_asset(
            &mut files, p4k, &mut PngCache::new(), &mut HashMap::new(), source, flavor, 0, Some(&existing), container,
        );
        assert_eq!(path.as_ref(), existing.values().next(), "{container:?}");
        assert_eq!(files.len(), 0);
    }

    let existing = on_disk("Data/TEST/fallback_ddna.exr");
    let mut files = OutputFiles::new();
    let lamp = projector_texture::export(
        &mut files, p4k, &mut PngCache::new(), &mut HashMap::new(), SOURCE, 0, Some(&existing),
    );
    assert_eq!(lamp.as_deref(), Some("Data/TEST/fallback_ddna.exr"));
}

#[test]
fn a_reused_roughness_image_is_named_as_it_is_on_disk() {
    let fixture = archive_with_extra(Vec::new());
    let source = "Data/Test/synthetic_ddna.dds";
    let requested =
        texture_relative_path(&fixture.p4k, source, TextureFlavor::Roughness, 0, TextureContainer::Png);
    let existing = on_disk(&requested.replace("Data/Test", "Data/TEST"));
    let (reference, _) = export_ddna_roughness_asset_with_status(
        &mut OutputFiles::new(), &fixture.p4k, &mut HashMap::new(), &mut HashMap::new(), &mut RoughnessCache::new(),
        source, 0, Some(&existing), TextureContainer::Png,
    );
    assert_eq!(Some(&reference.unwrap().export_path), existing.values().next());
}

#[test]
fn a_reused_mesh_is_named_as_it_is_on_disk() {
    let fixture = archive_with_extra(Vec::new());
    let existing = on_disk("Data/objects/part_LOD0.blend");
    let mesh = write_mesh_asset(
        &mut OutputFiles::new(), &fixture.p4k, "Data/Objects/part.cgf", "Data/Objects/part_LOD0.blend".into(), None,
        &[], 0, ExportFormat::Blend, Some(&existing), false,
    );
    assert_eq!(mesh.unwrap(), "Data/objects/part_LOD0.blend");

    // An older package's manifest may name the interior files in another case.
    let mut existing = existing;
    existing.extend(on_disk("Data/objects/part_TEX0.materials.json"));
    let older = ExistingInteriorAssetMap::from([(
        "key".to_string(),
        ("Data/Objects/part_LOD0.blend".to_string(), Some("Data/Objects/part_TEX0.materials.json".to_string())),
    )]);
    assert_eq!(
        existing_interior_asset_paths(Some(&older), Some(&existing), "key"),
        Some(("Data/objects/part_LOD0.blend".into(), Some("Data/objects/part_TEX0.materials.json".into()))),
    );
}

#[test]
fn a_material_sidecar_names_itself_as_it_is_stored() {
    let mut files = files_with_lower_case_folder();
    let requested = "Data/Test/part_TEX0.materials.json".to_string();
    let value = serde_json::json!({ "normalized_export_relative_path": requested });
    let path = insert_material_sidecar(&mut files, requested, "Data/Test/part.mtl".into(), value);
    let stored: serde_json::Value = serde_json::from_slice(&files.get(&path).unwrap()).unwrap();
    assert_eq!(path, "Data/test/part_TEX0.materials.json");
    assert_eq!(stored["normalized_export_relative_path"], path);
}

/// A mesh with a slot past its source `.mtl` gets its sidecar made again, also in an outfit export.
#[test]
fn sidecar_reuse_preserves_slot_rules_path_precedence_and_source_mapping() {
    let source = crate::test_xml::encode(
        r#"<Material MtlFlags="256"><SubMaterials><Material Name="own" Shader="Illum"/></SubMaterials></Material>"#,
    );
    let fixture = archive_with_extra(vec![(r"Data\Test\part.mtl", source)]);
    let mut mtl_cache = MtlCache::new();
    let own = load_mtl_cached(&fixture.p4k, &mut mtl_cache, "Data/Test/part.mtl").unwrap();
    let mut with_default = (*own).clone();
    with_default.materials.push(own.materials[0].clone());
    let existing = on_disk("Data/TEST/part_TEX0.materials.json");
    let requested = "Data/Test/part_TEX0.materials.json";
    let mut sidecar = |files: &mut OutputFiles, materials: &MtlFile, slots: SidecarSlots<'_>, reuse: bool| {
        let path = write_material_sidecar_with(
            files, &fixture.p4k, &mut PngCache::new(), &mut HashMap::new(), &mut HashMap::new(),
            &mut RoughnessCache::new(), "Packages/P/palettes.json", "part", "Data/Test/part.cgf", "Data/Test/part.mtl",
            materials, slots, 0, Some(&existing), &mut mtl_cache, TextureContainer::Png, None, false, reuse,
        );
        assert_eq!(files.material_sidecar_sources[&path], "Data/Test/part.mtl");
        path
    };
    let no_paint = BTreeSet::new();
    let interior = SidecarSlots::Interior {
        include_nodraw: false,
        paint_drawn: &no_paint,
    };
    let mut files = OutputFiles::new();
    let path = sidecar(&mut files, &own, interior, true);
    assert_eq!(path, "Data/TEST/part_TEX0.materials.json");
    assert!(!files.contains_key(&path));
    assert_eq!(files.material_sidecar_reuse_hits, 1);

    let path = sidecar(&mut files, &with_default, interior, true);
    assert_eq!(path, "Data/TEST/part_TEX0.materials.json");
    assert!(files.contains_key(&path));
    assert_eq!(files.material_sidecar_reuse_hits, 1);

    let mut files = OutputFiles::new();
    let path = sidecar(&mut files, &own, interior, false);
    assert_eq!(path, requested);
    let bytes = files.get(&path).unwrap();

    // With both candidates present, the writer names the one from this export.
    files.material_sidecar_sources.clear();
    assert_eq!(sidecar(&mut files, &own, interior, true), requested);
    assert_eq!(files.get(requested).as_deref(), Some(bytes.as_slice()));

    // Past-source slots also prevent reuse of a sidecar written in this export.
    let variant = sidecar(&mut files, &with_default, SidecarSlots::Projected(&[0, 1]), false);
    assert_ne!(variant, requested);
    assert!(files.contains_key(&variant));
    assert_eq!(files.get(requested).as_deref(), Some(bytes.as_slice()));
    assert_eq!(files.material_sidecar_reuse_hits, 1);

    // A hidden tail slot matters only when a paint or include_nodraw keeps it.
    with_default.materials[1].is_nodraw = true;
    assert_eq!(sidecar(&mut files, &with_default, interior, true), requested);
    let drawn = BTreeSet::from([1]);
    let painted = SidecarSlots::Interior { include_nodraw: false, paint_drawn: &drawn };
    assert_ne!(sidecar(&mut files, &with_default, painted, true), requested);
    let include_nodraw = SidecarSlots::Interior { include_nodraw: true, paint_drawn: &no_paint };
    assert_ne!(sidecar(&mut files, &with_default, include_nodraw, true), requested);
    assert_eq!(files.material_sidecar_reuse_hits, 2);
}

/// The set of a merged mesh has the slots of its later parts after those of the first one, also when the file has
/// more materials than the first part (WOR-4431). Neither the sidecar of an interior nor the prewarm reads those.
#[test]
fn only_the_slots_of_the_first_part_come_from_the_source_file() {
    let source = crate::test_xml::encode(
        r#"<Material MtlFlags="256"><SubMaterials><Material Name="own" Shader="Illum"/>
          <Material Name="spare" Shader="Illum"><Textures>
            <Texture Map="TexSlot1" File="Data/Test/spare_diff.dds"/>
          </Textures></Material></SubMaterials></Material>"#,
    );
    let fixture = archive_with_extra(vec![(r"Data\Test\part.mtl", source)]);
    let mut mtl_cache = MtlCache::new();
    let file = load_mtl_cached(&fixture.p4k, &mut mtl_cache, "Data/Test/part.mtl").unwrap();
    let mut first = (*file).clone();
    first.materials.truncate(1);
    let mut merged = crate::material_slots::PartMaterials::new(first, Default::default()).finish();
    let later = SubMaterial { name: "later".into(), ..file.materials[0].clone() };
    merged.materials.push(later);

    // The slot of the later part is not in the file, so the file's own sidecar on the disk does not serve it.
    let existing = on_disk("Data/Test/part_TEX0.materials.json");
    let mut files = OutputFiles::new();
    let path = write_material_sidecar_with(
        &mut files, &fixture.p4k, &mut PngCache::new(), &mut HashMap::new(), &mut HashMap::new(),
        &mut RoughnessCache::new(), "Packages/P/palettes.json", "part", "Data/Test/part.cgf", "Data/Test/part.mtl",
        &merged, SidecarSlots::Interior { include_nodraw: false, paint_drawn: &BTreeSet::new() }, 0, Some(&existing),
        &mut mtl_cache, TextureContainer::Png, None, false, true,
    );
    assert_eq!(files.material_sidecar_reuse_hits, 0);
    let sidecar: serde_json::Value = serde_json::from_slice(&files.get(&path).unwrap()).unwrap();
    let names: Vec<_> = sidecar["submaterials"].as_array().unwrap().iter().map(|record| &record["submaterial_name"]).collect();
    assert_eq!(names, ["own", "later"]);

    let mut loads_spare = |materials: MtlFile| {
        let assets = [(materials, "Data/Test/part.mtl".to_string(), "Data/Test/part.cgf".to_string())];
        let requests = collect_prewarm_requests(&fixture.p4k, &assets, 0, &mut mtl_cache);
        requests.textures.iter().any(|(path, ..)| path.ends_with("spare_diff.dds"))
    };
    assert!(loads_spare((*file).clone()));
    assert!(!loads_spare(merged));
}
