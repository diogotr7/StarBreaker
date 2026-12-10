//! Tests for the instance glow of a GeomLink-linked brush in `scene.blend`
//! (WOR-1381): the sum over the lights that name the placement's `brush_key`
//! of state colour x `intensity_raw` x `glow_multiplier`, for the active state
//! of each light and for each state name. Values are synthetic, not game data.

use super::instance_glow::linked_instance_glows;
use super::*;

fn light(brush: &str, container: usize, extra: serde_json::Value) -> serde_json::Value {
    let mut value = serde_json::json!({
        "name": "synthetic",
        "geom_link_brush_key": brush,
        "source_container_index": container,
        "glow_multiplier": 2.0,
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
    // 2 lights x (1, 0.5, 0.25) x 0.25 x 2.
    close(&value["active"], [1.0, 0.5, 0.25]);
    close(&value["states"]["defaultState"], [1.0, 0.5, 0.25]);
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
    close(&glow(&scene, 0, "a.soc#3").unwrap()["active"], [r, g, b]);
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
    let instances = scene_manifest_instances(&[file]);
    let glows: Vec<bool> = instances.iter().map(|i| i.instance_glow.is_some()).collect();
    assert_eq!(glows, [true, false, false]);
}
