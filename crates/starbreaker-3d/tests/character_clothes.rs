//! Clothes in `character build` with the game data (WOR-1509): the clothes
//! of the catalogue, a clothes outfit, and the slots an undersuit or a helmet
//! hides (`HiddenParts`).
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent.

use std::collections::BTreeMap;

use starbreaker_3d::character::catalogue::{Catalogue, Category, localization};
use starbreaker_3d::character::hidden::{hider_of, hiders};
use starbreaker_3d::character::wear::{WearSlot, dress_entries};
use starbreaker_3d::character::{Gender, default_wearer_chf_file};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

/// An undersuit and a helmet it takes (C0 spike, WOR-1436). Since the LIVE
/// build of 19 Dec 2026 most undersuits (`cds_undersuit_*`) hide only
/// `Underwear`; a flight suit still hides the feet, hands and legs ports
/// (WOR-2651).
const UNDERSUIT: &str = "basl_combat_light_flightsuit_02_01_01";
const UNDERSUIT_HIDES: [&str; 3] = ["Clothing_Feet", "Clothing_Hands", "Clothing_Legs"];
/// A full helmet: it hides `Head_ItemPort`, so the hat port below it (since
/// 19 Dec 2026 no helmet lists `Hat_ItemPort` itself, WOR-2651).
const HELMET: &str = "ccc_bear_helmet_01_01_01";
/// A clothes outfit with a mesh for both sexes: jacket, trousers, boots,
/// gloves, hat. (The jacket hides the shirt port: no shirt. Since 19 Dec
/// 2026 most jackets hide `Torso_2` instead; `thp_jacket_*` still hides
/// `Clothing_Torso_0`, WOR-2651.)
const OUTFIT: [&str; 5] = [
    "thp_jacket_01_01_01",
    "987_pants_01_01_01",
    "987_shoes_01_01_01",
    "alb_gloves_01_01_01",
    "987_hat_01_01_01",
];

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

#[test]
fn the_catalogue_has_the_clothes_of_each_type() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let catalogue = Catalogue::load(&p4k, &db, &localization(&p4k), "test");
    let mut by_type = BTreeMap::<&str, usize>::new();
    for p in &catalogue.pieces {
        assert_eq!(Category::of(&p.item_type), Some(p.category), "{}", p.class);
        if p.category == Category::Clothes {
            *by_type.entry(p.item_type.as_str()).or_default() += 1;
            assert!(p.set.is_none(), "{}: clothes have no set", p.class);
        }
    }
    eprintln!("clothes {by_type:?}");
    for t in ["Char_Clothing_Torso_0", "Char_Clothing_Torso_1", "Char_Clothing_Legs", "Char_Clothing_Feet", "Char_Clothing_Hands", "Char_Clothing_Hat"] {
        assert!(by_type.get(t).copied().unwrap_or(0) > 100, "{t}: {by_type:?}");
    }
    for class in OUTFIT {
        let piece = catalogue.pieces.iter().find(|p| p.class == class).unwrap_or_else(|| panic!("{class}"));
        assert_eq!(piece.sexes, ["Male", "Female"], "{class}");
    }
}

/// The slot rows of `wear` on the default wearer of `gender`, with the item
/// that hides each, as `character build` gives them.
fn slots(p4k: &MappedP4k, db: &Database, gender: Gender, wear: &[&str]) -> Vec<WearSlot> {
    let (_, bytes) = default_wearer_chf_file(p4k, gender).unwrap();
    let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
    let wear: Vec<String> = wear.iter().map(|s| s.to_string()).collect();
    let placed = dress_entries(db, &chf, &[], &wear).unwrap();
    assert!(placed.unplaced.is_empty(), "{gender:?}: {:?}", placed.unplaced);
    let found = hiders(db, &placed.entries);
    let mut slots = placed.slots;
    for slot in &mut slots {
        slot.hidden_by = hider_of(&slot.port_path, &found).map(str::to_owned);
    }
    slots
}

fn clothes_slots(slots: &[WearSlot]) -> Vec<&WearSlot> {
    slots.iter().filter(|s| s.types.iter().any(|t| Category::of(t) == Some(Category::Clothes))).collect()
}

fn is_hat(slot: &WearSlot) -> bool {
    slot.types.iter().any(|t| t == "Char_Clothing_Hat")
}

