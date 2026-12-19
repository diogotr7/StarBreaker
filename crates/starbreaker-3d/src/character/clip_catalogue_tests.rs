//! Unit tests of the clip catalogue rules (`clip_catalogue.rs`) on synthetic
//! archive names and headers: source expansion, id / name / group, the
//! `.dba`-over-`.caf` rule and the order.

use super::*;

fn info(flags: u32, fps: u16, end_frame: u32) -> AnimInfo {
    AnimInfo { flags, fps, num_controllers: 0, end_frame, start_rotation: [0.0, 0.0, 0.0, 1.0], start_position: [0.0; 3] }
}

fn params() -> ChrParams {
    ChrParams::from_entries([
        ("$TracksDatabase", "Animations/Synthetic/Rig/*/*.dba"),
        ("$TracksDatabase", "Animations/Synthetic/Shared/persistent.dba"),
        ("#filepath", "Animations/Synthetic/Rig"),
        ("*", "*/*.caf"),
        ("*", "*/*.bspace"),
    ])
}

#[test]
fn sources_expand_the_engine_patterns_over_the_archive() {
    let names = [
        r"Data\Animations\Synthetic\Rig\top.dba",
        r"Data\Animations\Synthetic\Rig\a\b\deep.dba",
        r"Data\Animations\Synthetic\Shared\persistent.dba",
        r"Data\Animations\Synthetic\Shared\other.dba",
        r"Data\Animations\Synthetic\Rig\loose\idle.caf",
        r"Data\Animations\Synthetic\Rig\loose\walk.bspace",
        r"Data\Animations\Synthetic\Other\idle.caf",
        r"Engine\Animations\Synthetic\Rig\top.dba",
    ];
    let sources = clip_sources(&params(), names.into_iter());
    assert_eq!(
        sources.dbas,
        [
            "Animations/Synthetic/Rig/a/b/deep.dba",
            "Animations/Synthetic/Rig/top.dba",
            "Animations/Synthetic/Shared/persistent.dba"
        ]
    );
    assert_eq!(sources.cafs, ["Animations/Synthetic/Rig/loose/idle.caf"], "only .caf files are loose clips");
}

#[test]
fn dba_clips_take_their_metadata_name_as_id() {
    let infos = [
        DbaClipInfo { name: "animations/synthetic/rig/gestures/Wave_Add.caf".into(), info: info(3, 30, 60) },
        DbaClipInfo { name: String::new(), info: info(0, 30, 10) },
    ];
    let entries = dba_entries("Animations/Synthetic/Rig/Gestures.dba", &infos);
    assert_eq!(entries.len(), 1, "an unnamed record has no id");
    let e = &entries[0];
    assert_eq!(e.id, "animations/synthetic/rig/gestures/wave_add.caf");
    assert_eq!(e.name, "wave_add");
    assert_eq!(e.group, "Gestures", "the source's stem");
    assert_eq!(e.source, "Animations/Synthetic/Rig/Gestures.dba");
    assert_eq!((e.fps, e.frames, e.additive), (30, 61, true));
}

#[test]
fn a_loose_caf_is_grouped_by_its_folder() {
    let e = caf_entry("Animations/Synthetic/Rig/Loose_Poses/Idle_01.caf", &info(2, 24, 23));
    assert_eq!(e.id, "animations/synthetic/rig/loose_poses/idle_01.caf");
    assert_eq!((e.name.as_str(), e.group.as_str()), ("idle_01", "Loose_Poses"));
    assert_eq!((e.fps, e.frames, e.additive), (24, 24, false), "flags 2 is not additive");
}

#[test]
fn ids_are_unique_dba_first_and_sorted_by_group_then_name() {
    let dba = dba_entries(
        "Animations/Synthetic/Rig/b.dba",
        &[
            DbaClipInfo { name: "animations/synthetic/rig/z/zeta.caf".into(), info: info(0, 30, 1) },
            DbaClipInfo { name: "animations/synthetic/rig/z/alpha.caf".into(), info: info(0, 30, 1) },
        ],
    );
    let again = dba_entries(
        "Animations/Synthetic/Rig/c.dba",
        &[DbaClipInfo { name: "animations/synthetic/rig/z/zeta.caf".into(), info: info(1, 30, 9) }],
    );
    let cafs = [
        caf_entry("Animations/Synthetic/Rig/z/zeta.caf", &info(0, 30, 5)),
        caf_entry("Animations/Synthetic/Rig/a/solo.caf", &info(0, 30, 5)),
    ];
    let merged = merge_entries(dba.into_iter().chain(again), cafs);
    let ids: Vec<(&str, &str)> = merged.iter().map(|e| (e.group.as_str(), e.name.as_str())).collect();
    assert_eq!(ids, [("a", "solo"), ("b", "alpha"), ("b", "zeta")]);
    assert_eq!(merged[2].source, "Animations/Synthetic/Rig/b.dba", "the first .dba entry wins over later ones and the .caf");
}

#[test]
fn engine_paths_and_the_sibling_chrparams() {
    assert_eq!(engine_path(r"Data\Animations\x.dba").as_deref(), Some("Animations/x.dba"));
    assert_eq!(engine_path(r"Engine\x.dba"), None);
    assert_eq!(archive_path("Animations/x.dba"), r"Data\Animations\x.dba");
    assert_eq!(
        sibling_chrparams("Objects/Synthetic/export/rig_skeleton.chr").as_deref(),
        Some("Objects/Synthetic/export/rig_skeleton.chrparams")
    );
    assert_eq!(sibling_chrparams("Objects/Synthetic/v1.2/noext"), None);
    assert_eq!(clip_catalogue_file(Gender::Female), "character_clips_female.json");
}
