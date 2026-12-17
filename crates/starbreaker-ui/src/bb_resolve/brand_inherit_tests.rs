//! Brand pick of a nested canvas from an INHERITED style (WOR-2228).
//!
//! A master canvas with no `style` of its own (the status-indicator selector
//! `HC_HUD_Ship_LInd_Master`) picks its brand `Set Canvas` entry by the style
//! of the canvas that hosts it, or, at the top, by the style of the item that
//! owns the screen (`SCItemManufacturer.BuildingBlocksStyle`). The RSI Apollo
//! dashboard is `RSI_2025` → `s_rsi_hud_2025`, a brand id that no
//! `s_<mfr>_{hud,env}` candidate names, so without the inherited style the
//! master fell back to its generic canvas.

use super::*;
use crate::bb_scene::BbScene;
use crate::defaults::DefaultValueRegistry;

fn marker_canvas(record: &str, marker: &str) -> serde_json::Value {
    serde_json::json!({
        "_RecordName_": format!("BuildingBlocks_Canvas.{record}"),
        "_RecordId_": "00000000-0000-0000-0000-0000000w2228",
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
            "scene": [{"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                       "name": marker, "isActive": true}],
            "operations": []
        }
    })
}

fn set_canvas_entry(variant_url: &str) -> serde_json::Value {
    serde_json::json!({"_Type_": "BuildingBlocks_StyleEntry", "name": "Set Canvas",
        "conditionsList": [{"_Type_": "BuildingBlocks_StyleConditionList", "name": "cl",
            "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionType", "type": "Canvas"}]}],
        "modifiers": [{"_Type_": "BuildingBlocks_FieldModifierRecordRef",
            "field": {"_Type_": "BuildingBlocks_FieldModifierRecordRefTypeCanvasReferenceRecord",
                      "value": variant_url}}],
        "transitions": []})
}

/// The selector: a generic default variant, and one brand entry keyed by a
/// dated style id (`s_rsi_hud_2025`), as `hc_hud_ship_lind_master` authors.
fn selector_master() -> serde_json::Value {
    serde_json::json!({
        "_RecordName_": "BuildingBlocks_Canvas.Test_Selector_Master",
        "_RecordId_": "00000000-0000-0000-0000-0000000w2229",
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
            "defaultStyles": {"_Type_": "BuildingBlocks_DefaultStyles",
                              "entries": [set_canvas_entry("file://./test_generic_variant.json")]},
            "brandStyles": [{"_Type_": "BuildingBlocks_BrandStyles",
                             "brandIdentifier": "file://./../styles/s_rsi_hud_2025.json",
                             "entries": [set_canvas_entry("file://./test_rsi_2025_variant.json")]}],
            "scene": [
                {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetCanvas",
                 "name": "canvas_Interchangeable", "isActive": true, "canvas": ""}
            ],
            "operations": []
        }
    })
}

/// A screen canvas that hosts the selector in a slot, with or without its own
/// `style` link.
fn host_canvas(style: Option<&str>) -> serde_json::Value {
    let mut value = serde_json::json!({
        "_Type_": "BuildingBlocks_Canvas",
        "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
        "scene": [
            {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetCanvas",
             "name": "canvas_Indicator", "isActive": true,
             "canvas": "file://./test_selector_master.json"}
        ],
        "operations": []
    });
    if let Some(style) = style {
        value["style"] = serde_json::Value::from(style);
    }
    serde_json::json!({"_RecordName_": "BuildingBlocks_Canvas.Test_Host",
                       "_RecordId_": "00000000-0000-0000-0000-0000000w2230",
                       "_RecordValue_": value})
}

