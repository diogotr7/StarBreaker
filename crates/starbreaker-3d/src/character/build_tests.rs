//! Tests of [`super`]: missing-only atomic writes, the build record, the
//! export root lock, two builds at the same time, and an outfit swap on a
//! package that exists. Synthetic files only.

use super::*;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

pub(super) const SCENE: &str = "Packages/Synthetic_LOD0_TEX0/scene.json";
pub(super) const CHARACTER_RECORD: &str = "Data/Characters/synthetic/character_build.json";

pub(super) fn paths(scene: &str) -> PackagePaths {
    PackagePaths { scene: scene.into(), character_record: CHARACTER_RECORD.into() }
}

pub(super) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sb-build-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn record(sha: &str) -> BuildRecord {
    BuildRecord {
        version: BUILD_RECORD_VERSION,
        source: BuildSource { kind: "chf".into(), file: "synthetic.chf".into(), sha256: sha.into() },
        gender: "Male".into(),
        shader_graphs: true,
        lod_level: 0,
        texture_mip: 0,
        archive_build_id: "synthetic-build".into(),
        choices: Default::default(),
        shader_graph_build: "synthetic-graphs".into(),
        exporter_source: "synthetic-exporter".into(),
    }
}

#[test]
fn the_choice_set_is_an_option_of_the_package() {
    let mut all = record("aa");
    all.choices.set = super::super::choices::ChoiceSetKind::All;
    assert_eq!(record("aa").differences(&all), ["choices"]);
    // A record made before the choices reads as the file's only.
    let mut old = serde_json::to_value(record("aa")).unwrap();
    old.as_object_mut().unwrap().remove("choices");
    let old: BuildRecord = serde_json::from_value(old).unwrap();
    assert!(old.differences(&record("aa")).is_empty());
}

fn file(path: &str, bytes: &[u8], kind: ExportedFileKind) -> ExportedFile {
    ExportedFile { relative_path: path.into(), bytes: bytes.to_vec(), kind }
}

