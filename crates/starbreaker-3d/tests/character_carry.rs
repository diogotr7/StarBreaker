//! Items on ports with the game data (step W1, `character::carry`,
//! `character::carry_build`): the carry ports of three outfits, and items
//! put on them by `character build --attach`.
//!
//! The expected rows are the C0 spike's reading of the records (WOR-1436,
//! section 2.4), less the ports that take armour (the helmet hook and the
//! backpack port are section 4's slots).
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent.

use std::collections::BTreeSet;

use starbreaker_3d::character::build::{CharacterRequest, build_character};
use starbreaker_3d::character::carry::CarryPort;
use starbreaker_3d::character::carry_build::{AttachRequest, CarryContext, place_carried};
use starbreaker_3d::character::catalogue::{Catalogue, localization};
use starbreaker_3d::character::{Gender, default_wearer_chf_file};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

const UNDERSUIT: &str = "cds_undersuit_01_01_01";
const CORE: &str = "cds_armor_medium_core_01_01_01";
const ARMS: &str = "cds_armor_medium_arms_01_01_01";
const LEGS: &str = "cds_armor_medium_legs_01_01_01";
const BACKPACK: &str = "cds_combat_medium_backpack_01_01_01";
/// A medium rifle (sub-type Medium, size 3: fits both back ports).
const RIFLE: &str = "behr_rifle_ballistic_01";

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

fn names(rows: &[CarryPort], owner: &str) -> BTreeSet<String> {
    rows.iter().filter(|r| r.owner == owner && !r.hand).map(|r| r.port.clone()).collect()
}
fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn the_carry_ports_of_three_outfits_follow_the_records() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let localization = localization(&p4k);
    let catalogue = Catalogue::load(&p4k, &db, &localization, "test");
    let is_slot = catalogue.slot_test();
    let (_, bytes) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
    let cx = CarryContext { p4k: &p4k, db: &db, chf: &chf, localization: &localization, is_slot: &is_slot };
    let rows = |wear: &[&str]| {
        let wear: Vec<String> = wear.iter().map(|s| s.to_string()).collect();
        let mut placed = starbreaker_3d::character::wear::dress_entries(&db, &chf, &[], &wear).unwrap();
        assert!(placed.unplaced.is_empty(), "{:?}", placed.unplaced);
        let carried = place_carried(&cx, &mut placed.entries, &[]).unwrap();
        for r in &carried.ports {
            eprintln!("{:<45} {:<28} owner {:<36} bone {:<32} {}", r.key(), r.label, r.owner, r.bone, r.reason);
        }
        carried.ports
    };

    // (a) The undersuit only: its own 7 carry ports, one on the back.
    let a = rows(&[UNDERSUIT]);
    let suit = ["wep_stocked_3", "magazine_attach_1", "magazine_attach_2", "medPen_attach_1", "oxyPen_attach_1", "utility_attach_1", "wep_sidearm"];
    assert_eq!(names(&a, UNDERSUIT), set(&suit));
    // The hands are on the body, flagged.
    assert!(a.iter().filter(|r| r.hand).all(|r| r.owner.is_empty()));
    assert_eq!(a.iter().filter(|r| r.hand).count(), 2, "both hands");
    let mut hands: Vec<&str> = a.iter().filter(|r| r.hand).map(|r| r.hand_mode.as_str()).collect();
    hands.sort();
    assert_eq!(hands, ["LeftHand", "RightHand"], "each hand row names its hand");
    assert!(a.iter().all(|r| r.reason.is_empty()), "every port bone is in the outfit");

    // (b) A medium core, arms and legs: the core's and the legs' ports win
    // over the undersuit's (`transferable`); 19 rows.
    let b = rows(&[UNDERSUIT, CORE, ARMS, LEGS]);
    let core = [
        "wep_stocked_2", "wep_stocked_3", "magazine_attach_1", "magazine_attach_2", "magazine_attach_3", "magazine_attach_4",
        "magazine_attach_5", "magazine_attach_6", "grenade_attach_1", "grenade_attach_2", "grenade_attach_3", "gadget_attach_1",
    ];
    let legs = ["wep_sidearm", "utility_attach_1", "utility_attach_2", "medPen_attach_1", "medPen_attach_2", "oxyPen_attach_1", "oxyPen_attach_2"];
    assert_eq!(names(&b, CORE), set(&core));
    assert_eq!(names(&b, LEGS), set(&legs));
    assert!(names(&b, UNDERSUIT).is_empty(), "{:?}", names(&b, UNDERSUIT));
    assert_eq!(b.iter().filter(|r| !r.hand).count(), 19);
    // The blank sub-helpers of `medPen_attach_2` do not take its bone.
    let pen2 = b.iter().find(|r| r.port == "medPen_attach_2").unwrap();
    assert_eq!(pen2.bone, "medPen_attach_2_override");
    // Display text from the game data, the pendulum of a slung weapon.
    let back = b.iter().find(|r| r.port == "wep_stocked_2").unwrap();
    assert_ne!(back.label, back.port, "a display name");
    assert!(back.pendulum["Mass"].as_f64().is_some_and(|m| m > 0.0), "{}", back.pendulum);

    // (c) And a backpack: its back ports and gadget port win over the core's.
    let c = rows(&[UNDERSUIT, CORE, ARMS, LEGS, BACKPACK]);
    assert_eq!(names(&c, BACKPACK), set(&["wep_stocked_2", "wep_stocked_3", "gadget_attach_1"]));
    let core_left: Vec<&str> = core.iter().copied().filter(|n| !["wep_stocked_2", "wep_stocked_3", "gadget_attach_1"].contains(n)).collect();
    assert_eq!(names(&c, CORE), set(&core_left));
    assert_eq!(c.iter().filter(|r| !r.hand).count(), 19);
    let pack = c.iter().find(|r| r.owner == BACKPACK && r.port == "wep_stocked_2").unwrap();
    assert!(pack.owner_rigid && !pack.owner_name.is_empty());
}

