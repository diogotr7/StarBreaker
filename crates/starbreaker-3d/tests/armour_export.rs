//! Armour export (spec `docs/superpowers/specs/2026-10-13-armour-export-design.md`):
//! wearable items export as their worn, gendered `.skin` — alone through the
//! entity pipeline, or in sets worn by a character.
//!
//! Gated on `Data.p4k` being accessible; skips gracefully when absent.

use std::path::PathBuf;

use starbreaker_3d::character::loadout::worn_geometry;
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_p4k::MappedP4k;

const DEFAULT_P4K_PATH: &str = r"C:\Program Files\Roberts Space Industries\StarCitizen\LIVE\Data.p4k";
const ARMS: &str = "cds_armor_heavy_arms_01_01_01";

fn p4k() -> Option<MappedP4k> {
    let path = std::env::var("SC_DATA_P4K").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(DEFAULT_P4K_PATH));
    if !path.exists() {
        eprintln!("Data.p4k not found at {}, skipping", path.display());
        return None;
    }
    Some(MappedP4k::open(&path).expect("open p4k"))
}

fn db_bytes(p4k: &MappedP4k) -> Vec<u8> {
    p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap()
}

/// Armour has a worn mesh per gender; a ship has none.
#[test]
fn armour_has_a_worn_mesh_per_gender() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let index = EntityIndex::new(&db);
    let arms = index.find_record(ARMS).unwrap();
    let male = worn_geometry(&db, arms, "Male", &["Male".into()]).unwrap();
    assert!(male.geometry.to_lowercase().ends_with("male_v7/armor/cds/m_cds_heavy_armor_01_arms.skin"), "{}", male.geometry);
    assert!(!male.other_gender);
    let female = worn_geometry(&db, arms, "Female", &["Female".into()]).unwrap();
    assert!(female.geometry.to_lowercase().ends_with("female_v2/armor/cds/f_cds_heavy_armor_01_arms.skin"), "{}", female.geometry);
    let ship = index.find_record("AEGS_Gladius").unwrap();
    assert!(worn_geometry(&db, ship, "Male", &["Male".into()]).is_none());
}

fn export(p4k: &MappedP4k, db: &Database, name: &str, opts: &starbreaker_3d::ExportOptions) -> starbreaker_3d::ExportResult {
    let index = EntityIndex::new(db);
    let record = index.find_record(name).unwrap();
    let tree = starbreaker_datacore::loadout::resolve_loadout_indexed(&index, record);
    starbreaker_3d::assemble_glb_with_loadout(db, p4k, record, &tree, opts).unwrap()
}

/// `entity export --geometry-tag Male|Female` of an armour piece is the
/// piece (its gendered .skin, skinned to its own bones), not its storage
/// crate — GLB and package.
#[test]
fn armour_pieces_export_as_worn() {
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    for (tag, file) in [("Male", "m_cds_heavy_armor_01_arms.skin"), ("Female", "f_cds_heavy_armor_01_arms.skin")] {
        let opts = ExportOptions { geometry_tag: Some(tag.into()), lod_level: 0, ..ExportOptions::default() };
        let result = export(&p4k, &db, ARMS, &opts);
        assert!(result.geometry_path.to_lowercase().ends_with(file), "{tag}: {}", result.geometry_path);
        let (doc, _, _) = gltf::import_slice(result.bundled_bytes().unwrap()).unwrap();
        assert!(doc.skins().any(|s| s.joints().count() > 20), "{tag}: skinned to its bones");
    }
    let opts = ExportOptions {
        kind: ExportKind::Decomposed,
        format: ExportFormat::Blend,
        geometry_tag: Some("Male".into()),
        lod_level: 0,
        ..ExportOptions::default()
    };
    let result = export(&p4k, &db, ARMS, &opts);
    let files = &result.decomposed.as_ref().unwrap().files;
    assert!(
        files.iter().any(|f| f.relative_path.to_lowercase().contains("m_cds_heavy_armor_01_arms") && f.relative_path.ends_with(".blend")),
        "{:?}",
        files.iter().map(|f| &f.relative_path).collect::<Vec<_>>()
    );
}