fn synthetic_export() -> DecomposedExport {
    DecomposedExport {
        files: vec![
            file(SCENE, br#"{"root_entity":{"character":{"source":"chf"}}}"#, ExportedFileKind::PackageManifest),
            file("Data/Shared/mesh.blend", b"mesh", ExportedFileKind::MeshAsset),
            file("Data/Shared/tex.png", b"tex", ExportedFileKind::TextureAsset),
        ],
        streamed_paths: Default::default(),
    }
}

fn mtimes(root: &Path) -> Vec<(PathBuf, std::time::SystemTime, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                out.push((entry.path(), meta.modified().unwrap(), meta.len()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn write_missing_keeps_existing_files_and_writes_scene_last() {
    let root = scratch("missing");
    fs::create_dir_all(root.join("Data/Shared")).unwrap();
    fs::write(root.join("Data/Shared/tex.png"), b"older").unwrap();
    let report = write_missing(&root, &synthetic_export().files).unwrap();
    assert_eq!(report.kept, ["Data/Shared/tex.png"]);
    assert_eq!(report.written, ["Data/Shared/mesh.blend", SCENE]);
    assert_eq!(fs::read(root.join("Data/Shared/tex.png")).unwrap(), b"older");
    // No temporary file is left.
    assert!(mtimes(&root).iter().all(|(p, ..)| !p.to_string_lossy().ends_with(".tmp")));
    fs::remove_dir_all(&root).unwrap();
}

/// WOR-2869: no write outside the export root, by `..` or through a link.
#[test]
fn write_missing_stays_in_the_export_root() {
    let dir = scratch("containment");
    let root = dir.join("root");
    fs::create_dir(&root).unwrap();
    let mesh = |path: &str| [file(path, b"new", ExportedFileKind::MeshAsset)];
    assert!(write_missing(&root, &mesh("Data/../../new.blend")).is_err());
    assert!(!dir.join("new.blend").exists());
    #[cfg(unix)]
    {
        fs::write(dir.join("mesh.blend"), b"old").unwrap();
        std::os::unix::fs::symlink(&dir, root.join("Data")).unwrap();
        assert!(write_missing(&root, &mesh("Data/mesh.blend")).is_err());
        assert_eq!(fs::read(dir.join("mesh.blend")).unwrap(), b"old");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// WOR-2100: a shared sidecar that an older exporter wrote names graph files
/// of an older contract, which the add-on refuses (magenta eyes). A sidecar
/// whose JSON differs is written again; one with the same JSON (other key
/// order or spacing) is kept.
#[test]
fn write_missing_writes_a_sidecar_with_other_content_again() {
    let root = scratch("sidecar");
    let stale = "Data/Shared/stale.materials.json";
    let same = "Data/Shared/same.materials.json";
    fs::create_dir_all(root.join("Data/Shared")).unwrap();
    fs::write(root.join(stale), br#"{"variant_key":"old"}"#).unwrap();
    fs::write(root.join(same), b"{ \"b\": 2,\n  \"a\": 1 }").unwrap();
    let files = [
        file(stale, br#"{"variant_key":"new"}"#, ExportedFileKind::MaterialSidecar),
        file(same, br#"{"a":1,"b":2}"#, ExportedFileKind::MaterialSidecar),
    ];
    let report = write_missing(&root, &files).unwrap();
    assert_eq!(report.written, [stale]);
    assert_eq!(report.kept, [same]);
    assert_eq!(fs::read(root.join(stale)).unwrap(), br#"{"variant_key":"new"}"#);
    assert_eq!(fs::read(root.join(same)).unwrap(), b"{ \"b\": 2,\n  \"a\": 1 }");
    fs::remove_dir_all(&root).unwrap();
}

/// The name of an item's materials file is a hash of its bytes: other bytes are a damaged file.
#[test]
fn write_missing_repairs_a_damaged_materials_file() {
    let root = scratch("item-materials");
    let path = "Packages/P/item_vial_00.blend";
    let files = [file(path, b"whole", ExportedFileKind::ItemMaterials)];
    assert_eq!(write_missing(&root, &files).unwrap().written, [path]);
    assert_eq!(write_missing(&root, &files).unwrap().kept, [path]);
    fs::write(root.join(path), b"wh").unwrap();
    assert_eq!(write_missing(&root, &files).unwrap().written, [path]);
    assert_eq!(fs::read(root.join(path)).unwrap(), b"whole");
    fs::remove_dir_all(&root).unwrap();
}

/// A `.blend` holding one `Attribute` array with these names.
fn blend_with_attributes(names: &[&str]) -> Vec<u8> {
    use starbreaker_blend::{
        build_attribute, write_block, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT3, BLEND_MAGIC, SDNA_IDX_ATTRIBUTE,
    };
    let mut out = BLEND_MAGIC.to_vec();
    let mut attrs = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let name_ptr = 0x1000 + 0x10 * i as u64;
        write_block(&mut out, b"DATA", 0, name_ptr, 1, format!("{name}\0").as_bytes());
        attrs.extend(build_attribute(name_ptr, ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, 0));
    }
    write_block(&mut out, b"DATA", SDNA_IDX_ATTRIBUTE, 0x9000, names.len() as u32, &attrs);
    write_block(&mut out, b"ENDB", 0, 0, 0, &[]);
    out
}

/// WOR-2277: a mesh an older exporter wrote lacks an attribute this exporter
/// writes (`starbreaker_uv_metric`, contract v12), and the graph of the new
/// contract reads it. WOR-2368: a mesh an older exporter wrote has each
/// attribute but other geometry (the duplicate left hand WOR-2305 drops). A
/// kept mesh with other bytes is written again; one with the same bytes is kept.
#[test]
fn write_missing_writes_a_mesh_with_other_bytes_again() {
    let root = scratch("mesh-bytes");
    let lacking = "Data/Shared/lacking.blend";
    let other_geometry = "Data/Shared/other_geometry.blend";
    let same = "Data/Shared/same.blend";
    fs::create_dir_all(root.join("Data/Shared")).unwrap();
    let new = blend_with_attributes(&["position_extra", "starbreaker_uv_metric"]);
    fs::write(root.join(lacking), blend_with_attributes(&["position_extra"])).unwrap();
    // Same attribute names, other content (a stand-in for other geometry).
    let mut older = new.clone();
    older.extend_from_slice(b"older geometry");
    fs::write(root.join(other_geometry), &older).unwrap();
    fs::write(root.join(same), &new).unwrap();
    let files = [lacking, other_geometry, same].map(|p| file(p, &new, ExportedFileKind::MeshAsset));
    let report = write_missing(&root, &files).unwrap();
    assert_eq!(report.written, [lacking, other_geometry]);
    assert_eq!(report.kept, [same]);
    for p in [lacking, other_geometry, same] {
        assert_eq!(fs::read(root.join(p)).unwrap(), new, "{p}");
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn build_stores_the_record_and_a_second_call_writes_no_file() {
    let root = scratch("second");
    let first = build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    assert!(first.created);
    assert_eq!(first.files.written.len(), 4);
    assert_eq!(first.files.written.last().map(String::as_str), Some(SCENE));
    assert_eq!(existing_record(&root.join(SCENE)).unwrap(), Some(record("aa")));
    // The record keeps the exporter's own character block.
    let scene: serde_json::Value = serde_json::from_slice(&fs::read(root.join(SCENE)).unwrap()).unwrap();
    assert_eq!(scene["root_entity"]["character"]["source"], "chf");

    let before = mtimes(&root);
    std::thread::sleep(Duration::from_millis(20));
    let mut moved = record("aa");
    moved.source.file = "elsewhere/synthetic.chf".into();
    let second = build_package(&root, &paths(SCENE), &moved, false, |_| panic!("an existing package must not export again")).unwrap();
    assert!(!second.created);
    assert_eq!(second.files, WriteReport::default());
    assert_eq!(mtimes(&root), before);
    fs::remove_dir_all(&root).unwrap();
}

/// WOR-2117: a package that an exporter of another shader graph contract
/// made (its record has other graph versions, or none: a record from before
/// them) names graph files the add-on refuses. The next request exports it
/// again and writes its manifests and record over the old ones; it is not a
/// conflict and not reused.
#[test]
fn a_package_of_other_graph_versions_is_exported_again() {
    let root = scratch("graphversions");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    // The record as the exporter before WOR-2117 wrote it: no graph versions.
    let mut scene: serde_json::Value = serde_json::from_slice(&fs::read(root.join(SCENE)).unwrap()).unwrap();
    scene["root_entity"]["character"]["build"].as_object_mut().unwrap().remove("shader_graph_build");
    scene["root_entity"]["character"]["source"] = "old".into();
    fs::write(root.join(SCENE), serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut folder: serde_json::Value = serde_json::from_slice(&fs::read(root.join(CHARACTER_RECORD)).unwrap()).unwrap();
    folder.as_object_mut().unwrap().remove("shader_graph_build");
    fs::write(root.join(CHARACTER_RECORD), serde_json::to_vec(&folder).unwrap()).unwrap();

    let exports = AtomicUsize::new(0);
    let again = build_package(&root, &paths(SCENE), &record("aa"), false, |_| {
        exports.fetch_add(1, Ordering::SeqCst);
        Ok(synthetic_export())
    })
    .unwrap();
    assert_eq!(exports.load(Ordering::SeqCst), 1, "a package of other graph versions must export again");
    assert!(again.created);
    assert_eq!(again.files.written.last().map(String::as_str), Some(SCENE));
    assert_eq!(existing_record(&root.join(SCENE)).unwrap(), Some(record("aa")));
    let scene: serde_json::Value = serde_json::from_slice(&fs::read(root.join(SCENE)).unwrap()).unwrap();
    assert_eq!(scene["root_entity"]["character"]["source"], "chf");
    let folder: BuildRecord = serde_json::from_slice(&fs::read(root.join(CHARACTER_RECORD)).unwrap()).unwrap();
    assert_eq!(folder, record("aa"));
    // Then it is current: the next request reuses it.
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("a current package must not export again"))
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
}

/// WOR-2625 (Tom on WOR-2599): a package made from another game build (alone
/// or with another exporter source) is stale, so it is exported again and
/// is not a conflict. The character folder's record is stale the same way.
#[test]
fn a_package_of_another_game_build_is_exported_again() {
    for also_exporter in [false, true] {
        let root = scratch(if also_exporter { "gamebuild_exporter" } else { "gamebuild" });
        let mut old = record("aa");
        old.archive_build_id = "older-build".into();
        if also_exporter {
            old.exporter_source = "older-exporter".into();
        }
        build_package(&root, &paths(SCENE), &old, false, |_| Ok(synthetic_export())).unwrap();

        let exports = AtomicUsize::new(0);
        let again = build_package(&root, &paths(SCENE), &record("aa"), false, |_| {
            exports.fetch_add(1, Ordering::SeqCst);
            Ok(synthetic_export())
        })
        .unwrap();
        assert_eq!(exports.load(Ordering::SeqCst), 1, "a package of another game build must export again");
        assert!(again.created);
        assert_eq!(existing_record(&root.join(SCENE)).unwrap(), Some(record("aa")));
        let folder: BuildRecord = serde_json::from_slice(&fs::read(root.join(CHARACTER_RECORD)).unwrap()).unwrap();
        assert_eq!(folder, record("aa"));
        fs::remove_dir_all(&root).unwrap();
    }
}

/// WOR-2117 (Tom's data on WOR-2116): a package whose record is current but
/// whose files were deleted (`Data/Characters`, `Data/ShaderGraphs`), or
/// whose graph is of another contract, is exported again, not reused: reused,
/// it imports as bones with no mesh, or with refused materials.
#[test]
fn a_package_with_files_missing_is_exported_again() {
    let root = scratch("incomplete");
    let contract = starbreaker_shadergraph::CONTRACT_VERSION;
    let graph = format!("{}/g1.json", crate::shader_graph::GRAPH_DIR);
    let graph_bytes = serde_json::to_vec(&serde_json::json!({"contract_version": contract})).unwrap();
    let export = || {
        Ok(DecomposedExport {
            files: vec![
                file(
                    SCENE,
                    br#"{"root_entity":{"character":{"source":"chf"},"children":[{"mesh_asset":"Data/Shared/mesh.blend","material_sidecar":"Data/Shared/m.materials.json"}]}}"#,
                    ExportedFileKind::PackageManifest,
                ),
                file("Data/Shared/mesh.blend", b"mesh", ExportedFileKind::MeshAsset),
                file(
                    "Data/Shared/m.materials.json",
                    br#"{"submaterials":[{"shader_graph":{"variant_key":"g1"}}]}"#,
                    ExportedFileKind::MaterialSidecar,
                ),
                file(&graph, &graph_bytes, ExportedFileKind::ShaderGraph),
            ],
            streamed_paths: Default::default(),
        })
    };
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| export()).unwrap();
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("a complete package is reused")).unwrap();
    let old_graph = serde_json::to_vec(&serde_json::json!({"contract_version": contract - 1})).unwrap();
    let cases: [(&str, &dyn Fn()); 3] = [
        ("a deleted mesh", &|| fs::remove_file(root.join("Data/Shared/mesh.blend")).unwrap()),
        ("a deleted graph", &|| fs::remove_file(root.join(&graph)).unwrap()),
        ("a graph of another contract", &|| fs::write(root.join(&graph), &old_graph).unwrap()),
    ];
    for (case, break_it) in cases {
        break_it();
        let exports = AtomicUsize::new(0);
        let again = build_package(&root, &paths(SCENE), &record("aa"), false, |_| {
            exports.fetch_add(1, Ordering::SeqCst);
            export()
        })
        .unwrap();
        assert_eq!(exports.load(Ordering::SeqCst), 1, "{case}: must export again");
        assert!(again.created, "{case}");
        assert_eq!(again.files.written.last().map(String::as_str), Some(SCENE), "{case}");
        assert_eq!(fs::read(root.join(&graph)).unwrap(), graph_bytes, "{case}: the graph is current");
        assert!(root.join("Data/Shared/mesh.blend").is_file(), "{case}");
        build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("{case}: then it is reused")).unwrap();
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_package_with_other_options_is_a_conflict() {
    let root = scratch("conflict");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let before = mtimes(&root);
    let mut other = record("bb");
    other.texture_mip = 2;
    let err = build_package(&root, &paths(SCENE), &other, false, |_| panic!("no export on a conflict")).unwrap_err();
    assert_eq!(err.code, "package_conflict");
    assert!(err.message.contains("source.sha256") && err.message.contains("texture_mip"), "{}", err.message);
    assert_eq!(mtimes(&root), before);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_scene_without_a_record_is_a_conflict() {
    let root = scratch("norecord");
    fs::create_dir_all(root.join(SCENE).parent().unwrap()).unwrap();
    fs::write(root.join(SCENE), br#"{"root_entity":{"character":{}}}"#).unwrap();
    let err = build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("no export")).unwrap_err();
    assert_eq!(err.code, "package_conflict");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_character_folder_without_a_record_is_a_conflict() {
    // An older `chf` export made the folder; its meshes have no build record.
    let root = scratch("nofolderrecord");
    let folder = root.join(CHARACTER_RECORD);
    let folder = folder.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    fs::write(folder.join("body.blend"), b"older").unwrap();
    let before = mtimes(folder);
    let err = build_package(&root, &paths(SCENE), &record("aa"), false, |_| panic!("no export")).unwrap_err();
    assert_eq!(err.code, "package_conflict");
    assert!(err.message.contains("Data/Characters/synthetic"), "{}", err.message);
    assert_eq!(mtimes(folder), before);
    assert!(!root.join(SCENE).exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_interrupted_build_is_finished_by_the_next_one() {
    // The first build stops after the character folder's first mesh: a
    // file where a later asset needs a folder makes that asset's write fail.
    let root = scratch("interrupted");
    let export = |_: bool| {
        let mut e = synthetic_export();
        let body = "Data/Characters/synthetic/body.blend";
        e.files.insert(1, file(body, b"body", ExportedFileKind::MeshAsset));
        e.files.push(file("Data/Blocked/mesh.blend", b"blocked", ExportedFileKind::MeshAsset));
        Ok(e)
    };
    fs::create_dir_all(root.join("Data")).unwrap();
    fs::write(root.join("Data/Blocked"), b"not a folder").unwrap();
    let err = build_package(&root, &paths(SCENE), &record("aa"), false, export).unwrap_err();
    assert_eq!(err.code, "io");
    assert!(root.join("Data/Characters/synthetic/body.blend").exists());
    assert!(!root.join(SCENE).exists());

    // The folder is claimed by its record, so the next build finishes it.
    fs::remove_file(root.join("Data/Blocked")).unwrap();
    let next = build_package(&root, &paths(SCENE), &record("aa"), false, export).unwrap();
    assert!(next.created);
    assert!(next.files.kept.iter().any(|p| p == "Data/Characters/synthetic/body.blend"), "{:?}", next.files);
    assert!(next.files.written.iter().any(|p| p == "Data/Blocked/mesh.blend"), "{:?}", next.files);
    assert_eq!(next.files.written.last().map(String::as_str), Some(SCENE));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_failed_export_writes_nothing() {
    let root = scratch("failed");
    let err = build_package(&root, &paths(SCENE), &record("aa"), false, |_| Err(BuildError::new("export_failed", "synthetic"))).unwrap_err();
    assert_eq!(err.code, "export_failed");
    assert!(!root.join(SCENE).exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_lock_makes_a_second_holder_wait() {
    let root = scratch("lock");
    let held = ExportRootLock::acquire(&root).unwrap();
    let entered = Arc::new(AtomicUsize::new(0));
    let waiter = {
        let (root, entered) = (root.clone(), entered.clone());
        std::thread::spawn(move || {
            let _lock = ExportRootLock::acquire(&root).unwrap();
            entered.store(1, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(entered.load(Ordering::SeqCst), 0, "the second holder must wait");
    drop(held);
    waiter.join().unwrap();
    assert_eq!(entered.load(Ordering::SeqCst), 1);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn two_builds_at_the_same_time_export_once() {
    let root = scratch("parallel");
    let exports = Arc::new(AtomicUsize::new(0));
    let start = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (root, exports, start) = (root.clone(), exports.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                build_package(&root, &paths(SCENE), &record("aa"), false, |_| {
                    exports.fetch_add(1, Ordering::SeqCst);
                    // Long enough that the other call reaches the lock meanwhile.
                    std::thread::sleep(Duration::from_millis(200));
                    Ok(synthetic_export())
                })
                .unwrap()
            })
        })
        .collect();
    let outcomes: Vec<BuildOutcome> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(exports.load(Ordering::SeqCst), 1);
    assert_eq!(outcomes.iter().filter(|o| o.created).count(), 1);
    let written: usize = outcomes.iter().map(|o| o.files.written.len()).sum();
    assert_eq!(written, 4);
    assert_eq!(existing_record(&root.join(SCENE)).unwrap(), Some(record("aa")));
    assert_eq!(fs::read(root.join("Data/Shared/mesh.blend")).unwrap(), b"mesh");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn another_character_in_the_same_folder_is_a_conflict() {
    let root = scratch("folder");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    // Another package (other texture mip) of the same character may share the folder.
    let mip2 = "Packages/Synthetic_LOD0_TEX2/scene.json";
    let mut same = record("aa");
    same.texture_mip = 2;
    let export = |_: bool| {
        let mut e = synthetic_export();
        e.files[0].relative_path = mip2.into();
        Ok(e)
    };
    assert!(build_package(&root, &paths(mip2), &same, false, export).unwrap().created);
    // Another character may not: it would keep the first one's meshes.
    // Not a case variant of SCENE: on a case-insensitive file system
    // (Windows) that is the first package's own folder.
    let other_scene = "Packages/Synthetic Other_LOD0_TEX0/scene.json";
    let err = build_package(&root, &paths(other_scene), &record("bb"), false, |_| panic!("no export")).unwrap_err();
    assert_eq!(err.code, "package_conflict");
    assert!(err.message.contains(CHARACTER_RECORD), "{}", err.message);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn package_paths_follow_the_exporter() {
    let opts = build_options(0);
    let p = PackagePaths::of("My_Char", &opts);
    assert_eq!(p.scene, "Packages/My Char_LOD0_TEX0/scene.json");
    assert_eq!(p.character_record, "Data/Characters/my_char/character_build.json");
    assert_eq!(PackagePaths::of("MY_CHAR", &opts).character_record, p.character_record);
}

/// The synthetic export of a swap: the package's manifests (changed: a
/// swap must not write them), the shared files and one new piece.
fn swap_export(piece: &str) -> DecomposedExport {
    let mut e = synthetic_export();
    e.files[0].bytes = br#"{"root_entity":{"character":{"outfit":{"pieces":[{"class":"synthetic_piece"}]}}}}"#.to_vec();
    e.files.push(file("Packages/Synthetic_LOD0_TEX0/scene.blend", b"changed", ExportedFileKind::PackageManifest));
    e.files.push(file(piece, b"piece", ExportedFileKind::MeshAsset));
    e
}

#[test]
fn a_swap_to_a_new_piece_adds_files_only() {
    let root = scratch("swap");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let before = mtimes(&root);
    std::thread::sleep(Duration::from_millis(20));
    let piece = "Data/Characters/Pieces/synthetic/piece_LOD0.blend";
    let swap = build_package(&root, &paths(SCENE), &record("aa"), true, |_| Ok(swap_export(piece))).unwrap();
    assert!(!swap.created);
    assert_eq!(swap.files.written, [piece]);
    assert_eq!(swap.files.kept, ["Data/Shared/mesh.blend", "Data/Shared/tex.png"]);
    assert_eq!(swap.outfit.unwrap()["pieces"][0]["class"], "synthetic_piece");
    // Each file that existed is as it was; the only new file is the piece.
    let after = mtimes(&root);
    let new: Vec<_> = after.iter().filter(|f| !before.contains(f)).map(|(p, ..)| p.clone()).collect();
    assert_eq!(new, [root.join(piece)]);
    assert!(!root.join("Packages/Synthetic_LOD0_TEX0/scene.blend").exists(), "a swap writes no manifest");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_swap_adds_the_palettes_of_new_pieces_to_the_package() {
    // A new piece names its tint palette by `palette_id`; the add-on finds it in
    // the package's palettes.json (WOR-1915). Records that are there stay as they are.
    let root = scratch("swap-palettes");
    let palettes = "Packages/Synthetic_LOD0_TEX0/palettes.json";
    let manifest = |ids: &[(&str, &str)]| {
        let list: Vec<_> = ids.iter().map(|(id, tag)| serde_json::json!({"id": id, "source_name": tag})).collect();
        serde_json::to_vec_pretty(&serde_json::json!({"version": 1, "palettes": list})).unwrap()
    };
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| {
        let mut e = synthetic_export();
        e.files.push(file(palettes, &manifest(&[("palette/body", "first")]), ExportedFileKind::PackageManifest));
        Ok(e)
    })
    .unwrap();
    let swap = build_package(&root, &paths(SCENE), &record("aa"), true, |_| {
        let mut e = swap_export("Data/Characters/Pieces/synthetic/piece_LOD0.blend");
        let both = manifest(&[("palette/body", "second"), ("palette/piece", "second")]);
        e.files.push(file(palettes, &both, ExportedFileKind::PackageManifest));
        Ok(e)
    })
    .unwrap();
    assert!(swap.files.written.iter().any(|f| f == palettes), "{:?}", swap.files.written);
    let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(root.join(palettes)).unwrap()).unwrap();
    let list: Vec<(&str, &str)> = on_disk["palettes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["source_name"].as_str().unwrap()))
        .collect();
    assert_eq!(list, [("palette/body", "first"), ("palette/piece", "second")]);
    // A second swap with nothing new does not write it again.
    let again = build_package(&root, &paths(SCENE), &record("aa"), true, |_| {
        let mut e = swap_export("Data/Characters/Pieces/synthetic/piece_LOD0.blend");
        e.files.push(file(palettes, &manifest(&[("palette/piece", "third")]), ExportedFileKind::PackageManifest));
        Ok(e)
    })
    .unwrap();
    assert!(!again.files.written.iter().any(|f| f == palettes), "{:?}", again.files.written);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_swap_writes_the_shader_graphs_of_a_new_piece() {
    // A new piece's sidecar names graph files (`shader_graph.variant_key`) that
    // the first build did not make. Without them every material of the piece
    // imports as missing data (WOR-1915). The graph index stays a manifest.
    let root = scratch("swap-graphs");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let graph = format!("{}/synthetic_variant.json", crate::shader_graph::GRAPH_DIR);
    let index = format!("{}/index.json", crate::shader_graph::GRAPH_DIR);
    let swap = build_package(&root, &paths(SCENE), &record("aa"), true, |_| {
        let mut e = swap_export("Data/Characters/Pieces/synthetic/piece_LOD0.blend");
        for path in [&graph, &index] {
            e.files.push(file(path, b"{}", crate::decomposed::classify_exported_file_kind(path)));
        }
        Ok(e)
    })
    .unwrap();
    assert!(swap.files.written.contains(&graph), "{:?}", swap.files.written);
    assert!(root.join(&graph).is_file());
    assert!(!root.join(&index).exists(), "a swap writes no manifest");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_swap_with_nothing_missing_writes_nothing() {
    let root = scratch("swapnone");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let before = mtimes(&root);
    let swap = build_package(&root, &paths(SCENE), &record("aa"), true, |_| Ok(synthetic_export())).unwrap();
    assert!(swap.files.written.is_empty(), "{:?}", swap.files);
    assert_eq!(mtimes(&root), before);
    fs::remove_dir_all(&root).unwrap();
}

/// Every file under `root` (relative path, bytes), sorted.
fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out: Vec<_> = mtimes(root)
        .into_iter()
        .map(|(p, ..)| (p.strip_prefix(root).unwrap().to_path_buf(), fs::read(&p).unwrap()))
        .collect();
    out.sort();
    out
}

const SWAP_PIECES: [&str; 2] = ["Data/Characters/Pieces/a/a_LOD0.blend", "Data/Characters/Pieces/b/b_LOD0.blend"];

/// The swap export of `piece`, with a new piece that both outfits share.
fn shared_swap_export(piece: &str) -> DecomposedExport {
    let mut e = swap_export(piece);
    e.files.push(file("Data/Characters/Pieces/shared/s_LOD0.blend", b"shared", ExportedFileKind::MeshAsset));
    e
}

#[test]
fn two_swaps_at_the_same_time_export_in_parallel_and_give_the_serial_files() {
    // Serial: one swap after the other.
    let serial = scratch("swapserial");
    build_package(&serial, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    for piece in SWAP_PIECES {
        build_package(&serial, &paths(SCENE), &record("aa"), true, |_| Ok(shared_swap_export(piece))).unwrap();
    }
    // Parallel: both swaps at once.
    let root = scratch("swapparallel");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let start = Arc::new(Barrier::new(2));
    let inside = Arc::new(AtomicUsize::new(0));
    let overlap = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = SWAP_PIECES
        .iter()
        .map(|piece| {
            let (root, start, inside, overlap, piece) =
                (root.clone(), start.clone(), inside.clone(), overlap.clone(), piece.to_string());
            std::thread::spawn(move || {
                start.wait();
                build_package(&root, &paths(SCENE), &record("aa"), true, |_| {
                    // The export of a swap runs outside the export root lock:
                    // the other swap's export starts while this one runs.
                    inside.fetch_add(1, Ordering::SeqCst);
                    for _ in 0..100 {
                        if inside.load(Ordering::SeqCst) == 2 {
                            overlap.store(1, Ordering::SeqCst);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    inside.fetch_sub(1, Ordering::SeqCst);
                    Ok(shared_swap_export(&piece))
                })
                .unwrap()
            })
        })
        .collect();
    let outcomes: Vec<BuildOutcome> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(overlap.load(Ordering::SeqCst), 1, "the two swap exports must run at the same time");
    let shared_writes = outcomes
        .iter()
        .filter(|o| o.files.written.iter().any(|p| p.ends_with("s_LOD0.blend")))
        .count();
    assert_eq!(shared_writes, 1, "the shared piece is written once");
    assert_eq!(tree(&root), tree(&serial), "parallel swaps give the files of serial swaps");
    assert!(mtimes(&root).iter().all(|(p, ..)| !p.to_string_lossy().ends_with(".tmp")));
    fs::remove_dir_all(&root).unwrap();
    fs::remove_dir_all(&serial).unwrap();
}

#[test]
fn a_package_made_while_a_swap_exports_is_a_conflict_for_the_swap() {
    // The record is checked again under the lock before the swap writes.
    let root = scratch("swaprecheck");
    build_package(&root, &paths(SCENE), &record("aa"), false, |_| Ok(synthetic_export())).unwrap();
    let err = build_package(&root, &paths(SCENE), &record("aa"), true, |_| {
        // Meanwhile the package is replaced by one with other options.
        let mut other = serde_json::from_slice::<serde_json::Value>(&fs::read(root.join(SCENE)).unwrap()).unwrap();
        other["root_entity"]["character"]["build"] = serde_json::to_value(record("bb")).unwrap();
        fs::write(root.join(SCENE), serde_json::to_vec(&other).unwrap()).unwrap();
        Ok(swap_export("Data/Characters/Pieces/x/x_LOD0.blend"))
    })
    .unwrap_err();
    assert_eq!(err.code, "package_conflict");
    assert!(!root.join("Data/Characters/Pieces/x/x_LOD0.blend").exists(), "a conflict writes nothing");
    fs::remove_dir_all(&root).unwrap();
}
