//! Tests of the decals in `scene.blend` (`relief_hosts`): which slots get a copy of their host.

use serde_json::{json, Value};

use super::tests_scene_materials::{finished, fixed_groups, instance, record, scene_blend, slot, slot_materials, text_with, SIDECAR};
use super::*;

const POM: &str = "PARALLAX_OCCLUSION_MAPPING";

/// A `MeshDecal` with parallax and no colour of its own.
pub(super) fn relief() -> Value {
    let mut relief = record("relief", 2);
    relief["shader_family"] = json!("MeshDecal");
    relief["texture_slots"] = json!([{"slot": "TexSlot1", "role": "base_color"}]);
    relief["decoded_feature_flags"] = json!({"has_parallax_occlusion_mapping": true, "tokens": [POM]});
    relief
}

/// The hull, the relief, and the relief again in the split slot over the hull.
fn hull() -> LinkedMeshInstance {
    let split = BlendMaterialSlot { host_slot: Some(0), ..slot("relief", 2) };
    instance(vec![slot("hull", 1), slot("relief", 2), split])
}

fn hull_record(changes: &[(&str, Value)]) -> Value {
    let mut hull = record("hull", 1);
    hull["shader_family"] = json!("HardSurface");
    for (field, value) in changes {
        hull[*field] = value.clone();
    }
    hull
}

fn slots(hull: Value, relief: Value) -> Vec<String> {
    slot_materials(&scene_blend(vec![hull, relief], &[self::hull()])).remove(0)
}

#[test]
fn a_relief_over_a_solid_surface_draws_in_a_copy_of_it() {
    let second = LinkedMeshInstance { name: "Second".into(), ..hull() };
    let bytes = scene_blend(vec![hull_record(&[]), relief()], &[hull(), second]);
    let slots = slot_materials(&bytes);
    assert_eq!(slots[0][..2], ["seat:hull", "seat:relief"]);
    let copy = &slots[0][2];
    let key = copy.strip_prefix("seat:relief__host_relief_").expect(copy);
    assert!(key.len() == 8 && key.bytes().all(|byte| byte.is_ascii_hexdigit()), "{key}");
    assert_eq!(slots[1], slots[0], "one copy for each pair");
    assert_eq!(finished(&bytes).len(), 3);

    assert_eq!(text_with(&bytes, "relief_pom_multiply_v1").as_deref(), Some("relief_pom_multiply_v1"));
    assert_eq!(text_with(&bytes, "relief_pom_host_v2").as_deref(), Some("relief_pom_host_v2"));
    assert_eq!(text_with(&bytes, "decal_host_variant:").unwrap().len(), "decal_host_variant:".len() + 32);
    let report = r#"{"fallbacks": [], "missing_data": {}, "missing_data_examples": {}, "translated": 2}"#;
    assert_eq!(text_with(&bytes, "\"translated\":").as_deref(), Some(report), "the add-on does not count a copy");
    let groups = fixed_groups(&bytes);
    for group in ["StarBreaker Runtime Decal Card Edge", "StarBreaker Runtime Shadowless Wrapper"] {
        assert!(groups.iter().any(|name| name == group), "{group} is not in {groups:?}");
    }
}

/// The relief stays a multiply of what is below it.
#[test]
fn a_relief_over_no_solid_surface_keeps_its_multiply() {
    for change in [
        ("shader_family", json!("GlassPBR")),
        ("shader_family", json!("NoDraw")),
        ("shader_family", json!("Illum")), // with no `Opacity` it blends
        ("shader_graph", Value::Null),     // the add-on builds the host and then binds the decal
    ] {
        assert_eq!(slots(hull_record(std::slice::from_ref(&change)), relief())[1..], ["seat:relief", "seat:relief"], "{change:?}");
    }
    let mut missing = hull_record(&[("missing_data", json!({"cause": "retired"}))]);
    missing.as_object_mut().unwrap().remove("shader_graph");
    assert_eq!(slots(missing, relief())[1..], ["seat:relief", "seat:relief"]);
}

/// A decal that shows more than a relief takes the colour of its host from the add-on.
#[test]
fn a_visible_decal_gets_no_copy() {
    let mut visible = relief();
    visible["decoded_feature_flags"]["tokens"] = json!([POM, "DISABLE_ALPHA_BLEND"]);
    let bytes = scene_blend(vec![hull_record(&[]), visible], &[hull()]);
    assert_eq!(slot_materials(&bytes)[0], ["seat:hull", "seat:relief", "seat:relief"]);
    assert_eq!(text_with(&bytes, "relief_pom_"), None);
}

/// Its texture comes at run time, and the export has none (`hidden_when_untranslated`).
#[test]
fn an_inactive_decal_with_no_source_draws_nothing() {
    let mut decal = relief();
    decal["activation_state"] = json!({"state": "inactive", "reason": "missing_base_color_texture"});
    let slots = || [instance(vec![slot("relief", 2)])];
    let with_source = scene_blend(vec![decal.clone()], &slots());
    assert!(!fixed_groups(&with_source).contains(&"StarBreaker Runtime NoDraw".to_string()));

    let mut no_graph = decal.clone();
    no_graph["shader_graph"] = Value::Null;
    let mut no_palette_decal = decal;
    no_palette_decal["shader_graph"]["textures"]["Mask"] = json!("$TintPaletteDecal");
    for record in [no_graph, no_palette_decal] {
        let bytes = scene_blend(vec![record], &slots());
        assert_eq!(finished(&bytes), ["seat:relief"]);
        assert_eq!(fixed_groups(&bytes), ["StarBreaker Runtime NoDraw"]);
        assert_eq!(text_with(&bytes, "decal_stencil").as_deref(), Some("decal_stencil"));
        assert!(text_with(&bytes, "runtime_material_").unwrap().contains(SIDECAR));
    }
}
