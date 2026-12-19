//! A canvas's selected brand entries override its own `embeddedStyles`
//! (WOR-2239).
//!
//! The annunciator canvas (`h_eng_annunciator`) authors a generic look in its
//! `embeddedStyles` ("Common - Item" Base outline, "Common - Text" Base text,
//! "Show Glow in online state" turns the gradient image on) and a per-brand
//! look in `brandStyles[]` (`s_rsi_hud_2025`: Accent2 outline and text,
//! `Image_Gradient` off, Critical/Moderate as coloured outlines). The game
//! draws the brand look (fleet capture of the RSI Apollo annunciators: steel
//! blue outlines, no glow fill, WPN red outline, SHLD orange outline). With
//! embedded applied last every brand entry that restyles an embedded field
//! was dead, which also holds for the argo and mrai `Item Style` entries.

use super::*;
use crate::bb_scene::BbScene;
use crate::defaults::DefaultValueRegistry;

fn is_active_entry(name: &str, value: bool) -> serde_json::Value {
    serde_json::json!({"_Type_": "BuildingBlocks_StyleEntry", "name": name,
        "conditionsList": [{"_Type_": "BuildingBlocks_StyleConditionList", "name": "cl",
            "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionType", "type": "Image"}]}],
        "modifiers": [{"_Type_": "BuildingBlocks_FieldModifierBoolean",
                       "field": "IsActive", "value": value}],
        "transitions": []})
}

/// One image; embedded turns it on, the brand turns it off.
fn canvas() -> serde_json::Value {
    serde_json::json!({
        "_RecordName_": "BuildingBlocks_Canvas.Test_BrandOverEmbedded",
        "_RecordId_": "00000000-0000-0000-0000-0000000w2239",
        "_RecordValue_": {
            "_Type_": "BuildingBlocks_Canvas",
            "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
            "embeddedStyles": [is_active_entry("Show Glow", true)],
            "brandStyles": [{"_Type_": "BuildingBlocks_BrandStyles",
                             "brandIdentifier": "file://./../styles/s_rsi_hud_2025.json",
                             "entries": [is_active_entry("Image_Gradient", false)]}],
            "scene": [{"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_WidgetImage",
                       "name": "Image_Gradient", "isActive": true}],
            "operations": []
        }
    })
}

fn fetch(path: &str) -> Result<serde_json::Value, String> {
    if path.to_ascii_lowercase().contains("s_rsi_hud_2025") {
        Ok(serde_json::json!({"_RecordValue_": {"_Type_": "BuildingBlocks_Style", "colorStyles": []}}))
    } else {
        Err(format!("no record for '{path}'"))
    }
}

fn gradient_active(owner_style: Option<&str>) -> bool {
    let scene: BbScene = resolve_canvas_graph_with_defaults_and_host_stage(
        &canvas(),
        Some("rsi"),
        &fetch,
        None,
        None,
        &DefaultValueRegistry::default(),
        None,
        owner_style,
    )
    .expect("resolve");
    scene
        .nodes
        .values()
        .find(|n| n.name == "Image_Gradient")
        .expect("image node")
        .is_active
}

#[test]
fn brand_entry_overrides_the_canvas_embedded_entry() {
    assert!(!gradient_active(Some("s_rsi_hud_2025")), "the brand turns the gradient off");
}

/// With no brand selected, the embedded entry still applies.
#[test]
fn embedded_entry_applies_when_no_brand_matches() {
    assert!(gradient_active(None), "no brand: the embedded entry turns the gradient on");
}
