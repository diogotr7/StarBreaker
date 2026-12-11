//! Tests of the rigid item rule: the port's mount, the helper choice for the
//! wearer, and the item root that puts the item's helper on the port place.

use super::*;

fn obj<'a>(type_name: &'a str, fields: Vec<(&'a str, Value<'a>)>) -> Value<'a> {
    Value::Object { type_name, fields, record_id: None }
}
fn vec3<'a>(x: f32, y: f32, z: f32) -> Value<'a> {
    obj("Vec3", vec![("x", Value::Float(x)), ("y", Value::Float(y)), ("z", Value::Float(z))])
}
/// A synthetic helper: bone `bone`, offset `pos` / `rot` (degrees), item helper `item`.
fn helper<'a>(bone: &'a str, pos: [f32; 3], rot: [f32; 3], item: &'a str) -> Value<'a> {
    obj(
        "SItemPortDefHelper",
        vec![
            ("Name", Value::String(bone)),
            ("ItemOffsetHelperName", Value::String(item)),
            ("Offset", obj("QuatT", vec![("Position", vec3(pos[0], pos[1], pos[2])), ("Rotation", vec3(rot[0], rot[1], rot[2]))])),
        ],
    )
}
fn node<'a>(tags: &'a str, helper: Value<'a>, subs: Vec<Value<'a>>) -> Value<'a> {
    obj("SItemPortDefHelperNode", vec![("Tags", Value::String(tags)), ("Helper", helper), ("SubHelpers", Value::Array(subs))])
}
fn port<'a>(attachment: &'a str, helper: Value<'a>) -> Value<'a> {
    obj("SItemPortDef", vec![("Name", Value::String("slot")), ("AttachmentImplementation", obj(attachment, vec![("Helper", helper)]))])
}

#[test]
fn a_bone_port_mounts_on_its_bone_with_its_offset_and_item_helper() {
    let p = port(BONE_ATTACHMENT, node("", helper("joint", [1.0, 2.0, 3.0], [0.0, 0.0, 90.0], "anchor"), vec![]));
    let m = mount(&p, &["Male".into()]).expect("bone port");
    assert_eq!((m.port.as_str(), m.bone.as_str(), m.item_helper.as_str()), ("slot", "joint", "anchor"));
    let x = m.offset.transform_point3(Vec3::X);
    assert!((x - Vec3::new(1.0, 3.0, 3.0)).length() < 1e-5, "{x}");
}

#[test]
fn skin_ports_have_no_mount() {
    let p = port("SItemPortDefAttachmentImplementationSkin", node("", helper("Spine1", [0.0; 3], [0.0; 3], ""), vec![]));
    assert!(mount(&p, &[]).is_none());
}

/// A sub-helper applies when the wearer has all its tags (`Female`).
#[test]
fn the_helper_follows_the_wearer_tags() {
    let p = port(
        BONE_ATTACHMENT,
        node("", helper("joint", [0.0; 3], [0.0; 3], "anchor"), vec![node("Female", helper("other", [0.0; 3], [0.0; 3], "other_anchor"), vec![])]),
    );
    assert_eq!(mount(&p, &["Male".into()]).unwrap().bone, "joint");
    let f = mount(&p, &["female".into()]).unwrap();
    assert_eq!((f.bone.as_str(), f.item_helper.as_str()), ("other", "other_anchor"));
}

/// A sub-helper with no tags selects nothing: the legs' `medPen_attach_2`
/// has two blank ones (no tags, no bone) before any tagged one, and the
/// port's own helper must stay (C0 spike, WOR-1436 section 2.5).
#[test]
fn a_sub_helper_with_no_tags_is_never_chosen() {
    let blank = || node("", helper("", [0.0; 3], [0.0; 3], ""), vec![]);
    let p = port(BONE_ATTACHMENT, node("", helper("joint", [0.0; 3], [0.0; 3], "anchor"), vec![blank(), blank()]));
    let m = mount(&p, &["Male".into()]).unwrap();
    assert_eq!((m.bone.as_str(), m.item_helper.as_str()), ("joint", "anchor"));
}

/// The item's own tags select a sub-helper too: a `shouldered` rifle on the
/// back port takes the `shouldered` helper, another rifle the port's.
#[test]
fn the_helper_follows_the_item_tags() {
    let p = port(
        BONE_ATTACHMENT,
        node("", helper("joint", [0.0; 3], [0.0; 3], "left"), vec![node("shouldered", helper("high", [0.0; 3], [0.0; 3], "left"), vec![])]),
    );
    assert_eq!(mount(&p, &["Male".into(), "Rifle".into()]).unwrap().bone, "joint");
    assert_eq!(mount(&p, &["Male".into(), "Shouldered".into()]).unwrap().bone, "high");
}

/// The item root puts the item's helper exactly on the port place.
#[test]
fn the_item_helper_lands_on_the_port_place() {
    let offset = offset_matrix(Vec3::new(0.1, -0.2, 0.3), Vec3::new(10.0, 20.0, 30.0));
    let helper = Mat4::from_rotation_translation(Quat::from_rotation_z(0.7), Vec3::new(0.0, 0.25, 0.4));
    let place = item_root(offset, Some(helper)) * helper;
    assert!(place.abs_diff_eq(offset, 1e-5), "{place} vs {offset}");
    assert_eq!(item_root(offset, None), offset);
}

#[test]
fn row_major_3x4_is_read_as_rotation_and_translation() {
    let m = mat4_from_rows(&[[0.0, -1.0, 0.0, 5.0], [1.0, 0.0, 0.0, 6.0], [0.0, 0.0, 1.0, 7.0]]);
    assert!((m.transform_point3(Vec3::X) - Vec3::new(5.0, 7.0, 7.0)).length() < 1e-6);
}
