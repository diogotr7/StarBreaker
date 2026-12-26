//! Tests of the materials that are made by hand (`hand_made`): a sky, a water, a beam and a glow in
//! `scene.blend`. The nodes are tested in `starbreaker-nodes`, and against the add-on's own by
//! `blender_addon/scripts/ready_file_check.py`.

use serde_json::{json, Value};
use starbreaker_blend::reader::BlendFile;

use super::hand_made::EXCLUDED_FAMILIES;
use super::tests_scene_materials::{finished, fixed_groups, instance, record, scene_blend, slot, text_with};

/// A record of an excluded family: it has no graph.
fn hand_made(family: &str, changes: &[(&str, Value)]) -> Value {
    let mut record = record("wave", 1);
    record["shader_family"] = json!(family);
    record["shader_graph"] = Value::Null;
    record["direct_textures"] = json!([{"role": "diffuse", "export_path": "Data/Colour.png"}]);
    record["texture_slots"] = json!([{"slot": "TexSlot1", "role": "base_color", "export_path": "Data/Colour.png"}]);
    for (field, value) in changes {
        record[*field] = value.clone();
    }
    record
}

fn scene(record: Value) -> Vec<u8> {
    scene_blend(vec![record], &[instance(vec![slot("wave", 1)])])
}

/// The result of the task (WOR-3855): no family that has no graph by design is left to the add-on.
#[test]
fn each_excluded_family_is_finished_in_each_template() {
    let flags = |decal: bool, relief: bool| {
        ("decoded_feature_flags", json!({"has_decal": decal, "has_stencil_map": false, "has_parallax_occlusion_mapping": relief}))
    };
    for family in EXCLUDED_FAMILIES {
        for (flags, template) in [(flags(false, false), None), (flags(true, false), Some("decal_stencil")), (flags(false, true), Some("parallax_pom"))] {
            let bytes = scene(hand_made(family, &[flags]));
            assert_eq!(finished(&bytes), ["seat:wave"], "{family} {template:?}");
            assert!(!fixed_groups(&bytes).contains(&"SB_MissingData".to_string()), "{family}");
            let is_glow = ["ping", "vfx_transparent"].contains(&&*family.to_ascii_lowercase());
            let template = template.unwrap_or(if is_glow { "effects" } else { "physical_surface" });
            assert!(text_with(&bytes, template).is_some(), "{family}: {template}");
        }
    }
}

#[test]
fn the_package_root_names_each_hand_made_material() {
    let bytes = scene(hand_made("Waterfall", &[]));
    assert_eq!(
        text_with(&bytes, "\"translated\"").as_deref(),
        Some(concat!(
            r#"{"fallbacks": [{"family": "Waterfall", "material": "seat:wave", "reason": "the package has no graph for this material", "#,
            r#""source": "hand_port", "submaterial": "wave"}], "missing_data": {}, "missing_data_examples": {}, "translated": 0}"#
        ))
    );
}

/// The engine names shaders without case.
#[test]
fn the_case_of_a_family_does_not_matter() {
    for family in ["waterfall", "PARTICLEIMPOSTER", "ping"] {
        assert!(!fixed_groups(&scene(hand_made(family, &[]))).contains(&"SB_MissingData".to_string()), "{family}");
    }
}

/// The add-on can find a file that the exporter cannot: the slot keeps its placeholder.
#[test]
fn a_file_that_is_not_in_the_export_leaves_the_slot_to_the_add_on() {
    let missing = json!([{"slot": "TexSlot1", "role": "base_color", "export_path": "Data/None.png"}]);
    for family in ["Water", "Ping"] {
        assert!(finished(&scene(hand_made(family, &[("texture_slots", missing.clone())]))).is_empty(), "{family}");
    }
    assert!(finished(&scene(hand_made("Ping", &[("public_params", json!({"RimWeight": "wide"}))]))).is_empty());
}

/// A glow reads the colour and the alpha of one file as two values, a surface does not.
#[test]
fn the_image_of_a_glow_is_not_the_one_of_a_surface() {
    let image = |family: &str| {
        let bytes = scene(hand_made(family, &[]));
        let blend = BlendFile::parse(&bytes).unwrap();
        let names: Vec<_> = blend.ids(b"IM").map(|image| image.id_name().to_string()).collect();
        names
    };
    assert_eq!(image("GeometryBeam"), ["Colour.png"]);
    assert_eq!(image("VFX_Transparent"), ["Colour.png [packed alpha]"]);
}
