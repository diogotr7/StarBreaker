//! `character build` with the game data (`character::build`,
//! `character::catalogue`): the armour catalogue, and a swap to a piece that
//! is not in the export root, which adds files only.
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use starbreaker_3d::character::build::{CharacterRequest, build_character};
use starbreaker_3d::character::catalogue::{CATALOGUE_FILE, Catalogue};
use starbreaker_3d::character::{Gender, default_wearer_chf_file};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

/// A medium arms piece and a backpack with no `.skin` (C0 spike, WOR-1436).
const ARMS: &str = "cds_armor_medium_arms_01_01_01";
const BACKPACK: &str = "cds_combat_medium_backpack_01_01_01";
/// The undersuit that holds the arms port.
const UNDERSUIT: &str = "cds_undersuit_01_01_01";
/// A core with the backpack's port (`armour_export.rs`).
const CORE: &str = "cds_armor_heavy_core_01_01_01";

fn p4k() -> Option<MappedP4k> {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("no Data.p4k found, skipping");
        return None;
    };
    Some(MappedP4k::open(found.path).expect("open p4k"))
}

fn db_bytes(p4k: &MappedP4k) -> Vec<u8> {
    p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap()
}

fn files(root: &Path) -> BTreeMap<PathBuf, (SystemTime, u64)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                out.insert(entry.path(), (meta.modified().unwrap(), meta.len()));
            }
        }
    }
    out
}

#[test]
fn the_catalogue_lists_the_armour_with_sexes_and_sets() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let catalogue = Catalogue::load(&p4k, &db, &starbreaker_3d::character::catalogue::localization(&p4k), "test");
    let by_type = catalogue.pieces.iter().fold(BTreeMap::<&str, usize>::new(), |mut m, p| {
        *m.entry(p.item_type.as_str()).or_default() += 1;
        m
    });
    let sets = catalogue.pieces.iter().filter_map(|p| p.set.as_deref()).collect::<std::collections::BTreeSet<_>>();
    let no_set = catalogue.pieces.iter().filter(|p| p.set.is_none()).count();
    eprintln!("{} pieces {by_type:?}; {} sets, {no_set} pieces with no set; slot words {:?}",
        catalogue.pieces.len(), sets.len(), catalogue.slot_words);
    // No placeholder names (the engine's reserved `@LOC_PLACEHOLDER` key).
    let placeholder: Vec<(&str, &str)> = catalogue.pieces.iter().filter(|p| p.display_name.contains("PLACEHOLDER")).map(|p| (p.class.as_str(), p.display_name.as_str())).collect();
    assert!(placeholder.is_empty(), "{placeholder:?}");
    // Each armour type of the data is in the catalogue, with its slot word.
    for t in ["Char_Armor_Undersuit", "Char_Armor_Torso", "Char_Armor_Arms", "Char_Armor_Legs", "Char_Armor_Helmet", "Char_Armor_Backpack"] {
        assert!(by_type.get(t).copied().unwrap_or(0) > 0, "{t}");
        assert!(catalogue.slot_words.contains_key(t), "{t}: {:?}", catalogue.slot_words);
    }
    let arms = catalogue.pieces.iter().find(|p| p.class == ARMS).expect("arms");
    assert_eq!(arms.item_type, "Char_Armor_Arms");
    assert_eq!(arms.sexes, ["Male", "Female"]);
    assert!(!arms.rigid);
    let set = arms.set.as_deref().expect("the arms have a set");
    // The set has the core and the legs of the same name.
    let members: Vec<&str> = catalogue.pieces.iter().filter(|p| p.set.as_deref() == Some(set)).map(|p| p.item_type.as_str()).collect();
    assert!(members.contains(&"Char_Armor_Torso") && members.contains(&"Char_Armor_Legs"), "{set}: {members:?}");
    let backpack = catalogue.pieces.iter().find(|p| p.class == BACKPACK).expect("backpack");
    assert!(backpack.rigid);
    assert_eq!(backpack.sexes, ["Male", "Female"]);
    // Each sex the piece has has its mesh asset (a Blender LOD0 file).
    for p in [arms, backpack] {
        let sexes: Vec<&String> = p.mesh_assets.keys().collect();
        assert_eq!(sexes.len(), p.sexes.len(), "{}: {:?}", p.class, p.mesh_assets);
        assert!(p.mesh_assets.values().all(|a| a.starts_with("Data/") && a.ends_with("_LOD0.blend")), "{:?}", p.mesh_assets);
    }
    assert_ne!(arms.mesh_assets["Male"], arms.mesh_assets["Female"]);
    // No class twice.
    let mut classes: Vec<&str> = catalogue.pieces.iter().map(|p| p.class.as_str()).collect();
    classes.sort_unstable();
    classes.dedup();
    assert_eq!(classes.len(), catalogue.pieces.len());
}

