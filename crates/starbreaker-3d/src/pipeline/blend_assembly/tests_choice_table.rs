//! Tests of the choice table (`choice_table`): the options, the rows and the registry, read back from
//! the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::reader::BlendFile;

use super::tests_paint_table::{object_with, Properties};
use super::tests_scene_materials::{file, finished, instance, package_files, record, slot, write_scene, GRAPH, SIDECAR};
use super::*;

const LONG: &str = "Data/Objects/long.materials.json";
const BROKEN: &str = "Data/Objects/broken.materials.json";
const LIST: &str = "starbreaker_choice_materials";

/// A head with a short (the export), a long and a broken hair, a scalp of two meshes and a cap. The exporter
/// cannot finish the broken one.
fn head(options: Value) -> (Vec<ExportedFile>, Vec<LinkedMeshInstance>) {
    let mut files = package_files(GRAPH, vec![record("short", 1), record("short cap", 2)]);
    let slots = json!([{"id": "Hair", "options": options}, {"id": "Makeup", "options": [{"id": "red", "image": null}]}]);
    files[0].bytes = json!({"root_entity": {"palette_id": null, "character": {"choices": {"slots": slots}}}}).to_string().into_bytes();
    let mut broken = record("broken cap", 2);
    broken["record_key"] = json!("");
    for (path, records) in [(LONG, [record("long", 1), record("long cap", 2)]), (BROKEN, [record("broken", 1), broken])] {
        files.push(file(path, json!({"normalized_export_relative_path": path, "submaterials": records}).to_string()));
    }
    let object = |entity: &str, name: &str, sidecar: &str, slots| LinkedMeshInstance {
        entity_name: entity.to_string(), name: name.to_string(), material_sidecar: Some(sidecar.to_string()), ..instance(slots)
    };
    let (hair, cap) = (slot("hair", 1), slot("cap", 2));
    let objects = vec![
        object("short", "short", SIDECAR, vec![hair.clone()]),
        object("long", "long", LONG, vec![hair.clone()]),
        object("broken", "broken", BROKEN, vec![hair.clone()]),
        object("scalp", "scalp top", SIDECAR, vec![cap.clone(), hair.clone()]),
        object("scalp", "scalp side", SIDECAR, vec![cap.clone()]),
        object("cap", "cap", SIDECAR, vec![cap]),
    ];
    (files, objects)
}

fn option(id: &str, linked: &[&str]) -> Value {
    json!({"id": id, "exported": true, "objects": [id], "linked": [{"port": "p", "objects": linked, "material_from": id}]})
}

#[test]
fn a_linked_object_has_a_row_with_the_materials_of_each_option() {
    let bald = json!({"id": "", "exported": true, "objects": []});
    let options = json!([bald, option("short", &["scalp"]), option("long", &["scalp", "cap"]), option("broken", &["scalp"])]);
    let (files, objects) = head(options);
    let bytes = write_scene(&files, &objects, None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    let root = object_with(&blend, LIST).expect("the table");

    let list: Value = serde_json::from_str(&properties.text(&root, LIST).unwrap()).unwrap();
    let row = |option: &str, object: &str, row: usize| json!({"slot": "Hair", "option": option, "object": object, "row": row});
    let rows = [row("short", "scalp", 0), row("long", "scalp", 1), row("long", "cap", 0)];
    assert_eq!(list, json!({"schema": 1, "rows": rows}), "an option with a slot that is not finished has no row");

    let shown = |object: &str, row: usize| {
        let names = properties.row(&root, "starbreaker_choice_registry", object, &format!("starbreaker_choice_slots_{row}"));
        names.map(|names| names.into_iter().map(Option::unwrap).collect::<Vec<_>>())
    };
    assert_eq!(shown("scalp top", 0).unwrap(), ["seat:short cap", "seat:short"]);
    assert_eq!(shown("scalp top", 1).unwrap(), ["seat:long cap", "seat:long"]);
    assert_eq!(shown("scalp side", 0).unwrap(), ["seat:short cap"]);
    assert_eq!(shown("scalp side", 1).unwrap(), ["seat:long cap"]);
    assert_eq!(shown("cap", 0).unwrap(), ["seat:long cap"]);
    assert_eq!(shown("scalp top", 2), None);
    assert_eq!(shown("long", 0), None, "the object of an option keeps its materials");
    // The scalp and the hair share a material: each one is there once.
    assert_eq!(finished(&bytes), ["seat:broken", "seat:long", "seat:long cap", "seat:short", "seat:short cap"]);
}

#[test]
fn options_with_one_material_file_share_a_row() {
    let mut other = option("other", &["scalp"]);
    other["linked"][0]["material_from"] = json!("long");
    let (files, objects) = head(json!([option("short", &["scalp"]), option("long", &["scalp"]), other]));
    let bytes = write_scene(&files, &objects, None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let list = Properties { blend: &blend }.text(&object_with(&blend, LIST).unwrap(), LIST).unwrap();
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["rows"].as_array().unwrap().iter().map(|row| &row["row"]).collect::<Vec<_>>(), [0, 1, 1]);
}

/// A character with no hair and one hair to choose: the scalp of the export is that of no option (WOR-4285).
#[test]
fn the_only_option_has_a_row_when_the_export_shows_something_else() {
    let bald = json!({"id": "", "exported": true, "objects": []});
    let (files, objects) = head(json!([bald, option("long", &["scalp"])]));
    let bytes = write_scene(&files, &objects, None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    let root = object_with(&blend, LIST).expect("the table");
    let list: Value = serde_json::from_str(&properties.text(&root, LIST).unwrap()).unwrap();
    assert_eq!(list["rows"], json!([{"slot": "Hair", "option": "long", "object": "scalp", "row": 0}]));
    let names = properties.row(&root, "starbreaker_choice_registry", "scalp top", "starbreaker_choice_slots_0").unwrap();
    assert_eq!(names, [Some("seat:long cap".to_string()), Some("seat:long".to_string())]);
}

#[test]
fn a_character_whose_options_change_no_object_has_no_table() {
    for options in [json!([option("short", &["scalp"])]), json!([])] {
        let (files, objects) = head(options);
        let bytes = write_scene(&files, &objects, None);
        assert_eq!(object_with(&BlendFile::parse(&bytes).unwrap(), LIST), None);
    }
}
