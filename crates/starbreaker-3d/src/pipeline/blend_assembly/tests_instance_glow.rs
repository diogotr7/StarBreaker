//! Tests for the instance glow of a GeomLink-linked brush in `scene.blend`
//! (WOR-1381): the sum over the lights that name the placement's `brush_key`
//! of state colour x `intensity_raw` x `glow_multiplier` x the light's
//! geometry term (WOR-1524: omni `4π (1 + r)²`, projector `Ω (1 + r)²`, halved
//! with a texture, planar `w h (1 + 1/r)²`), for the active state of each light
//! and for each state name. Values are synthetic, not game data.

use super::instance_glow::linked_instance_glows;
use super::*;

fn light(brush: &str, container: usize, extra: serde_json::Value) -> serde_json::Value {
    let mut value = serde_json::json!({
        "name": "synthetic",
        "geom_link_brush_key": brush,
        "source_container_index": container,
        "glow_multiplier": 2.0,
        "light_type": "Omni",
        "bulb_radius_m": 1.0,
        "active_state": "defaultState",
        "states": {
            "defaultState": {"intensity_raw": 0.25, "color": [1.0, 0.5, 0.25], "use_temperature": false, "temperature": null},
            "offState": {"intensity_raw": 0.0, "color": [1.0, 0.5, 0.25], "use_temperature": false, "temperature": null},
        },
    });
    for (key, field) in extra.as_object().unwrap() {
        value[key] = field.clone();
    }
    value
}

/// Geometry term of the helper's light: an omni of bulb radius 1 m, `4π (1 + 1)²`.
const OMNI_R1: f64 = 16.0 * std::f64::consts::PI;

