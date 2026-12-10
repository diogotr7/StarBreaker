//! Tests for the engine light rule in `scene.blend` lamps (WOR-1331):
//! power from `intensity x bulbRadius^2` / plane area, soft size = bulb radius,
//! area rectangle = plane size, `affects_objects = false` lights left out.

use super::*;
use std::f32::consts::PI;

/// Synthetic light; `extra` overrides fields (values are not game data).
fn light(extra: serde_json::Value) -> crate::types::LightInfo {
    let mut value = serde_json::json!({
        "name": "synthetic", "position": [0.0, 0.0, 0.0], "transform_basis": "cryengine_z_up",
        "rotation": [1.0, 0.0, 0.0, 0.0], "direction_sc": [1.0, 0.0, 0.0],
        "color": [1.0, 1.0, 1.0], "light_type": "Omni", "semantic_light_kind": "point",
        "intensity_raw": 0.5, "intensity_unit": "cryengine_authored_intensity",
        "intensity_candela_proxy": 750.0, "intensity": 750.0, "radius": 8.0, "radius_m": 8.0,
        "bulb_radius_m": 0.2, "attenuation_tweak": 1.0, "active_state": "", "states": {},
        "light_style": 0, "affect_gi_mode": null, "plane_width_m": null, "plane_height_m": null,
        "max_shadow_cast_distance_m": null, "plane_softness": null, "fade_min_distance_m": null,
        "fade_max_distance_m": null, "importance": null, "importance_name": null,
        "inner_angle": null, "outer_angle": null, "projector_texture": null
    });
    for (key, field) in extra.as_object().unwrap() {
        value[key] = field.clone();
    }
    serde_json::from_value(value).unwrap()
}

fn extract(lights: Vec<crate::types::LightInfo>) -> Vec<ExtractedLight> {
    let interiors = LoadedInteriors {
        unique_cgfs: Vec::new(),
        containers: vec![super::super::interiors::InteriorContainerData {
            name: "room".to_string(),
            parent_entity_name: None,
            parent_node_name: None,
            container_transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
            placements: Vec::new(),
            lights,
            room_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            palette: None,
            proximity_sensors: Vec::new(),
        }],
    };
    extract_lights_from_interiors(&interiors).unwrap()
}

#[test]
fn point_power_is_four_pi_squared_intensity_bulb_radius_squared() {
    let out = extract(vec![light(serde_json::json!({"attenuation_tweak": 0.5}))]);
    let expected_factor = 4.0 * PI * PI * 0.2 * 0.2 / 0.25;
    assert!((out[0].energy_watts - 0.5 * expected_factor).abs() < 1e-4, "{}", out[0].energy_watts);
    assert_eq!(out[0].power_per_intensity, Some(expected_factor));
    assert_eq!(out[0].radius, 0.2, "soft size is the bulb radius");
    assert_eq!(out[0].cutoff_distance, 8.0);
}

#[test]
fn area_power_is_pi_squared_intensity_plane_area_and_size_is_the_plane() {
    let out = extract(vec![light(serde_json::json!({
        "light_type": "Planar", "semantic_light_kind": "area",
        "plane_width_m": 1.5, "plane_height_m": 0.25}))]);
    let expected_factor = PI * PI * 1.5 * 0.25;
    assert!((out[0].energy_watts - 0.5 * expected_factor).abs() < 1e-4, "{}", out[0].energy_watts);
    assert_eq!((out[0].radius, out[0].area_size_y), (1.5, 0.25));
}

#[test]
fn ambient_light_keeps_its_legacy_power() {
    let out = extract(vec![light(serde_json::json!({
        "light_type": "Ambient", "semantic_light_kind": "ambient_proxy"}))]);
    assert_eq!(out[0].power_per_intensity, None);
    assert!((out[0].energy_watts - 750.0 * 4.0 * PI / 683.0).abs() < 1e-3);
}

#[test]
fn light_that_does_not_affect_objects_is_left_out() {
    let out = extract(vec![
        light(serde_json::json!({"name": "glow", "affects_objects": false})),
        light(serde_json::json!({"name": "lit", "affects_objects": true})),
        light(serde_json::json!({"name": "old_package"})),
    ]);
    let names: Vec<_> = out.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["lit", "old_package"]);
}

#[test]
fn area_lamp_block_is_a_rectangle_of_the_plane_size() {
    let mut data = build_lamp("area", 4, [1.0; 3], 1.0, 1.5, 8.0, 0.0, 0.0, 0.0, false);
    starbreaker_blend::set_lamp_area_rectangle(&mut data, 1.5, 0.25);
    let f = |o: usize| f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    assert_eq!(i16::from_le_bytes([data[460], data[461]]), 1, "RECTANGLE");
    assert_eq!((f(464), f(468)), (1.5, 0.25));
    assert!((f(476) - PI).abs() < 1e-6, "spread 180 degrees");
}
