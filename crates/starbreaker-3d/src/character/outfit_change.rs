//! The fast form of an outfit change (WOR-1984): when every asset of the new
//! outfit is in the export root already, `character build` takes the outfit
//! block from the outfit export ([`super::package::export_character_outfit`]:
//! no shape work, no new file) instead of the full export.
//!
//! - [`existing_assets`]: the files under the export root's `Data/`, by
//!   their lower-case path (the writer's existing asset paths), each with its
//!   path on disk.
//! - [`name_on_disk`]: the outfit export names each existing file by its
//!   path on disk. The full export folds the case of a folder to the first
//!   file it stores there (`decomposed::OutputFiles`); the outfit export
//!   stores none of the existing files, so its case can differ
//!   (`Data/Objects/...` for `Data/objects/...`).
//! - [`fast_export`]: the outfit export, kept only when it needs no new file
//!   but the finished materials of its items (`ExportedFileKind::ItemMaterials`):
//!   each reusable asset it holds is on disk, and each mesh, sidecar and
//!   sidecar shader graph and texture its outfit block names is on disk at
//!   that path (a graph of another contract, WOR-2117, or a sidecar of
//!   another exporter, WOR-2417, counts as missing).
//!   It reads the meshes on disk, so its slots are the ones the add-on opens;
//!   a mesh that it had to make again lacks the shapes of a full one
//!   (WOR-2399). `None`: the caller runs the full export.
//! - [`missing_asset`]: the first file an outfit block or a whole
//!   `scene.json` names that is not on disk; `character build` also uses it
//!   to export a package again whose files were deleted (WOR-2117). A sidecar
//!   another exporter wrote counts as missing (WOR-2417).
//! - [`graph_is_current`]: a graph file of this exporter's contract.
//! - [`stamp_sidecar`]: a material sidecar with this exporter's source
//!   identity, as `character build` writes each one (WOR-2417).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

use crate::pipeline::{DecomposedExport, ExportedFileKind};

use super::build::BuildError;
use crate::pipeline::blend_assembly::item_materials::MATERIALS_FILE;

