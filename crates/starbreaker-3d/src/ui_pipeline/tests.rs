//! Tests for the ui_pipeline bridge module.

use std::rc::Rc;

use crate::ui_pipeline::canvas_fetcher::{CanvasNameIndex, DatacoreCanvasFetcher};
use crate::ui_pipeline::p4k_fetchers::{P4kSwfFetcher, p4k_swf_candidates, swf_immediate_subdirs};
use crate::ui_pipeline::{
    UiExportData, authored_canvas_size, binding_target_size, datacore_ui_lookup_type_names,
};
use serde_json::json;
use starbreaker_datacore::Database;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::types::{CigGuid, DataMapping, Record, StringId2, StructDefinition};
use starbreaker_p4k::MappedP4k;
use starbreaker_ui::pipeline::{CanvasFetcher, SwfFetcher};

#[test]
fn authored_canvas_size_reads_record_value_size() {
    let canvas = json!({
        "_RecordValue_": {
            "size": { "x": 1920.0, "y": 1080.0, "z": 0.0 }
        }
    });
    assert_eq!(authored_canvas_size(&canvas), Some((1920, 1080)));
}

#[test]
fn authored_canvas_size_ignores_invalid_size() {
    let canvas = json!({
        "_RecordValue_": {
            "size": { "x": 0.0, "y": 1080.0, "z": 0.0 }
        }
    });
    assert_eq!(authored_canvas_size(&canvas), None);
}

#[test]
fn non_mfd_prefers_authored_canvas_size() {
    assert_eq!(binding_target_size("physical", Some((1920, 1080))), (1920, 1080));
    assert_eq!(binding_target_size("physical", None), (2048, 1024));
}

#[test]
fn mfd_and_radar_keep_fixed_sizes() {
    assert_eq!(binding_target_size("mfd", Some((1920, 1080))), (1600, 900));
    assert_eq!(binding_target_size("radar", Some((1920, 1080))), (1024, 1024));
}

#[test]
fn live_ui_lookup_includes_referenced_ui_support_records() {
    assert!(datacore_ui_lookup_type_names().contains(&"TagDatabase"));
    assert!(datacore_ui_lookup_type_names().contains(&"BuildingBlocks_Timeline"));
}

#[test]
fn swf_candidates_normalize_forward_slashes_to_p4k_paths() {
    assert_eq!(
        p4k_swf_candidates("Data/UI/fonts/Shared/fonts_en.gfx"),
        vec!["Data\\UI\\fonts\\Shared\\fonts_en.gfx".to_string()]
    );
}

#[test]
fn swf_candidates_add_data_prefix_for_relative_paths() {
    assert_eq!(
        p4k_swf_candidates("UI/BuildingBlocks/assets/SWF/Canvas.swf"),
        vec![
            "UI\\BuildingBlocks\\assets\\SWF\\Canvas.swf".to_string(),
            "Data\\UI\\BuildingBlocks\\assets\\SWF\\Canvas.swf".to_string(),
        ]
    );
}

#[test]
fn swf_fetch_uses_first_case_insensitive_match_in_archive_order() {
    // Synthetic stored entries with distinct payloads identify which path won.
    let archive = MappedP4k::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/swf-lookup.p4k"
    ))
    .unwrap();
    let fetcher = P4kSwfFetcher { p4k: &archive };

    for (path, expected) in [
        ("ui/prefixed_first.swf", "first prefixed"),
        ("ui/native_first.swf", "first native"),
        ("data/ui/native_first.swf", "second prefixed"),
        ("DATA/UI/PREFIXED_FIRST.SWF", "first prefixed"),
    ] {
        assert_eq!(fetcher.fetch_swf_bytes(path).unwrap(), expected.as_bytes(), "{path}");
    }
}

#[test]
fn swf_immediate_subdirs_lists_ship_dirs_case_insensitively() {
    // P4K entry names are native (`\`-separated). Their casing is not guaranteed
    // to match the uppercase-brand prefix the resolver builds, so enumeration
    // must be case-insensitive (mirroring `fetch_swf_bytes`'s eq_ignore_ascii_case).
    let names = [
        r"Data\UI\ShipInterface\assets\SWF\DRA\DRAK_Buccaneer\AnnunciatorScreen\AnnunciatorHalve1.swf",
        r"Data\UI\ShipInterface\assets\SWF\DRA\DRAK_Buccaneer\AnnunciatorScreen\AnnunciatorHalve2.swf",
        r"Data\UI\ShipInterface\assets\SWF\DRA\DRAK_Dragonfly\Support_Bespoke_2\TargetStatus.swf",
        r"Data\UI\ShipInterface\assets\SWF\DRA\RadarScreen\Radar.swf",
        r"Data\UI\ShipInterface\assets\SWF\DRA\BrandLevelFile.swf", // direct file → not a subdir
        r"Data\UI\ShipInterface\assets\SWF\AEG\AEGS_Avenger\Foo.swf", // different brand
    ];
    // Prefix built by `p4k_ship_subdirs` (uppercase brand, trailing `\`),
    // deliberately lower-cased here to prove case-insensitive matching.
    let prefix = r"data\ui\shipinterface\assets\swf\dra\";
    let dirs = swf_immediate_subdirs(names.iter().copied(), prefix);
    assert_eq!(
        dirs,
        vec![
            "DRAK_Buccaneer".to_string(),
            "DRAK_Dragonfly".to_string(),
            "RadarScreen".to_string(),
        ],
        "must return deduped, sorted immediate subdirs, excluding brand-level files and other brands"
    );
}

