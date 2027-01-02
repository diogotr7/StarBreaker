//! End-to-end synthetic decomposed exports: reusable DDS assets and weapon assembly.
use super::*;

#[test]
fn final_decomposed_export_classifies_dds_as_reusable_textures() {
    let fixture = archive();
    let data = starbreaker_datacore::dcb_builder::DcbBuilder::new().build();
    let db = Database::from_bytes(&data).unwrap();
    let mut sub = super::super::tests::sample_submaterial();
    sub.shader = "Illum".into();
    sub.layers.clear();
    sub.texture_slots.clear();
    sub.diffuse_tex = Some("Data/Test/synthetic_ddna.tif".into());
    sub.normal_tex = sub.diffuse_tex.clone();
    let mut mesh = super::super::tests::sample_mesh(vec![crate::types::SubMesh { zone: None,
        material_name: Some(sub.name.clone()),
        material_id: 0,
        source_material_id: None,
        first_index: 0,
        num_indices: 3,
        first_vertex: 0,
        num_vertices: 3,
        node_parent_index: 0,
    }]);
    mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let material = MtlFile {
        materials: vec![sub],
        source_path: None,
        merged: None,
        paint_override: None,
        material_set: Default::default(),
    };
    let input = DecomposedInput {
        entity_name: "synthetic".into(),
        geometry_path: "Data/Test/synthetic.cgf".into(),
        material_path: "Data/Test/synthetic.mtl".into(),
        assembly_kind: None,
        weapon_assembly: None,
        weapon_assembly_diagnostics: None,
        root_mesh: mesh,
        root_materials: Some(material),
        root_nmc: None,
        root_palette: None,
        available_palettes: vec![],
        root_bones: vec![],
        animation_sources: vec![],
        root_animation_controller: None,
        children: vec![],
        interiors: LoadedInteriors::default(),
        paint_variants: vec![],
        animations: vec![],
        physics_grid: None,
        landing: None,
        vehicle_length: None,
        character: None,
    };
    let opts = ExportOptions {
        kind: crate::ExportKind::Decomposed,
        texture_container: TextureContainer::Dds,
        texture_mip: 0,
        material_mode: MaterialMode::Textures,
        ..Default::default()
    };
    let export = write_decomposed_export(
        &db,
        &fixture.p4k,
        input,
        &opts,
        None,
        None,
        None,
        None,
        PngCache::new(),
        RoughnessCache::new(),
        HashMap::new(),
        &mut |_| panic!("no interiors in synthetic fixture"),
    )
    .unwrap();
    let textures: Vec<_> = export
        .files
        .iter()
        .filter(|f| f.relative_path.ends_with(".dds"))
        .collect();
    assert!(!textures.is_empty(), "fixture must write DDS assets");
    for file in textures {
        assert_eq!(
            file.kind,
            ExportedFileKind::TextureAsset,
            "{}",
            file.relative_path
        );
        assert!(file.kind.is_reusable_asset());
    }
}

#[path = "decomposed_assembly_fixture.rs"]
mod assembly_fixture;

