//! Style-driven canvas swaps for Pass 2.
//!
//! The engine applies a style entry's `CanvasReferenceRecord` modifier to
//! every widget its conditions select, so a WidgetCanvas that authors a
//! `canvas` loses it to the style's record when a conditional entry of the
//! active scope matches the slot. Example: brand `s_rsi_hud_2025` on
//! `gen_mc_s_powerlists` swaps each `canvas_assignmentListItem` (parent tagged
//! `general-list-item` + `UI_Generic_Flag_01`) from `gen_mc_s_powerlistitem`
//! to `rsi_mc_s_powerlistitem`.
//!
//! [`apply_style_canvas_swaps`] rewrites the Pass-2 URL list before list
//! slots are materialised, so every cloned instance follows the swapped
//! canvas. Unconditional entries are left to Pass 1, which follows them into
//! their host (they match every widget and carry no per-slot selection).
//! When Pass 1's at-rest pick at the same level is itself a canvas-ref entry,
//! Pass 1 has decided the scope's canvas refs: the entries it did not follow
//! are mode alternatives and do not swap. Example: the Drake Clipper master-
//! mode screen picks `Set Canvas (Screen)`; the plain `Set Canvas` entry must
//! not also fill `canvas_Interchangeable_Master_Mode_Display`.

use std::collections::HashSet;

use crate::bb_scene::{BbNodeId, BbNodeType, BbScene};

const CANVAS_REF_TYPE: &str = "BuildingBlocks_FieldModifierRecordRefTypeCanvasReferenceRecord";

/// The canvas record a style entry assigns, if it carries a
/// `CanvasReferenceRecord` modifier.
pub(super) fn entry_canvas_ref(entry: &serde_json::Value) -> Option<&str> {
    entry
        .get("modifiers")?
        .as_array()?
        .iter()
        .filter_map(|m| m.get("field"))
        .find(|f| f.get("_Type_").and_then(|v| v.as_str()) == Some(CANVAS_REF_TYPE))?
        .get("value")?
        .as_str()
        .filter(|s| !s.is_empty())
}

fn has_conditions(entry: &serde_json::Value) -> bool {
    entry
        .get("conditionsList")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
}

/// Replace the authored `canvas` URL of each WidgetCanvas slot that a
/// conditional canvas-reference entry in `entries` matches (last matching
/// entry wins, as later style entries override earlier ones). Returns the
/// lower-cased record names of the swapped-in canvases, which Pass 2 must
/// follow even though they appear in a conditional entry. `pass1_decided`
/// (the entries Pass 1 followed after a canvas-ref pick) restricts the swap
/// to those entries.
pub(crate) fn apply_style_canvas_swaps(
    scene: &BbScene,
    entries: &[&serde_json::Value],
    pass1_decided: Option<&[&serde_json::Value]>,
    canvas_urls: &mut [(BbNodeId, String, Vec<serde_json::Value>)],
) -> HashSet<String> {
    let swaps: Vec<(&serde_json::Value, &str)> = entries
        .iter()
        .copied()
        .filter(|e| has_conditions(e))
        .filter(|e| pass1_decided.is_none_or(|d| d.iter().any(|f| std::ptr::eq(*f, *e))))
        .filter_map(|e| entry_canvas_ref(e).map(|url| (e, url)))
        .collect();
    let mut swapped = HashSet::new();
    if swaps.is_empty() {
        return swapped;
    }
    for (node_id, url, _) in canvas_urls.iter_mut() {
        let Some(node) = scene.nodes.get(node_id) else {
            continue;
        };
        if node.ty != BbNodeType::WidgetCanvas {
            continue;
        }
        let matched = swaps
            .iter()
            .rev()
            .find(|(entry, _)| crate::bb_brand_apply::entry_matches_scene(entry, *node_id, node, scene));
        if let Some((entry, new_url)) = matched {
            log::debug!(
                "canvas_swap: slot '{}' {} -> {} (entry '{}')",
                node.name,
                url,
                new_url,
                entry.get("name").and_then(|v| v.as_str()).unwrap_or_default()
            );
            *url = (*new_url).to_owned();
            swapped.insert(crate::record_name::extract_record_name(new_url).to_ascii_lowercase());
        }
    }
    swapped
}

