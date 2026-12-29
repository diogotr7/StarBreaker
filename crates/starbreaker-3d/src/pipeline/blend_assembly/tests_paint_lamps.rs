//! Tests of the blockers of the lamps in the paint table (`paint_table/lamps.rs`): the collections of a lamp and which
//! one each paint uses, read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::reader::BlendFile;

use super::tests_lamp_state::{blockers, lamp};
use super::tests_paint_decals::{named, not_drawn, painted_with};
use super::tests_paint_table::{object_with, Properties};
use super::tests_projected_decals::projector;
use super::tests_scene_materials::record;
use super::tests_scene_state::passes;

const PLACES: &str = "starbreaker_paint_blockers";
const COLLECTION: &str = "SB Shadow Exclusions near";

/// The room with a lamp on the hull and one far from it. The game has no shadow for them.
fn lit(hull: Value, red: Value, projectors: Vec<Value>) -> Vec<u8> {
    let records = ["near", "far"].map(|name| json!({"name": name, "shadow_casting": false})).to_vec();
    painted_with(hull, red, projectors, &[lamp("near", 0.01), lamp("far", 0.5)], records)
}

fn has_every_paint(properties: &Properties) -> bool {
    let root = object_with(properties.blend, "starbreaker_paints").unwrap();
    let header: Value = serde_json::from_str(&properties.text(&root, "starbreaker_paints").unwrap()).unwrap();
    header["blockers"].as_bool().unwrap()
}

fn collections(blend: &BlendFile) -> usize {
    blend.ids(b"GR").filter(|group| group.id_name().starts_with("SB Shadow Exclusions")).count()
}

/// The rays meet only faces that are drawn.
#[test]
fn a_paint_that_takes_the_faces_away_takes_the_blocker_away() {
    for (hull, red, places) in [(record("hull", 1), not_drawn(), [0, -1]), (not_drawn(), named("seat:red hull"), [-1, 0])] {
        let bytes = lit(hull, red, Vec::new());
        let blend = BlendFile::parse(&bytes).unwrap();
        let properties = Properties { blend: &blend };
        assert!(has_every_paint(&properties));
        assert_eq!(properties.numbers("near", PLACES), Some(places.to_vec()));
        assert_eq!(properties.pointed("near", "starbreaker_paint_blocker_0").as_deref(), Some(COLLECTION));
        assert_eq!(blockers(&blend, "near").is_some(), places[0] == 0, "the lamp shows the paint of the export");
        assert_eq!((properties.numbers("far", PLACES), collections(&blend)), (None, 1));
        // The other properties of the lamp stay.
        assert_eq!(properties.text("near", "starbreaker_source_node_name").as_deref(), Some("near"));
    }
}

#[test]
fn a_paint_with_other_colours_changes_no_blocker() {
    let bytes = lit(record("hull", 1), named("seat:red hull"), Vec::new());
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    assert_eq!((has_every_paint(&properties), properties.numbers("near", PLACES), collections(&blend)), (true, None, 1));
    assert!(blockers(&blend, "near").is_some());
}

/// The decal on the hull goes away with the faces, and the rays go through it: only the hull is a blocker.
#[test]
fn a_decal_changes_no_blocker_of_a_paint() {
    for (hull, red, places) in [(record("hull", 1), not_drawn(), [0, -1]), (not_drawn(), named("seat:red hull"), [-1, 0])] {
        let bytes = lit(hull, red, vec![projector(16, json!(1.0))]);
        let blend = BlendFile::parse(&bytes).unwrap();
        let properties = Properties { blend: &blend };
        assert_eq!((has_every_paint(&properties), properties.numbers("near", PLACES), collections(&blend)), (true, Some(places.to_vec()), 1));
    }
}

/// The file still opens with the blockers of its own paint.
#[test]
fn a_paint_that_the_exporter_cannot_finish_leaves_the_blockers_of_the_others_to_the_add_on() {
    let mut open = named("seat:red hull");
    open["record_key"] = json!("");
    let bytes = lit(record("hull", 1), open, Vec::new());
    assert_eq!(passes(&bytes)["area_lights"], 1);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    assert_eq!((has_every_paint(&properties), properties.numbers("near", PLACES)), (false, None));
    assert!(blockers(&blend, "near").is_some());
}