#[test]
fn graph_free_exports_publish_the_scalar_pass_opacity() {
    let bytes = assembly_fixture::database_bytes();
    let db = Database::from_bytes(&bytes).unwrap();
    let root = db.records()[0];
    let tree = starbreaker_datacore::loadout::LoadoutTree {
        root: assembly_fixture::node(root, "synthetic_fps_weapon"),
    };
    let opts = ExportOptions {
        kind: crate::ExportKind::Decomposed,
        material_mode: MaterialMode::Textures,
        lod_level: 0,
        include_interior: false,
        include_lights: false,
        shader_graphs: false,
        ..Default::default()
    };
    for (shader, authored, parsed, effective) in [
        ("DisplayScreen", "", 0.0, 1.0),
        ("HardSurface", "", 0.0, 1.0),
        ("MeshDecal", "", 0.0, 1.0),
        ("Illum", "", 0.0, 0.0),
        ("Illum", r#"Opacity="0.625""#, 0.625, 0.625),
        ("Illum", r#"Opacity="1""#, 1.0, 1.0),
    ] {
        let mesh = assembly_fixture::mesh_bytes();
        let material = crate::test_xml::encode(&format!(
            r#"<Material Name="synthetic" Shader="{shader}" {authored}/>"#
        ));
        let fixture = fixture::archive_with_extra(vec![
            ("Data\\Test\\synthetic.cgf", mesh.clone()),
            ("Data\\Test\\synthetic.cgfm", mesh),
            ("Data\\Test\\synthetic.mtl", material),
        ]);
        let package =
            crate::pipeline::assemble_glb_with_loadout(&db, &fixture.p4k, &root, &tree, &opts)
                .unwrap()
                .decomposed
                .unwrap();
        let sidecar = package
            .files
            .iter()
            .find(|f| f.relative_path.ends_with(".materials.json"))
            .expect("material sidecar");
        let value: serde_json::Value = serde_json::from_slice(&sidecar.bytes).unwrap();
        let sub = &value["submaterials"][0];
        assert!(sub.get("shader_graph").is_none());
        assert_eq!(
            sub["alpha_config"]["opacity"],
            serde_json::json!(parsed),
            "{shader}"
        );
        assert_eq!(
            sub["alpha_config"]["pass_opacity"],
            serde_json::json!(effective),
            "{shader}"
        );
    }
}

#[test]
fn weapon_assembly_entry_skips_bundled_texture_loading_for_root_and_attachment() {
    // A dedicated worker also runs nested Rayon prewarm jobs, isolating the
    // thread-local observation from other concurrently running unit tests.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| {
            use crate::pipeline::{BUNDLED_TEXTURE_LOADS, assemble_glb_with_loadout};
            let mesh = assembly_fixture::mesh_bytes();
            assert_eq!(crate::parse_skin(&mesh).unwrap().positions.len(), 3);
            let material = crate::test_xml::encode(
                r#"<Material Name="synthetic" Shader="Illum">
            <Textures><Texture Map="Diffuse" File="Data/Test/synthetic_ddna.tif"/>
            <Texture Map="Bumpmap" File="Data/Test/synthetic_ddna.tif"/></Textures>
            </Material>"#,
            );
            let fixture = fixture::archive_with_extra(vec![
                ("Data\\Test\\synthetic.cgf", mesh.clone()),
                ("Data\\Test\\synthetic.cgfm", mesh),
                ("Data\\Test\\synthetic.mtl", material),
            ]);
            let bytes = assembly_fixture::database_bytes(None);
            let db = Database::from_bytes(&bytes).unwrap();
            let root = db.records()[0];
            let child = db.records()[1];
            let mut tree = starbreaker_datacore::loadout::LoadoutTree {
                root: assembly_fixture::node(root, "synthetic_fps_weapon"),
            };
            tree.root
                .children
                .push(assembly_fixture::node(child, "synthetic_attachment"));
            let opts = ExportOptions {
                kind: crate::ExportKind::Decomposed,
                texture_container: TextureContainer::Dds,
                texture_mip: 0,
                lod_level: 0,
                include_interior: false,
                include_lights: false,
                ..Default::default()
            };
            let run = |opts: &ExportOptions| {
                BUNDLED_TEXTURE_LOADS.set(0);
                let package = assemble_glb_with_loadout(&db, &fixture.p4k, &root, &tree, opts)
                    .unwrap()
                    .decomposed
                    .unwrap();
                let count = BUNDLED_TEXTURE_LOADS.get();
                (package, count)
            };
            let (dds, loads) = run(&opts);
            assert!(dds.files.iter().any(|f| f.relative_path.ends_with(".dds")));
            assert_eq!(loads, 0, "DDS assembly must not run the bundled PNG loader");
            let png_opts = ExportOptions {
                texture_container: TextureContainer::Png,
                ..opts
            };
            let (png, loads) = run(&png_opts);
            assert!(
                loads >= 2,
                "PNG still loads root and attachment textures: {loads}"
            );
            assert!(png.files.iter().any(|f| f.relative_path.ends_with(".png")));
            assert!(!png.files.iter().any(|f| f.relative_path.ends_with(".dds")));
            let scene = png
                .files
                .iter()
                .find(|f| f.relative_path.ends_with("scene.json"))
                .unwrap();
            assert!(
                std::str::from_utf8(&scene.bytes)
                    .unwrap()
                    .contains("synthetic_attachment")
            );
        });
}

