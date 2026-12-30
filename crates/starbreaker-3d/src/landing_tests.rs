//! Tests for `landing`: `root_entity.landing` from a synthetic `VehicleComponentParams` value.
use super::*;

fn obj<'a>(type_name: &'a str, fields: Vec<(&'a str, Value<'a>)>) -> Value<'a> {
    Value::Object { type_name, fields, record_id: None }
}

fn vec3<'a>(type_name: &'a str, x: f32, y: f32, z: f32) -> Value<'a> {
    obj(type_name, vec![("x", Value::Float(x)), ("y", Value::Float(y)), ("z", Value::Float(z))])
}

#[test]
fn attitude_offset_and_gear_springs_are_carried() {
    let spring = obj("VehicleLandingGearSpring", vec![
        ("followBoneAnimation", Value::Bool(false)),
        ("lengthMax", Value::Float(4.5)),
        ("lengthMin", Value::Float(3.5)),
        ("lengthTarget", Value::Float(4.0)),
        ("offset", vec3("Vec3", 0.0, 0.0, 0.0)),
        ("rotationalOffset", vec3("Vec3", -10.0, 0.0, 0.0)),
        ("springBone", Value::String("springbone_test")),
    ]);
    let gears = vec![
        obj("VehicleLandingGear", vec![
            ("bone", Value::String("hardpoint_test_a")),
            ("scopeContext", Value::String("TestLeg")),
            ("vehicleScopeContext", Value::String("TestHull")),
            ("alwaysVisible", Value::Bool(false)),
            ("spring", spring),
            ("geometry", obj("GlobalResourceGeometry", vec![
                ("path", Value::String("Objects/Test/test_gear.skin")),
            ])),
        ]),
        obj("VehicleLandingGear", vec![("bone", Value::String("hardpoint_test_b")), ("spring", Value::Null)]),
        Value::Null,
    ];
    let params = obj("VehicleComponentParams", vec![
        ("landingRotationOffset", vec3("Ang3", 10.0, 0.0, 0.0)),
        ("landingOffset", vec3("Vec3", 0.0, 0.0, -2.0)),
        ("landingSystem", obj("VehicleLandingGearSystem", vec![
            ("fragment", Value::String("TestGear")),
            ("fragmentDeploy", Value::String("TestDeploy")),
            ("fragmentRetract", Value::String("TestRetract")),
            ("fragmentCompress", Value::String("TestCompress")),
            ("gears", Value::Array(gears)),
        ])),
    ]);
    let landing = landing_json(&params);
    assert_eq!(landing["rotation_offset_deg"], json!([10.0, 0.0, 0.0]));
    assert_eq!(landing["offset"], json!([0.0, 0.0, -2.0]));
    assert_eq!(landing["fragment"], "TestGear");
    assert_eq!(landing["deploy_tag"], "TestDeploy");
    assert_eq!(landing["retract_tag"], "TestRetract");
    assert_eq!(landing["compress_tag"], "TestCompress");
    let gear = &landing["gears"][0];
    assert_eq!(gear["index"], 0);
    assert_eq!(gear["authored_geometry_path"], "Objects/Test/test_gear.skin");
    assert_eq!(gear["attachment_kind"], "external");
    assert_eq!(landing["gears"][1]["attachment_kind"], "none");
    assert_eq!(landing["gears"][2]["attachment_kind"], "unused");
    assert_eq!(gear["scope_context"], "TestLeg");
    assert_eq!(gear["vehicle_scope_context"], "TestHull");
    assert_eq!(gear["always_visible"], false);
    assert_eq!(gear["bone"], "hardpoint_test_a");
    assert_eq!(gear["spring"]["bone"], "springbone_test");
    assert_eq!(gear["spring"]["follow_bone_animation"], false);
    assert_eq!(gear["spring"]["length_target"], 4.0);
    assert_eq!(gear["spring"]["length_min"], 3.5);
    assert_eq!(gear["spring"]["length_max"], 4.5);
    assert_eq!(gear["spring"]["rotational_offset_deg"], json!([-10.0, 0.0, 0.0]));
    assert_eq!(landing["gears"][1]["spring"], Json::Null);
}

#[test]
fn no_landing_system_means_no_gears_and_empty_spring_bone_is_null() {
    let params = obj("VehicleComponentParams", vec![
        ("landingRotationOffset", vec3("Ang3", 0.0, 0.0, 0.0)),
        ("landingOffset", vec3("Vec3", 0.0, 0.0, 0.0)),
        ("landingSystem", Value::Null),
    ]);
    let landing = landing_json(&params);
    assert_eq!(landing["gears"], json!([]));
    assert_eq!(landing["offset"], json!([0.0, 0.0, 0.0]));
    assert_eq!(text(Some(&Value::String(""))), Json::Null);
}
