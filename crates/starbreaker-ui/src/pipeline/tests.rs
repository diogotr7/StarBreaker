use super::*;

#[test]
fn pipeline_defaults_seeds_placeholder_keys_and_merges_localization() {
    let defaults = DefaultValueRegistry::with_pipeline_defaults(Some(std::collections::HashMap::from([(
        "hud_custom".to_string(),
        "CUSTOM".to_string(),
    )])));

    assert_eq!(defaults.lookup_localization("@hud_custom"), Some("CUSTOM"));
    assert_eq!(defaults.lookup_localization("@loc_placeholder"), Some(""));
    assert_eq!(defaults.lookup_localization("@loc_empty"), Some(""));
}

#[test]
fn fallback_counter_warnings_emit_human_readable_messages() {
    let warnings = fallback_counter_warnings([
        ("swf_candidate_miss", 1),
        ("manufacturer_style_fallback_drak", 2),
        ("ignored_zero", 0),
    ]);

    assert_eq!(warnings.len(), 2);
    assert_eq!(warnings[0], "fallback path used: swf_candidate_miss=1");
    assert_eq!(warnings[1], "fallback path used: manufacturer_style_fallback_drak=2");
}

/// A transit binding overlays its LOCALIZED floor name at the transit panel
/// location path; non-transit bindings reuse the shared registry untouched.
#[test]
fn binding_overlay_registry_pins_localized_floor_name() {
    let mut defaults = DefaultValueRegistry::new();
    defaults.set_localization(std::collections::HashMap::from([(
        "ui_interactor_test_floor".to_string(),
        "Test Floor".to_string(),
    )]));

    let binding = UiBindingView {
        canvas_guid: Some("guid"),
        content_canvas_guid: None,
        binding_kind: Some("physical"),
        manufacturer_id: None,
        helper_name: None,
        default_view_index: None,
        default_screen_slot: None,
        screen_name_loc_key: None,
        transit_location_loc_key: Some("@ui_interactor_test_floor"),
        host_swf_path: None,
        screen_aspect_w_over_h: None,
        rtt_stage: None,
        owner_style: None,
        mfd_background_enabled: None,
        mfd_holographic: None,
    };
    let overlay = binding_overlay_registry(&binding, &defaults)
        .expect("transit binding must produce an overlay");
    assert_eq!(
        overlay.lookup_path("transitdisplay.panelLocation"),
        Some(&crate::canvas::Value::Str("Test Floor".to_string())),
    );

    // Unlocalized key falls back to the bare key (better than nothing).
    let bare = UiBindingView {
        transit_location_loc_key: Some("@ui_interactor_unknown"),
        ..binding
    };
    let overlay = binding_overlay_registry(&bare, &defaults).expect("overlay");
    assert_eq!(
        overlay.lookup_path("transitdisplay.panelLocation"),
        Some(&crate::canvas::Value::Str("ui_interactor_unknown".to_string())),
    );

    // Non-transit binding → no overlay (shared registry reused).
    let none = UiBindingView {
        transit_location_loc_key: None,
        ..binding
    };
    assert!(binding_overlay_registry(&none, &defaults).is_none());
}

/// An MFD binding overlays its dashboard `SMFD.backgroundEnabled` at the MFD
/// namespace boolean the content view's body background reads; a binding
/// without it keeps the shared registry (WOR-2158).
#[test]
fn binding_overlay_registry_pins_mfd_background_enabled() {
    let mut defaults = DefaultValueRegistry::new();
    defaults.insert_path(MFD_BACKGROUND_ENABLED_PATH, crate::canvas::Value::Bool(true));
    let binding = UiBindingView {
        canvas_guid: Some("frame"),
        content_canvas_guid: Some("content"),
        binding_kind: Some("mfd"),
        manufacturer_id: None,
        helper_name: Some("Screen_Support_Left"),
        default_view_index: None,
        default_screen_slot: None,
        screen_name_loc_key: None,
        transit_location_loc_key: None,
        host_swf_path: None,
        screen_aspect_w_over_h: None,
        rtt_stage: None,
        owner_style: None,
        mfd_background_enabled: Some(false),
        mfd_holographic: None,
    };
    let overlay = binding_overlay_registry(&binding, &defaults).expect("mfd overlay");
    assert_eq!(
        overlay.lookup_path("backgroundenabled"),
        Some(&crate::canvas::Value::Bool(false)),
    );
    let unset = UiBindingView { mfd_background_enabled: None, ..binding };
    assert!(binding_overlay_registry(&unset, &defaults).is_none());
}

/// An MFD binding overlays its item's `isHolographic` at the boolean the
/// content view's grounding fill reads (WOR-2169).
#[test]
fn binding_overlay_registry_pins_mfd_holographic() {
    let defaults = DefaultValueRegistry::new();
    let binding = UiBindingView {
        canvas_guid: Some("frame"),
        content_canvas_guid: Some("content"),
        binding_kind: Some("mfd"),
        manufacturer_id: None,
        helper_name: Some("Screen_MFD_Right"),
        default_view_index: None,
        default_screen_slot: None,
        screen_name_loc_key: None,
        transit_location_loc_key: None,
        host_swf_path: None,
        screen_aspect_w_over_h: None,
        mfd_background_enabled: None,
        mfd_holographic: Some(false),
        rtt_stage: None,
        owner_style: None,
    };
    let overlay = binding_overlay_registry(&binding, &defaults).expect("mfd overlay");
    assert_eq!(
        overlay.lookup_path("holographicmfd"),
        Some(&crate::canvas::Value::Bool(false)),
    );
}