#[test]
fn a_swap_to_a_new_piece_adds_files_only() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let request = |wear: &'static [String]| CharacterRequest {
        package: "Swap",
        source_kind: "default",
        source_file: &file,
        chf_bytes: &chf,
        texture_mip: 4,
        wear,
        outfit: false,
        attach: &[],
        choices: Default::default(),
        fast_only: false,
    };
    let first = build_character(&p4k, &db, &root, &request(&[])).unwrap();
    assert!(first.created);
    assert!(first.files.written.iter().any(|f| f == CATALOGUE_FILE));
    let before = files(&root);

    static WEAR: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| vec![UNDERSUIT.into(), ARMS.into(), CORE.into(), BACKPACK.into(), "no_such_piece".into()]);
    let swap = build_character(&p4k, &db, &root, &request(&WEAR)).unwrap();
    assert!(!swap.created);
    assert!(swap.files.kept.iter().any(|f| f == CATALOGUE_FILE));
    let outfit = swap.outfit.as_ref().expect("a swap returns its outfit");
    let pieces = outfit["pieces"].as_array().unwrap();
    let classes: Vec<&str> = pieces.iter().filter_map(|p| p["class"].as_str()).collect();
    assert!(classes.contains(&ARMS) && classes.contains(&UNDERSUIT), "{classes:?}");
    assert_eq!(swap.not_worn.len(), 1, "{:?}", swap.not_worn);
    assert_eq!(swap.not_worn[0].class, "no_such_piece");
    // The arms piece's mesh is new; each file that existed is as it was, but
    // the package's palettes.json, which gets the new pieces' palettes.
    let after = files(&root);
    let palettes_file = root.join("Packages/Swap_LOD0_TEX4/palettes.json");
    for (path, stamp) in before.iter().filter(|(path, _)| **path != palettes_file) {
        assert_eq!(after.get(path), Some(stamp), "{} changed", path.display());
    }
    let new: Vec<String> = after.keys().filter(|p| !before.contains_key(*p)).map(|p| p.strip_prefix(&root).unwrap().display().to_string()).collect();
    assert!(!new.is_empty());
    let arms_geometry = pieces.iter().find(|p| p["class"] == ARMS).unwrap()["geometry"].as_str().unwrap().to_owned();
    let stem = Path::new(&arms_geometry).file_stem().unwrap().to_string_lossy().into_owned();
    assert!(new.iter().any(|p| p.contains(&stem)), "{stem} not in {new:?}");
    // Only the finished materials of the worn items are in the package, and the outfit names each (WOR-3856).
    let items = pieces.iter().chain(outfit["rigid"].as_array().unwrap());
    let materials: std::collections::BTreeSet<&str> = items.filter_map(|p| p["finished"]["materials_file"].as_str()).collect();
    assert!(!materials.is_empty());
    let in_package: std::collections::BTreeSet<&str> = new.iter().map(String::as_str).filter(|p| !p.starts_with("Data/")).collect();
    assert_eq!(in_package, materials);
    assert_eq!(swap.files.written.len(), new.len() + 1, "the new files and palettes.json");
    // A swap writes no scene.blend: the outfit names each piece's mesh and
    // material files, and the bones the pieces add to the skeleton.
    for piece in pieces {
        for key in ["mesh_asset", "material_sidecar"] {
            let path = piece[key].as_str().unwrap_or_else(|| panic!("{key} of {piece}"));
            assert!(root.join(path).is_file(), "{path}");
        }
    }
    // Each graph a piece's sidecar names is in the root: a swap writes the
    // graph files of new pieces too (WOR-1915: without them every material
    // of the piece imported as missing data).
    for piece in pieces {
        let sidecar: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(piece["material_sidecar"].as_str().unwrap())).unwrap()).unwrap();
        for sub in sidecar["submaterials"].as_array().unwrap() {
            if let Some(key) = sub["shader_graph"]["variant_key"].as_str() {
                let graph = format!("{}/{key}.json", starbreaker_3d::shader_graph::GRAPH_DIR);
                assert!(root.join(&graph).is_file(), "{}: {graph}", piece["class"]);
            }
        }
    }
    // A worn piece has the tint palette of the geometry node it wears
    // (`SubGeometry[Tags = gender].Geometry.Palette`: the undersuit has one,
    // the medium arms none), and the package's palettes.json has it: the
    // shaders read it (WOR-1915).
    let palettes: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("Packages/Swap_LOD0_TEX4/palettes.json")).unwrap(),
    )
    .unwrap();
    let undersuit = pieces.iter().find(|p| p["class"] == UNDERSUIT).unwrap();
    assert!(undersuit["palette_id"].is_string(), "the undersuit has no palette_id");
    for piece in pieces.iter().filter(|p| p["palette_id"].is_string()) {
        let listed = palettes["palettes"].as_array().unwrap().iter().any(|p| p["id"] == piece["palette_id"]);
        assert!(listed, "{}: {} not in palettes.json", piece["class"], piece["palette_id"]);
    }
    // The catalogue names each worn item's mesh asset before it is exported
    // (the add-on marks the pieces not in the root yet): the build's name.
    let catalogue: Catalogue = serde_json::from_slice(&std::fs::read(root.join(CATALOGUE_FILE)).unwrap()).unwrap();
    let rigid = outfit["rigid"].as_array().expect("outfit.rigid");
    assert!(rigid.iter().any(|r| r["class"] == BACKPACK), "{rigid:?}");
    let worn = pieces.iter().chain(rigid);
    for item in worn {
        let class = item["class"].as_str().unwrap();
        let entry = catalogue.pieces.iter().find(|p| p.class.eq_ignore_ascii_case(class)).unwrap();
        // In any case: the writer folds a folder to the case of its first file.
        let named = entry.mesh_assets.get("Male").map(|a| a.to_ascii_lowercase());
        assert_eq!(named, item["mesh_asset"].as_str().map(str::to_ascii_lowercase), "{class}");
    }
    let bones = outfit["bones"].as_array().expect("outfit.bones");
    assert!(!bones.is_empty(), "the undersuit adds bones");
    assert!(bones.iter().all(|b| b["length"].as_f64().unwrap() > 0.0 && b["rotation"].as_array().unwrap().len() == 3));
    // The slots: the body's undersuit port, and the worn undersuit's ports,
    // empty ones too (its helmet port).
    let undersuit_port = pieces.iter().find(|p| p["class"] == UNDERSUIT).unwrap()["port_path"].clone();
    let slot_paths: Vec<serde_json::Value> = swap.slots.iter().map(|s| serde_json::json!(s.port_path)).collect();
    assert!(slot_paths.contains(&undersuit_port), "{slot_paths:?}");
    let arms_port = pieces.iter().find(|p| p["class"] == ARMS).unwrap()["port_path"].clone();
    assert!(slot_paths.contains(&arms_port), "{slot_paths:?}");
    // A port with a `DisplayName` has its English name; the helmet hook's
    // key is the engine's reserved `@LOC_EMPTY`: none.
    let named = |port: &str| swap.slots.iter().find(|s| s.owner == UNDERSUIT && s.port_path.last().unwrap() == port).unwrap().display_name.clone();
    assert!(named("Armor_Helmet").is_some_and(|n| !n.is_empty()));
    assert_eq!(named("helmethook_attach"), None);
    let under_undersuit = swap.slots.iter().filter(|s| s.owner == UNDERSUIT).count();
    assert!(under_undersuit >= 2, "{:?}", swap.slots);
    // Without `outfit` and with nothing to wear, the call exports nothing;
    // with it, all armour comes off and the result has that outfit.
    let plain = build_character(&p4k, &db, &root, &request(&[])).unwrap();
    assert!(plain.outfit.is_none());
    assert!(plain.slots.iter().all(|s| s.owner.is_empty()), "{:?}", plain.slots);
    let bare = build_character(&p4k, &db, &root, &CharacterRequest { outfit: true, ..request(&[]) }).unwrap();
    let bare_outfit = bare.outfit.expect("an outfit request returns its outfit");
    assert!(bare_outfit["pieces"].as_array().is_none_or(|p| p.is_empty()), "{bare_outfit}");
    let _ = std::fs::remove_dir_all(&root);
}