fn active(extra: serde_json::Value) -> Option<[f64; 3]> {
    let scene = serde_json::json!({"interiors": [{"lights": [light("a.soc#3", 0, extra)]}]});
    let value = glow(&scene, 0, "a.soc#3")?;
    let got: Vec<f64> = value["active"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    Some([got[0], got[1], got[2]])
}

fn near(got: [f64; 3], expected: [f64; 3]) {
    for (g, e) in got.iter().zip(expected) {
        assert!((g - e).abs() < 1e-9 * e.abs().max(1.0), "{got:?} != {expected:?}");
    }
}

fn glow(scene: &serde_json::Value, container: usize, brush: &str) -> Option<serde_json::Value> {
    let glows = linked_instance_glows(scene);
    glows.get(&(container, brush.to_string())).map(|text| serde_json::from_str(text).unwrap())
}

fn close(value: &serde_json::Value, expected: [f64; 3]) {
    let got: Vec<f64> = value.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    for (g, e) in got.iter().zip(expected) {
        assert!((g - e).abs() < 1e-6, "{got:?} != {expected:?}");
    }
}

/// Lights of the interior list and of an entity list that link one brush add
/// up; each state name is kept so the add-on's state switcher can update it.
#[test]
fn the_glow_of_a_brush_is_the_sum_of_its_linked_lights_for_each_state() {
    let scene = serde_json::json!({
        "interiors": [{"lights": [light("a.soc#3", 0, serde_json::json!({}))]}],
        "children": [{"lights": [light("a.soc#3", 0, serde_json::json!({}))]}],
    });
    let value = glow(&scene, 0, "a.soc#3").expect("the brush has a glow");
    // 2 lights x (1, 0.5, 0.25) x 0.25 x 2 x the omni term.
    let g = OMNI_R1;
    close(&value["active"], [g, 0.5 * g, 0.25 * g]);
    close(&value["states"]["defaultState"], [g, 0.5 * g, 0.25 * g]);
    close(&value["states"]["offState"], [0.0, 0.0, 0.0]);
}

/// A brush key is unique within one interior only: a light of another
/// container does not light it, and a brush that no light names has no glow.
#[test]
fn a_light_glows_only_the_brush_of_its_own_container() {
    let scene = serde_json::json!({"interiors": [{"lights": [light("a.soc#3", 1, serde_json::json!({}))]}, {}]});
    assert!(glow(&scene, 0, "a.soc#3").is_none());
    assert!(glow(&scene, 1, "a.soc#3").is_some());
    assert!(glow(&scene, 1, "a.soc#4").is_none());
}

/// A state with `use_temperature` glows in the colour of its temperature, as
/// the light itself does.
#[test]
fn a_temperature_state_glows_in_the_colour_of_its_temperature() {
    let states = serde_json::json!({"defaultState": {"intensity_raw": 0.5, "color": [1.0, 1.0, 1.0], "use_temperature": true, "temperature": 3000.0}});
    let scene = serde_json::json!({"interiors": [{"lights": [light("a.soc#3", 0, serde_json::json!({"states": states}))]}]});
    let [r, g, b] = crate::socpak::temperature_rgb(3000.0).map(|c| c as f64);
    // 0.5 x 2 x the omni term.
    close(&glow(&scene, 0, "a.soc#3").unwrap()["active"], [r, g, b].map(|c| c * OMNI_R1));
}

/// The glow multiplier is a factor of the rule: a light that does not have
/// one gives the brush no value (no factor is invented).
#[test]
fn a_light_without_a_glow_multiplier_adds_no_glow() {
    let scene = serde_json::json!({"interiors": [{"lights": [light("a.soc#3", 0, serde_json::json!({"glow_multiplier": null}))]}]});
    assert!(glow(&scene, 0, "a.soc#3").is_none());
}

/// The placement of a linked brush carries the glow to its scene object.
#[test]
fn a_linked_placement_carries_its_glow_to_the_scene_object() {
    let scene = serde_json::json!({"interiors": [{
        "name": "int",
        "placements": [
            {"mesh_asset": "Data/a.glb", "brush_key": "a.soc#3"},
            {"mesh_asset": "Data/b.glb", "brush_key": "a.soc#4"},
            {"mesh_asset": "Data/c.glb"},
        ],
        "lights": [light("a.soc#3", 0, serde_json::json!({}))],
    }]});
    let file = ExportedFile {
        relative_path: "Packages/p/scene.json".to_string(),
        bytes: serde_json::to_vec(&scene).unwrap(),
        kind: ExportedFileKind::PackageManifest,
    };
    let instances = scene_manifest_instances(&[file], &[]);
    let glows: Vec<bool> = instances.iter().map(|i| i.instance_glow.is_some()).collect();
    assert_eq!(glows, [true, false, false]);
}

/// Omni and SoftOmni: `4π r² (1 + 1/r)² = 4π (1 + r)²`, with the bulb radius
/// clamped to at least 2 mm as the engine's setter does.
#[test]
fn an_omni_glows_with_its_bulb_solid_angle_term() {
    let pi = std::f64::consts::PI;
    // (1, 0.5, 0.25) x 0.25 x 2 = (0.5, 0.25, 0.125).
    let unit = [0.5, 0.25, 0.125];
    near(active(serde_json::json!({"bulb_radius_m": 0.5})).unwrap(), unit.map(|c| c * 4.0 * pi * 2.25));
    near(
        active(serde_json::json!({"light_type": "SoftOmni", "bulb_radius_m": 0.0})).unwrap(),
        unit.map(|c| c * 4.0 * pi * 1.002 * 1.002),
    );
}

/// Projector: `Ω (1 + r)²`, `Ω = 4 asin(sin² a)` the solid angle of the square
/// frustum of half FOV `a` (`outer_angle`, clamped to 87.5°), halved when the
/// projector has a texture.
#[test]
fn a_projector_glows_with_its_frustum_solid_angle() {
    let omega = 4.0 * (45f64.to_radians().sin().powi(2)).asin();
    let unit = [0.5, 0.25, 0.125];
    let plain = serde_json::json!({"light_type": "Projector", "bulb_radius_m": 0.5, "outer_angle": 45.0});
    near(active(plain.clone()).unwrap(), unit.map(|c| c * omega * 2.25));
    let mut textured = plain;
    textured["projector_texture"] = serde_json::json!("textures/lights/synthetic.dds");
    near(active(textured).unwrap(), unit.map(|c| c * 0.5 * omega * 2.25));
    let wide = 4.0 * (87.5f64.to_radians().sin().powi(2)).asin();
    near(
        active(serde_json::json!({"light_type": "Projector", "bulb_radius_m": 0.5, "outer_angle": 89.0})).unwrap(),
        unit.map(|c| c * wide * 2.25),
    );
}

/// Planar: `w h (1 + 1/r)²` with `r = (w + h) / 4`, each side clamped to at
/// least 4 mm.
#[test]
fn a_planar_light_glows_with_its_area_term() {
    let unit = [0.5, 0.25, 0.125];
    // w = 1, h = 3: r = 1, term 3 x 4.
    let planar = serde_json::json!({"light_type": "Planar", "plane_width_m": 1.0, "plane_height_m": 3.0});
    near(active(planar).unwrap(), unit.map(|c| c * 12.0));
    // h clamps to 0.004: r = 0.251.
    let thin = serde_json::json!({"light_type": "Planar", "plane_width_m": 1.0, "plane_height_m": 0.0});
    let r: f64 = 1.004 / 4.0;
    near(active(thin).unwrap(), unit.map(|c| c * 0.004 * (1.0 + 1.0 / r).powi(2)));
}

/// `link_ignores_color`: the brush glows with the Rec. 709 luminance of the
/// light colour in all three channels.
#[test]
fn a_light_that_ignores_colour_glows_grey_with_its_luminance() {
    let luminance = 0.2126 * 1.0 + 0.7152 * 0.5 + 0.0722 * 0.25;
    let got = active(serde_json::json!({"link_ignores_color": true})).unwrap();
    near(got, [luminance * 0.5 * OMNI_R1; 3]);
}

/// A light whose geometry the data does not give (a projector without a FOV,
/// a planar light without a size, an Ambient light) gives no glow: no
/// geometry is invented.
#[test]
fn a_light_without_its_geometry_adds_no_glow() {
    assert!(active(serde_json::json!({"light_type": "Projector", "outer_angle": null})).is_none());
    assert!(active(serde_json::json!({"light_type": "Planar", "plane_width_m": null, "plane_height_m": 1.0})).is_none());
    assert!(active(serde_json::json!({"light_type": "Ambient"})).is_none());
}

/// The materials read the RGB of the active state from a property of its own (WOR-3792).
#[test]
fn an_object_of_a_linked_brush_has_the_glow_as_three_numbers() {
    let instance = LinkedMeshInstance {
        instance_glow: Some(r#"{"active": [0.5, 0.25, 0.125], "states": {"offState": [0.0, 0.0, 0.0]}}"#.into()),
        ..super::tests_custom_normals::scene_instance()
    };
    let glow = |instance: &LinkedMeshInstance| {
        let props = scene_instance_properties("pkg", instance, &DecalLifts::of_hull(LARGE_HULL_DECAL_LIFT));
        props.into_iter().find(|(key, _)| key == "starbreaker_instance_glow_rgb").map(|(_, value)| value)
    };
    assert_eq!(glow(&instance), Some(IdPropValue::DoubleArray(vec![0.5, 0.25, 0.125])));
    assert_eq!(glow(&LinkedMeshInstance { instance_glow: None, ..instance }), None);
}