#[test]
fn swf_immediate_subdirs_empty_when_no_match() {
    let names = [r"Data\UI\ShipInterface\assets\SWF\AEG\AEGS_Avenger\Foo.swf"];
    let dirs = swf_immediate_subdirs(names.iter().copied(), r"Data\UI\ShipInterface\assets\SWF\DRA\");
    assert!(dirs.is_empty(), "no DRA entries → empty");
}

#[test]
fn swf_immediate_subdirs_empty_prefix_returns_nothing() {
    // A degenerate empty prefix would otherwise match every entry's leading
    // path segment and enumerate the whole archive's top-level directories.
    let names = [
        r"Data\UI\ShipInterface\assets\SWF\DRA\Radar.swf",
        r"Engine\Fonts\Arial.swf",
    ];
    let dirs = swf_immediate_subdirs(names.iter().copied(), "");
    assert!(
        dirs.is_empty(),
        "empty prefix must enumerate nothing, not every top-level dir: {dirs:?}"
    );
}

#[test]
fn shared_canvas_index_preserves_lookup_order_and_per_fetcher_cache() {
    let mut dcb = DcbBuilder::new();
    let file_name_offset = dcb.add_string1("synthetic.xml");
    let families = ["BuildingBlocks_Canvas", "BuildingBlocks_Style"];
    for (struct_index, family) in families.into_iter().enumerate() {
        let name_offset = dcb.add_string2(family);
        dcb.struct_defs.push(StructDefinition {
            name_offset,
            parent_type_index: -1,
            attribute_count: 0,
            first_attribute_index: 0,
            struct_size: 0,
        });
        dcb.data_mappings.push(DataMapping {
            struct_count: if struct_index == 0 { 2 } else { 1 },
            struct_index: struct_index as i32,
        });
    }
    // Put the style first in record order to exercise family precedence as
    // well as the order of the two canvases within their family.
    let mut add_record = |family: usize, instance_index, id_byte| {
        let name_offset = dcb.add_string2(&format!("{}.SyntheticScreen", families[family]));
        let id = CigGuid::from_bytes([id_byte; 16]);
        dcb.records.push(Record {
            name_offset,
            file_name_offset,
            tag_offset: StringId2(-1),
            struct_index: family as i32,
            id,
            instance_index,
            struct_size: 0,
        });
        id
    };
    let style = add_record(1, 0, 1);
    let first_canvas = add_record(0, 0, 2);
    add_record(0, 1, 3);

    let bytes = dcb.build();
    let db = Database::from_bytes(&bytes).unwrap();
    let export = UiExportData {
        db: &db,
        canvas_names: Default::default(),
        draw_cache: Default::default(),
        map: Default::default(),
        ini: starbreaker_ui::bb_loc_p4k::load_global_ini(|_| None),
    };
    let shared = [export.canvas_fetcher(), export.canvas_fetcher()];
    let independent_indexes = [CanvasNameIndex::build(&db), CanvasNameIndex::build(&db)];
    let independent = independent_indexes
        .each_ref()
        .map(|index| DatacoreCanvasFetcher::new(&db, index));

    for (shared, independent) in shared.iter().zip(&independent) {
        for (name, expected) in [
            ("sYntheticScreen", first_canvas),
            ("buildingblocks_canvas.syntheticscreen", first_canvas),
            ("buildingblocks_style.syntheticscreen", style),
        ] {
            let value = shared.fetch_canvas_by_name(name).unwrap();
            assert_eq!(value, independent.fetch_canvas_by_name(name).unwrap());
            let guid = expected.to_string();
            assert_eq!(value, independent.fetch_canvas_json(&guid).unwrap());
        }
        assert!(shared.fetch_canvas_by_name("MissingSyntheticScreen").is_err());
        assert!(independent.fetch_canvas_by_name("MissingSyntheticScreen").is_err());
    }

    let path = "file://synthetic/SyntheticScreen.json";
    let first = shared[0].fetch_canvas_by_path_shared(path).unwrap();
    let repeated = shared[0].fetch_canvas_by_path_shared(path).unwrap();
    let second = shared[1].fetch_canvas_by_path_shared(path).unwrap();
    assert!(Rc::ptr_eq(&first, &repeated));
    assert_eq!(first, second);
    assert!(!Rc::ptr_eq(&first, &second));
}