/// An outfit change whose assets all exist (WOR-1984): taking the core off
/// the undersuit brings the undersuit's covered zones and its ports back,
/// and the fast outfit export gives the same outfit block as the full
/// export, with no new file.
#[test]
fn a_take_off_from_existing_assets_matches_the_full_export() {
    use starbreaker_3d::character::build::build_options;
    use starbreaker_3d::character::outfit_change::fast_export;
    use starbreaker_3d::character::package::{export_character_outfit, export_character_package_with};
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-fast-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let request = |wear: &'static [String]| CharacterRequest {
        package: "Fast",
        source_kind: "default",
        source_file: &file,
        chf_bytes: &chf,
        texture_mip: 4,
        wear,
        outfit: true,
        attach: &[],
        choices: Default::default(),
        fast_only: false,
    };
    static WITH_CORE: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| vec![UNDERSUIT.into(), CORE.into()]);
    static TAKE_OFF: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| vec![UNDERSUIT.into()]);
    // `fast_only` (`character serve`, WOR-2002): a new package needs an export.
    let fast_only = |wear: &'static [String]| CharacterRequest { fast_only: true, ..request(wear) };
    let refused = build_character(&p4k, &db, &root, &fast_only(&[])).unwrap_err();
    assert_eq!(refused.code, "needs_export", "{refused}");
    assert!(!root.join("Packages/Fast_LOD0_TEX4/scene.json").exists());
    build_character(&p4k, &db, &root, &request(&[])).unwrap();
    // A piece whose assets are not in the root needs an export: no package file changes.
    let before = files(&root);
    let refused = build_character(&p4k, &db, &root, &fast_only(&WITH_CORE)).unwrap_err();
    assert_eq!(refused.code, "needs_export", "{refused}");
    let after = files(&root);
    let package_files = |files: &BTreeMap<PathBuf, (SystemTime, u64)>| {
        files.keys().filter(|p| p.starts_with(root.join("Packages"))).cloned().collect::<Vec<_>>()
    };
    assert_eq!(package_files(&before), package_files(&after));
    let with_core = build_character(&p4k, &db, &root, &request(&WITH_CORE)).unwrap();
    // With its assets in the root, `fast_only` answers as `character build` does.
    let served = build_character(&p4k, &db, &root, &fast_only(&WITH_CORE)).unwrap();
    let built = build_character(&p4k, &db, &root, &request(&WITH_CORE)).unwrap();
    assert_eq!(serde_json::to_value(&served).unwrap(), serde_json::to_value(&built).unwrap());
    assert_eq!(served.outfit, with_core.outfit);

    // The take-off's outfit, from the full export and from the fast one.
    let parsed = starbreaker_chf::ChfFile::from_chf(&chf).unwrap().parse().unwrap();
    let loadout = starbreaker_3d::character::wear::dress_entries(&db, &parsed, &[], &TAKE_OFF).unwrap().entries;
    let opts = build_options(4);
    let scene = with_core.scene.clone();
    let outfit_of = |export: &starbreaker_3d::DecomposedExport| -> serde_json::Value {
        let file = export.files.iter().find(|f| f.relative_path == scene).expect("scene.json");
        serde_json::from_slice::<serde_json::Value>(&file.bytes).unwrap()["root_entity"]["character"]["outfit"].clone()
    };
    let full = export_character_package_with(
        &p4k, &db, &chf, "Fast", &opts, &Default::default(), &loadout, &Default::default(),
    )
    .unwrap();
    let fast = fast_export(&root, &scene, &[], |existing| {
        export_character_outfit(&p4k, &db, &chf, "Fast", &opts, &loadout, &Default::default(), &root, existing)
            .map_err(|e| starbreaker_3d::character::build::BuildError::new("export_failed", e.to_string()))
    })
    .unwrap()
    .expect("every asset of the take-off exists: the fast export");
    let (full, fast) = (outfit_of(&full), outfit_of(&fast));
    assert!(full.is_object());
    for key in full.as_object().unwrap().keys() {
        assert_eq!(fast[key], full[key], "outfit.{key}");
    }
    assert_eq!(fast, full);

    // `character build` takes the fast path: the same outfit, no file written.
    // The full meshes on disk keep their bytes: the outfit export's meshes
    // have no shapes (WOR-2399).
    let meshes = || -> BTreeMap<PathBuf, Vec<u8>> {
        files(&root)
            .into_keys()
            .filter(|p| p.starts_with(root.join("Data")) && p.extension().is_some_and(|e| e == "blend"))
            .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
            .collect()
    };
    let meshes_before = meshes();
    assert!(!meshes_before.is_empty());
    let take_off = build_character(&p4k, &db, &root, &request(&TAKE_OFF)).unwrap();
    assert_eq!(take_off.outfit.as_ref(), Some(&full));
    assert!(take_off.files.written.is_empty(), "{:?}", take_off.files.written);
    let meshes_after = meshes();
    let changed: Vec<_> = meshes_before.keys().filter(|p| meshes_after.get(*p) != meshes_before.get(*p)).collect();
    assert!(changed.is_empty(), "{changed:?}");
    // The core covered undersuit zones and held the undersuit's ports.
    let zones = |outfit: &serde_json::Value| {
        outfit["pieces"].as_array().unwrap().iter().find(|p| p["class"] == UNDERSUIT).unwrap()["covered_zones"]
            .as_array()
            .unwrap()
            .len()
    };
    let core_outfit = with_core.outfit.as_ref().unwrap();
    assert!(zones(core_outfit) > zones(&full), "the take-off shows undersuit zones again");
    let undersuit_ports = |ports: &[starbreaker_3d::character::carry::CarryPort]| {
        ports.iter().filter(|p| p.owner == UNDERSUIT).map(|p| p.port.clone()).collect::<std::collections::BTreeSet<_>>()
    };
    let (back, under_core) = (undersuit_ports(&take_off.ports), undersuit_ports(&with_core.ports));
    assert!(back.len() > under_core.len(), "the take-off brings undersuit ports back: {back:?} / {under_core:?}");
    let _ = std::fs::remove_dir_all(&root);
}
