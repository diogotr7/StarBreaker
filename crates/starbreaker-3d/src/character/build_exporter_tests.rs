//! Tests of [`super`]: a package that another exporter made is exported
//! again (WOR-2412), for a plain build and for an outfit change, and a
//! package of this exporter is still kept. Synthetic files only.

use super::tests::{paths, record, scratch, SCENE};
use super::*;
use std::sync::Mutex;

const MESH: &str = "Data/Characters/synthetic/body.blend";
const SIDECAR: &str = "Data/Characters/synthetic/body.materials.json";

/// The export of an exporter whose body mesh and material sidecar are `mesh`
/// and `sidecar` (WOR-2305 changed a mesh, WOR-2311 a sidecar; neither
/// changed the graph versions).
fn export_of(mesh: &[u8], sidecar: serde_json::Value) -> DecomposedExport {
    let file = |path: &str, bytes: Vec<u8>, kind| ExportedFile { relative_path: path.into(), bytes, kind };
    DecomposedExport {
        files: vec![
            file(SCENE, br#"{"root_entity":{"character":{"source":"chf"}}}"#.to_vec(), ExportedFileKind::PackageManifest),
            file(MESH, mesh.to_vec(), ExportedFileKind::MeshAsset),
            file(SIDECAR, serde_json::to_vec(&sidecar).unwrap(), ExportedFileKind::MaterialSidecar),
        ],
        streamed_paths: Default::default(),
    }
}

fn old_export() -> DecomposedExport {
    export_of(b"mesh with duplicate triangles", serde_json::json!({"glass": {"graph": null}}))
}

fn new_export() -> DecomposedExport {
    export_of(b"mesh", serde_json::json!({"glass": {"graph": "g.json"}}))
}

/// The record of a package that an older exporter made: the graph versions
/// are the same, the exporter's source is not.
fn older_exporter() -> BuildRecord {
    BuildRecord { exporter_source: "older-exporter".into(), ..record("aa") }
}

/// WOR-2412: a package from an older exporter whose fixes changed a mesh and
/// a sidecar but no graph version is exported again: its meshes, sidecars and
/// records are replaced. For an outfit change too: the stale package takes the
/// full export, not the fast one (which keeps the old meshes, WOR-2399).
#[test]
fn a_package_of_another_exporter_is_exported_again() {
    for swap in [false, true] {
        let root = scratch(&format!("exporter-{swap}"));
        build_package(&root, &paths(SCENE), &older_exporter(), false, |_| Ok(old_export())).unwrap();

        let calls = Mutex::new(Vec::new());
        let again = build_package(&root, &paths(SCENE), &record("aa"), swap, |outfit_change| {
            calls.lock().unwrap().push(outfit_change);
            Ok(new_export())
        })
        .unwrap();
        assert_eq!(*calls.lock().unwrap(), [false], "swap {swap}: the full export, once");
        assert!(again.created);
        assert_eq!(fs::read(root.join(MESH)).unwrap(), b"mesh", "swap {swap}: the mesh is replaced");
        let sidecar: serde_json::Value = serde_json::from_slice(&fs::read(root.join(SIDECAR)).unwrap()).unwrap();
        assert_eq!(sidecar["glass"]["graph"], "g.json", "swap {swap}: the sidecar is replaced");
        assert_eq!(existing_record(&root.join(SCENE)).unwrap(), Some(record("aa")));
        let folder: BuildRecord =
            serde_json::from_slice(&fs::read(root.join(super::tests::CHARACTER_RECORD)).unwrap()).unwrap();
        assert_eq!(folder, record("aa"));

        // Then it is current: kept as it is.
        build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("a current package must not export again"))
            .unwrap();
        fs::remove_dir_all(&root).unwrap();
    }
}

/// A record made before the exporter's source was recorded reads as another
/// exporter: its package is exported again, not a conflict.
#[test]
fn a_record_without_the_exporter_source_is_of_another_exporter() {
    let root = scratch("exporter-none");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(old_export())).unwrap();
    // Both records as the exporter before WOR-2412 wrote them.
    let scene_path = root.join(SCENE);
    let mut scene: serde_json::Value = serde_json::from_slice(&fs::read(&scene_path).unwrap()).unwrap();
    scene["root_entity"]["character"]["build"].as_object_mut().unwrap().remove(EXPORTER_SOURCE_FIELD);
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let folder_path = root.join(super::tests::CHARACTER_RECORD);
    let mut folder: serde_json::Value = serde_json::from_slice(&fs::read(&folder_path).unwrap()).unwrap();
    folder.as_object_mut().unwrap().remove(EXPORTER_SOURCE_FIELD);
    fs::write(&folder_path, serde_json::to_vec(&folder).unwrap()).unwrap();

    let again = build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(new_export())).unwrap();
    assert!(again.created, "a record without the exporter source is stale, not a conflict");
    assert_eq!(fs::read(root.join(MESH)).unwrap(), b"mesh");
    assert_eq!(existing_record(&scene_path).unwrap(), Some(record("aa")));
    fs::remove_dir_all(&root).unwrap();
}

/// The record of a build holds this exporter's source identity, the one the
/// export stamp of a ship holds.
#[test]
fn the_record_names_this_exporter() {
    assert_eq!(exporter_source(), crate::export_stamp::SOURCE_SHA256);
    assert!(!exporter_source().is_empty());
}

/// WOR-2417: each material sidecar a build writes carries this exporter's
/// source identity, so a later fast outfit change can tell it from the
/// sidecar of another exporter in the shared `Data/` folder.
#[test]
fn a_build_stamps_its_sidecars_with_this_exporter() {
    let root = scratch("exporter-stamp");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(new_export())).unwrap();
    let sidecar: serde_json::Value = serde_json::from_slice(&fs::read(root.join(SIDECAR)).unwrap()).unwrap();
    assert_eq!(sidecar[EXPORTER_SOURCE_FIELD], exporter_source());
    assert_eq!(sidecar["glass"]["graph"], "g.json", "the content is kept");
    fs::remove_dir_all(&root).unwrap();
}
