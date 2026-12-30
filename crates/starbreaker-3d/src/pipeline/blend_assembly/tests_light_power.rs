//! Tests for the engine light rule in `scene.blend` lamps (WOR-1331, WOR-1733):
//! power from the intensity alone (the engine uploads `I / rb_gpu^2`), the window on
//! the engine's bulb radius `rb_gpu`, soft size = bulb radius,
//! area rectangle = plane size, `affects_objects = false` and Ambient lights left out;
//! the Cycles window (punctual and Planar), the Planar spot cone (WOR-2108) and the
//! light clip box (WOR-1517).

use super::*;
use std::f32::consts::PI;
use starbreaker_blend::{LightWindow, PlanarCone, PlanarWindow};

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
        "fade_max_distance_m": null, "fade_min_fade_m": null, "fade_max_fade_m": null, "importance": null, "importance_name": null,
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
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            palette: None,
            proximity_sensors: Vec::new(),
        }],
    };
    extract_lights_from_interiors(&interiors).unwrap()
}

#[test]
fn point_power_is_four_pi_squared_intensity_independent_of_bulb() {
    // The engine uploads `C = I colour / rb_gpu^2` (WOR-1733 capture), so with `t = 1` the
    // light `C rb_gpu^2 / d^2 = I / d^2` does not depend on the bulb radius.
    let out = extract(vec![
        light(serde_json::json!({"name": "small"})),
        light(serde_json::json!({"name": "big", "bulb_radius_m": 0.6})),
    ]);
    let expected_factor = 4.0 * PI * PI;
    for lamp in &out {
        assert!((lamp.energy_watts - 0.5 * expected_factor).abs() < 1e-3, "{} {}", lamp.name, lamp.energy_watts);
        assert_eq!(lamp.power_per_intensity, Some(expected_factor));
    }
    assert_eq!(out[0].radius, 0.2, "soft size is the authored bulb radius");
    assert_eq!(out[0].cutoff_distance, 8.0);
}

#[test]
fn area_power_is_pi_squared_intensity_plane_area_over_engine_radius_squared() {
    // Planar: `rb_gpu = (w + h) / 4`, so the power is `pi^2 w h / rb_gpu^2`.
    let out = extract(vec![light(serde_json::json!({
        "light_type": "Planar", "semantic_light_kind": "area",
        "plane_width_m": 1.5, "plane_height_m": 0.25}))]);
    let rb_gpu = (1.5 + 0.25) / 4.0;
    let expected_factor = PI * PI * 1.5 * 0.25 / (rb_gpu * rb_gpu);
    assert!((out[0].energy_watts - 0.5 * expected_factor).abs() < 1e-3, "{}", out[0].energy_watts);
    assert_eq!((out[0].radius, out[0].area_size_y), (1.5, 0.25));
}

#[test]
fn window_uses_the_engine_bulb_radius() {
    // Omni: max(rb, 0.002); Projector: max(rb, 0.002) / tan(outer half-angle).
    let out = extract(vec![
        light(serde_json::json!({"name": "led", "bulb_radius_m": 0.00035})),
        light(serde_json::json!({"name": "spot", "light_type": "Projector", "semantic_light_kind": "spot",
            "inner_angle": 20.0, "outer_angle": 30.0})),
        light(serde_json::json!({"name": "spot_led", "light_type": "Projector", "semantic_light_kind": "spot",
            "bulb_radius_m": 0.0, "inner_angle": 20.0, "outer_angle": 45.0})),
    ]);
    let rb = |name: &str| match out.iter().find(|l| l.name == name).unwrap().window {
        Some(LightDistance::Punctual(w)) => w.bulb_radius_m,
        other => panic!("{name}: {other:?}"),
    };
    assert!((rb("led") - 0.002).abs() < 1e-7);
    assert!((rb("spot") - 0.2 / 30.0_f32.to_radians().tan()).abs() < 1e-5);
    assert!((rb("spot_led") - 0.002).abs() < 1e-6);
    let spot = out.iter().find(|l| l.name == "spot").unwrap();
    assert_eq!(spot.radius, 0.2, "the soft size keeps the authored bulb radius");
}

