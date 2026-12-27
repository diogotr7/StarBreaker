//! Synthetic archive tests for catalogue sources, clip assets and skeleton animation extraction.

use super::*;
use crate::character::Gender;
use crate::test_archive;

const AIM_INFO: u32 = 0x1BBC4103;
const AIM_DATA: u32 = 0xF5C6EB5B;
const SKELETON: &str = "Objects/Test/rig.chr";
const AIM: &str = "animations/test/loose/turn.aim";

fn ivo(chunks: &[(u32, &[u8])]) -> Vec<u8> {
    let mut bytes = b"#ivo".to_vec();
    bytes.extend_from_slice(&0x900_u32.to_le_bytes());
    bytes.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    let mut offset = (16 + 16 * chunks.len()) as u64;
    for (kind, chunk) in chunks {
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
        offset += chunk.len() as u64;
    }
    for (_, chunk) in chunks {
        bytes.extend_from_slice(chunk);
    }
    bytes
}

fn skeleton() -> Vec<u8> {
    let mut bytes = vec![0; 48 + 16];
    bytes[..4].copy_from_slice(&1_u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&5_u32.to_le_bytes());
    bytes[56..58].copy_from_slice(&(-1_i16).to_le_bytes());
    bytes.extend_from_slice(b"Root\0");
    for _ in 0..2 {
        for value in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    ivo(&[(starbreaker_chunks::known_types::ivo::COMPILED_BONES, &bytes)])
}

fn block(signature: &[u8; 4]) -> Vec<u8> {
    let mut bytes = vec![0; 40];
    bytes[..4].copy_from_slice(signature);
    bytes[4..6].copy_from_slice(&1_u16.to_le_bytes());
    bytes[12..16].copy_from_slice(&crate::animation::bone_name_hash("Root").to_le_bytes());
    // Two uncompressed translation keys, at frames 0 and 5.
    bytes[28..30].copy_from_slice(&2_u16.to_le_bytes());
    bytes[30..32].copy_from_slice(&0xC000_u16.to_le_bytes());
    bytes[32..36].copy_from_slice(&24_u32.to_le_bytes());
    bytes[36..40].copy_from_slice(&26_u32.to_le_bytes());
    bytes.extend_from_slice(&[0, 5]);
    for value in [0.0_f32, 1.0, 2.0, 3.0, 4.0, 5.0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn aim(end_frame: u32) -> Vec<u8> {
    let mut header = [0; 16];
    header[..4].copy_from_slice(&1_u32.to_le_bytes());
    header[4..6].copy_from_slice(&20_u16.to_le_bytes());
    header[6..8].copy_from_slice(&1_u16.to_le_bytes());
    header[12..].copy_from_slice(&end_frame.to_le_bytes());
    ivo(&[(AIM_INFO, &header), (AIM_DATA, &block(b"#caf"))])
}

fn caf_info() -> [u8; 48] {
    let mut bytes = [0; 48];
    bytes[4..6].copy_from_slice(&25_u16.to_le_bytes());
    bytes[6..8].copy_from_slice(&1_u16.to_le_bytes());
    bytes[16..20].copy_from_slice(&5_u32.to_le_bytes());
    bytes
}

fn caf() -> Vec<u8> {
    ivo(&[(0x4733C6ED, &caf_info()), (0xA9496CB5, &block(b"#caf"))])
}

fn dba(clip_id: &str) -> Vec<u8> {
    let mut metadata = vec![0; 8];
    metadata[..4].copy_from_slice(&1_u32.to_le_bytes());
    metadata.extend_from_slice(&caf_info());
    metadata.extend_from_slice(clip_id.as_bytes());
    metadata.push(0);
    ivo(&[(0xF7351608, &metadata), (0x194FBC50, &block(b"#dba"))])
}

#[test]
fn skeleton_animation_extraction_ignores_explicit_aim_entries() {
    let archive = |extra| {
        let params = crate::test_xml::encode(&format!(
            r#"<Params><AnimationList>
            <Animation name="stand" path="animations/test/loose/stand.caf"/>
            {extra}
            </AnimationList></Params>"#,
        ));
        test_archive::archive(&[
            (r"Data\Objects\Test\rig.chr", skeleton()),
            (r"Data\Objects\Test\rig.chrparams", params),
            (r"Data\animations\test\loose\stand.caf", caf()),
            (r"Data\animations\test\loose\turn.aim", aim(5)),
        ])
    };
    let caf_only = archive("");
    let caf_and_aim =
        archive(r#"<Animation name="aim_grid" path="animations/test/loose/turn.aim"/>"#);
    for endpoints in [false, true] {
        let extract = |p4k| {
            crate::animation::extraction::extract_skeleton_json(p4k, SKELETON, true, endpoints)
                .unwrap()
                .unwrap()
        };
        let expected = extract(&caf_only.p4k);
        assert_eq!(expected.as_array().unwrap().len(), 1);
        assert_eq!(expected[0]["name"], "stand");
        let actual = extract(&caf_and_aim.p4k);
        let names = |value: &Value| {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|clip| clip["name"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&actual), names(&expected), "endpoints={endpoints}");
        assert_eq!(actual, expected, "endpoints={endpoints}");
    }
}

#[test]
fn a_short_aim_header_exports_timed_bone_keys() {
    const DBA_ID: &str = "animations/test/loose/turn.caf";
    const CAF_ID: &str = "animations/test/loose/stand.caf";
    const NAMED_AIM: &str = "animations/test/named/set.aim";
    let params = crate::test_xml::encode(
        r##"<Params><AnimationList>
        <Animation name="#filepath" path="Animations/Test"/>
        <Animation name="$TracksDatabase" path="animations/test/rig.dba"/>
        <Animation name="*" path="loose/*.caf"/>
        <Animation name="*" path="loose/*.aim"/>
        <Animation name="named" path="named/set.aim"/>
        </AnimationList></Params>"##,
    );
    let fixture = test_archive::archive(&[
        (r"Data\Objects\Test\rig.chr", skeleton()),
        (r"Data\Objects\Test\rig.chrparams", params),
        (r"Data\animations\test\rig.dba", dba(DBA_ID)),
        (r"Data\animations\test\loose\turn.caf", caf()),
        (r"Data\animations\test\loose\stand.caf", caf()),
        (r"Data\animations\test\loose\turn.aim", aim(5)),
        (r"Data\animations\test\named\set.aim", aim(5)),
        (r"Data\animations\outside\unregistered.aim", Vec::new()),
    ]);
    let catalogue =
        ClipCatalogue::load_for_skeleton(&fixture.p4k, SKELETON.into(), Gender::Female, "test")
            .unwrap();
    assert_eq!(catalogue.clips.len(), 4);
    for (id, source, fps, additive) in [
        (DBA_ID, "animations/test/rig.dba", 25, false),
        (CAF_ID, CAF_ID, 25, false),
        (AIM, AIM, 20, true),
        (NAMED_AIM, NAMED_AIM, 20, true),
    ] {
        let entry = catalogue.clip(id).unwrap();
        assert_eq!(
            (&*entry.source, entry.fps, entry.frames, entry.additive),
            (source, fps, 6, additive)
        );
    }
    let root = std::env::temp_dir().join(format!("synthetic-aim-assets-{}", std::process::id()));
    let ids = [DBA_ID.into(), CAF_ID.into(), AIM.into()];
    let (paths, report) = ensure_clip_assets(&fixture.p4k, &catalogue, &root, &ids).unwrap();
    assert_eq!(report.written.len(), ids.len());
    assert_eq!(paths[DBA_ID], "Data/animations/test/loose/turn.clip.json");
    assert_eq!(paths[AIM], "Data/animations/test/loose/turn.aim.clip.json");
    let clip: Value =
        serde_json::from_slice(&std::fs::read(root.join(&paths[AIM])).unwrap()).unwrap();
    assert_eq!(clip["fps"], 20);
    assert_eq!(clip["frames"], 6);
    assert_eq!(clip["additive"], true);
    assert_eq!(clip["bones"][0]["bone"], "Root");
    assert_eq!(clip["bones"][0]["translation"]["times"], json!([0.0, 0.25]));
    assert_eq!(
        clip["bones"][0]["translation"]["values"],
        json!([[0.0, 1.0, 2.0], [3.0, 4.0, 5.0]])
    );
    for path in paths.values() {
        std::fs::remove_file(root.join(path)).unwrap();
    }
}
