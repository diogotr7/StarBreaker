//! Tests of the customizer controls (`super`): the walk of the customizer
//! features, the slot rules of `assign` and the `character.controls` block.
//! Names and numbers are synthetic, not game values.

use super::*;
use crate::character::customization::CustomizedSubmaterial;

fn obj<'a>(type_name: &'a str, fields: Vec<(&'a str, Value<'a>)>) -> Value<'a> {
    Value::Object { type_name, fields, record_id: None }
}

fn material(attachment: &str) -> Value<'_> {
    obj("SCustomizableMaterialParams", vec![("attachmentName", Value::String(attachment))])
}

fn float<'a>(name: &'a str, attachment: Option<&'a str>, current: bool) -> Value<'a> {
    obj(
        "SCharacterCustomizerShaderParamFloat",
        vec![
            ("materialParams", attachment.map(material).unwrap_or(Value::Null)),
            ("applyToCurrentFeatureMaterial", Value::Bool(current)),
            ("shaderParamName", Value::String(name)),
            ("min", Value::Float(0.25)),
            ("max", Value::Float(0.75)),
        ],
    )
}

fn colour<'a>(name: &'a str, attachment: &'a str) -> Value<'a> {
    obj(
        "SCharacterCustomizerShaderParamColor",
        vec![
            ("materialParams", material(attachment)),
            ("applyToCurrentFeatureMaterial", Value::Bool(false)),
            ("shaderParamName", Value::String(name)),
        ],
    )
}

fn feature<'a>(
    type_name: &'a str,
    id: &'a str,
    key: &'a str,
    params: Vec<Value<'a>>,
    subs: Vec<Value<'a>>,
    extra: Vec<(&'a str, Value<'a>)>,
) -> Value<'a> {
    let mut fields = vec![
        ("debugName", Value::String(id)),
        ("idString", Value::String(id)),
        ("displayNameLocId", Value::Locale(key)),
        ("devModeOnly", Value::Bool(false)),
        ("shaderParams", Value::Array(params)),
        ("subFeatures", Value::Array(subs)),
    ];
    // An extra field replaces the default of its name.
    fields.retain(|(k, _)| !extra.iter().any(|(e, _)| e == k));
    fields.extend(extra);
    obj(type_name, fields)
}

fn slot(attachment: &str) -> u32 {
    crc32fast::hash(attachment.to_lowercase().as_bytes())
}

#[test]
fn customizer_parameters_become_controls() {
    let sculpt = feature(
        "SCharacterCustomizerFeatureDNA",
        "TestSculpt",
        "@test_sculpt",
        vec![],
        vec![feature(
            "SCharacterCustomizerFeatureShaderEdit",
            "TestSkin",
            "@LOC_EMPTY",
            vec![float("TestAmount", Some("Test_Head"), false), colour("TestTone", "Test_Head")],
            vec![],
            vec![],
        )],
        vec![],
    );
    let dev = feature(
        "SCharacterCustomizerFeatureShaderEdit",
        "TestDev",
        "@test_dev",
        vec![float("TestHidden", Some("Test_Head"), false)],
        vec![],
        vec![("devModeOnly", Value::Bool(true))],
    );
    let dye = feature(
        "SCharacterCustomizerFeatureShaderEdit",
        "TestDye",
        "@test_dye",
        vec![float("TestDyeAmount", None, true)],
        vec![
            feature("SCharacterCustomizerFeatureShaderEdit", "TestDye_A", "@LOC_EMPTY", vec![], vec![], vec![("materialParams", material("Test_A"))]),
            feature("SCharacterCustomizerFeatureShaderEdit", "TestDye_B", "@LOC_EMPTY", vec![], vec![], vec![("materialParams", material("Test_B"))]),
        ],
        vec![],
    );
    let defs = controls_of([&sculpt, &dev, &dye]);
    let ids: Vec<&str> = defs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["TestSkin/TestAmount", "TestSkin/TestTone", "TestDye_A/TestDyeAmount", "TestDye_B/TestDyeAmount"]);
    // A DNA parent's name is not the group's name; the debug name is.
    assert_eq!(defs[0].group_name_key, None);
    assert_eq!(defs[0].group_debug_name, "TestSkin");
    assert_eq!(defs[0].range, Some([0.25, 0.75]));
    assert_eq!(defs[0].slot, slot("Test_Head"));
    assert!(defs[1].colour && defs[1].range.is_none());
    // A per-item control edits each sub-feature's item, in the feature's group.
    assert_eq!(defs[2].slot, slot("Test_A"));
    assert_eq!(defs[3].slot, slot("Test_B"));
    assert_eq!(defs[3].group, "TestDye");
    assert_eq!(defs[3].group_name_key.as_deref(), Some("@test_dye"));
    assert_eq!(defs[3].item.as_deref(), Some("TestDye_B"));
}