#[test]
fn wide_light_has_the_engines_largest_half_angle() {
    // The engine's light node stores `min(FOV / 2, 87.5)` degrees, for each light type, and
    // takes the bulb radius, the projector matrix and the Planar cone from it (WOR-4185).
    let widest = 87.5_f32.to_radians();
    for outer in [88.0, 90.0, 120.0] {
        let out = extract(vec![
            light(serde_json::json!({"name": "spot", "light_type": "Projector", "semantic_light_kind": "spot",
                "attenuation_tweak": 0.01, "bulb_radius_m": 0.1, "radius": 30.0, "radius_m": 30.0,
                "inner_angle": outer * 0.8, "outer_angle": outer})),
            light(serde_json::json!({"name": "panel", "light_type": "Planar", "semantic_light_kind": "area",
                "plane_width_m": 1.5, "plane_height_m": 0.25, "outer_angle": outer})),
        ]);
        let (spot, panel) = (&out[0], &out[1]);
        let Some(LightDistance::Punctual(window)) = spot.window else { panic!("{outer}: no window") };
        assert!((window.bulb_radius_m - 0.1 / widest.tan()).abs() < 1e-7, "{outer}: {}", window.bulb_radius_m);
        for d in [3.0, 20.0, 27.0, 31.0] {
            let blender = spot.energy_watts * window.strength(d) / (4.0 * PI * PI * d * d);
            let engine = engine_light(0.5, 0.1 / widest.tan(), 0.01, 30.0, d);
            assert!((blender - engine).abs() <= 1e-4 * engine, "{outer} d={d}: {blender} for {engine}");
        }
        assert_eq!(window.strength(30.0), 0.0, "{outer}: no light from the light radius on");
        // The gobo lookup divides by tan(spot_size / 2), so it needs the same angle.
        assert!((spot.spot_size - 2.0 * widest).abs() < 1e-6, "{outer}: {}", spot.spot_size);
        assert!((spot.spot_blend - 0.2).abs() < 1e-6, "{outer}: {}", spot.spot_blend);
        let Some(LightDistance::Planar(PlanarWindow { cone: Some(cone), .. })) = panel.window else { panic!("{outer}: no cone") };
        assert!((cone.cos_outer - widest.cos()).abs() < 1e-7, "{outer}: {}", cone.cos_outer);
    }
}

#[test]
fn ambient_light_is_left_out() {
    // An engine Ambient light adds no light of its own: it scales the ambient
    // (probe) term inside its radius (`TiledLight_LightCallback_Forward`,
    // `ambientAcc *= lerp(1, colour, attenuation)`). A Blender lamp would add light
    // (rule section 1, "Ambient lights"; WOR-1448).
    let out = extract(vec![
        light(serde_json::json!({"name": "fill", "light_type": "Ambient", "semantic_light_kind": "ambient_proxy"})),
        light(serde_json::json!({"name": "proxy_only", "semantic_light_kind": "ambient_proxy"})),
        light(serde_json::json!({"name": "lit"})),
    ]);
    let names: Vec<_> = out.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["lit"]);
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

#[test]
fn punctual_and_planar_lamps_get_the_cycles_window_a_sun_does_not() {
    let out = extract(vec![
        light(serde_json::json!({"name": "omni", "attenuation_tweak": 0.5})),
        light(serde_json::json!({"name": "spot", "light_type": "Projector", "semantic_light_kind": "spot",
            "inner_angle": 20.0, "outer_angle": 30.0})),
        light(serde_json::json!({"name": "spot_no_angle", "light_type": "Projector", "semantic_light_kind": "spot"})),
        light(serde_json::json!({"name": "sun", "light_type": "Sun", "semantic_light_kind": "sun"})),
        light(serde_json::json!({"name": "panel", "light_type": "Planar", "semantic_light_kind": "area",
            "plane_width_m": 1.0, "plane_height_m": 1.0})),
        light(serde_json::json!({"name": "panel_cone", "light_type": "Planar", "semantic_light_kind": "area",
            "plane_width_m": 1.5, "plane_height_m": 0.25, "outer_angle": 40.0})),
    ]);
    let window = |name: &str| out.iter().find(|l| l.name == name).unwrap().window;
    assert_eq!(
        window("omni"),
        Some(LightDistance::Punctual(LightWindow {
            bulb_radius_m: 0.2,
            attenuation_tweak: 0.5,
            radius_m: 8.0,
            fade_fraction: 0.2
        }))
    );
    assert!(matches!(window("spot"), Some(LightDistance::Punctual(_))));
    // rb_gpu of a projector needs its angle: no window without one.
    assert_eq!(window("spot_no_angle"), None);
    // The engine fades Planar lights at lightRadius too (WOR-1517).
    assert_eq!(window("panel"), Some(LightDistance::Planar(PlanarWindow { radius_m: 8.0, fade_fraction: 0.2, cone: None })));
    // A Planar light with a projector FOV has the engine's spot cone too (WOR-2108).
    assert_eq!(
        window("panel_cone"),
        Some(LightDistance::Planar(PlanarWindow {
            radius_m: 8.0,
            fade_fraction: 0.2,
            cone: Some(PlanarCone { cos_outer: 40f32.to_radians().cos(), half_size: [0.75, 0.125] }),
        }))
    );
    assert_eq!(window("sun"), None);
}

