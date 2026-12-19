use serde_json::json;

use super::*;
use crate::defaults::DefaultValueRegistry;

fn resolver() -> BindingResolver {
    BindingResolver {
        widget_to_path: Default::default(),
        widget_to_loc_key: Default::default(),
        widget_to_input_ptrs: Default::default(),
        widget_field_to_input_ptrs: Default::default(),
        field_name_to_input_ptrs: Default::default(),
        ptr_to_op: Default::default(),
        ptr_to_path: Default::default(),
        widget_to_string: Default::default(),
        static_variable_values: Default::default(),
    }
}

    #[test]
    fn text_at_key_resolves_via_loc_map() {
        let resolver = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("foo".to_string(), "POWER MANAGEMENT".to_string())].into());

        let raw = json!({"text": "@foo"});
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "POWER MANAGEMENT");
    }

    #[test]
    fn text_literal_returned_as_is() {
        let resolver = resolver();
        let defaults = DefaultValueRegistry::default();

        let raw = json!({"text": "Hello World"});
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "Hello World");
    }

    #[test]
    fn loc_string_field_resolved() {
        let resolver = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("mykey".to_string(), "My Label".to_string())].into());

        // `locString` field carries the loc key; `text` is absent.
        let raw = json!({"locString": "@mykey"});
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "My Label");
    }

    #[test]
    fn loc_string_field_respects_case_modifier() {
        let resolver = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("mykey".to_string(), "My Label".to_string())].into());

        let raw = json!({
            "locString": "@mykey",
            "labelProperties": {
                "caseModifier": "Upper"
            }
        });
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "MY LABEL");
    }

    #[test]
    fn top_level_case_modifier_applies_to_loc_string_field() {
        let resolver = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("mykey".to_string(), "My Label".to_string())].into());

        let raw = json!({
            "locString": "@mykey",
            "caseModifier": "Upper"
        });
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "MY LABEL");
    }

    #[test]
    fn label_properties_case_modifier_upper_applied() {
        let resolver = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("info_kiosks_logoscreen_001".to_string(), "Touch to start".to_string())].into());

        let raw = json!({
            "labelProperties": {
                "label": "@Info_Kiosks_LogoScreen_001",
                "caseModifier": "Upper"
            }
        });
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "TOUCH TO START");
    }

    #[test]
    fn loc_empty_sentinel_skipped() {
        let resolver = resolver();
        let defaults = DefaultValueRegistry::default();

        // @LOC_EMPTY resolves to "" (suppressed sentinel) — must not emit that.
        let raw = json!({"locString": "@LOC_EMPTY"});
        let result = resolver.resolve_text_detailed(0, &raw, &defaults);
        assert_eq!(result.text, "");
    }

    /// Build a resolver where node 5 is a component-parameter-driven label: it has
    /// a `ComponentLabelProperties` with a placeholder `label`, plus a
    /// `LocalizedField → ParamInput0` op whose `LocalizedComponentParameter`
    /// resolves to `param_default`. `node_raw` carries the placeholder label.
    fn param_label_resolver(param_default: &str) -> (BindingResolver, serde_json::Value) {
        let mut r = resolver();
        // The LocalizedComponentParameter op (the field's runtime content source).
        r.ptr_to_op.insert(
            70,
            json!({
                "_Pointer_": "ptr:70",
                "_Type_": "BuildingBlocks_BindingsLocalizedComponentParameter",
                "parameter": "ParamInput0",
                "defaultValue": param_default
            }),
        );
        r.widget_field_to_input_ptrs.insert((5, "ParamInput0".to_string()), vec![70]);
        r.widget_to_input_ptrs.insert(5, vec![70]);
        let raw = json!({
            "labelProperties": {
                "_Type_": "BuildingBlocks_ComponentLabelProperties",
                "label": "@placeholder_loadout",
                "caseModifier": "Upper"
            }
        });
        (r, raw)
    }

    /// An inactive component-parameter-driven label (its param resolves to
    /// `@LOC_PLACEHOLDER`) renders EMPTY — the authored `labelProperties.label`
    /// placeholder must NOT leak (the footer "LOADOUT" bug).
    #[test]
    fn component_param_label_with_empty_param_resolves_empty() {
        let (r, raw) = param_label_resolver("@LOC_PLACEHOLDER");
        let mut defaults = DefaultValueRegistry::default();
        // Prove the placeholder would otherwise resolve to visible text.
        defaults.merge_localization([("placeholder_loadout".to_string(), "LOADOUT".to_string())].into());
        let result = r.resolve_text_detailed(5, &raw, &defaults);
        assert_eq!(result.text, "", "empty param ⇒ empty field, not the placeholder label");
    }

    /// An active component-parameter-driven label shows the PARAM value (with the
    /// authored case modifier), not the placeholder label.
    #[test]
    fn component_param_label_with_content_uses_param_and_case_modifier() {
        let (r, raw) = param_label_resolver("@screen_name");
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([
            ("screen_name".to_string(), "Target Status".to_string()),
            ("placeholder_loadout".to_string(), "LOADOUT".to_string()),
        ].into());
        let result = r.resolve_text_detailed(5, &raw, &defaults);
        assert_eq!(result.text, "TARGET STATUS", "param value wins, upper-cased; placeholder ignored");
    }

    /// A static label (no `ParamInput0` binding) still uses `labelProperties.label`.
    #[test]
    fn static_label_without_param_binding_uses_label() {
        let r = resolver();
        let mut defaults = DefaultValueRegistry::default();
        defaults.merge_localization([("hud_notarget".to_string(), "NO TARGET".to_string())].into());
        let raw = json!({
            "labelProperties": {
                "_Type_": "BuildingBlocks_ComponentLabelProperties",
                "label": "@hud_NoTarget"
            }
        });
        let result = r.resolve_text_detailed(5, &raw, &defaults);
        assert_eq!(result.text, "NO TARGET");
    }

    /// `LocalizedSIUnitFromNumber` with a real `unitSuffix` appends the localized
    /// SI unit symbol (`text_ui_SIUnit_<suffix>`): the velocity-num HUD readout
    /// renders "0m/s", not the bare "0". `forcedSIPrefix=Unit` pins the base unit.
    #[test]
    fn si_unit_speed_appends_localized_unit_symbol() {
        let mut r = resolver();
        r.ptr_to_op.insert(7, json!({"_Type_": "_SynthNumberParam_", "resolvedNumber": 0.0}));
        r.ptr_to_op.insert(24, json!({
            "_Type_": "BuildingBlocks_BindingsLocalizedSIUnitFromNumber",
            "nPlaces": 0,
            "unitSuffix": "Speed",
            "forcedSIPrefix": "Unit",
            "input": "_PointsTo_:ptr:7"
        }));
        let mut defaults = DefaultValueRegistry::default();
        // The live global.ini supplies this at runtime; the test mirrors it.
        defaults.merge_localization([("text_ui_siunit_speed".to_string(), "m/s".to_string())].into());
        let out = r.eval_localized_ptr(24, &defaults, &mut std::collections::HashSet::new());
        assert_eq!(out.as_deref(), Some("0m/s"));
    }

    /// `forcedSIPrefix=Kilo` FORCES the kilo prefix (÷1000 + "k") regardless of
    /// magnitude — the MFD-radar range readout renders 700 m as "0.7km" (number
    /// 0.7, prefix "k", Distance unit "m"). Distinct from the auto-scale path
    /// (only scales magnitude ≥ 1000) and the "Unit" base path.
    #[test]
    fn si_unit_forced_kilo_prefix_scales_and_prefixes() {
        let mut r = resolver();
        r.ptr_to_op.insert(7, json!({"_Type_": "_SynthNumberParam_", "resolvedNumber": 700.0}));
        r.ptr_to_op.insert(24, json!({
            "_Type_": "BuildingBlocks_BindingsLocalizedSIUnitFromNumber",
            "nPlaces": 1,
            "unitSuffix": "Distance",
            "forcedSIPrefix": "Kilo",
            "input": "_PointsTo_:ptr:7"
        }));
        let mut defaults = DefaultValueRegistry::default();
        // The live global.ini supplies this at runtime; the test mirrors it.
        defaults.merge_localization([("text_ui_siunit_distance".to_string(), "m".to_string())].into());
        let out = r.eval_localized_ptr(24, &defaults, &mut std::collections::HashSet::new());
        assert_eq!(out.as_deref(), Some("0.7km"));
    }

    /// `unitSuffix=None` adds no unit (the g-force readout, whose "G" comes from a
    /// later `LocalizationCombine`): the SIUnit op stays the bare formatted number.
    #[test]
    fn si_unit_none_suffix_adds_no_unit() {
        let mut r = resolver();
        r.ptr_to_op.insert(7, json!({"_Type_": "_SynthNumberParam_", "resolvedNumber": 0.0}));
        r.ptr_to_op.insert(13, json!({
            "_Type_": "BuildingBlocks_BindingsLocalizedSIUnitFromNumber",
            "nPlaces": 1,
            "unitSuffix": "None",
            "forcedSIPrefix": "Unit",
            "input": "_PointsTo_:ptr:7"
        }));
        let defaults = DefaultValueRegistry::default();
        let out = r.eval_localized_ptr(13, &defaults, &mut std::collections::HashSet::new());
        assert_eq!(out.as_deref(), Some("0.0"));
    }

    /// `forcedSIPrefix` other than `Unit` keeps the magnitude prefix (the emissions
    /// "3.5K"); a non-None suffix is appended after it.
    #[test]
    fn si_unit_auto_prefix_keeps_magnitude_scaling() {
        let mut r = resolver();
        r.ptr_to_op.insert(7, json!({"_Type_": "_SynthNumberParam_", "resolvedNumber": 3500.0}));
        r.ptr_to_op.insert(9, json!({
            "_Type_": "BuildingBlocks_BindingsLocalizedSIUnitFromNumber",
            "nPlaces": 1,
            "unitSuffix": "None",
            "forcedSIPrefix": "INVALID",
            "input": "_PointsTo_:ptr:7"
        }));
        let defaults = DefaultValueRegistry::default();
        let out = r.eval_localized_ptr(9, &defaults, &mut std::collections::HashSet::new());
        assert_eq!(out.as_deref(), Some("3.5K"));
    }