fn chf(p4k: &MappedP4k, name: &str) -> starbreaker_chf::ChfData {
    let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
    starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap()
}

/// Hand-picked marine heavy pieces dress the character exactly as the
/// marine heavy loadout does (minus its mobiGlas), in any listing order.
#[test]
fn picked_pieces_dress_like_the_loadout() {
    use starbreaker_3d::character::loadout::{parse_loadout, resolve_garments};
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let chf = chf(&p4k, "masculinedefault");
    let picked: Vec<String> = ["cds_armor_heavy_core_01_01_01", "cds_armor_heavy_arms_01_01_01", "cds_undersuit_01_01_01", "cds_armor_heavy_legs_01_01_01"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let placed = dress_entries(&db, &chf, &[], &picked).unwrap();
    assert!(placed.unplaced.is_empty(), "{:?}", placed.unplaced);
    let worn = |entries| {
        let mut g: Vec<(String, String)> =
            resolve_garments(&db, entries, "Male", "body_itemport").garments.into_iter().map(|g| (g.port, g.geometry)).collect();
        g.sort();
        g
    };
    let loadout = parse_loadout(&p4k.read_file(r"Data\Scripts\Loadouts\Character\Human\Armor\NPC\UEE\marine_Armor_Heavy.xml").unwrap()).unwrap();
    let mut expected = worn(&loadout);
    expected.retain(|(port, _)| port != "mobiglas_attach");
    assert_eq!(worn(&placed.entries), expected);
}

/// Trousers picked with an undersuit go on the body's legs clothing port. An
/// undersuit that lists the port in `HiddenParts` hides them; one that does
/// not (most, since LIVE 5.0: only `Underwear`) leaves clothes worn over it.
/// An unknown name is reported, not guessed.
#[test]
fn undersuits_hide_picked_clothing_and_unknown_names_are_reported() {
    use starbreaker_3d::character::loadout::resolve_garments;
    use starbreaker_3d::character::wear::dress_entries;
    const TROUSERS: &str = "dmc_pants_01_01_01";
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let chf = chf(&p4k, "masculinedefault");
    for (undersuit, hides) in [("basl_combat_light_flightsuit_02_01_01", true), ("cds_undersuit_01_01_01", false)] {
        let picked: Vec<String> = [undersuit, TROUSERS, "cds_armor_heavy"].iter().map(|s| s.to_string()).collect();
        let placed = dress_entries(&db, &chf, &[], &picked).unwrap();
        assert_eq!(placed.unplaced.len(), 1, "{:?}", placed.unplaced);
        assert!(placed.unplaced[0].starts_with("cds_armor_heavy:"), "a partial name is not an item: {:?}", placed.unplaced);
        let port = placed.entries[0].children.iter().find(|e| e.item == TROUSERS).map(|e| e.port.as_str());
        assert_eq!(port, Some("Clothing_Legs"));
        let worn = resolve_garments(&db, &placed.entries, "Male", "body_itemport");
        let wears = |item: &str| worn.garments.iter().any(|g| g.item == item);
        assert!(wears(undersuit), "{undersuit} is worn");
        assert_eq!(wears(TROUSERS), !hides, "{undersuit} hides the trousers: {hides}");
    }
}

/// Without a CHF, the wearer is the game's default character of the gender.
#[test]
fn default_wearers_match_their_gender() {
    use starbreaker_3d::character::{Gender, default_wearer_chf};
    let Some(p4k) = p4k() else { return };
    for gender in [Gender::Male, Gender::Female] {
        let bytes = default_wearer_chf(&p4k, gender).unwrap();
        let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        assert_eq!(Gender::from_hash(chf.dna.gender_hash), gender);
    }
}

fn loadout(p4k: &MappedP4k, path: &str) -> Vec<starbreaker_3d::character::loadout::LoadoutEntry> {
    starbreaker_3d::character::loadout::parse_loadout(&p4k.read_file(path).unwrap()).unwrap()
}

/// Picked pieces join a loadout: the arms go on the loadout's undersuit,
/// and a helmet the loadout already wears keeps its port (a second one is
/// reported, not stacked).
#[test]
fn picked_pieces_join_a_loadout() {
    use starbreaker_3d::character::loadout::resolve_garments;
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let chf = chf(&p4k, "masculinedefault");
    let suit = loadout(&p4k, r"Data\Scripts\Loadouts\Character\Human\Armor\NPC\UEE\marine_Undersuit.xml");
    let placed = dress_entries(&db, &chf, &suit, &["cds_armor_heavy_arms_01_01_01".to_string()]).unwrap();
    assert!(placed.unplaced.is_empty(), "{:?}", placed.unplaced);
    let worn = resolve_garments(&db, &placed.entries, "Male", "body_itemport");
    let ports: Vec<&str> = worn.garments.iter().map(|g| g.port.as_str()).collect();
    assert!(ports.contains(&"Armor_Undersuit") && ports.contains(&"Armor_Arms"), "{ports:?}");

    let pirate = loadout(&p4k, r"Data\Scripts\Loadouts\Character\Human\Armor\NPC\Pirate\Pirate_Heavy_01.xml");
    let placed = dress_entries(&db, &chf, &pirate, &["slaver_armor_heavy_helmet_01_01_01".to_string()]).unwrap();
    assert_eq!(placed.unplaced.len(), 1, "the loadout's helmet keeps its port: {:?}", placed.unplaced);
    let helmets = resolve_garments(&db, &placed.entries, "Male", "body_itemport").garments.iter().filter(|g| g.port == "Armor_Helmet").count();
    assert_eq!(helmets, 1);
}

/// Hats go on the head's hat port: the CHF's own items (its head) are worn
/// items with ports too.
#[test]
fn hats_go_on_the_heads_port() {
    use starbreaker_3d::character::loadout::resolve_garments;
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let chf = chf(&p4k, "masculinedefault");
    let placed = dress_entries(&db, &chf, &[], &["ctl_hat_01_01_01".to_string()]).unwrap();
    assert!(placed.unplaced.is_empty(), "{:?}", placed.unplaced);
    let worn = resolve_garments(&db, &placed.entries, "Male", "body_itemport");
    assert_eq!(worn.garments.iter().map(|g| g.item.as_str()).collect::<Vec<_>>(), ["ctl_hat_01_01_01"], "only the hat: the CHF's own items are kept, not worn again");
}

/// A picked piece the wearer's gender has no mesh for is reported, not
/// placed and then silently dropped when the outfit is built.
#[test]
fn pieces_without_the_wearers_mesh_are_reported() {
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let chf = chf(&p4k, "masculinedefault");
    let placed = dress_entries(&db, &chf, &[], &["srvl_helmet_01_01_01_hair_extension".to_string()]).unwrap();
    assert_eq!(placed.unplaced.len(), 1, "{:?}", placed.unplaced);
    assert!(placed.unplaced[0].contains("no Male mesh"), "{:?}", placed.unplaced);
}

/// A CHF whose body record DataCore lacks is an error, not a body without
/// ports (every pick then "no free port").
#[test]
fn a_missing_body_record_is_an_error() {
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let mut chf = chf(&p4k, "masculinedefault");
    chf.itemport.id = "00000000-0000-0000-0000-000000000001".parse().unwrap();
    let err = dress_entries(&db, &chf, &[], &[ARMS.to_string()]).unwrap_err();
    assert!(err.to_string().contains("body"), "{err}");
}

/// A backpack is a rigid item (no `.skin`; its geometry is the same for both
/// sexes): it goes on the core's `body_attach` bone port, hangs on that
/// port's bone, and its root is placed so that its own helper lands on the
/// port place (plan section 3.3 point 7).
#[test]
fn a_backpack_hangs_on_the_cores_bone_port_for_both_sexes() {
    use starbreaker_3d::character::outfit::Outfit;
    use starbreaker_3d::character::rigid::helper_transform;
    use starbreaker_3d::character::wear::dress_entries;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    for (name, backpack) in BACKPACKS.iter().flat_map(|b| ["masculinedefault", "femininedefault"].map(|n| (n, *b))) {
        let chf = chf(&p4k, name);
        let name = format!("{name} + {backpack}");
        let picked: Vec<String> =
            ["cds_undersuit_01_01_01", "cds_armor_heavy_core_01_01_01", backpack].iter().map(|s| s.to_string()).collect();
        let placed = dress_entries(&db, &chf, &[], &picked).unwrap();
        assert!(placed.unplaced.is_empty(), "{name}: {:?}", placed.unplaced);
        let outfit = Outfit::load(&p4k, &db, &chf, &placed.entries);
        assert_eq!(outfit.rigid.len(), 1, "{name}");
        let pack = &outfit.rigid[0];
        assert_eq!(pack.owner, "cds_armor_heavy_core_01_01_01", "{name}");
        assert!(!pack.mount.bone.is_empty() && !pack.mount.item_helper.is_empty(), "{name}: {:?}", pack.mount);
        let helper = helper_transform(&p4k, &pack.garment.geometry, &pack.mount.item_helper).unwrap();
        assert!((pack.item_root * helper).abs_diff_eq(pack.mount.offset, 1e-5), "{name}: the helper lands on the port place");
        assert!(outfit.garments.iter().all(|g| g.garment.item != backpack), "{name}: not a skinned piece");
    }
}

/// A character package writes the backpack's own mesh as a child of the
/// root on the port bone, with `bone_to_item` as its offset, and names that
/// child in `outfit.rigid[]`.
#[test]
fn a_package_writes_the_backpack_on_its_port_bone() {
    use starbreaker_3d::character::{clips::CharacterAnimation, package::export_character_package, wear::dress_entries};
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let bytes = p4k.read_file(r"Data\Libs\CharacterCustomizer\masculinedefault.chf").unwrap();
    let picked: Vec<String> =
        ["cds_undersuit_01_01_01", "cds_armor_heavy_core_01_01_01", BACKPACKS[1]].iter().map(|s| s.to_string()).collect();
    let placed = dress_entries(&db, &chf(&p4k, "masculinedefault"), &[], &picked).unwrap();
    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, texture_mip: 4, ..ExportOptions::default() };
    let export = export_character_package(&p4k, &db, &bytes, "wearer", &opts, &CharacterAnimation::default(), &placed.entries).unwrap();
    let scene = export.files.iter().find(|f| f.relative_path.ends_with("/scene.json")).unwrap();
    let scene: serde_json::Value = serde_json::from_slice(&scene.bytes).unwrap();
    let rigid = &scene["root_entity"]["character"]["outfit"]["rigid"][0];
    let child = scene["children"].as_array().unwrap().iter().find(|c| c["entity_name"] == rigid["object"]).expect("the backpack child");
    assert_eq!(child["parent_node_name"], rigid["bone"]);
    assert_eq!(child["parent_entity_name"], "wearer");
    let mesh = child["mesh_asset"].as_str().unwrap();
    assert!(export.files.iter().any(|f| f.relative_path.eq_ignore_ascii_case(mesh)), "{mesh} is written");
    let offset = |key: &str| child[key].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>();
    let (p, r) = (offset("offset_position"), offset("offset_rotation"));
    let m = starbreaker_3d::character::rigid::offset_matrix(glam::Vec3::new(p[0], p[1], p[2]), glam::Vec3::new(r[0], r[1], r[2]));
    let want: Vec<f32> = rigid["bone_to_item"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
    assert!(m.abs_diff_eq(glam::Mat4::from_cols_slice(&want), 1e-4), "{m:?} vs {want:?}");
}

/// A backpack whose geometry is a `.cdf` (its own skeleton) and one whose
/// geometry is a `.cga` (nodes).
const BACKPACKS: [&str; 2] = ["clda_env_heavy_backpack_01_01_01", "cds_combat_heavy_backpack_01_01_01"];
