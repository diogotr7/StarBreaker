//! An export that reuses the files of its output folder (`--skip-existing-assets`)
//! binds the images of a full export into an empty folder, also when a plain slot
//! and a normal slot name one `_ddna` file and so ask for one file name (WOR-4092).
use super::*;
use crate::pipeline::write_decomposed_export_blend;

const SHARED: &str = "Data/Test/synthetic_ddna.tif";
const PLAIN: &str = "diffuse";
const NORMAL: &str = "normal_gloss";

/// The files in the output folder, by their path from its root.
type Disk = BTreeMap<String, Vec<u8>>;

/// Exports one mesh with a material per role in `roles`, each with only
/// [`SHARED`] in that slot, and reuses the images in `disk`.
fn export(p4k: &MappedP4k, roles: &[&str], disk: &Disk) -> DecomposedExport {
    let materials = roles
        .iter()
        .map(|role| {
            let mut sub = super::super::tests::sample_submaterial();
            sub.name = (*role).into();
            sub.shader = "Illum".into();
            sub.layers.clear();
            sub.texture_slots.clear();
            sub.diffuse_tex = (*role == PLAIN).then(|| SHARED.into());
            sub.normal_tex = (*role == NORMAL).then(|| SHARED.into());
            sub
        })
        .collect();
    let mut mesh = super::super::tests::sample_mesh(
        (0..roles.len() as u32)
            .map(|id| crate::types::SubMesh {
                zone: None,
                material_name: None,
                material_id: id,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            })
            .collect(),
    );
    mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let input = DecomposedInput {
        entity_name: "synthetic".into(),
        geometry_path: "Data/Test/synthetic.cgf".into(),
        material_path: "Data/Test/synthetic.mtl".into(),
        assembly_kind: None,
        weapon_assembly: None,
        weapon_assembly_diagnostics: None,
        root_mesh: mesh,
        root_materials: Some(MtlFile {
            materials,
            source_path: None,
            merged: None,
            paint_override: None,
            material_set: Default::default(),
        }),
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
        format: ExportFormat::Glb,
        texture_mip: 0,
        material_mode: MaterialMode::Textures,
        ..Default::default()
    };
    let data = starbreaker_datacore::dcb_builder::DcbBuilder::new().build();
    let db = Database::from_bytes(&data).unwrap();
    let existing: ExistingAssetPaths =
        disk.keys().map(|path| (path.to_ascii_lowercase(), path.clone())).collect();
    write_decomposed_export_blend(
        &db, p4k, input, &opts, None, Some(&existing), None, Some(&|path| disk.get(path).cloned()),
    )
    .unwrap()
}

/// The images that `export` writes.
fn images(export: &DecomposedExport) -> Disk {
    export
        .files
        .iter()
        .filter(|file| file.relative_path.ends_with(".png"))
        .map(|file| (file.relative_path.clone(), file.bytes.clone()))
        .collect()
}

/// Role -> the image that its material binds, from `export` or else from `disk`.
fn bound(export: &DecomposedExport, disk: &Disk) -> BTreeMap<String, Vec<u8>> {
    let written = images(export);
    let sidecar = export.files.iter().find(|file| file.relative_path.ends_with(".materials.json")).unwrap();
    let sidecar: serde_json::Value = serde_json::from_slice(&sidecar.bytes).unwrap();
    sidecar["submaterials"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|material| material["direct_textures"].as_array().unwrap())
        .filter(|texture| texture["role"] == PLAIN || texture["role"] == NORMAL)
        .map(|texture| {
            let path = texture["export_path"].as_str().unwrap();
            let image = written.get(path).or_else(|| disk.get(path)).expect("the bound image exists");
            (texture["role"].as_str().unwrap().to_string(), image.clone())
        })
        .collect()
}

#[test]
fn an_export_that_reuses_images_binds_those_of_a_full_export() {
    let fixture = archive();
    let p4k = &fixture.p4k;
    let empty = Disk::new();
    let packages: [&[&str]; 4] = [&[PLAIN, NORMAL], &[NORMAL, PLAIN], &[PLAIN], &[NORMAL]];
    for first in packages {
        for second in packages {
            let case = format!("{second:?} after {first:?}");
            let mut disk = images(&export(p4k, first, &empty));
            let full = bound(&export(p4k, second, &empty), &empty);
            assert_eq!(full.len(), second.len(), "{case}");

            let reusing = export(p4k, second, &disk);
            assert!(bound(&reusing, &disk) == full, "{case}: another image than a full export");
            for (path, image) in images(&reusing) {
                let before = disk.insert(path.clone(), image.clone());
                assert!(before.is_none_or(|before| before == image), "{case}: {path} of the first package changed");
            }

            // Every image is there now, so the next export makes none.
            let last = export(p4k, second, &disk);
            assert!(bound(&last, &disk) == full, "{case}: another image than a full export");
            assert_eq!(images(&last).len(), 0, "{case}");
        }
    }
    let both = bound(&export(p4k, packages[0], &empty), &empty);
    assert!(both[PLAIN] != both[NORMAL], "the two slots get different images");
}