#[test]
fn planar_window_is_the_forced_fade_alone() {
    let w = PlanarWindow { radius_m: 10.0, fade_fraction: 0.2, cone: None };
    assert_eq!(w.strength(5.0), 1.0);
    assert!((w.strength(9.0) - 0.25).abs() < 1e-5);
    assert_eq!(w.strength(10.5), 0.0);
}

/// The engine's box factor of a point `q` in the light's frame (SC axes).
fn engine_box_factor(b: &crate::types::LightClipBox, q: glam::DVec3) -> f64 {
    let edges = glam::DMat3::from_cols_array_2d(&b.axes);
    let u = edges.inverse() * (q - glam::DVec3::from_array(b.origin));
    let mut product = 1.0;
    for k in 0..3 {
        let low = (u[k] / f64::from(b.fade_min[k])).clamp(0.0, 1.0);
        let high = ((1.0 - u[k]) / (1.0 - f64::from(b.fade_max[k]))).clamp(0.0, 1.0);
        product *= low * high;
    }
    product * product
}

#[test]
fn clip_box_in_the_lamp_frame_matches_the_engine_box_through_the_lamp_transform() {
    // Synthetic box and turned light (not game data).
    let clip_box = crate::types::LightClipBox {
        origin: [-2.0, -10.0, -1.0],
        axes: [[4.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 1.0, 6.0]],
        fade_min: [0.1, 0.2, 0.25],
        fade_max: [0.9, 0.8, 0.5],
    };
    let rotation = glam::DQuat::from_euler(glam::EulerRot::ZYX, 0.7, -0.3, 1.1);
    let rotation_sc = [rotation.w, rotation.x, rotation.y, rotation.z];
    let position_sc = [3.0, -4.0, 5.0];
    let mut info = light(serde_json::json!({"name": "boxed", "position": position_sc, "rotation": rotation_sc}));
    info.clip_box = Some(clip_box);
    let lamp = extract(vec![info]).remove(0);
    let lamp_box = lamp.clip_box.expect("an active box gives the lamp a box");

    // World point of a light-frame point, then the lamp frame from the lamp's own
    // Blender transform.
    let lamp_rotation = glam::Quat::from_xyzw(
        lamp.rotation_blend[1], lamp.rotation_blend[2], lamp.rotation_blend[3], lamp.rotation_blend[0],
    );
    let lamp_position = glam::Vec3::from_array(lamp.position_blend);
    for q in [[0.0, 0.0, 0.0], [0.5, -1.0, 1.0], [-1.85, 9.0, 3.0], [1.9, 0.0, 4.5], [0.0, 0.0, 5.5], [3.0, 0.0, 0.0]] {
        let q = glam::DVec3::from_array(q);
        let world_sc = glam::DVec3::from_array(position_sc) + rotation * q;
        let world = glam::Vec3::from_array(convert_position_sc_to_blender(world_sc.to_array()));
        let p_lamp = lamp_rotation.inverse() * (world - lamp_position);
        let (got, want) = (lamp_box.factor(p_lamp.to_array()), engine_box_factor(&clip_box, q));
        assert!((f64::from(got) - want).abs() < 1e-4, "q {q:?}: lamp {got}, engine {want}");
    }
}