fn def(id: &str, slot: u32, parameter: &str) -> ControlDef {
    ControlDef {
        id: id.into(),
        group: "TestGroup".into(),
        group_name_key: None,
        group_debug_name: "TestGroup".into(),
        item: None,
        slot,
        parameter: parameter.into(),
        colour: false,
        range: None,
    }
}

fn chf(slot: u32, colours: &[&str]) -> CustomizedMaterial {
    CustomizedMaterial {
        name: format!("{slot:08x}"),
        slot,
        mtl_path: None,
        applies_to: None,
        submaterials: vec![CustomizedSubmaterial {
            name: "test".into(),
            textures: Default::default(),
            params: Default::default(),
            colors: colours.iter().map(|c| ((*c).to_owned(), [0.5; 4])).collect(),
        }],
    }
}

#[test]
fn linked_slots_and_shared_colour_keys_follow_a_control() {
    // `BodyColor` is a manual CHF colour key: its parameter comes from the
    // checked-in table, so the test takes it from there.
    let skin = starbreaker_common::name_hash::colour_parameter("BodyColor").expect("BodyColor in the manual table");
    let (head, body, hair, scalp) = (1, 2, 3, 4);
    let defs = [def("TestSkin/tone", head, skin), def("TestDye/amount", hair, "TestDyeAmount")];
    let editable = HashMap::from([(
        hair,
        CustomizableMaterial { submaterials: vec![0], additional_flags: String::new(), linked: vec![scalp] },
    )]);
    let customization = [chf(head, &["BodyColor"]), chf(body, &["BodyColor"])];
    let assigned = assign(&defs, &editable, &customization);
    assert_eq!(assigned[&body][skin], "TestSkin/tone");
    assert_eq!(assigned[&scalp]["TestDyeAmount"], "TestDye/amount");
    assert!(!assigned[&body].contains_key("TestDyeAmount"));
}

#[test]
fn the_scene_block_lists_each_control_with_its_targets() {
    let mut float_def = def("TestSkin/amount", 1, "TestAmount");
    float_def.range = Some([0.25, 0.75]);
    let defs = [float_def];
    let mut set = ControlSet::default();
    set.add("TestSkin/amount", "Characters/test/head.mtl", 0, Some("0.5"));
    set.add("TestSkin/amount", "Characters/test/body.mtl", 1, Some("0.125"));
    set.add("TestSkin/amount", "Characters/test/body.mtl", 0, Some("0.125"));
    set.add_pattern("Test Material", "TexSlot9", "TestPattern", "Characters/test/head.mtl", 0);
    let block = set.scene_block(&defs, &HashMap::new());
    assert_eq!(
        block,
        json!([
            {
                "id": "TestSkin/amount", "group": "TestGroup", "group_name": "TestGroup", "input": "TestAmount",
                "type": "float", "value": 0.5, "range": [0.25, 0.75],
                "targets": [
                    {"material": "Characters/test/head.mtl", "submaterials": [0]},
                    {"material": "Characters/test/body.mtl", "submaterials": [1, 0]},
                ],
            },
            {
                "id": "Test Material/TexSlot9", "group": "pattern/Test Material", "group_name": "Test Material",
                "label": "TestPattern",
                "input": "TexSlot9", "type": "pattern", "value": true,
                "targets": [{"material": "Characters/test/head.mtl", "submaterials": [0]}],
            },
        ])
    );
}

#[test]
fn material_text_becomes_a_number_or_a_colour() {
    assert_eq!(parse_value("0.5"), Some(json!(0.5)));
    assert_eq!(parse_value("1,0.5,0"), Some(json!([1.0, 0.5, 0.0])));
    assert_eq!(parse_value("abc"), None);
}

#[test]
fn feature_types_are_each_subtype_of_the_base_in_the_schema() {
    // (name, parent index); a subtype of a subtype counts, the base itself and unrelated types do not.
    let types = [("TestBase", -1), ("TestFeatureA", 0), ("TestOther", -1), ("TestFeatureB", 1), ("TestLeaf", 2)];
    assert_eq!(subtypes_of(&types, "TestBase"), ["TestFeatureA", "TestFeatureB"]);
    assert!(subtypes_of(&types, "TestMissing").is_empty());
    // A parent loop in bad data ends.
    assert!(subtypes_of(&[("TestLoopA", 1), ("TestLoopB", 0)], "TestBase").is_empty());
}