fn fetch(path: &str) -> Result<serde_json::Value, String> {
    let p = path.to_ascii_lowercase();
    if p.contains("test_selector_master") {
        Ok(selector_master())
    } else if p.contains("test_generic_variant") {
        Ok(marker_canvas("Test_GenericVariant", "generic_marker"))
    } else if p.contains("test_rsi_2025_variant") {
        Ok(marker_canvas("Test_Rsi2025Variant", "rsi_2025_marker"))
    } else if p.contains("s_rsi_hud_2025") {
        Ok(serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Style", "colorStyles": []}}))
    } else {
        Err(format!("no record for '{path}'"))
    }
}

fn markers(scene: &BbScene) -> (usize, usize) {
    let count = |name: &str| scene.nodes.values().filter(|n| n.name == name).count();
    (count("rsi_2025_marker"), count("generic_marker"))
}

fn resolve(root: &serde_json::Value, owner_style: Option<&str>) -> BbScene {
    resolve_canvas_graph_with_defaults_and_host_stage(
        root,
        Some("rsi"),
        &fetch,
        None,
        None,
        &DefaultValueRegistry::default(),
        None,
        owner_style,
    )
    .expect("resolve")
}

/// The host's own `style` link reaches the nested selector's brand pick.
#[test]
fn nested_selector_picks_brand_of_host_style_link() {
    let scene = resolve(&host_canvas(Some("file://./../styles/s_rsi_hud_2025.json")), None);
    assert_eq!(markers(&scene), (1, 0), "the s_rsi_hud_2025 variant, not the generic one");
}

/// A host with no style link takes the owning item's style.
#[test]
fn nested_selector_picks_brand_of_owner_style() {
    let scene = resolve(&host_canvas(None), Some("s_rsi_hud_2025"));
    assert_eq!(markers(&scene), (1, 0), "the owner's s_rsi_hud_2025 variant, not the generic one");
}

/// With no style anywhere the selector keeps its generic default (as before).
#[test]
fn nested_selector_without_any_style_keeps_default() {
    let scene = resolve(&host_canvas(None), None);
    assert_eq!(markers(&scene), (0, 1));
}

/// A brand `Set Canvas` entry REPLACES the host widget's authored default
/// `canvas`: the default must not also draw in the same slot. The RSI 2025
/// power screen swaps `canvas_Emissions` (authored `gen_mc_s_emissions`) for
/// `rsi_mc_s_emissions`; both drew, on top of each other.
#[test]
fn brand_set_canvas_replaces_the_hosts_authored_default() {
    let root = serde_json::json!({
        "_RecordName_": "BuildingBlocks_Canvas.Test_PowerLike",
        "_RecordId_": "00000000-0000-0000-0000-0000000w2231",
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
            "brandStyles": [{"_Type_": "BuildingBlocks_BrandStyles",
                             "brandIdentifier": "file://./../styles/s_rsi_hud_2025.json",
                             "entries": [set_canvas_entry("file://./test_rsi_2025_variant.json")]}],
            "scene": [
                {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetCanvas",
                 "name": "canvas_Emissions", "isActive": true,
                 "canvas": "file://./test_generic_variant.json"}
            ],
            "operations": []
        }
    });
    let scene = resolve(&root, Some("s_rsi_hud_2025"));
    assert_eq!(markers(&scene), (1, 0), "only the brand variant fills the slot");
    // Without a brand the authored default still draws.
    assert_eq!(markers(&resolve(&root, None)), (0, 1));
}

/// A brand `Set Canvas` entry that fills a host with an ABSOLUTE `urlPostfix`
/// resolves the variant under that namespace, as the host's own `canvas` does
/// (WOR-2238). `gen_mc_s_power`'s `canvas_Emissions` (`/Vehicle/SignatureSystem`)
/// swapped to `rsi_mc_s_emissions` lost it, so `Signatures/[000i]/Emitted`
/// bound nothing and the IR/EM/CS values were blank.
#[test]
fn brand_set_canvas_takes_the_hosts_absolute_url_postfix_namespace() {
    let root = serde_json::json!({
        "_RecordName_": "BuildingBlocks_Canvas.Test_PowerLike",
        "_RecordId_": "00000000-0000-0000-0000-0000000w2238",
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
            "brandStyles": [{"_Type_": "BuildingBlocks_BrandStyles",
                             "brandIdentifier": "file://./../styles/s_rsi_hud_2025.json",
                             "entries": [set_canvas_entry("file://./test_rsi_2025_variant.json")]}],
            "scene": [
                {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetCanvas",
                 "name": "canvas_Emissions", "isActive": true,
                 "urlPostfix": "/Vehicle/SignatureSystem",
                 "canvas": "file://./test_generic_variant.json"}
            ],
            "operations": []
        }
    });
    let fetch_bound = |path: &str| -> Result<serde_json::Value, String> {
        let mut json = fetch(path)?;
        if path.to_ascii_lowercase().contains("variant") {
            json["_RecordValue_"]["operations"] = serde_json::json!([
                {"_Pointer_": "ptr:9", "_Type_": "BuildingBlocks_BindingsNumberVariable",
                 "path": [], "binding": "Emitted", "inheritsNamespace": true}
            ]);
        }
        Ok(json)
    };
    let scene = resolve_canvas_graph_with_defaults_and_host_stage(
        &root,
        Some("rsi"),
        &fetch_bound,
        None,
        None,
        &DefaultValueRegistry::default(),
        None,
        Some("s_rsi_hud_2025"),
    )
    .expect("resolve");
    assert_eq!(markers(&scene), (1, 0), "the brand variant fills the slot");
    let bindings: Vec<&str> = scene
        .operations
        .iter()
        .filter_map(|op| op.get("binding").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(bindings, ["Vehicle/SignatureSystem/Emitted"]);
}