#[test]
fn scene_blend_lamp_with_a_clip_box_multiplies_the_box_into_the_strength() {
    let mut info = light(serde_json::json!({"name": "boxed"}));
    info.clip_box = Some(crate::types::LightClipBox {
        origin: [-1.0, -1.0, -1.0],
        axes: [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]],
        fade_min: [0.1; 3],
        fade_max: [0.9; 3],
    });
    let lamp = extract(vec![info]).remove(0);
    let bytes = create_scene_blend_package_with_instances("Synthetic", "Synthetic", &[], &[lamp], &HashMap::new()).unwrap();
    let (nodes, links) = lamp_tree(&bytes);
    let count = |idname: &str| nodes.iter().filter(|n| n.0 == idname).count();
    assert_eq!(
        [count("ShaderNodeTexCoord"), count("ShaderNodeNewGeometry"), count("ShaderNodeVectorTransform")],
        [1, 1, 1]
    );
    // Scale, add, the window's centre distance, subtract and three dot products.
    assert_eq!(count("ShaderNodeVectorMath"), 7);
    assert!(links.iter().any(|l| l.0 == "ShaderNodeTexCoord" && l.1 == "Object"), "{links:?}");
    assert!(links.iter().any(|l| l.0 == "ShaderNodeNewGeometry" && l.1 == "Incoming"), "{links:?}");
    let into_strength: Vec<_> = links.iter().filter(|l| l.2 == "ShaderNodeEmission" && l.3 == "Strength").collect();
    assert_eq!(into_strength.len(), 1, "{links:?}");
    if let Ok(path) = std::env::var("SB_LIGHT_CLIP_BOX_PROBE_BLEND") {
        std::fs::write(path, &bytes).unwrap();
    }
}

#[test]
fn window_strength_is_the_engine_distance_terms_over_the_lamp_power() {
    let w = LightWindow { bulb_radius_m: 0.2, attenuation_tweak: 1.0, radius_m: 8.0, fade_fraction: 0.2 };
    // t = 1, rb < d < 0.8 R: phys * (d / rb)^2 = 1 and fade = 1.
    assert!((w.strength(4.0) - 1.0).abs() < 1e-5);
    // 0.8 R < d < R: the fade alone, ((1 - d/R) / f)^2 = 0.25 at d = 0.9 R.
    assert!((w.strength(7.2) - 0.25).abs() < 1e-4);
    assert_eq!(w.strength(8.5), 0.0);
    // t != 1 is exact for d > rb: phys = (1 + t (d/rb - 1))^-2.
    let t = LightWindow { attenuation_tweak: 0.5, ..w };
    let d = 2.0_f32;
    let engine = 1.0 / (1.0 + 0.5 * (d / 0.2 - 1.0)).powi(2);
    // The lamp power matches at R = 8 = 40 rb: n = (R/rb) sqrt(phys(R)) = 40 / 20.5.
    let n = 40.0_f32 / 20.5;
    assert!((t.strength(d) * n * n * 0.2 * 0.2 / (d * d) - engine).abs() < 1e-6);
}

/// Node idnames, Math operations and the identifier of the Emission input the
/// last Math node feeds, read back from a written `scene.blend`.
fn lamp_tree(bytes: &[u8]) -> (Vec<(String, i16, i16)>, Vec<(String, String, String, String)>) {
    use super::tests_5a_scene_blend::{cstr_at, parse_blend_blocks};
    let blocks = parse_blend_blocks(bytes);
    let mut node_names = HashMap::new();
    let mut nodes = Vec::new();
    for b in blocks.iter().filter(|b| b.sdna == starbreaker_blend::SDNA_IDX_BNODE) {
        let idname = cstr_at(b.data, 0x78, 64).to_string();
        let c = |o: usize| i16::from_le_bytes([b.data[o], b.data[o + 1]]);
        node_names.insert(b.old_ptr, idname.clone());
        nodes.push((idname, c(0xc4), c(0xc6)));
    }
    let sockets: HashMap<u64, String> = blocks
        .iter()
        .filter(|b| b.sdna == starbreaker_blend::SDNA_IDX_BNODE_SOCKET)
        .map(|b| (b.old_ptr, cstr_at(b.data, 0x18, 64).to_string()))
        .collect();
    let p = |data: &[u8], o: usize| u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    let links = blocks
        .iter()
        .filter(|b| b.sdna == starbreaker_blend::SDNA_IDX_BNODE_LINK)
        .map(|b| {
            (
                node_names[&p(b.data, 16)].clone(),
                sockets[&p(b.data, 32)].clone(),
                node_names[&p(b.data, 24)].clone(),
                sockets[&p(b.data, 40)].clone(),
            )
        })
        .collect();
    (nodes, links)
}