/// The hull of a bundled GLB gets its textures with its palette: a stencil decal
/// has its picture from there.
#[test]
fn bundled_assembly_loads_the_hull_textures_with_the_palette() {
    let mesh = assembly_fixture::mesh_bytes();
    let material = crate::test_xml::encode(
        r#"<Material Name="card" Shader="MeshDecal" StringGenMask="%STENCIL_MAP">
        <Textures><Texture Map="TexSlot7" File="$TintPaletteDecal"/></Textures></Material>"#,
    );
    let fixture = fixture::archive_with_extra(vec![
        ("Data\\Test\\synthetic.cgf", mesh.clone()),
        ("Data\\Test\\synthetic.cgfm", mesh),
        ("Data\\Test\\synthetic.mtl", material),
        ("Data\\Test\\rings_stencil.dds", fixture::synthetic_dds(28, &[255; 64])),
    ]);
    let card = |picture: Option<&str>| {
        let bytes = assembly_fixture::database_bytes(picture);
        let db = Database::from_bytes(&bytes).unwrap();
        let root = db.records()[0];
        let tree = starbreaker_datacore::loadout::LoadoutTree { root: assembly_fixture::node(root, "synthetic_fps_weapon") };
        let opts = ExportOptions {
            kind: crate::ExportKind::Bundled,
            material_mode: MaterialMode::Textures,
            texture_mip: 0,
            lod_level: 0,
            include_interior: false,
            include_lights: false,
            ..Default::default()
        };
        let glb = crate::pipeline::assemble_glb_with_loadout(&db, &fixture.p4k, &root, &tree, &opts).unwrap().glb;
        let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let document: serde_json::Value = serde_json::from_slice(&glb[20..20 + length]).unwrap();
        document["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"].is_object()
    };
    assert!(card(Some("Test/rings_stencil.tif")));
    assert!(!card(None));
}