/// A rifle on each back port, with and without the backpack: the rifle's
/// helper is on the port place (bone) within 1 mm, and the package hangs the
/// rifle on that bone (the core) or node (the backpack).
#[test]
fn a_rifle_on_each_back_port_lands_on_the_port_bone() {
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-carry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let attach: Vec<AttachRequest> = ["wep_stocked_2", "wep_stocked_3"].iter().map(|p| format!("{p}={RIFLE}").parse().unwrap()).collect();
    for (package, wear) in [("Core", vec![UNDERSUIT, CORE, LEGS]), ("Pack", vec![UNDERSUIT, CORE, LEGS, BACKPACK])] {
        let wear: Vec<String> = wear.into_iter().map(str::to_owned).collect();
        let request = CharacterRequest {
            package,
            source_kind: "default",
            source_file: &file,
            chf_bytes: &chf,
            texture_mip: 4,
            wear: &wear,
            outfit: false,
            attach: &attach,
            choices: Default::default(),
            fast_only: false,
        };
        let outcome = build_character(&p4k, &db, &root, &request).unwrap();
        assert!(outcome.not_attached.is_empty(), "{package}: {:?}", outcome.not_attached);
        assert_eq!(outcome.attached.len(), 2, "{package}");
        let owner = if package == "Pack" { BACKPACK } else { CORE };
        let outfit = outcome.outfit.as_ref().unwrap();
        let scene: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(&outcome.scene)).unwrap()).unwrap();
        for port in ["wep_stocked_2", "wep_stocked_3"] {
            let row = outcome.ports.iter().find(|r| r.port == port).unwrap();
            assert_eq!(row.owner, owner, "{package} {port}");
            assert_eq!(row.item.as_ref().map(|i| i.class.as_str()), Some(RIFLE));
            let rigid = outfit["rigid"].as_array().unwrap().iter().find(|r| r["port_path"] == serde_json::json!(row.port_path)).unwrap();
            assert_eq!(rigid["bone"], row.bone.as_str(), "{package} {port}");
            assert_eq!(rigid["owner"], owner);
            // One object for each port: the same rifle is on two.
            assert_eq!(rigid["object"], format!("{RIFLE}@{port}").as_str());
            let m = glam::Mat4::from_cols_slice(
                &rigid["bone_to_item"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>(),
            );
            let helper_name = rigid["item_helper"].as_str().unwrap();
            let geometry = rigid["source_geometry"].as_str().unwrap();
            let helper = starbreaker_3d::character::rigid::helper_transform(&p4k, geometry, helper_name).unwrap();
            // The port offsets are zero on these ports: the helper lands on the bone.
            let at = (m * helper).transform_point3(glam::Vec3::ZERO);
            assert!(at.length() < 0.001, "{package} {port}: helper at {at} from the bone");
            // The scene child hangs on the port bone (or the backpack node).
            let children = scene["children"].as_array().expect("children");
            assert!(
                children.iter().any(|c| c["parent_node_name"] == row.bone.as_str()
                    && c["entity_name"] == format!("{RIFLE}@{port}").as_str()
                    && (owner != BACKPACK || c["parent_entity_name"] == BACKPACK)),
                "{package} {port}: no child {RIFLE} on {}",
                row.bone
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The helper follows the item: a `shouldered` rifle on `wep_stocked_3`
/// takes the port's `shouldered` sub-helper (its pendulum turns 90°), and a
/// med pen on `medPen_attach_2` keeps the port's own bone past the blank
/// sub-helpers (C0 spike, WOR-1436 section 2.5).
#[test]
fn the_item_tags_choose_the_helper() {
    /// A Large rifle tagged `shouldered`, and a med pen.
    const SHOULDERED: &str = "apar_special_ballistic_01";
    const PEN: &str = "crlf_consumable_healing_01";
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-carry-tags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let wear: Vec<String> = [UNDERSUIT, CORE, LEGS].into_iter().map(str::to_owned).collect();
    let attach: Vec<AttachRequest> =
        [format!("wep_stocked_3={SHOULDERED}"), format!("medPen_attach_2={PEN}")].iter().map(|a| a.parse().unwrap()).collect();
    let request = CharacterRequest {
        package: "Tags",
        source_kind: "default",
        source_file: &file,
        chf_bytes: &chf,
        texture_mip: 4,
        wear: &wear,
        outfit: false,
        attach: &attach,
        choices: Default::default(),
        fast_only: false,
    };
    let outcome = build_character(&p4k, &db, &root, &request).unwrap();
    assert!(outcome.not_attached.is_empty(), "{:?}", outcome.not_attached);
    let rigid = outcome.outfit.as_ref().unwrap()["rigid"].as_array().unwrap().clone();
    let on = |port: &str| rigid.iter().find(|r| r["port"] == port).unwrap_or_else(|| panic!("nothing on {port}")).clone();
    let rifle = on("wep_stocked_3");
    assert_eq!(rifle["class"], SHOULDERED);
    assert_eq!(rifle["pendulum"]["HingeRotation"].as_f64(), Some(90.0), "the shouldered helper");
    let pen = on("medPen_attach_2");
    assert_eq!(pen["bone"], "medPen_attach_2_override");
    assert!(!pen["item_helper"].as_str().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// The item catalogue: the types that the armour's carry ports take (weapons,
/// gadgets, consumables, magazines; no armour, no food), and their items.
#[test]
fn the_item_catalogue_has_the_carry_types_of_the_armour() {
    use starbreaker_3d::character::item_catalogue::ItemCatalogue;
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let localization = localization(&p4k);
    let armour = Catalogue::load(&p4k, &db, &localization, "test");
    let items = ItemCatalogue::load(&db, &localization, &armour, "test");
    let types: Vec<String> = items.types.iter().map(|t| format!("{}{:?}", t.item_type, t.sub_types)).collect();
    eprintln!("{} items; types {types:?}", items.items.len());
    let has = |t: &str| items.types.iter().any(|x| x.item_type == t);
    for t in ["WeaponPersonal", "WeaponAttachment", "FPS_Consumable", "Gadget"] {
        assert!(has(t), "{t}: {types:?}");
    }
    assert!(items.types.iter().all(|t| !t.item_type.starts_with("Char_Armor_") && t.item_type != "Food"), "{types:?}");
    let rifle = items.items.iter().find(|i| i.class == RIFLE).expect("the rifle");
    assert_eq!((rifle.item_type.as_str(), rifle.sub_type.as_str()), ("WeaponPersonal", "Medium"));
    assert!(rifle.size >= 2 && !rifle.display_name.is_empty(), "{rifle:?}");
    // The hand menus offer an item only to a hand it has a grip for (WOR-1658).
    assert_eq!(rifle.grips, ["RightHand", "LeftHand"], "{rifle:?}");
    let with = |hand: &str| items.items.iter().filter(|i| i.grips.iter().any(|g| g == hand)).count();
    eprintln!("hand choices before the grip rule {}, right hand {}, left hand {}", items.items.len(), with("RightHand"), with("LeftHand"));
    assert!(with("LeftHand") < with("RightHand") && with("RightHand") < items.items.len());
}

/// The hands hold an item by its grip for that hand (step W1b, C0 spike
/// section 2.2): the rifle's right-hand grip is its `root` on
/// `RightWeaponBone`; the medgun vial's left-hand grip is its `grip_left_1`
/// on `LeftWeaponBone`. Each grip helper lands on its hand bone, and the
/// package hangs the item on that bone. An item whose mesh lacks the helper
/// its grip names is refused with the cause.
#[test]
fn an_item_in_a_hand_takes_its_grip() {
    /// A magazine (fits the hand) whose grip names a helper.
    const VIAL: &str = "crlf_medgun_vial_01";
    /// A magazine whose mesh has no `grip_right_1` (LIVE, 11 Dec 2026).
    const NO_HELPER: &str = "utfl_crossbow_ballistic_01_mag";
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-carry-hands-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let wear: Vec<String> = vec![UNDERSUIT.to_owned()];
    let build = |package: &str, attach: &[String]| {
        let attach: Vec<AttachRequest> = attach.iter().map(|a| a.parse().unwrap()).collect();
        let request = CharacterRequest {
            package,
            source_kind: "default",
            source_file: &file,
            chf_bytes: &chf,
            texture_mip: 4,
            wear: &wear,
            outfit: false,
            attach: &attach,
            choices: Default::default(),
            fast_only: false,
        };
        build_character(&p4k, &db, &root, &request).unwrap()
    };
    let outcome = build("Hands", &[format!("weapon_attach_hand_right={RIFLE}"), format!("weapon_attach_hand_left={VIAL}")]);
    assert!(outcome.not_attached.is_empty(), "{:?}", outcome.not_attached);
    let scene: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(&outcome.scene)).unwrap()).unwrap();
    let rigid = outcome.outfit.as_ref().unwrap()["rigid"].as_array().unwrap().clone();
    for (port, class, bone, hand, helper) in [
        ("weapon_attach_hand_right", RIFLE, "RightWeaponBone", "RightHand", "root"),
        ("weapon_attach_hand_left", VIAL, "LeftWeaponBone", "LeftHand", "grip_left_1"),
    ] {
        let r = rigid.iter().find(|r| r["port"] == port).unwrap_or_else(|| panic!("nothing on {port}"));
        eprintln!("{port}: {}", serde_json::json!({"hand": r["hand"], "carry_style": r["carry_style"], "item_helper": r["item_helper"], "bone": r["bone"]}));
        assert_eq!(r["class"], class);
        assert_eq!(r["bone"], bone, "{port}");
        assert_eq!(r["hand"], hand, "{port}");
        assert_eq!(r["item_helper"], helper, "{port}: the grip's helper, not the port's");
        assert!(r["carry_style"].as_str().is_some_and(|s| !s.is_empty()), "{port}");
        let m = glam::Mat4::from_cols_slice(&r["bone_to_item"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>());
        let grip = starbreaker_3d::character::rigid::helper_transform(&p4k, r["source_geometry"].as_str().unwrap(), helper).unwrap();
        // The grip offsets are zero for these items: the helper is on the bone.
        assert!((m * grip).abs_diff_eq(glam::Mat4::IDENTITY, 1e-4), "{port}: grip at {:?}", m * grip);
        let children = scene["children"].as_array().expect("children");
        assert!(
            children.iter().any(|c| c["parent_node_name"] == bone && c["entity_name"] == format!("{class}@{port}").as_str()),
            "{port}: no child {class} on {bone}"
        );
    }
    // The refusal: the grip names a helper the mesh does not have.
    let refused = build("NoHelper", &[format!("weapon_attach_hand_right={NO_HELPER}")]);
    assert!(refused.attached.is_empty(), "{:?}", refused.attached);
    assert!(refused.not_attached.iter().any(|n| n.cause.contains("no grip helper")), "{:?}", refused.not_attached);
    let _ = std::fs::remove_dir_all(&root);
}

/// A carried weapon brings its default loadout (step W1c): the sniper rifle
/// on a back port has its magazine and scope, each a child of the rifle's
/// object on the rifle's port helper with the port's offset, its mesh at a
/// shared path, in `scene.json`, in `scene.blend` and in `rigid[].loadout`.
#[test]
fn a_carried_weapon_keeps_its_magazine_and_sight() {
    /// A rifle whose default loadout has a magazine and a scope (LIVE, 11 Dec 2026).
    const SNIPER: &str = "behr_sniper_ballistic_01";
    const PORT: &str = "wep_stocked_3";
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-carry-loadout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let wear: Vec<String> = [UNDERSUIT, CORE, LEGS].into_iter().map(str::to_owned).collect();
    let attach: Vec<AttachRequest> = vec![format!("{PORT}={SNIPER}").parse().unwrap()];
    let request = CharacterRequest {
        package: "Loadout",
        source_kind: "default",
        source_file: &file,
        chf_bytes: &chf,
        texture_mip: 4,
        wear: &wear,
        outfit: false,
        attach: &attach,
        choices: Default::default(),
        fast_only: false,
    };
    let outcome = build_character(&p4k, &db, &root, &request).unwrap();
    assert!(outcome.not_attached.is_empty(), "{:?}", outcome.not_attached);
    let rigid = outcome.outfit.as_ref().unwrap()["rigid"].as_array().unwrap().clone();
    let rifle = rigid.iter().find(|r| r["port"] == PORT).expect("the rifle");
    let rifle_object = format!("{SNIPER}@{PORT}");
    let geometry = rifle["source_geometry"].as_str().unwrap();

    // Each worn item names the ports it hides (`HiddenParts`, WOR-1917): the
    // add-on takes off an item that hides none (and owns no port) without a
    // call. The undersuit hides the body's clothes ports; the rifle hides none.
    let index = starbreaker_datacore::loadout::EntityIndex::new(&db);
    let hidden = |class: &str| {
        let record = index.find_record(class).unwrap();
        serde_json::json!(starbreaker_3d::character::clothing::clothing_params(&db, record).hidden_ports)
    };
    assert_eq!(rifle["hidden_ports"], serde_json::json!([]));
    let pieces = outcome.outfit.as_ref().unwrap()["pieces"].as_array().unwrap().clone();
    let suit = pieces.iter().find(|p| p["class"] == UNDERSUIT).expect("the undersuit");
    assert_ne!(suit["hidden_ports"], serde_json::json!([]));
    assert_eq!(suit["hidden_ports"], hidden(UNDERSUIT));

    // The expected parts: the rifle's default loadout from DataCore.
    let tree = starbreaker_datacore::loadout::resolve_loadout(&db, index.find_record(SNIPER).unwrap());
    let roles: Vec<&str> = tree.root.children.iter().map(|n| n.item_port_name.as_str()).collect();
    assert!(roles.iter().any(|p| p.contains("magazine")) && roles.iter().any(|p| p.contains("optic")), "{roles:?}");

    let loadout = rifle["loadout"].as_array().expect("rigid[].loadout");
    assert_eq!(loadout.len(), tree.root.children.len(), "{loadout:?}");
    let scene: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(&outcome.scene)).unwrap()).unwrap();
    let blend = starbreaker_blend::decompress_blend_bytes_if_needed(
        &std::fs::read(root.join(&outcome.scene).with_file_name("scene.blend")).unwrap(),
    )
    .unwrap();
    let children = scene["children"].as_array().expect("children");
    for node in &tree.root.children {
        let part = loadout.iter().find(|p| p["class"] == node.entity_name.as_str()).unwrap_or_else(|| panic!("no {}", node.entity_name));
        let object = format!("{}@{PORT}", node.entity_name);
        assert_eq!(part["object"], object.as_str());
        assert_eq!(part["parent"], rifle_object.as_str());
        assert_eq!(part["port"], node.item_port_name.as_str());
        let child = children
            .iter()
            .find(|c| c["entity_name"] == object.as_str())
            .unwrap_or_else(|| panic!("{object}: not in scene.json"));
        assert_eq!(child["parent_entity_name"], rifle_object.as_str(), "{object}");
        // On the rifle's port helper, with the port's offset: the part's root
        // is on the port place within 1 mm.
        let helper_name = node.helper_bone_name.clone().unwrap_or_else(|| node.item_port_name.clone());
        assert!(child["parent_node_name"].as_str().unwrap().eq_ignore_ascii_case(&helper_name), "{object}: {}", child["parent_node_name"]);
        let at = |v: &serde_json::Value| glam::Vec3::from_slice(&v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect::<Vec<_>>());
        let helper = starbreaker_3d::character::rigid::helper_transform(&p4k, geometry, &helper_name).unwrap();
        let port = helper * starbreaker_3d::character::rigid::offset_matrix(node.offset_position.into(), node.offset_rotation.into());
        let placed = helper
            * starbreaker_3d::character::rigid::offset_matrix(at(&child["offset_position"]), at(&child["offset_rotation"]));
        let gap = (placed.transform_point3(glam::Vec3::ZERO) - port.transform_point3(glam::Vec3::ZERO)).length();
        assert!(gap < 0.001, "{object}: {gap} m from its port");
        // Its mesh is the shared asset of its geometry in `Data/`, and
        // scene.blend links that library (its objects are named by mesh node).
        let mesh = child["mesh_asset"].as_str().expect("mesh_asset");
        let source = node.geometry_path.as_deref().unwrap().to_ascii_lowercase();
        let stem = source.rsplit('/').next().unwrap().rsplit_once('.').unwrap().0.to_owned();
        assert!(mesh.starts_with("Data/") && mesh.to_ascii_lowercase().contains(&stem), "{object}: mesh {mesh}");
        let library = mesh.rsplit('/').next().unwrap();
        assert!(blend.windows(library.len()).any(|w| w == library.as_bytes()), "{object}: scene.blend does not link {library}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A weapon's own mesh is in the package, on its port, with its magazine on
/// it (WOR-1914). The LMG and the pistol name a `.cga` model in their `.cdf`
/// (the model has the mesh; the `.cdf` attachments are only the bullets); the
/// rifle names a `.chr` skeleton and a `.skin`. Each is on a carry port of the
/// armour (the LMG on the back, the pistol on the leg holster) and in the
/// right hand: the object's mesh is the weapon's, its helper is on the port
/// bone, and its default loadout hangs on it.
#[test]
fn a_weapon_on_a_port_has_its_own_mesh_and_its_magazine() {
    const LMG: &str = "none_lmg_ballistic_01";
    const PISTOL: &str = "none_pistol_ballistic_01";
    let Some(p4k) = p4k() else { return };
    let dcb = db_bytes(&p4k);
    let db = Database::from_bytes(&dcb).unwrap();
    let root = std::env::temp_dir().join(format!("sb-character-carry-weapons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (file, chf) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let wear: Vec<String> = [UNDERSUIT, CORE, LEGS].into_iter().map(str::to_owned).collect();
    for (class, port, model) in [(LMG, "wep_stocked_2", ".cga"), (PISTOL, "wep_sidearm", ".cga"), (RIFLE, "wep_stocked_3", ".skin")] {
        let ports = [port, "weapon_attach_hand_right"];
        let attach: Vec<AttachRequest> = ports.iter().map(|p| format!("{p}={class}").parse().unwrap()).collect();
        let request = CharacterRequest {
            package: class,
            source_kind: "default",
            source_file: &file,
            chf_bytes: &chf,
            texture_mip: 4,
            wear: &wear,
            outfit: false,
            attach: &attach,
            choices: Default::default(),
            fast_only: false,
        };
        let outcome = build_character(&p4k, &db, &root, &request).unwrap();
        assert!(outcome.not_attached.is_empty(), "{class}: {:?}", outcome.not_attached);
        let rigid = outcome.outfit.as_ref().unwrap()["rigid"].as_array().unwrap().clone();
        let scene: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(&outcome.scene)).unwrap()).unwrap();
        let children = scene["children"].as_array().expect("children");
        for port in ports {
            let r = rigid.iter().find(|r| r["port"] == port).unwrap_or_else(|| panic!("{class}: nothing on {port}"));
            let object = format!("{class}@{port}");
            let child = children.iter().find(|c| c["entity_name"] == object.as_str()).unwrap_or_else(|| panic!("{object}: not in scene.json"));
            assert_eq!(child["parent_node_name"], r["bone"], "{object}");
            // The weapon's own model (in its `.cdf`'s folder), not a bullet
            // the `.cdf` attaches (in the ammo folder).
            let geometry = child["geometry_path"].as_str().unwrap().to_ascii_lowercase();
            let source = r["source_geometry"].as_str().unwrap().to_ascii_lowercase();
            let folder = source.rsplit_once('/').unwrap().0;
            assert!(geometry.contains(folder) && geometry.ends_with(model), "{object}: geometry {geometry}, item {source}");
            // Its helper lands on the port bone (the port offsets are zero here).
            let m = glam::Mat4::from_cols_slice(&r["bone_to_item"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>());
            let helper = starbreaker_3d::character::rigid::helper_transform(&p4k, r["source_geometry"].as_str().unwrap(), r["item_helper"].as_str().unwrap()).unwrap();
            let at = (m * helper).transform_point3(glam::Vec3::ZERO);
            assert!(at.length() < 0.001, "{object}: helper at {at} from the bone");
            // The default loadout (the magazine) hangs on the weapon.
            let loadout = r["loadout"].as_array().unwrap();
            assert!(loadout.iter().any(|p| p["port"].as_str().is_some_and(|p| p.contains("magazine"))), "{object}: {loadout:?}");
            for part in loadout {
                let c = children.iter().find(|c| c["entity_name"] == part["object"]).unwrap_or_else(|| panic!("{}: not in scene.json", part["object"]));
                assert_eq!(c["parent_entity_name"], object.as_str());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