#[test]
fn scene_blend_lamp_writes_the_window_into_the_emission_strength() {
    let mut spot = extract(vec![light(serde_json::json!({
        "name": "spot", "light_type": "Projector", "semantic_light_kind": "spot",
        "inner_angle": 20.0, "outer_angle": 30.0}))])
    .remove(0);
    spot.gobo_path = Some("Data/Textures/lights/synthetic.dds".to_string());
    let projector_paths = HashMap::from([("spot".to_string(), "Data/Textures/lights/synthetic_TEX0.png".to_string())]);
    let bytes =
        create_scene_blend_package_with_instances("Synthetic", "Synthetic", &[], &[spot], &projector_paths).unwrap();
    let (nodes, links) = lamp_tree(&bytes);

    let count = |idname: &str| nodes.iter().filter(|n| n.0 == idname).count();
    // One Light Path, for the shaded point the gobo lookup and the window share.
    assert_eq!(count("ShaderNodeLightPath"), 1);
    // 8 window nodes and 5 of the gobo projection (depth, 2 x (divide, + 0.5)).
    assert_eq!(count("ShaderNodeMath"), 13);
    assert_eq!((count("ShaderNodeEmission"), count("ShaderNodeTexImage")), (1, 1));
    // One clamped MULTIPLY_ADD (36): the fade window.
    assert_eq!(nodes.iter().filter(|n| n.0 == "ShaderNodeMath" && n.2 == 1).map(|n| n.1).collect::<Vec<_>>(), [36]);

    let into_emission: Vec<_> = links.iter().filter(|l| l.2 == "ShaderNodeEmission").collect();
    assert!(into_emission.iter().any(|l| l.0 == "ShaderNodeMath" && l.3 == "Strength"), "{links:?}");
    assert!(into_emission.iter().any(|l| l.0 == "ShaderNodeTexImage" && l.3 == "Color"), "{links:?}");
    // Ray Length only scales the incoming vector to the shaded point; the window reads
    // the centre distance, length(point) (Vector Math LENGTH = 9), at its 3 inputs (WOR-1611).
    let ray_length_uses = links.iter().filter(|l| l.0 == "ShaderNodeLightPath" && l.1 == "Ray Length").count();
    assert_eq!(ray_length_uses, 1);
    assert_eq!(nodes.iter().filter(|n| n.0 == "ShaderNodeVectorMath" && n.1 == 9).count(), 1);
    let from_length = links.iter().filter(|l| l.0 == "ShaderNodeVectorMath" && l.1 == "Value" && l.2 == "ShaderNodeMath");
    assert_eq!(from_length.count(), 3, "{links:?}");
    assert!(lamp_modes(&bytes).iter().all(|mode| mode & starbreaker_blend::LA_USE_SOFT_FALLOFF == 0));
    // The gobo is looked up from the light's centre (WOR-1570), not Cycles' bulb-sample UV.
    assert!(
        links.iter().any(|l| l.0 == "ShaderNodeCombineXYZ" && l.2 == "ShaderNodeTexImage" && l.3 == "Vector"),
        "{links:?}"
    );
    assert!(links.iter().any(|l| l.0 == "ShaderNodeTexCoord" && l.1 == "Object"), "{links:?}");
    if let Ok(path) = std::env::var("SB_LIGHT_WINDOW_PROBE_BLEND") {
        std::fs::write(path, &bytes).unwrap();
    }
}

/// `Lamp.mode` of every lamp in a written `scene.blend`.
fn lamp_modes(bytes: &[u8]) -> Vec<u32> {
    use super::tests_5a_scene_blend::parse_blend_blocks;
    let lamps: Vec<u32> = parse_blend_blocks(bytes)
        .iter()
        .filter(|b| b.code == b"LA\0\0")
        .map(|b| u32::from_le_bytes(b.data[420..424].try_into().unwrap()))
        .collect();
    assert!(!lamps.is_empty());
    lamps
}

#[test]
fn windowed_lamps_have_soft_falloff_off_and_the_rest_keep_it() {
    // Blender's soft falloff dims a point light near its radius; the engine has no such
    // term (rule section 2, "Large bulbs", WOR-1611). An area lamp has no window to match.
    let modes = |extra: serde_json::Value| {
        let lamp = extract(vec![light(extra)]).remove(0);
        lamp_modes(&create_scene_blend_package_with_instances("Synthetic", "Synthetic", &[], &[lamp], &HashMap::new()).unwrap())
    };
    let soft = starbreaker_blend::LA_USE_SOFT_FALLOFF;
    assert_eq!(modes(serde_json::json!({}))[0] & soft, 0);
    let no_window = modes(serde_json::json!({"radius": 0.0, "radius_m": 0.0}));
    assert_eq!(no_window[0] & soft, soft);
}