/// The geometry and names are synthetic. Alpha and Gamma share geometry but
/// bind different sidecars, including one authored ID hidden on Gamma.
#[test]
fn variant_material_layout_identity() {
    use crate::pipeline::write_decomposed_export_blend;

    let fixture = archive();
    let data = starbreaker_datacore::dcb_builder::DcbBuilder::new().build();
    let db = Database::from_bytes(&data).unwrap();
    let opts = ExportOptions {
        kind: crate::ExportKind::Decomposed,
        format: ExportFormat::Blend,
        include_interior: false,
        ..Default::default()
    };
    let (alpha_path, gamma_path) = ("Data/Test/alpha/hull.mtl", "Data/Test/gamma/hull.mtl");
    let geometry = "Data/Test/synthetic.cgf";
    let material = |name: &str, hidden| {
        let mut sub = super::super::tests::sample_submaterial();
        sub.name = name.into();
        sub.shader = "Illum".into();
        sub.is_nodraw = hidden;
        sub.layers.clear();
        sub.texture_slots.clear();
        sub.diffuse_tex = None;
        sub.normal_tex = None;
        sub
    };
    let alpha = MtlFile {
        materials: vec![material("alpha_hull", false), material("trim", false)],
        source_path: Some(alpha_path.into()),
        merged: None,
        paint_override: None,
        material_set: Default::default(),
    };
    let mut gamma = alpha.clone();
    gamma.source_path = Some(gamma_path.into());
    gamma.materials[0].name = "gamma_hull".into();
    gamma.materials[1].is_nodraw = true;

    let make_mesh = || {
        let mut mesh = super::super::tests::sample_mesh(
            (0..2).map(|id| crate::types::SubMesh {
                zone: None,
                material_name: None,
                material_id: id,
                source_material_id: None,
                first_index: id * 3,
                num_indices: 3,
                first_vertex: id * 3,
                num_vertices: 3,
                node_parent_index: 0,
            }).collect(),
        );
        mesh.positions = vec![
            [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0],
        ];
        mesh
    };
    let make_input = |name: &str, path: &str, mtl: &MtlFile, children| DecomposedInput {
        entity_name: name.into(),
        geometry_path: geometry.into(),
        material_path: path.into(),
        assembly_kind: None,
        weapon_assembly: None,
        weapon_assembly_diagnostics: None,
        root_mesh: make_mesh(),
        root_materials: Some(mtl.clone()),
        root_nmc: None,
        root_palette: None,
        available_palettes: vec![],
        root_bones: vec![],
        animation_sources: vec![],
        root_animation_controller: None,
        children,
        interiors: LoadedInteriors::default(),
        paint_variants: vec![],
        animations: vec![],
        physics_grid: None,
        landing: None,
        vehicle_length: None,
        character: None,
    };
    let make_child = |name: &str, path: &str, mtl: &MtlFile| EntityPayload {
        mesh: make_mesh(),
        materials: Some(mtl.clone()),
        textures: None,
        nmc: None,
        palette: None,
        geometry_path: geometry.into(),
        material_path: path.into(),
        bones: vec![],
        skeleton_source_path: None,
        entity_name: name.into(),
        entity_category: None,
        attach_def_type: None,
        thruster_anim_driver: None,
        landing_gear_index: None,
        docking_collar_port: None,
        parent_node_name: String::new(),
        parent_entity_name: "Alpha".into(),
        no_rotation: false,
        offset_position: [0.0; 3],
        offset_rotation: [0.0; 3],
        offset_in_owner_frame: false,
        detach_direction: [0.0; 3],
        port_flags: String::new(),
        ui_bindings: vec![],
    };
    let export = |input, published: &HashMap<String, Vec<u8>>| {
        let paths = published.keys().map(|p| (p.to_ascii_lowercase(), p.clone())).collect();
        write_decomposed_export_blend(
            &db, &fixture.p4k, input, &opts, None, Some(&paths), None,
            Some(&|path| published.get(path).cloned()),
        ).unwrap()
    };
    let scene = |export: &DecomposedExport| -> serde_json::Value {
        let manifest = export.files.iter().find(|f| f.relative_path.ends_with("/scene.json")).unwrap();
        serde_json::from_slice(&manifest.bytes).unwrap()
    };
    let root_ref = |export: &DecomposedExport| {
        scene(export)["root_entity"]["mesh_asset"].as_str().unwrap().to_owned()
    };
    let publish = |export: DecomposedExport, disk: &mut HashMap<String, Vec<u8>>| {
        for file in export.files.into_iter().filter(|f| f.kind == ExportedFileKind::MeshAsset) {
            assert!(disk.insert(file.relative_path, file.bytes).is_none(), "native library overwritten");
        }
    };
    // The visible child uses only authored IDs above zero. The other child
    // has the same geometry but a sidecar that defines only ID 0.
    let mut visible = alpha.clone();
    visible.materials.push(material("extra_trim", false));
    let mut empty = gamma.clone();
    empty.materials.truncate(1);
    for order in [[false, true], [true, false]] {
        let children = order
            .into_iter()
            .map(|is_empty| {
                let mut child = if is_empty {
                    make_child("Empty", gamma_path, &empty)
                } else {
                    make_child("Visible", alpha_path, &visible)
                };
                child.geometry_path = "Data/Test/child.cgf".into();
                for submesh in &mut child.mesh.submeshes {
                    submesh.material_id += 1;
                }
                child
            })
            .collect();
        let package = export(make_input("Alpha", alpha_path, &alpha, children), &HashMap::new());
        let manifest = scene(&package);
        let children = manifest["children"].as_array().unwrap();
        for (child, is_empty) in children.iter().zip(order) {
            let path = child["mesh_asset"].as_str().unwrap();
            let file = package
                .files
                .iter()
                .find(|file| file.relative_path == path && file.kind == ExportedFileKind::MeshAsset)
                .unwrap();
            let blend = starbreaker_blend::reader::BlendFile::parse(&file.bytes).unwrap();
            // Mesh.faces_num is the face count written by build_mesh.
            let faces: i32 = blend
                .ids(b"ME")
                .map(|mesh| starbreaker_blend::reader::i32_at(mesh.data, 440))
                .sum();
            assert_eq!(faces, if is_empty { 0 } else { 2 }, "{path}");
        }
        assert_ne!(children[0]["mesh_asset"], children[1]["mesh_asset"]);
    }

    let mut orders = Vec::new();
    let mut published = Vec::new();
    for order in [
        [("Alpha", alpha_path, &alpha), ("Gamma", gamma_path, &gamma)],
        [("Gamma", gamma_path, &gamma), ("Alpha", alpha_path, &alpha)],
    ] {
        let mut disk = HashMap::new();
        let mut refs = BTreeMap::new();
        for (name, path, materials) in order {
            let exported = export(make_input(name, path, materials, vec![]), &disk);
            let reference = root_ref(&exported);
            publish(exported, &mut disk);
            assert!(disk.contains_key(&reference));
            refs.insert(name, reference);
        }
        assert_ne!(refs["Alpha"], refs["Gamma"]);
        assert_eq!(disk.len(), 2);
        let reused = export(make_input("Alpha", alpha_path, &alpha, vec![]), &disk);
        assert_eq!(root_ref(&reused), refs["Alpha"]);
        publish(reused, &mut disk);
        orders.push(refs);
        published.push(disk);
    }
    assert_eq!(orders[0], orders[1]);
    assert!(published[0] == published[1], "variant library bytes depend on export order");

    let package = export(make_input("Alpha", alpha_path, &alpha, vec![
        make_child("Gamma", gamma_path, &gamma),
        make_child("Same layout", alpha_path, &alpha),
    ]), &HashMap::new());
    let manifest = scene(&package);
    let children = manifest["children"].as_array().unwrap();
    assert_eq!(children[0]["mesh_asset"], orders[0]["Gamma"]);
    assert_ne!(children[0]["material_sidecar"], manifest["root_entity"]["material_sidecar"]);
    assert_eq!(children[1]["mesh_asset"], orders[0]["Alpha"]);
    assert_eq!(package.files.iter().filter(|f| f.kind == ExportedFileKind::MeshAsset).count(), 2);

    let mut other_source = alpha.clone();
    other_source.source_path = Some(gamma_path.into());
    let other = export(make_input("Alpha", gamma_path, &other_source, vec![]), &HashMap::new());
    assert_ne!(root_ref(&other), orders[0]["Alpha"]);

    let mut hidden = alpha.clone();
    hidden.materials[1].is_nodraw = true;
    let hidden_export = export(make_input("Alpha", alpha_path, &hidden, vec![]), &HashMap::new());
    assert_ne!(root_ref(&hidden_export), orders[0]["Alpha"]);
    let mut decal = alpha.clone();
    decal.materials[1].shader = "MeshDecal".into();
    decal.materials[1].string_gen_mask = "%PARALLAX_OCCLUSION_MAPPING".into();
    let decal_export = export(make_input("Alpha", alpha_path, &decal, vec![]), &HashMap::new());
    assert_ne!(root_ref(&decal_export), orders[0]["Alpha"]);
}