#[cfg(test)]
mod tests {
    use super::super::resolve_canvas_graph_with_defaults;
    use crate::defaults::DefaultValueRegistry;

    const TAG_ITEM: &str = "00000000-0000-0000-0000-00000000a001";
    const TAG_FLAG: &str = "00000000-0000-0000-0000-00000000a002";

    fn tag(id: &str) -> serde_json::Value {
        serde_json::json!({"_RecordName_": format!("Tag.{id}"), "_RecordId_": id})
    }

    fn marker_canvas(record: &str, marker: &str) -> serde_json::Value {
        serde_json::json!({
            "_RecordName_": format!("BuildingBlocks_Canvas.{record}"),
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"_Type_": "Vec3", "x": 10.0, "y": 10.0, "z": 0.0},
                "scene": [{"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                           "name": marker, "isActive": true}],
                "operations": []
            }
        })
    }

    /// The power list: no own `style` link; its `s_test_hud_2025` brand block
    /// swaps the item slot whose PARENT carries both item tags.
    fn list_canvas() -> serde_json::Value {
        serde_json::json!({
            "_RecordName_": "BuildingBlocks_Canvas.Test_SwapList",
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
                "brandStyles": [{
                    "_Type_": "BuildingBlocks_BrandStyles",
                    "brandIdentifier": "file://./../styles/s_test_hud_2025.json",
                    "entries": [{
                        "_Type_": "BuildingBlocks_StyleEntry", "name": "Swap Item",
                        "conditionsList": [{"_Type_": "BuildingBlocks_StyleConditionList",
                            "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionParent",
                                "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionAllOfCondition",
                                    "conditions": [
                                        {"_Type_": "BuildingBlocks_StyleSelectorConditionTag", "tag": tag(TAG_FLAG)},
                                        {"_Type_": "BuildingBlocks_StyleSelectorConditionTag", "tag": tag(TAG_ITEM)}
                                    ]}]}]}],
                        "modifiers": [{"_Type_": "BuildingBlocks_FieldModifierRecordRef",
                            "field": {"_Type_": "BuildingBlocks_FieldModifierRecordRefTypeCanvasReferenceRecord",
                                      "value": "file://./test_brand_item.json"}}],
                        "transitions": []}]
                }],
                "scene": [
                    {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "list", "isActive": true},
                    {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "item", "parent": "_PointsTo_:ptr:1", "isActive": true,
                     "styleTags": [tag(TAG_ITEM), tag(TAG_FLAG)]},
                    {"_Pointer_": "ptr:3", "_Type_": "BuildingBlocks_WidgetCanvas",
                     "name": "canvas_item", "parent": "_PointsTo_:ptr:2",
                     "isActive": true, "instantiated": true,
                     "canvas": "file://./test_generic_item.json"}
                ],
                "operations": []
            }
        })
    }

    /// The MFD view: carries the brand `style` link the list inherits.
    fn root_canvas() -> serde_json::Value {
        serde_json::json!({
            "_RecordName_": "BuildingBlocks_Canvas.Test_SwapRoot",
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
                "style": "file://./../styles/s_test_hud_2025.json",
                "scene": [
                    {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "root", "isActive": true},
                    {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_WidgetCanvas",
                     "name": "canvas_list", "parent": "_PointsTo_:ptr:1",
                     "isActive": true, "instantiated": true,
                     "canvas": "file://./test_swap_list.json"}
                ],
                "operations": []
            }
        })
    }

    fn fetcher(path: &str) -> Result<serde_json::Value, String> {
        let p = path.to_ascii_lowercase();
        if p.contains("test_swap_list") {
            Ok(list_canvas())
        } else if p.contains("test_brand_item") {
            Ok(marker_canvas("Test_BrandItem", "brand_marker"))
        } else if p.contains("test_generic_item") {
            Ok(marker_canvas("Test_GenericItem", "generic_marker"))
        } else {
            Err(format!("no record for '{path}'"))
        }
    }

    const TAG_SCREEN: &str = "00000000-0000-0000-0000-00000000a003";
    const TAG_EXTRA: &str = "00000000-0000-0000-0000-00000000a004";
    const TAG_SLOT: &str = "00000000-0000-0000-0000-00000000a005";

    fn set_canvas_entry(name: &str, tag_id: &str, canvas: &str) -> serde_json::Value {
        serde_json::json!({
            "_Type_": "BuildingBlocks_StyleEntry", "name": name,
            "conditionsList": [{"_Type_": "BuildingBlocks_StyleConditionList",
                "conditions": [{"_Type_": "BuildingBlocks_StyleSelectorConditionTag", "tag": tag(tag_id)}]}],
            "modifiers": [{"_Type_": "BuildingBlocks_FieldModifierRecordRef",
                "field": {"_Type_": "BuildingBlocks_FieldModifierRecordRefTypeCanvasReferenceRecord",
                          "value": canvas}}],
            "transitions": []})
    }

    /// Master-mode shape: Pass 1 picks `Set Canvas (Screen)` (its tag sits on
    /// the more-tagged root widget, no WidgetCanvas host); the plain
    /// `Set Canvas` entry matches the slot but lost the pick.
    fn mode_master_canvas() -> serde_json::Value {
        serde_json::json!({
            "_RecordName_": "BuildingBlocks_Canvas.Test_ModeMaster",
            "_RecordValue_": {
                "_Type_": "BuildingBlocks_Canvas",
                "size": {"_Type_": "Vec3", "x": 100.0, "y": 100.0, "z": 0.0},
                "style": "file://./../styles/s_test_hud.json",
                "brandStyles": [{
                    "_Type_": "BuildingBlocks_BrandStyles",
                    "brandIdentifier": "file://./../styles/s_test_hud.json",
                    "entries": [
                        set_canvas_entry("Set Canvas", TAG_SLOT, "file://./test_plain_mode.json"),
                        set_canvas_entry("Set Canvas (Screen)", TAG_SCREEN, "file://./test_screen_mode.json")
                    ]}],
                "scene": [
                    {"_Pointer_": "ptr:1", "_Type_": "BuildingBlocks_DisplayWidget",
                     "name": "root", "isActive": true,
                     "styleTags": [tag(TAG_SCREEN), tag(TAG_EXTRA)]},
                    {"_Pointer_": "ptr:2", "_Type_": "BuildingBlocks_WidgetCanvas",
                     "name": "canvas_mode", "parent": "_PointsTo_:ptr:1",
                     "isActive": true, "instantiated": true,
                     "styleTags": [tag(TAG_SLOT)],
                     "canvas": "file://./test_default_mode.json"}
                ],
                "operations": []
            }
        })
    }

    #[test]
    fn pass1_canvas_ref_pick_blocks_losing_entry_swap() {
        let fetch = |path: &str| -> Result<serde_json::Value, String> {
            let p = path.to_ascii_lowercase();
            if p.contains("test_screen_mode") {
                Ok(marker_canvas("Test_ScreenMode", "screen_marker"))
            } else if p.contains("test_plain_mode") {
                Ok(marker_canvas("Test_PlainMode", "plain_marker"))
            } else if p.contains("test_default_mode") {
                Ok(marker_canvas("Test_DefaultMode", "default_marker"))
            } else {
                Err(format!("no record for '{path}'"))
            }
        };
        let scene = resolve_canvas_graph_with_defaults(
            &mode_master_canvas(),
            Some("test"),
            &fetch,
            None,
            None,
            &DefaultValueRegistry::default(),
        )
        .expect("resolve");
        let count = |name: &str| scene.nodes.values().filter(|n| n.name == name).count();
        assert_eq!(count("screen_marker"), 1, "Pass 1's pick must render once");
        assert_eq!(count("plain_marker"), 0, "the losing Set Canvas entry must not fill the slot too");
    }

    #[test]
    fn inherited_brand_entry_swaps_authored_slot_canvas() {
        let scene = resolve_canvas_graph_with_defaults(
            &root_canvas(),
            Some("test"),
            &fetcher,
            None,
            None,
            &DefaultValueRegistry::default(),
        )
        .expect("resolve");
        let count = |name: &str| scene.nodes.values().filter(|n| n.name == name).count();
        assert_eq!(count("brand_marker"), 1, "inherited brand's item canvas must replace the slot's");
        assert_eq!(count("generic_marker"), 0, "the authored generic item must not render");
    }
}
