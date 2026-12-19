//! `PrimitiveMaterialPath` binding tests: a radar host plane picks its disc
//! material from `GeneralMapData/IsRTT` (the `_Screen` variant on a render
//! target, the hologram one otherwise). The chain below has the shape of
//! `RC_RadarMapScreen_HostPlane_Visuals_Small` operations 0, 1, 6, 7 and 8.

use serde_json::json;

use crate::canvas::Value;
use crate::defaults::DefaultValueRegistry;

const IS_RTT: &str = "/~/MapNamespace~/GeneralMapData/IsRTT";
const IS_RADAR: &str = "/~/MapNamespace~/StarMapData/CommonData/IsRadar";
const AUTHORED: &str = "Materials/UI/starmap/ui_r_radarmapscreen_radial_grid.mtl";
const SCREEN: &str = "Materials/UI/starmap/ui_r_radarmapscreen_radial_grid_Screen.mtl";

fn radar_disc_scene() -> crate::bb_scene::BbScene {
    let canvas = json!({
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"x": 100.0, "y": 100.0},
            "coordinateMethod": "useRaw",
            "scene": [
                {"_Pointer_": "ptr:11", "_Type_": "BuildingBlocks_DisplayWidget",
                 "name": "Circle_Radial_Grid", "isActive": true,
                 "primitiveSettings": {"primitiveMaterialPath": AUTHORED}}
            ],
            "operations": [
                {"_Pointer_": "ptr:5", "_Type_": "BuildingBlocks_BindingsBooleanVariable",
                 "path": [], "binding": IS_RTT, "inheritsNamespace": true},
                {"_Pointer_": "ptr:9", "_Type_": "BuildingBlocks_BindingsBooleanVariable",
                 "path": [], "binding": IS_RADAR, "inheritsNamespace": true},
                {"_Pointer_": "ptr:10", "_Type_": "BuildingBlocks_BindingsStringFromBoolean",
                 "isTrue": AUTHORED,
                 "isFalse": "materials/ui/starmap/ui_r_radarmapscreen_line_a.mtl",
                 "inputTrue": null, "inputFalse": null, "input": "_PointsTo_:ptr:9"},
                {"_Pointer_": "ptr:12", "_Type_": "BuildingBlocks_BindingsStringFromBoolean",
                 "isTrue": SCREEN, "isFalse": AUTHORED,
                 "inputTrue": null, "inputFalse": "_PointsTo_:ptr:10", "input": "_PointsTo_:ptr:5"},
                {"_Type_": "BuildingBlocks_BindingsStringField", "widget": "_PointsTo_:ptr:11",
                 "field": "PrimitiveMaterialPath", "input": "_PointsTo_:ptr:12"}
            ]
        }
    });
    crate::bb_scene::parse_bb_canvas(&canvas).expect("fixture parses")
}

fn bound_material(scene: &crate::bb_scene::BbScene) -> Option<&str> {
    scene.nodes[&11].raw.get("PrimitiveMaterialPath").and_then(|v| v.as_str())
}

#[test]
fn render_target_radar_binds_the_screen_material() {
    let mut scene = radar_disc_scene();
    let mut defaults = DefaultValueRegistry::default();
    defaults.insert_path(IS_RTT, Value::Bool(true));
    defaults.insert_path(IS_RADAR, Value::Bool(true));
    super::resolve_material_fields_into_scene(&mut scene, &defaults);
    assert_eq!(bound_material(&scene), Some(SCREEN));
}

#[test]
fn non_render_target_radar_binds_the_hologram_material() {
    let mut scene = radar_disc_scene();
    let mut defaults = DefaultValueRegistry::default();
    defaults.insert_path(IS_RTT, Value::Bool(false));
    defaults.insert_path(IS_RADAR, Value::Bool(true));
    super::resolve_material_fields_into_scene(&mut scene, &defaults);
    assert_eq!(bound_material(&scene), Some(AUTHORED));
}

/// An unresolvable boolean is unknown, not `false`: the binding must not pick
/// the `isFalse` branch (here the spoke `line_a` material) for the disc.
#[test]
fn unresolved_flags_keep_the_authored_material() {
    let mut scene = radar_disc_scene();
    super::resolve_material_fields_into_scene(&mut scene, &DefaultValueRegistry::default());
    assert_eq!(bound_material(&scene), None);
}

/// A child canvas instanced under a namespace keeps its ABSOLUTE bindings (a
/// leading `/`): the radar host plane's `/~/MapNamespace~/GeneralMapData/IsRTT`
/// was rewritten to `~/MapNamespace~//~/MapNamespace~/…`, which no registry
/// path matches, so the `_Screen` material switch never resolved.
#[test]
fn instance_namespace_keeps_absolute_bindings() {
    let mut scene = radar_disc_scene();
    crate::bb_resolve::namespace_child_scene_bindings(&mut scene, "~/MapNamespace~/");
    let mut defaults = DefaultValueRegistry::default();
    defaults.insert_path(IS_RTT, Value::Bool(true));
    defaults.insert_path(IS_RADAR, Value::Bool(true));
    super::resolve_material_fields_into_scene(&mut scene, &defaults);
    assert_eq!(bound_material(&scene), Some(SCREEN));
}

/// An ancestor canvas re-runs binding resolution over the merged child ops.
/// The child level already wrote the material and then ran its brand cascade
/// (GRIN swaps the disc to its own grid in every state); that result is final
/// and the ancestor pass must not overwrite it with the binding again.
#[test]
fn ancestor_pass_keeps_the_child_level_material() {
    const BRAND: &str = "Materials/UI/starmap/ui_grin_r_radarmapscreen_radial_grid.mtl";
    let mut scene = radar_disc_scene();
    scene.nodes.get_mut(&11).unwrap().raw.as_object_mut().unwrap()
        .insert("PrimitiveMaterialPath".into(), serde_json::Value::String(BRAND.into()));
    let mut defaults = DefaultValueRegistry::default();
    defaults.insert_path(IS_RTT, Value::Bool(true));
    defaults.insert_path(IS_RADAR, Value::Bool(true));
    super::resolve_material_fields_into_scene(&mut scene, &defaults);
    assert_eq!(bound_material(&scene), Some(BRAND));
}
