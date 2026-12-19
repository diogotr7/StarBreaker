//! Head wear and the hair (WOR-1601): a hat or helmet publishes tags into the
//! head items' tag context (`SCItemClothingParams.Type` =
//! `ClothingTypeHeadWear { HairTag, maskFacialHair }`, and its own `$tag+`
//! tokens), and each head item takes the geometry of its first sub-geometry
//! child whose tags are all in that context (`snoopy_cap`: the cap under a
//! helmet; `hatHair`: the short cut under a hat).
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent.

use starbreaker_3d::character::clothing::clothing_params;
use starbreaker_3d::character::items::{HeadItem, head_item_variants, resolve_head_items};
use starbreaker_3d::character::outfit::Outfit;
use starbreaker_3d::character::wear::dress_entries;
use starbreaker_3d::character::{Gender, default_wearer_chf_file, gender_tag};
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_p4k::MappedP4k;

/// A clothing hat that hides no port: `HairTag = snoopy_cap`,
/// `maskFacialHair = true` (the hat of the WOR-1434 screenshot case).
const CAP_HAT: &str = "gys_helmet_01_01_01";
/// A hat with `HairTag = hatHair`, `maskFacialHair = false`.
const HAT_HAIR_HAT: &str = "sc_nvy_commodore_bridgeofficer_hat_01_01_01";
/// A mask that publishes `$hatHair_mask+`.
const MASK: &str = "alb_mask_02_01_04";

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

fn head_tags(db: &Database, class: &str) -> Vec<String> {
    let index = EntityIndex::new(db);
    clothing_params(db, index.find_record(class).unwrap_or_else(|| panic!("{class}"))).head_tags
}

#[test]
fn head_wear_publishes_its_hair_tags() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let cap = head_tags(&db, CAP_HAT);
    assert!(cap.iter().any(|t| t == "snoopy_cap") && cap.iter().any(|t| t == "maskFacialHair"), "{cap:?}");
    let hat = head_tags(&db, HAT_HAIR_HAT);
    assert!(hat.iter().any(|t| t == "hatHair") && !hat.iter().any(|t| t == "maskFacialHair"), "{hat:?}");
    assert_eq!(head_tags(&db, "cbd_hat_03_itg_01"), ["hatHair"], "a tag the hat publishes twice is listed once");
    let mask = head_tags(&db, MASK);
    assert!(mask.iter().any(|t| t == "hatHair_mask"), "{mask:?}");
    assert!(head_tags(&db, "987_jacket_02_01_01").is_empty(), "a jacket is no head wear");
}

/// The default male's hair (`hair_31`) has a cap, a hat-hair and a mask
/// variant; each is a head item of its own, on the hair's port.
fn items_of(p4k: &MappedP4k, db: &Database, gender: Gender) -> (starbreaker_chf::ChfData, Vec<HeadItem>) {
    let (_, bytes) = default_wearer_chf_file(p4k, gender).unwrap();
    let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
    let base = resolve_head_items(db, &chf.itemport, gender_tag(chf.dna.gender_hash));
    let mut items = base.clone();
    items.extend(head_item_variants(&base));
    (chf, items)
}

fn shown(outfit: &Outfit, items: &[HeadItem]) -> Vec<String> {
    let mut found: Vec<String> = items
        .iter()
        .filter(|i| outfit.shows(i))
        .map(|i| i.geometry.rsplit(['/', '\\']).next().unwrap().to_lowercase())
        .collect();
    found.sort();
    found
}

#[test]
fn head_wear_swaps_the_hair() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let (chf, items) = items_of(&p4k, &db, Gender::Male);
    let hair: Vec<&str> = items.iter().filter(|i| i.port.eq_ignore_ascii_case("hair_itemport")).map(|i| i.geometry.as_str()).collect();
    assert!(hair.len() >= 3, "the hair and its variants: {hair:?}");

    let dressed = |wear: &[&str]| {
        let wear: Vec<String> = wear.iter().map(|s| s.to_string()).collect();
        let placed = dress_entries(&db, &chf, &[], &wear).unwrap();
        assert!(placed.unplaced.is_empty(), "{:?}", placed.unplaced);
        Outfit::load(&p4k, &db, &chf, &placed.entries)
    };
    let bare = shown(&Outfit::load(&p4k, &db, &chf, &[]), &items);
    assert!(bare.contains(&"m_hair_31.skin".into()), "{bare:?}");
    assert!(!bare.iter().any(|g| g.contains("snoopy_cap") || g.contains("_casual") || g.contains("_mask")), "{bare:?}");

    let hat = dressed(&[CAP_HAT]);
    let cap = shown(&hat, &items);
    assert!(cap.contains(&"m_rsi_snoopy_cap_01.skin".into()), "{cap:?}");
    assert!(!cap.contains(&"m_hair_31.skin".into()), "the hair is swapped for the cap: {cap:?}");
    // `maskFacialHair` selects the beard's own mesh here: it stays. Brows
    // and lashes have no tagged children.
    for kept in ["m_brows_002.skin", "m_lashes_01.skin", "m_facial_hair_045.skin"] {
        assert!(cap.contains(&kept.into()), "{kept}: {cap:?}");
    }
    assert_eq!(cap.iter().filter(|g| g.contains("hair_31") || g.contains("snoopy_cap")).count(), 1, "one hair mesh: {cap:?}");
}

/// A variant takes its own material, not the base's: the item's
/// `materialVariants` tree resolved with the child's tags (a `hatHair` cut
/// takes the hair's dyed `.mtl`; the `snoopy_cap` branch names none), else
/// the child's own `Material.path` (empty: the `.skin`'s own). Female hair
/// sets its `.mtl` on the gender node, so a copied base material put the
/// hair shader (and the hair dye) on the RSI cap.
#[test]
fn head_wear_variants_take_their_own_material() {
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let (_, items) = items_of(&p4k, &db, Gender::Female);
    let hair: Vec<&HeadItem> = items.iter().filter(|i| i.port.eq_ignore_ascii_case("hair_itemport")).collect();
    let base = hair.iter().find(|i| i.geometry == i.base).expect("base hair");
    assert!(!base.material.is_empty(), "female hair names its .mtl: {}", base.geometry);
    let cap = hair.iter().find(|i| i.geometry.contains("snoopy_cap")).expect("cap variant");
    assert_eq!(cap.material, "", "the cap draws its .skin's own material");

    let (_, chf) = default_wearer_chf_file(&p4k, Gender::Female).unwrap();
    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, ..ExportOptions::default() };
    let export = starbreaker_3d::character::package::export_character_package(&p4k, &db, &chf, "wearer", &opts, &Default::default(), &[]).unwrap();
    let scene = export.files.iter().find(|f| f.relative_path.to_lowercase().ends_with("/scene.json")).expect("scene.json");
    let scene: serde_json::Value = serde_json::from_slice(&scene.bytes).unwrap();
    let sidecar = |suffix: &str| {
        let child = scene["children"].as_array().unwrap().iter().find(|c| c["entity_name"].as_str().is_some_and(|n| n.ends_with(suffix)));
        child.unwrap_or_else(|| panic!("{suffix} not exported"))["material_sidecar"].as_str().unwrap().to_lowercase()
    };
    let (hair, cap, casual) = (sidecar("hair_36"), sidecar("snoopy_cap_01"), sidecar("hair_36_casual"));
    assert_ne!(cap, hair, "the cap is not drawn with the hair's material");
    assert!(!cap.contains("hair"), "{cap}");
    assert_eq!(casual, hair, "the hat-hair cut is drawn (and dyed) as the hair");
}