/// The files under `root/Data`: export-root-relative path (`/`) in lower
/// case → the path on disk. An older exporter could store one file in two
/// cases; the newest counts, as only that one is of the last full export.
pub fn existing_assets(root: &Path) -> std::io::Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    let mut stack = vec![root.join("Data")];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                let relative = path.strip_prefix(root).expect("under the root").to_string_lossy().replace('\\', "/");
                match out.entry(relative.to_ascii_lowercase()) {
                    Entry::Vacant(slot) => drop(slot.insert(relative)),
                    Entry::Occupied(mut slot) => {
                        let modified = |path: &Path| std::fs::metadata(path)?.modified();
                        if modified(&path)? > modified(&root.join(slot.get()))? {
                            slot.insert(relative);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The outfit export `outfit` makes from the existing assets of `root`, if
/// it needs no new file (see the module docs). `scene` is the package's
/// `scene.json` (export-root-relative); `needed` are files the outfit needs
/// for certain (the worn pieces' meshes, in any case): when one is missing
/// the outfit export does not run.
pub fn fast_export(
    root: &Path,
    scene: &str,
    needed: &[String],
    outfit: impl FnOnce(&HashMap<String, String>) -> Result<DecomposedExport, BuildError>,
) -> Result<Option<DecomposedExport>, BuildError> {
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let existing = existing_assets(root).map_err(io)?;
    if let Some(path) = needed.iter().find(|p| !existing.contains_key(&p.to_ascii_lowercase())) {
        log::info!("outfit change: {path} is not in the export root: full export");
        return Ok(None);
    }
    let export = outfit(&existing)?;
    // The export reads the meshes on disk. It makes one again only when the
    // one on disk is not as this exporter writes it, and its own has no
    // shapes: it does no shape work (WOR-2399).
    if let Some(mesh) = export.files.iter().find(|f| f.kind == ExportedFileKind::MeshAsset) {
        log::info!("outfit change: {} on disk is of another form: full export", mesh.relative_path);
        return Ok(None);
    }
    if let Some(new) = export
        .files
        .iter()
        .find(|f| f.kind.is_reusable_asset() && !existing.contains_key(&f.relative_path.to_ascii_lowercase()))
    {
        log::info!("outfit change: {} is new: full export", new.relative_path);
        return Ok(None);
    }
    let manifest = export
        .files
        .iter()
        .find(|f| f.relative_path == scene)
        .ok_or_else(|| BuildError::new("export_failed", format!("the outfit export has no {scene}")))?;
    let value: serde_json::Value =
        serde_json::from_slice(&manifest.bytes).map_err(|e| BuildError::new("export_failed", format!("{scene}: {e}")))?;
    let new: Vec<&str> =
        export.files.iter().filter(|f| f.kind == ExportedFileKind::ItemMaterials).map(|f| &*f.relative_path).collect();
    if let Some(missing) = missing_asset_but(root, &value["root_entity"]["character"]["outfit"], &new) {
        log::info!("outfit change: {missing} is not in the export root: full export");
        return Ok(None);
    }
    Ok(Some(export))
}

fn list(v: Option<&mut serde_json::Value>) -> impl Iterator<Item = &mut serde_json::Value> {
    v.and_then(|v| v.as_array_mut()).into_iter().flatten()
}

/// Call `f` on each worn or carried object of an `outfit` block: each piece,
/// each rigid item and each part of its loadout. The first error ends it.
pub(crate) fn for_each_item<E>(
    outfit: &mut serde_json::Value,
    f: &mut dyn FnMut(&mut serde_json::Value) -> Result<(), E>,
) -> Result<(), E> {
    for piece in list(outfit.get_mut("pieces")) {
        f(piece)?;
    }
    for item in list(outfit.get_mut("rigid")) {
        f(item)?;
        for part in list(item.get_mut("loadout")) {
            f(part)?;
        }
    }
    Ok(())
}

/// Call `f` on each object of an `outfit` block that names package files:
/// the body and each item ([`for_each_item`]).
fn for_each_object(outfit: &mut serde_json::Value, f: &mut dyn FnMut(&mut serde_json::Value)) {
    if let Some(body) = outfit.get_mut("body").filter(|b| b.is_object()) {
        f(body);
    }
    let Ok(()) = for_each_item::<std::convert::Infallible>(outfit, &mut |item| {
        f(item);
        Ok(())
    });
}

/// Name each mesh and material sidecar of an `outfit` block that is in
/// `existing` (lower-case path → path on disk) by its path on disk; the
/// others stay as named.
pub(crate) fn name_on_disk(existing: &HashMap<String, String>, outfit: &mut serde_json::Value) {
    for_each_object(outfit, &mut |object| {
        for key in ["mesh_asset", "material_sidecar"] {
            if let Some(found) = object.get(key).and_then(|p| p.as_str()).and_then(|p| existing.get(&p.to_ascii_lowercase())) {
                object[key] = serde_json::Value::String(found.clone());
            }
        }
    });
}

/// The first file that `value` (an `outfit` block, or a whole `scene.json`)
/// names and that is not under `root`: a mesh or material sidecar (each
/// `mesh_asset` and `material_sidecar`, at any depth), the finished materials
/// of an item, or a shader graph or
/// texture a sidecar names (a sidecar written before its graphs, WOR-1915,
/// or its textures). A graph of another contract, or a sidecar that another
/// exporter wrote ([`sidecar_is_current`]), counts as missing.
pub(crate) fn missing_asset(root: &Path, value: &serde_json::Value) -> Option<String> {
    missing_asset_but(root, value, &[])
}

/// [`missing_asset`]; the files of `new` are written after this.
fn missing_asset_but(root: &Path, value: &serde_json::Value, new: &[&str]) -> Option<String> {
    let mut sidecars = Vec::new();
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            serde_json::Value::Object(map) => {
                for key in ["mesh_asset", "material_sidecar", MATERIALS_FILE] {
                    if let Some(path) = map.get(key).and_then(|p| p.as_str()) {
                        if !new.contains(&path) && !root.join(path).is_file() {
                            return Some(path.to_owned());
                        }
                        if key == "material_sidecar" && !sidecars.contains(&path) {
                            sidecars.push(path);
                        }
                    }
                }
                stack.extend(map.values().rev());
            }
            serde_json::Value::Array(items) => stack.extend(items.iter().rev()),
            _ => {}
        }
    }
    let mut graphs = std::collections::HashSet::new();
    for sidecar in sidecars {
        let Some(value) = std::fs::read(root.join(sidecar)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        else {
            return Some(sidecar.to_owned());
        };
        if !sidecar_is_current(&value) {
            return Some(sidecar.to_owned());
        }
        for sub in value["submaterials"].as_array().into_iter().flatten() {
            if let Some(key) = sub["shader_graph"]["variant_key"].as_str() {
                let graph = format!("{}/{key}.json", crate::shader_graph::GRAPH_DIR);
                if graphs.insert(key.to_owned()) && !graph_is_current(&root.join(&graph)) {
                    return Some(graph);
                }
            }
        }
        if let Some(texture) = texture_paths(&value).into_iter().find(|p| !root.join(p).is_file()) {
            return Some(texture);
        }
    }
    None
}

/// True when `path` is a graph file of this exporter's contract. The add-on
/// refuses a graph of another contract, so the sidecar of an older exporter
/// that names one needs the full export, which writes it again (WOR-2117).
pub(crate) fn graph_is_current(path: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Head {
        contract_version: u32,
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Head>(&bytes).ok())
        .is_some_and(|head| head.contract_version == starbreaker_shadergraph::CONTRACT_VERSION)
}

/// The sidecar field that names the exporter that wrote it (WOR-2417): the
/// same source identity as the build record's `exporter_source`.
pub(crate) const SIDECAR_EXPORTER_FIELD: &str = "exporter_source";

/// `bytes` (a material sidecar) with this exporter's source identity in
/// [`SIDECAR_EXPORTER_FIELD`]. `Data/` sidecars are shared by every package
/// and swap of an export root; the stamp tells a later swap which exporter
/// wrote one (see [`sidecar_is_current`]).
pub(crate) fn stamp_sidecar(bytes: &[u8]) -> Result<Vec<u8>, BuildError> {
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| BuildError::new("export_failed", format!("material sidecar: {e}")))?;
    let Some(map) = value.as_object_mut() else {
        return Err(BuildError::new("export_failed", "material sidecar is not a JSON object"));
    };
    map.insert(SIDECAR_EXPORTER_FIELD.into(), super::build::exporter_source().into());
    Ok(serde_json::to_vec_pretty(&value).expect("serialize material sidecar"))
}

/// True when this exporter wrote the sidecar `value`. A sidecar with no stamp
/// or another one is of another exporter: a fix can change a sidecar and no
/// graph version (WOR-2311), so it counts as missing (WOR-2417).
fn sidecar_is_current(value: &serde_json::Value) -> bool {
    value[SIDECAR_EXPORTER_FIELD].as_str() == Some(super::build::exporter_source().as_str())
}

/// Every texture a sidecar names: each `export_path` string in it (texture
/// slots, derived textures). The full export writes a sidecar and its
/// textures in no fixed order, so a stopped swap can leave a sidecar
/// without them.
fn texture_paths(sidecar: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![sidecar];
    while let Some(v) = stack.pop() {
        match v {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    match child.as_str() {
                        Some(path) if key == "export_path" => out.push(path.to_owned()),
                        _ => stack.push(child),
                    }
                }
            }
            serde_json::Value::Array(items) => stack.extend(items),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn root(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("sb-outfit-change-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn put(root: &Path, path: &str, bytes: &[u8]) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn existing_assets_are_the_data_files_by_lower_case_path() {
        let root = root("existing");
        put(&root, "Data/Objects/A.blend", b"");
        put(&root, "Packages/P/scene.json", b"{}");
        let existing = existing_assets(&root).unwrap();
        assert_eq!(existing, HashMap::from([("data/objects/a.blend".to_owned(), "Data/Objects/A.blend".to_owned())]));
        // The same file in two cases, on a file system that keeps them apart: the newest.
        let day = std::time::Duration::from_secs(86_400);
        for (path, age) in [("Data/Objects/A.blend", 1), ("Data/objects/A.blend", 0), ("Data/OBJECTS/A.blend", 2)] {
            put(&root, path, b"");
            let file = std::fs::File::options().write(true).open(root.join(path)).unwrap();
            file.set_modified(std::time::SystemTime::now() - day * age).unwrap();
        }
        if std::fs::read_dir(root.join("Data")).unwrap().count() == 3 {
            assert_eq!(existing_assets(&root).unwrap()["data/objects/a.blend"], "Data/objects/A.blend");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_outfit_needs_its_meshes_sidecars_and_their_graphs() {
        let root = root("missing");
        let sidecar = json!({"exporter_source": crate::export_stamp::SOURCE_SHA256, "submaterials": [
            {"shader_graph": {"variant_key": "k1"}, "texture_slots": [{"export_path": "Data/objects/a_diff.png"}]},
            {"texture_slots": [{"export_path": null}]},
        ]});
        put(&root, "Data/objects/a.blend", b"");
        put(&root, "Data/objects/a.materials.json", sidecar.to_string().as_bytes());
        let outfit = json!({
            "body": null,
            "pieces": [{"mesh_asset": "Data/objects/a.blend", "material_sidecar": "Data/objects/a.materials.json"}],
            "rigid": [{"mesh_asset": "Data/objects/a.blend", "loadout": [{"mesh_asset": "Data/sight.blend"}]}],
        });
        // Meshes and sidecars first, at any depth.
        assert_eq!(missing_asset(&root, &outfit), Some("Data/sight.blend".into()), "a rigid item's loadout part");
        put(&root, "Data/sight.blend", b"");
        let graph = format!("{}/k1.json", crate::shader_graph::GRAPH_DIR);
        assert_eq!(missing_asset(&root, &outfit), Some(graph.clone()), "a sidecar's graph");
        // A graph of another contract (an older exporter's) is refused by the
        // add-on: missing too (WOR-2117).
        let contract = starbreaker_shadergraph::CONTRACT_VERSION;
        put(&root, &graph, json!({"contract_version": contract - 1}).to_string().as_bytes());
        assert_eq!(missing_asset(&root, &outfit), Some(graph.clone()), "a graph of another contract");
        put(&root, &graph, json!({"contract_version": contract}).to_string().as_bytes());
        assert_eq!(missing_asset(&root, &outfit), Some("Data/objects/a_diff.png".into()), "a sidecar's texture");
        put(&root, "Data/objects/a_diff.png", b"");
        assert_eq!(missing_asset(&root, &outfit), None);
        // A whole scene.json: the root entity's and the children's files too.
        let scene = json!({"root_entity": {"mesh_asset": "Data/head.blend", "character": {"outfit": outfit}}});
        assert_eq!(missing_asset(&root, &scene), Some("Data/head.blend".into()));
        // The path as named: another case is another file where the file
        // system says so (Linux), and the same file where it does not
        // (Windows, macOS).
        let upper = json!({"pieces": [{"mesh_asset": "Data/Objects/a.blend"}]});
        let case_sensitive = !root.join("Data/Objects/a.blend").exists();
        let expected = case_sensitive.then(|| "Data/Objects/a.blend".to_string());
        assert_eq!(missing_asset(&root, &upper), expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// WOR-2417: a shared sidecar that another exporter wrote (no stamp, or
    /// another one) is not reused by the fast outfit path: an exporter fix can
    /// change a sidecar and no graph version (WOR-2311: a glass with a graph).
    /// The full export writes it again. A sidecar of this exporter is reused.
    #[test]
    fn the_fast_path_reuses_only_sidecars_of_this_exporter() {
        use crate::pipeline::{DecomposedExport, ExportedFile, ExportedFileKind};
        let root = root("stamp");
        let scene = "Packages/P/scene.json";
        let sidecar = "Data/objects/vial.materials.json";
        put(&root, "Data/objects/vial.blend", b"");
        let outfit = json!({"root_entity": {"character": {"outfit": {"pieces": [
            {"mesh_asset": "Data/objects/vial.blend", "material_sidecar": sidecar},
        ]}}}});
        let fast = |root: &Path| {
            fast_export(root, scene, &[], |_| {
                Ok(DecomposedExport {
                    files: vec![ExportedFile {
                        relative_path: scene.into(),
                        bytes: outfit.to_string().into_bytes(),
                        kind: ExportedFileKind::PackageManifest,
                    }],
                    streamed_paths: Default::default(),
                })
            })
            .unwrap()
        };
        for (what, stamp) in [("no stamp", None), ("another exporter", Some("older-exporter"))] {
            let mut old = json!({"submaterials": [{"name": "glass"}]});
            if let Some(stamp) = stamp {
                old["exporter_source"] = json!(stamp);
            }
            put(&root, sidecar, old.to_string().as_bytes());
            assert_eq!(missing_asset(&root, &outfit), Some(sidecar.into()), "{what}");
            assert!(fast(&root).is_none(), "{what}: the full export");
        }
        let current = stamp_sidecar(json!({"submaterials": [{"name": "glass"}]}).to_string().as_bytes()).unwrap();
        put(&root, sidecar, &current);
        assert_eq!(missing_asset(&root, &outfit), None);
        assert!(fast(&root).is_some(), "a sidecar of this exporter is reused");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The materials file of an item is written after the check. A mesh that the outfit export
    /// had to make is not the one on disk: its slots can be others.
    #[test]
    fn the_fast_path_writes_item_materials_and_no_mesh() {
        use crate::pipeline::ExportedFile;
        let root = root("item-materials");
        let scene = "Packages/P/scene.json";
        let item = "Packages/P/item_vial_00.blend";
        put(&root, "Data/vial.blend", b"");
        let outfit = json!({"pieces": [{"mesh_asset": "Data/vial.blend", "finished": {MATERIALS_FILE: item}}]});
        let manifest = json!({"root_entity": {"character": {"outfit": outfit}}});
        let file = |path: &str, bytes: Vec<u8>, kind| ExportedFile { relative_path: path.into(), bytes, kind };
        let fast = |kind_and_path: Option<(ExportedFileKind, &str)>| {
            fast_export(&root, scene, &[], |_| {
                let mut files = vec![file(scene, manifest.to_string().into_bytes(), ExportedFileKind::PackageManifest)];
                files.extend(kind_and_path.map(|(kind, path)| file(path, b"new".to_vec(), kind)));
                Ok(DecomposedExport { files, streamed_paths: Default::default() })
            })
            .unwrap()
        };
        assert_eq!(missing_asset(&root, &outfit), Some(item.into()), "a package without the file is made again");
        assert!(fast(None).is_none(), "the file is neither on disk nor in the export");
        assert!(fast(Some((ExportedFileKind::ItemMaterials, item))).is_some());
        put(&root, item, b"new");
        assert!(fast(None).is_some());
        assert!(fast(Some((ExportedFileKind::MeshAsset, "Data/vial.blend"))).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_files_are_named_by_their_path_on_disk() {
        let existing = HashMap::from([("data/objects/a.blend".to_owned(), "Data/objects/a.blend".to_owned())]);
        let mut outfit = json!({
            "pieces": [{"mesh_asset": "Data/Objects/A.blend", "material_sidecar": "Data/new.materials.json"}],
            "rigid": [{"loadout": [{"mesh_asset": "Data/OBJECTS/a.blend"}]}],
        });
        name_on_disk(&existing, &mut outfit);
        assert_eq!(outfit["pieces"][0]["mesh_asset"], "Data/objects/a.blend");
        assert_eq!(outfit["pieces"][0]["material_sidecar"], "Data/new.materials.json", "not on disk: as named");
        assert_eq!(outfit["rigid"][0]["loadout"][0]["mesh_asset"], "Data/objects/a.blend");
        assert!(outfit.get("body").is_none(), "no field added");
    }
}