/// Debug-log capture for the label-miss tests: the fleet scoreboard counts the
/// `unresolved labelProperties.label` debug lines as missing localization keys.
mod label_miss_log {
    use std::sync::{Mutex, Once};

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static INIT: Once = Once::new();

    struct Capture;
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            let msg = record.args().to_string();
            if msg.contains("unresolved labelProperties.label") {
                LINES.lock().unwrap().push(msg);
            }
        }
        fn flush(&self) {}
    }

    /// Lines logged so far that mention `key` (keys are unique per test).
    pub(super) fn lines_for(key: &str) -> usize {
        INIT.call_once(|| {
            let _ = log::set_logger(&Capture);
            log::set_max_level(log::LevelFilter::Debug);
        });
        LINES.lock().unwrap().iter().filter(|l| l.contains(key)).count()
    }
}

/// A key that IS in the localization table with an empty value (the game INI
/// has `LOC_EMPTY=` and the registry maps `LOC_PLACEHOLDER` to "") is resolved,
/// not missing: it must not be logged as an unresolved key (WOR-2010: all 978
/// "missing keys" in the WOR-1814 fleet table were these two sentinels).
#[test]
fn empty_valued_label_key_is_not_logged_as_unresolved() {
    label_miss_log::lines_for("");
    let r = resolver();
    let mut defaults = DefaultValueRegistry::default();
    defaults.merge_localization([("wor2010_empty_sentinel".to_string(), String::new())].into());
    let raw = json!({"labelProperties": {"label": "@WOR2010_Empty_Sentinel"}});
    assert_eq!(r.resolve_text_detailed(0, &raw, &defaults).text, "");
    assert_eq!(label_miss_log::lines_for("WOR2010_Empty_Sentinel"), 0);
}

/// A key absent from the localization table is a real miss and stays logged.
#[test]
fn absent_label_key_is_logged_as_unresolved() {
    label_miss_log::lines_for("");
    let r = resolver();
    let defaults = DefaultValueRegistry::default();
    let raw = json!({"labelProperties": {"label": "@WOR2010_Absent_Key"}});
    r.resolve_text_detailed(0, &raw, &defaults);
    assert_eq!(label_miss_log::lines_for("WOR2010_Absent_Key"), 1);
}
