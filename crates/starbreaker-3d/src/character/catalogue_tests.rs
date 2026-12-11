//! Tests of [`super`]: the slot word and set rules on synthetic names (the
//! names and types are invented; they only have the form of the game's).

use super::*;

fn piece(item_type: &str, display_name: &str) -> CatalogueEntry {
    in_category(Category::Armour, item_type, display_name)
}

fn in_category(category: Category, item_type: &str, display_name: &str) -> CatalogueEntry {
    CatalogueEntry {
        class: display_name.to_lowercase().replace(' ', "_"),
        record: String::new(),
        display_name: display_name.into(),
        item_type: item_type.into(),
        category,
        sub_type: String::new(),
        sexes: vec!["Male".into()],
        mesh_assets: BTreeMap::new(),
        rigid: false,
        set: None,
    }
}

fn synthetic() -> Vec<CatalogueEntry> {
    vec![
        piece("T_Limb", "Qa Limb Red"),
        piece("T_Limb", "Qb Limb"),
        piece("T_Limb", "Qc Limb Blue"),
        piece("T_Trunk", "Qa Trunk Red"),
        piece("T_Trunk", "Qb Trunk"),
        piece("T_Trunk", "Lone Trunk Piece"),
        piece("T_Hat", "Qa Hat Red"),
        piece("T_Hat", "Odd Name"),
        piece("T_Hat", "Other Hat"),
    ]
}

#[test]
fn the_slot_word_is_in_most_names_of_its_type_and_few_of_the_others() {
    let words = slot_words(&synthetic());
    assert_eq!(words["T_Limb"], "limb");
    assert_eq!(words["T_Trunk"], "trunk");
    // "Qa" and "Red" are in 1 of 3 hat names too, "Hat" in 2 of 3 and in no
    // other type's name.
    assert_eq!(words["T_Hat"], "hat");
}

#[test]
fn a_type_with_no_majority_word_has_no_slot_word() {
    let words = slot_words(&[piece("T_Odd", "Alpha One"), piece("T_Odd", "Beta Two")]);
    assert!(!words.contains_key("T_Odd"), "{words:?}");
}

#[test]
fn the_set_key_is_the_name_less_its_slot_word() {
    assert_eq!(set_key("Qa Limb Red", "limb").as_deref(), Some("Qa Red"));
    assert_eq!(set_key("Qb LIMB", "limb").as_deref(), Some("Qb"));
    assert_eq!(set_key("Odd Name", "hat"), None);
    assert_eq!(set_key("Limb", "limb"), None);
}

#[test]
fn a_set_needs_two_pieces() {
    let mut pieces = synthetic();
    let words = slot_words(&pieces);
    assign_sets(&mut pieces, &words);
    let set = |name: &str| pieces.iter().find(|p| p.display_name == name).unwrap().set.clone();
    assert_eq!(set("Qa Limb Red").as_deref(), Some("Qa Red"));
    assert_eq!(set("Qa Trunk Red").as_deref(), Some("Qa Red"));
    assert_eq!(set("Qa Hat Red").as_deref(), Some("Qa Red"));
    assert_eq!(set("Qb Limb").as_deref(), Some("Qb"));
    // Alone with its key, or no slot word.
    assert_eq!(set("Qc Limb Blue"), None);
    assert_eq!(set("Lone Trunk Piece"), None);
    assert_eq!(set("Odd Name"), None);
}

#[test]
fn the_category_comes_from_the_type_prefix() {
    assert_eq!(Category::of("Char_Armor_Arms"), Some(Category::Armour));
    assert_eq!(Category::of("Char_Clothing_Hat"), Some(Category::Clothes));
    assert_eq!(Category::of("WeaponPersonal"), None);
}

#[test]
fn a_slot_word_is_scored_against_its_own_category_only() {
    // Within armour, "Arm" is in every limb name and in no trunk name: it
    // wins. Scored against the clothes too (whose names have "Arm"), "Limb"
    // would win.
    let mut pieces = vec![piece("T_Limb", "Limb Arm X"), piece("T_Limb", "Limb Arm Y"), piece("T_Trunk", "Limb Trunk")];
    pieces.push(in_category(Category::Clothes, "C_Sleeve", "Arm Sleeve"));
    pieces.push(in_category(Category::Clothes, "C_Sleeve", "Arm Cuff"));
    let words = slot_words(&pieces);
    assert_eq!(words["T_Limb"], "arm");
    assert_eq!(words["C_Sleeve"], "arm");
}

#[test]
fn clothes_have_no_set() {
    let mut pieces = vec![
        in_category(Category::Clothes, "C_Shirt", "Qa Shirt"),
        in_category(Category::Clothes, "C_Pants", "Qa Pants"),
    ];
    let words = slot_words(&pieces);
    assert_eq!(words["C_Shirt"], "shirt");
    assign_sets(&mut pieces, &words);
    assert!(pieces.iter().all(|p| p.set.is_none()), "{pieces:?}");
}

#[test]
fn a_type_with_no_slot_word_takes_its_type_name_for_the_label_only() {
    let mut pieces = vec![
        in_category(Category::Clothes, "Char_Clothing_Hat", "Qa Cap"),
        in_category(Category::Clothes, "Char_Clothing_Hat", "Qb Beanie"),
        in_category(Category::Clothes, "Char_Clothing_Torso_0", "Qc Shirt"),
        in_category(Category::Clothes, "Char_Clothing_Torso_0", "Qd Shirt"),
    ];
    let mut words = slot_words(&pieces);
    assert!(!words.contains_key("Char_Clothing_Hat"), "{words:?}");
    assign_sets(&mut pieces, &words);
    add_type_words(&pieces, &mut words);
    assert_eq!(words["Char_Clothing_Hat"], "hat");
    assert_eq!(words["Char_Clothing_Torso_0"], "shirt", "a slot word stays");
    assert!(pieces.iter().all(|p| p.set.is_none()));
}
