//! Tests of the projected decals in the paint table (`paint_table/decals.rs`): the rows of the decal objects, their
//! meshes and what hides them, read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::reader::{i16_at, BlendFile};

use super::tests_paint_table::{object_with, Properties};
use super::tests_projected_decals::{object, projector, room_in, HULL};
use super::tests_scene_materials::{file, record};
use super::tests_scene_state::passes;
use super::*;

const RED: &str = "Data/Objects/hull_red.materials.json";
const DECAL: &str = "decal projector_cabin_c3_o16 Hull";
const REGISTRY: &str = "starbreaker_paint_registry";
const HIDDEN: &str = "starbreaker_paint_hidden";
const HAS_DECALS: &str = "starbreaker_paint_decals";

pub(super) fn named(name: &str) -> Value {
    let mut hull = record("hull", 1);
    hull["blender_material_name"] = json!(name);
    hull
}

pub(super) fn not_drawn() -> Value {
    let mut hull = named("seat:nothing");
    hull["shader_family"] = json!("NoDraw");
    hull
}

/// The room of `tests_projected_decals.rs` with a hull of its own material file in the paint `red`.
fn painted(hull: Value, red: Value) -> Vec<u8> {
    painted_with(hull, red, vec![projector(16, json!(1.0))], &[], Vec::new())
}

/// As [`painted`], with these projectors, and these lamps and their records.
pub(super) fn painted_with(hull: Value, red: Value, projectors: Vec<Value>, lamps: &[ExtractedLight], records: Vec<Value>) -> Vec<u8> {
    let paint = json!({"palette_id": "palette/red", "equipped": false, "parts": [], "exterior_material_sidecar": RED});
    let more = vec![
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint]}).to_string()),
        file(RED, json!({"normalized_export_relative_path": RED, "submaterials": [red]}).to_string()),
    ];
    room_in(json!({"mesh_asset": HULL, "palette_id": null}), hull, projectors, true, lamps, records, more)
}

fn meshes(blend: &BlendFile) -> usize {
    blend.ids(b"ME").count()
}

fn row(properties: &Properties, paint: usize) -> Vec<Option<String>> {
    let root = object_with(properties.blend, REGISTRY).unwrap();
    properties.row(&root, REGISTRY, DECAL, &format!("starbreaker_paint_slots_{paint}")).expect("a row")
}

#[test]
fn a_decal_has_the_material_of_each_paint_and_one_mesh() {
    let bytes = painted(record("hull", 1), named("seat:red hull"));
    assert_eq!(passes(&bytes)["projected_decals"], 1);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    let root = object_with(&blend, HAS_DECALS).expect("the mark of the decals");
    let copy = |receiver: &str| vec![Some(format!("{receiver} + projector_cabin_c3_o16"))];
    assert_eq!([row(&properties, 0), row(&properties, 1)], [copy("seat:hull"), copy("seat:red hull")]);
    assert_eq!(properties.numbers(DECAL, "starbreaker_paint_meshes"), Some(vec![0, 0]));
    assert_eq!((meshes(&blend), properties.numbers(DECAL, HIDDEN)), (1, None));

    // The table counts the objects without the decals.
    let header: Value = serde_json::from_str(&properties.text(&root, "starbreaker_paints").unwrap()).unwrap();
    assert_eq!((&header["objects"], &header["slots"]), (&json!(1), &json!(1)));
    let texts = properties.text("projector_cabin_c3_o16", "starbreaker_paint_texts").expect("the empty names the material");
    let texts: Value = serde_json::from_str(&texts).unwrap();
    let receivers = |material: &str| json!(format!("[{{\"materials\": [\"{material}\"], \"object\": \"Hull\"}}]"));
    assert_eq!(texts, json!({"starbreaker_projector_receivers": [receivers("seat:hull"), receivers("seat:red hull")]}));
    assert_eq!(properties.text(&root, "starbreaker_paint_texts"), None, "the report is the same in both paints");
}

#[test]
fn a_paint_hides_a_decal_and_shows_one_that_the_export_hides() {
    for (hull, red, hidden) in [(record("hull", 1), not_drawn(), [0, 1]), (not_drawn(), named("seat:red hull"), [1, 0])] {
        let bytes = painted(hull, red);
        let blend = BlendFile::parse(&bytes).unwrap();
        let properties = Properties { blend: &blend };
        assert_eq!(properties.numbers(DECAL, HIDDEN), Some(hidden.to_vec()));
        let visibility = i16_at(object(&blend, DECAL).data, starbreaker_blend::dna::layout("Object").offset("restrictflag"));
        assert_eq!(visibility, if hidden[0] == 1 { 256 + 4 + 1 } else { 256 }, "{hidden:?}");
        let rows = [0, 1].map(|paint| properties.numbers(DECAL, &format!("starbreaker_paint_slots_{paint}")).unwrap());
        assert!((0..2).all(|paint| (rows[paint] == [-3]) == (hidden[paint] == 1)), "{rows:?}");
        let root = object_with(&blend, HAS_DECALS).unwrap();
        let texts: Value = serde_json::from_str(&properties.text(&root, "starbreaker_paint_texts").unwrap()).unwrap();
        let counts = [0, 1].map(|paint| serde_json::from_str::<Value>(texts["starbreaker_projector_report"][paint].as_str().unwrap()).unwrap()["decal_meshes"].clone());
        assert_eq!(counts, hidden.map(|hidden| json!(1 - hidden)));
    }
}

/// The other paints keep their decals (WOR-4285). The hull has no finished slot in that paint, so the add-on refuses it.
#[test]
fn a_paint_that_the_exporter_cannot_finish_costs_only_its_own_decals() {
    let mut open = named("seat:red hull");
    open["record_key"] = json!("");
    let bytes = painted(record("hull", 1), open);
    assert_eq!(passes(&bytes).get("projected_decals"), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    assert!(object_with(&blend, HAS_DECALS).is_some());
    assert_eq!(properties.numbers(DECAL, HIDDEN), Some(vec![0, 1]));
    assert_eq!(properties.numbers("Hull", "starbreaker_paint_slots_1"), Some(vec![-2]));
}
