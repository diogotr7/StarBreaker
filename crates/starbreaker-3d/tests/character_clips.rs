//! The player clip catalogue and clip assets of `character clips` (WOR-2076)
//! on the game data: the engine's list (`.dba` clips and loose `.caf` files),
//! and one pose written as a skeleton-local asset.
//!
//! Gated on `Data.p4k` being accessible; skips gracefully when absent.

use std::path::PathBuf;
use std::sync::OnceLock;

use starbreaker_3d::character::Gender;
use starbreaker_3d::character::clip_asset::{clip_asset_path, ensure_clip_assets};
use starbreaker_3d::character::clip_catalogue::{ClipCatalogue, ClipEntry};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

const DEFAULT_P4K_PATH: &str = r"C:\Program Files\Roberts Space Industries\StarCitizen\LIVE\Data.p4k";

struct Loaded {
    p4k: MappedP4k,
    male: ClipCatalogue,
    female: ClipCatalogue,
}

/// The game data and both catalogues, loaded once for all tests.
fn loaded() -> Option<&'static Loaded> {
    static LOADED: OnceLock<Option<Loaded>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            let path = std::env::var("SC_DATA_P4K").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(DEFAULT_P4K_PATH));
            if !path.exists() {
                eprintln!("Data.p4k not found at {}, skipping", path.display());
                return None;
            }
            let p4k = MappedP4k::open(&path).expect("open p4k");
            let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
            let db = Database::from_bytes(&dcb).unwrap();
            let load = |g| {
                let started = std::time::Instant::now();
                let c = ClipCatalogue::load(&p4k, &db, g, "test").unwrap();
                eprintln!("{} catalogue: {} clips in {:.1} s", c.gender, c.clips.len(), started.elapsed().as_secs_f64());
                c
            };
            let (male, female) = (load(Gender::Male), load(Gender::Female));
            Some(Loaded { p4k, male, female })
        })
        .as_ref()
}

fn group<'a>(c: &'a ClipCatalogue, name: &str) -> Vec<&'a ClipEntry> {
    c.clips.iter().filter(|e| e.group.eq_ignore_ascii_case(name)).collect()
}

/// Each sex lists the emotes and the shop loadout display poses, from the
/// skeleton's own `.chrparams`; ids are unique and sorted by group, name.
#[test]
fn catalogues_list_emotes_and_display_poses() {
    let Some(l) = loaded() else { return };
    for c in [&l.male, &l.female] {
        assert!(c.chrparams.to_lowercase().ends_with(".chrparams"), "{}", c.chrparams);
        let emotes = group(c, "emotes").into_iter().filter(|e| e.source.to_lowercase().ends_with("/emotes.dba")).count();
        assert!(emotes > 50, "{}: {emotes} clips of emotes.dba", c.gender);
        let poses = group(c, "shop_loadout_display_poses");
        assert!(!poses.is_empty(), "{}: no display poses", c.gender);
        let mut ids: Vec<&str> = c.clips.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), c.clips.len(), "{}: ids are unique", c.gender);
        assert!(c.clips.windows(2).all(|w| (&w[0].group, &w[0].name) <= (&w[1].group, &w[1].name)));
        assert!(c.clips.iter().all(|e| e.fps > 0 && e.frames > 0 && e.id == e.id.to_lowercase()));
    }
}

/// A loose `.caf` that a wildcard rule names has its archive path as id and
/// its folder as group.
#[test]
fn a_loose_caf_is_listed_by_its_path() {
    let Some(l) = loaded() else { return };
    let e = l
        .male
        .clips
        .iter()
        .find(|e| e.id.ends_with("/pu_char_customizer/pu_char_custom_idle_m_01.caf"))
        .expect("the customizer idle is listed");
    assert_eq!(e.id, "animations/characters/human/male_v7/pu_char_customizer/pu_char_custom_idle_m_01.caf");
    assert_eq!(e.source.to_lowercase(), e.id, "a loose .caf is its own source");
    assert_eq!((e.name.as_str(), e.group.as_str()), ("pu_char_custom_idle_m_01", "pu_char_customizer"));
    assert_eq!((e.fps, e.frames, e.additive), (30, 300, false));
}

/// A display pose written as an asset: bones of the player skeleton, keys
/// spanning the catalogue's frames, the hips at the bind's height (the values
/// are parent-local in the skeleton's frame). A second call keeps the file.
#[test]
fn a_display_pose_asset_is_skeleton_local() {
    let Some(l) = loaded() else { return };
    let pose = group(&l.male, "shop_loadout_display_poses")[0];
    let root = std::env::temp_dir().join(format!("sb-character-clips-{}", std::process::id()));
    let ids = vec![pose.id.clone()];
    let (paths, report) = ensure_clip_assets(&l.p4k, &l.male, &root, &ids).unwrap();
    assert_eq!(paths[&pose.id], clip_asset_path(&pose.id));
    assert_eq!(report.written, [clip_asset_path(&pose.id)]);
    let asset: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(&paths[&pose.id])).unwrap()).unwrap();

    let skeleton = starbreaker_3d::skeleton::parse_skeleton(&l.p4k.read_file(&format!(r"Data\{}", l.male.skeleton.replace('/', r"\"))).unwrap()).unwrap();
    let bones = asset["bones"].as_array().unwrap();
    assert!(bones.len() > 50, "{} tracks", bones.len());
    for b in bones {
        let name = b["bone"].as_str().unwrap();
        assert!(skeleton.iter().any(|s| s.name == name), "{name} is no skeleton bone");
    }
    let hips = bones.iter().find(|b| b["bone"] == "Hips").expect("hips track");
    let z = hips["translation"]["values"][0][2].as_f64().unwrap() as f32;
    let bind = skeleton.iter().find(|b| b.name == "Hips").unwrap().local_position[2];
    assert!((z - bind).abs() < 0.1 * bind, "hips at {z}, bind {bind}");

    let duration = asset["duration"].as_f64().unwrap();
    let last = bones
        .iter()
        .flat_map(|b| [&b["rotation"]["times"], &b["translation"]["times"]])
        .filter_map(|t| t.as_array()?.last()?.as_f64())
        .fold(0.0, f64::max);
    assert!((last - duration).abs() < 1e-3, "last key {last} s, duration {duration} s ({} frames)", pose.frames);

    let (_, again) = ensure_clip_assets(&l.p4k, &l.male, &root, &ids).unwrap();
    assert_eq!((again.written.len(), again.kept.len()), (0, 1));
    let err = ensure_clip_assets(&l.p4k, &l.male, &root, &["animations/no/such.caf".into()]).unwrap_err();
    assert_eq!(err.code, "invalid_input");
    std::fs::remove_dir_all(&root).ok();
}