#[test]
fn scene_blend_big_bulb_lamp_for_the_cycles_probe() {
    // The hangar wall-fill shape of WOR-1539 (synthetic values): rb 10 m, t 0.3, R 80 m.
    // `light_window_blender_probe.py --big-bulb` of the add-on at the tag `last-material-builder`
    // renders it (rule section 2, "Large bulbs").
    let lamp = extract(vec![light(serde_json::json!({
        "name": "big", "light_type": "SoftOmni", "bulb_radius_m": 10.0, "attenuation_tweak": 0.3,
        "radius": 80.0, "radius_m": 80.0}))])
    .remove(0);
    assert!(matches!(lamp.window, Some(LightDistance::Punctual(_))));
    let bytes = create_scene_blend_package_with_instances("Synthetic", "Synthetic", &[], &[lamp], &HashMap::new()).unwrap();
    assert_eq!(lamp_modes(&bytes)[0] & starbreaker_blend::LA_USE_SOFT_FALLOFF, 0);
    if let Ok(path) = std::env::var("SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND") {
        std::fs::write(path, &bytes).unwrap();
    }
}

/// The light the engine puts on a surface at distance `d` (rule section 1):
/// `I / rb_gpu^2 * phys(d) * fade(d)`, `phys(d) = 1 / (1 + t max(d/rb - 1, 0))^2`.
fn engine_light(intensity: f32, rb: f32, t: f32, r: f32, d: f32) -> f32 {
    let phys = 1.0 / (1.0 + t * (d / rb - 1.0).max(0.0)).powi(2);
    let fade = ((1.0 - d / r) / 0.2).clamp(0.0, 1.0).powi(2);
    intensity / (rb * rb) * phys * fade
}

#[test]
fn lamp_gives_the_engine_light_for_every_attenuation_tweak() {
    // Power times window is the engine's light, also at `t = 0` (WOR-4183): the engine
    // then has no falloff (`phys = 1`), so the lamp has no far field `I / (t d)^2`.
    for t in [0.0, 0.003, 0.3, 1.0, 2.0] {
        let out = extract(vec![
            light(serde_json::json!({"name": "omni", "light_type": "SoftOmni", "attenuation_tweak": t,
                "bulb_radius_m": 0.4, "radius": 2.0, "radius_m": 2.0})),
            light(serde_json::json!({"name": "spot", "light_type": "Projector", "semantic_light_kind": "spot",
                "attenuation_tweak": t, "bulb_radius_m": 0.05, "radius": 3.0, "radius_m": 3.0,
                "inner_angle": 20.0, "outer_angle": 25.0})),
            light(serde_json::json!({"name": "bulb_over_radius", "attenuation_tweak": t, "bulb_radius_m": 10.0})),
        ]);
        assert_eq!(out.len(), 3);
        for lamp in &out {
            assert!(lamp.energy_watts.is_finite(), "{} t={t}: {} W", lamp.name, lamp.energy_watts);
            let Some(LightDistance::Punctual(w)) = lamp.window else { panic!("{} t={t}: no window", lamp.name) };
            for part in [0.3, 0.6, 0.9, 1.1] {
                let d = part * w.radius_m;
                let blender = lamp.energy_watts * w.strength(d) / (4.0 * PI * PI * d * d);
                let engine = engine_light(0.5, w.bulb_radius_m, t, w.radius_m, d);
                assert!((blender - engine).abs() <= 1e-4 * engine, "{} t={t} d={d}: {blender} for {engine}", lamp.name);
            }
        }
    }
}

#[test]
fn lamp_without_a_window_and_without_a_falloff_has_a_finite_power() {
    // No light radius or no projector angle: no window, and no far field at `t = 0`.
    let out = extract(vec![
        light(serde_json::json!({"name": "no_radius", "attenuation_tweak": 0.0, "radius": 0.0, "radius_m": 0.0})),
        light(serde_json::json!({"name": "no_angle", "light_type": "Projector", "semantic_light_kind": "spot",
            "attenuation_tweak": 0.0})),
    ]);
    for lamp in &out {
        assert_eq!(lamp.window, None);
        assert_eq!(lamp.power_per_intensity, None, "{}: the engine rule has no power for it", lamp.name);
        assert!(lamp.energy_watts.is_finite(), "{}: {} W", lamp.name, lamp.energy_watts);
    }
}