#[test]
fn an_undersuit_hides_the_clothes_slots_but_the_hat_and_a_helmet_hides_the_hat() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    for gender in [Gender::Male, Gender::Female] {
        // Nothing worn: every clothes slot can be used.
        let bare = slots(&p4k, &db, gender, &[]);
        let bare_clothes = clothes_slots(&bare);
        for s in &bare_clothes {
            eprintln!("{gender:?} {:?} {:?} {:?}", s.port_path, s.types, s.display_name);
        }
        assert!(bare_clothes.len() >= 6, "{gender:?}: {bare_clothes:?}");
        assert!(bare_clothes.iter().all(|s| s.hidden_by.is_none()), "{bare_clothes:?}");
        assert!(bare_clothes.iter().any(|s| is_hat(s)), "a hat slot");

        // An undersuit: the clothes slots of its `HiddenParts` are hidden
        // by it, the others (the hat's among them) are not.
        let suit = slots(&p4k, &db, gender, &[UNDERSUIT]);
        for s in clothes_slots(&suit) {
            let hidden = s.port_path.iter().any(|p| UNDERSUIT_HIDES.iter().any(|h| h.eq_ignore_ascii_case(p)));
            let expected = if hidden { Some(UNDERSUIT) } else { None };
            assert_eq!(s.hidden_by.as_deref(), expected, "{gender:?} {:?}", s.port_path);
        }
        // And its helmet: the hat slot is hidden by the helmet.
        let helmet = slots(&p4k, &db, gender, &[UNDERSUIT, HELMET]);
        let hat = clothes_slots(&helmet).into_iter().find(|s| is_hat(s)).unwrap();
        assert_eq!(hat.hidden_by.as_deref(), Some(HELMET), "{gender:?}");
        // No armour slot is hidden by the undersuit or the helmet.
        let armour = |s: &&WearSlot| s.types.iter().any(|t| Category::of(t) == Some(Category::Armour));
        assert!(helmet.iter().filter(armour).all(|s| s.hidden_by.is_none()), "{helmet:?}");
    }
}

/// A jumpsuit that hides the legs port but not the feet port, trousers that
/// hide the feet port, and shoes (their `HiddenParts`; since the LIVE build
/// of 19 Dec 2026 no undersuit hides a jacket's port, WOR-2651).
const JUMPSUIT: &str = "sc_nvy_bdu_jumpsuit_02_01_01";
const TROUSERS: &str = "alb_pants_02_01_01";
const SHOES: &str = OUTFIT[2];

fn is_feet(slot: &WearSlot) -> bool {
    slot.types.iter().any(|t| t == "Char_Clothing_Feet")
}

/// WOR-1634: an item on a hidden port is not worn, so its `HiddenParts`
/// hide nothing. The jumpsuit hides the trousers; the trousers then do not
/// hide the shoes, in the builder's slots and in the export.
#[test]
fn a_hidden_item_hides_no_port() {
    use starbreaker_3d::character::loadout::resolve_garments;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    for gender in [Gender::Male, Gender::Female] {
        // Without the jumpsuit the trousers hide the shoes (the case this needs).
        let trousers = slots(&p4k, &db, gender, &[TROUSERS, SHOES]);
        let feet = clothes_slots(&trousers).into_iter().find(|s| is_feet(s)).unwrap();
        assert_eq!(feet.hidden_by.as_deref(), Some(TROUSERS), "{gender:?}");

        let wear = [JUMPSUIT, TROUSERS, SHOES];
        let worn = slots(&p4k, &db, gender, &wear);
        let feet = clothes_slots(&worn).into_iter().find(|s| is_feet(s)).unwrap();
        assert_eq!(feet.hidden_by, None, "{gender:?}");

        let (_, bytes) = default_wearer_chf_file(&p4k, gender).unwrap();
        let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        let wear: Vec<String> = wear.iter().map(|s| s.to_string()).collect();
        let placed = dress_entries(&db, &chf, &[], &wear).unwrap();
        let sex = if gender == Gender::Male { "Male" } else { "Female" };
        let garments = resolve_garments(&db, &placed.entries, sex, "body_itemport");
        let items: Vec<&str> = garments.garments.iter().map(|g| g.item.as_str()).collect();
        assert!(items.contains(&SHOES), "{gender:?}: {items:?}");
        assert!(!items.contains(&TROUSERS), "{gender:?}: {items:?}");
    }
}

#[test]
fn a_clothes_outfit_goes_on_both_sexes() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    for gender in [Gender::Male, Gender::Female] {
        let worn = slots(&p4k, &db, gender, &OUTFIT);
        // Each piece's slot can be used: no piece of the outfit hides another's.
        let is_shirt = |s: &WearSlot| s.types.iter().any(|t| t == "Char_Clothing_Torso_0");
        let used: Vec<&WearSlot> = clothes_slots(&worn).into_iter().filter(|s| s.owner.is_empty() && !is_shirt(s)).collect();
        assert!(used.len() >= 5 && used.iter().all(|s| s.hidden_by.is_none()), "{gender:?}: {used:?}");
        // The shirt slot is hidden by the jacket (its `HiddenParts`).
        let shirt = worn.iter().find(|s| is_shirt(s)).unwrap();
        assert_eq!(shirt.hidden_by.as_deref(), Some(OUTFIT[0]), "{gender:?}");
    }
}
