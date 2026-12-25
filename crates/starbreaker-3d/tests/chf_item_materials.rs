//! The CHF values of the item slots (hair, brows, beard, eyes) reach the
//! translated shader graph of the submaterial that the game's customizer
//! edits, in the two default characters of the game (WOR-1437).
//!
//! For each CHF slot entry the test finds the exported part whose material
//! the entry's `applies_to` names, reads that part's material sidecar, and
//! checks that the shader graph values of each edited submaterial are the
//! CHF values (colours sRGB to linear). The finished materials of the same
//! `scene.blend` must read the face controls. Gated on `Data.p4k`
//! (`SC_DATA_P4K`); skips when absent.

use std::path::PathBuf;

use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

const DEFAULT_P4K_PATH: &str = r"C:\Program Files\Roberts Space Industries\StarCitizen\LIVE\Data.p4k";

fn p4k() -> Option<MappedP4k> {
    let path = std::env::var("SC_DATA_P4K").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(DEFAULT_P4K_PATH));
    if !path.exists() {
        eprintln!("Data.p4k not found at {}, skipping", path.display());
        return None;
    }
    Some(MappedP4k::open(&path).expect("open p4k"))
}

fn package(p4k: &MappedP4k, db: &Database, chf: &str) -> starbreaker_3d::DecomposedExport {
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{chf}.chf")).unwrap();
    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, shader_graphs: true, ..ExportOptions::default() };
    starbreaker_3d::character::package::export_character_package(p4k, db, &bytes, chf, &opts, &Default::default(), &[]).unwrap()
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// A P4k or package path, compared without case, separator or `Data/` root.
fn norm(p: &str) -> String {
    let p = p.to_lowercase().replace('\\', "/");
    p.strip_prefix("data/").map(str::to_owned).unwrap_or(p)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

/// The finished materials of `scene.blend` share the node group of the face
/// controls. The exporter makes the group only for a material that reads it.
fn check_controls_group(export: &starbreaker_3d::DecomposedExport) {
    let scene = export.files.iter().find(|f| f.relative_path.ends_with("/scene.blend")).expect("scene.blend");
    let bytes = starbreaker_blend::decompress_blend_bytes_if_needed(&scene.bytes).unwrap();
    let blend = starbreaker_blend::reader::BlendFile::parse(&bytes).unwrap();
    let groups = blend.ids(b"NT").filter(|block| block.id_name().starts_with("SB Character Controls ")).count();
    assert_eq!(groups, 1, "node groups of the face controls in scene.blend");
}

/// Every CHF slot entry of `chf` except the head (its own tests) is bound
/// to an exported part, and the shader graph of each submaterial it edits
/// has the CHF values. Returns the names of the checked entries.
fn check_entries(p4k: &MappedP4k, db: &Database, chf: &str) -> Vec<String> {
    let export = package(p4k, db, chf);
    let file = |path: &str| {
        let path = path.to_lowercase().replace('\\', "/");
        export.files.iter().find(|f| f.relative_path.to_lowercase() == path).map(|f| &f.bytes)
    };
    let scene = export.files.iter().find(|f| f.relative_path.ends_with("/scene.json")).expect("scene.json");
    let scene: serde_json::Value = serde_json::from_slice(&scene.bytes).unwrap();
    let customization = scene["root_entity"]["character"]["customization"].as_array().unwrap();
    let children = scene["children"].as_array().unwrap();
    check_controls_group(&export);
    let mut checked = Vec::new();
    for entry in customization {
        let name = entry["name"].as_str().unwrap();
        if name == "Head Material" {
            continue;
        }
        let Some(target) = entry["applies_to"]["mtl_path"].as_str() else {
            eprintln!("{chf}: {name} has no part (no item on its port)");
            continue;
        };
        let child = children
            .iter()
            .find(|c| c["material_path"].as_str().is_some_and(|m| norm(m) == norm(target)))
            .unwrap_or_else(|| panic!("{chf}: no part has the material of {name}: {target}"));
        let sidecar: serde_json::Value =
            serde_json::from_slice(file(child["material_sidecar"].as_str().unwrap()).expect("sidecar file")).unwrap();
        let edited: Vec<u64> = entry["applies_to"]["submaterials"].as_array().expect("edited submaterials").iter().map(|i| i.as_u64().unwrap()).collect();
        let overrides = entry["submaterials"].as_array().unwrap();
        assert!(!edited.is_empty() && overrides.len() <= edited.len(), "{chf}: {name}: {edited:?}");
        let mut compared = 0;
        for (overrides, index) in overrides.iter().zip(&edited) {
            let sub = sidecar["submaterials"].as_array().unwrap().iter().find(|s| s["index"] == *index).expect("edited submaterial");
            let values = &sub["shader_graph"]["values"];
            assert!(values.is_object(), "{chf}: {name}: submaterial {index} has no translated graph");
            for (param, value) in overrides["params"].as_object().unwrap() {
                // A parameter that the graph does not read has no value there.
                let Some(got) = values.get(param) else { continue };
                assert!(close(got.as_f64().unwrap(), value.as_f64().unwrap()), "{chf}: {name}: {param} {got} != {value}");
                compared += 1;
            }
            for (colour, rgba) in overrides["colors"].as_object().unwrap() {
                let param = match colour.as_str() {
                    "EyeColor" => "IrisColor",
                    "BodyColor" => "FinalSkinTone",
                    other => other,
                };
                // A dye colour has no value where `DyeAmount` is 0: the
                // translator folds the dye away (a live value that is 0).
                let Some(got) = values.get(param) else { continue };
                let got: Vec<f64> = got.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
                let want: Vec<f64> = rgba.as_array().unwrap()[..3].iter().map(|v| srgb_to_linear(v.as_f64().unwrap())).collect();
                assert!(got.iter().zip(&want).all(|(a, b)| close(*a, *b)), "{chf}: {name}: {param} {got:?} != {want:?}");
                compared += 1;
            }
        }
        assert!(compared > 0, "{chf}: {name}: no CHF value is in the graph");
        eprintln!("{chf}: {name}: {compared} values in the graphs of {target} {edited:?}");
        checked.push(name.to_owned());
    }
    checked
}

/// The default female: dyed hair (`DyeAmount` 1), brows, iris. Her brow
/// entry names a submaterial that the brow `.mtl` does not have
/// (`EyebrowDye2`): the entry applies by the customizer's index, not by name.
#[test]
fn feminine_default_dye_and_iris_reach_the_translated_materials() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let checked = check_entries(&p4k, &db, "femininedefault");
    for name in ["HairDyeMaterial", "EyebrowDyeMaterial", "EyeMaterial", "BodyMaterial"] {
        assert!(checked.iter().any(|c| c == name), "{name} not checked: {checked:?}");
    }
}

/// The default male: hair, brows, beard, iris.
#[test]
fn masculine_default_dye_and_iris_reach_the_translated_materials() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let checked = check_entries(&p4k, &db, "masculinedefault");
    for name in ["HairDyeMaterial", "EyebrowDyeMaterial", "BeardDyeMaterial", "EyeMaterial"] {
        assert!(checked.iter().any(|c| c == name), "{name} not checked: {checked:?}");
    }
}
