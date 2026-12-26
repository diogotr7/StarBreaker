//! The face choices of the character customizer (WOR-1671): the hair, beard
//! and brow styles of each sex, and the makeup and tattoo patterns with their
//! texture slot and tile parameters, read from DataCore.
//!
//! Gated on `Data.p4k` being found (`starbreaker_common::discover`); skips
//! when it is absent.

use std::collections::HashMap;

use starbreaker_3d::character::choices::{ItemTypes, customizer_choices, item_options};
use starbreaker_3d::character::customization::{customizable_materials, exported_parameters, exported_texture_slots, with_linked_parameters};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("no Data.p4k found, skipping");
        return None;
    };
    Some(MappedP4k::open(found.path).expect("open p4k"))
}

#[test]
fn the_customizer_offers_styles_and_patterns() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let textures = exported_texture_slots(&db);
    let exported = with_linked_parameters(exported_parameters(&db), &customizable_materials(&db));
    let localization = HashMap::new();
    let choices = customizer_choices(&db, &textures, &exported, &localization);
    let types = ItemTypes::load(&db);
    for item in &choices.items {
        for gender in ["Male", "Female"] {
            let options = item_options(&db, &types, item, gender, &localization);
            eprintln!("{} {} port {} empty {} linked {:?}: {} options", item.id, gender, item.port, item.empty, item.linked_ports, options.len());
        }
    }
    for p in &choices.patterns {
        let ids: Vec<&str> = p.options.iter().map(|o| o.id.as_str()).collect();
        eprintln!("{} slot {:08x} {} subs {:?} params {:?}: {:?}", p.id, p.slot, p.texture_slot, p.submaterials, p.params, ids);
    }
    let hair = choices.items.iter().find(|i| i.item_type.eq_ignore_ascii_case("Char_Head_Hair")).expect("a hair feature");
    assert!(hair.port.eq_ignore_ascii_case("hair_itemport"), "{}", hair.port);
    assert!(!hair.linked_ports.is_empty(), "the scalp follows the hair");
    for gender in ["Male", "Female"] {
        let n = item_options(&db, &types, hair, gender, &localization).len();
        assert!(n > 20, "{gender}: {n} hair styles");
    }
    // Each offered style has a readable material. The family census is printed: LIVE 4.x offers
    // `HairPBR` styles only (no player style of the old `Hair` family, which WOR-1137 translates).
    let index = starbreaker_datacore::loadout::EntityIndex::new(&db);
    let mut families: std::collections::BTreeMap<String, usize> = Default::default();
    for gender in ["Male", "Female"] {
        for option in item_options(&db, &types, hair, gender, &localization) {
            let item = starbreaker_3d::character::items::head_item(&db, &index, &hair.port, option.record, gender, &[gender.to_owned()]).unwrap();
            let mtl = if item.material.is_empty() { item.geometry.rsplit_once('.').map(|(s, _)| format!("{s}.mtl")).unwrap() } else { item.material.clone() };
            let shader = p4k
                .read_file(&format!(r"Data\{}", mtl.replace('/', r"\")))
                .ok()
                .and_then(|b| starbreaker_3d::mtl::parse_mtl(&b).ok())
                .and_then(|m| m.materials.first().map(|s| s.shader.clone()))
                .unwrap_or_else(|| format!("unread {mtl}"));
            *families.entry(shader).or_default() += 1;
        }
    }
    eprintln!("hair style shader families (both sexes): {families:?}");
    assert!(!families.keys().any(|f| f.starts_with("unread")), "{families:?}");
    let beard = choices.items.iter().find(|i| i.item_type.eq_ignore_ascii_case("Char_Head_Beard")).expect("a beard feature");
    assert!(beard.empty, "no beard is an option");
    assert!(!item_options(&db, &types, beard, "Male", &localization).is_empty());
    // The 3 makeup layers and the head tattoo: their own texture slot and tile parameters.
    let slots: Vec<&str> = choices.patterns.iter().map(|p| p.texture_slot.as_str()).collect();
    for slot in ["TexSlot13", "TexSlot14", "TexSlot15", "TexSlot9"] {
        assert!(slots.contains(&slot), "{slot} in {slots:?}");
    }
    let cheeks = choices.patterns.iter().find(|p| p.texture_slot == "TexSlot14").unwrap();
    assert_eq!(cheeks.params.get("numTilesV").map(String::as_str), Some("Makeup2NumTilesV"));
    let tattoo = choices.patterns.iter().find(|p| p.params.values().any(|v| v == "TattooOffsetU")).expect("head tattoo");
    assert_eq!(tattoo.texture_slot, "TexSlot9");
}

/// A package with a selected style holds it beside the file's, fitted as a
/// head item of the hair port: its objects and head wear cuts are children,
/// the hair dye control reaches its material, and the scalp takes its
/// `.mtl`. Under head wear the head-wear rule (WOR-1601) covers it as it
/// covers the file's hair. A GLB holds the file's style only.
#[test]
fn a_selected_style_is_in_the_package_and_follows_head_wear() {
    use starbreaker_3d::character::choices::{ChoiceSet, ChoiceSetKind};
    use starbreaker_3d::character::package::export_character_package_with;
    use starbreaker_3d::character::wear::dress_entries;
    use starbreaker_3d::character::{Gender, default_wearer_chf_file};
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let (_, bytes) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
    // A style that is not the default male's (`hair_31`).
    let set = ChoiceSet { set: ChoiceSetKind::Selected, styles: vec!["hair_33".into()] };
    let scene_of = |format: ExportFormat, loadout: &[starbreaker_3d::character::loadout::LoadoutEntry]| {
        let opts = ExportOptions { kind: ExportKind::Decomposed, format, ..ExportOptions::default() };
        let export = export_character_package_with(&p4k, &db, &bytes, "chooser", &opts, &Default::default(), loadout, &set).unwrap();
        let scene = export.files.iter().find(|f| f.relative_path.to_lowercase().ends_with("/scene.json")).expect("scene.json");
        serde_json::from_slice::<serde_json::Value>(&scene.bytes).unwrap()
    };
    let scene = scene_of(ExportFormat::Blend, &[]);
    let character = &scene["root_entity"]["character"];
    let children: Vec<&str> = scene["children"].as_array().unwrap().iter().filter_map(|c| c["entity_name"].as_str()).collect();
    let hair = character["choices"]["slots"].as_array().unwrap().iter().find(|s| s["id"] == "HairSelect").expect("hair slot");
    assert_eq!(hair["current"], "hair_31");
    let option = |id: &str| hair["options"].as_array().unwrap().iter().find(|o| o["id"] == id).unwrap_or_else(|| panic!("{id}")).clone();
    let chosen = option("hair_33");
    assert_eq!(chosen["exported"], true);
    let objects: Vec<&str> = chosen["objects"].as_array().unwrap().iter().filter_map(|o| o.as_str()).collect();
    assert!(objects.contains(&"m_hair_33") && objects.iter().any(|o| o.contains("snoopy_cap")), "{objects:?}");
    for o in &objects {
        assert!(children.contains(o), "{o} is a package child: {children:?}");
    }
    assert_eq!(option("hair_44")["exported"], false, "a style the set does not name is listed, not written");
    // The scalp follows the style's material.
    assert_eq!(chosen["linked"][0]["material_from"], "m_hair_33");
    // The scalp of the export has the material file that a choice of the file's style gives it.
    let sidecar = |name: &str| {
        let child = scene["children"].as_array().unwrap().iter().find(|c| c["entity_name"] == name).unwrap_or_else(|| panic!("{name}"));
        child["material_sidecar"].as_str().expect("a sidecar").to_owned()
    };
    let current = option("hair_31")["linked"][0].clone();
    assert_eq!(sidecar(current["objects"][0].as_str().unwrap()), sidecar(current["material_from"].as_str().unwrap()));
    // The hair dye of the file reaches the new style.
    let dye: Vec<String> = character["controls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"].as_str().is_some_and(|i| i.starts_with("HairColour_Hair/")))
        .flat_map(|c| c["targets"].as_array().unwrap().iter().filter_map(|t| t["material"].as_str().map(str::to_owned)))
        .collect();
    assert!(dye.iter().any(|m| m.contains("hair_33")), "{dye:?}");
    // No head wear: only the head wear cuts are covered.
    let covered = |scene: &serde_json::Value| -> Vec<String> {
        scene["root_entity"]["character"]["outfit"]["covered_objects"].as_array().unwrap().iter().filter_map(|o| o.as_str().map(str::to_owned)).collect()
    };
    let bare = covered(&scene);
    assert!(!bare.iter().any(|o| o == "m_hair_33" || o == "m_hair_31"), "{bare:?}");
    assert!(bare.iter().any(|o| o == "m_hair_33_casual"), "{bare:?}");
    // A cap hat covers each style and shows the cap.
    let wear = vec!["gys_helmet_01_01_01".to_owned()];
    let placed = dress_entries(&db, &chf, &[], &wear).unwrap();
    let capped = covered(&scene_of(ExportFormat::Blend, &placed.entries));
    assert!(capped.iter().any(|o| o == "m_hair_33") && capped.iter().any(|o| o == "m_hair_31"), "{capped:?}");
    assert!(!capped.iter().any(|o| o.contains("snoopy_cap")), "{capped:?}");
    // A GLB holds the file's style only.
    let glb = scene_of(ExportFormat::Glb, &[]);
    let names: Vec<&str> = glb["children"].as_array().unwrap().iter().filter_map(|c| c["entity_name"].as_str()).collect();
    assert!(!names.contains(&"m_hair_33"), "{names:?}");
}

/// Each pattern slot of the package can take another image: the translated
/// graph of each target submaterial names the slot's image in
/// `slot_defaults` (the image the add-on swaps), also when the file leaves
/// the slot empty and the graph reads the engine's default image there.
#[test]
fn each_pattern_slot_has_an_image_to_swap() {
    use starbreaker_3d::character::choices::{ChoiceSet, ChoiceSetKind};
    use starbreaker_3d::character::package::export_character_package_with;
    use starbreaker_3d::character::{Gender, default_wearer_chf_file};
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let (_, bytes) = default_wearer_chf_file(&p4k, Gender::Male).unwrap();
    let set = ChoiceSet { set: ChoiceSetKind::Selected, styles: vec!["makeup_lips_02".into()] };
    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, shader_graphs: true, ..ExportOptions::default() };
    let export = export_character_package_with(&p4k, &db, &bytes, "patterns", &opts, &Default::default(), &[], &set).unwrap();
    let file = |suffix: &str| {
        let suffix = suffix.to_lowercase();
        export.files.iter().find(|f| f.relative_path.to_lowercase().ends_with(&suffix)).map(|f| &f.bytes)
    };
    let scene: serde_json::Value = serde_json::from_slice(file("/scene.json").unwrap()).unwrap();
    let children = scene["children"].as_array().unwrap();
    let mut checked = 0;
    for slot in scene["root_entity"]["character"]["choices"]["slots"].as_array().unwrap() {
        if slot["kind"] != "pattern" {
            continue;
        }
        let input = slot["input"].as_str().unwrap();
        for target in slot["targets"].as_array().unwrap() {
            let material = target["material"].as_str().unwrap();
            let sidecar = children
                .iter()
                .chain(std::iter::once(&scene["root_entity"]))
                .filter(|c| c["material_path"].as_str().is_some_and(|m| m.strip_prefix("Data/").unwrap_or(m).eq_ignore_ascii_case(material)))
                .find_map(|c| c["material_sidecar"].as_str())
                .unwrap_or_else(|| panic!("no part has {material}"));
            let sidecar: serde_json::Value = serde_json::from_slice(file(sidecar).expect("sidecar")).unwrap();
            for index in target["submaterials"].as_array().unwrap() {
                let sub = sidecar["submaterials"].as_array().unwrap().iter().find(|s| s["index"] == *index).expect("submaterial");
                let defaults = &sub["shader_graph"]["slot_defaults"];
                let slots: Vec<&str> = defaults.as_object().map(|d| d.values().filter_map(|e| e["slot"].as_str()).collect()).unwrap_or_default();
                assert!(slots.iter().any(|s| s.eq_ignore_ascii_case(input)), "{}: {input} not in {slots:?}", slot["id"]);
                // A material's own image (a sample node for each material), not an engine
                // texture (one image for each material of the graph): the add-on swaps it.
                let image = defaults.as_object().unwrap().iter().find(|(_, e)| e["slot"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(input))).unwrap().0;
                let key = sub["shader_graph"]["variant_key"].as_str().unwrap();
                let graph: serde_json::Value = serde_json::from_slice(file(&format!("/ShaderGraphs/{key}.json")).expect("graph file")).unwrap();
                let class = graph["inputs"].as_array().unwrap().iter().find(|i| i["name"] == image.as_str()).map(|i| i["class"].clone());
                assert_eq!(class, Some(serde_json::json!("texture")), "{}: {image}", slot["id"]);
                checked += 1;
            }
        }
    }
    assert!(checked >= 4, "{checked} pattern targets");
    // Each slot's panel group is a control group, or its own (no controls).
    let character = &scene["root_entity"]["character"];
    let groups: Vec<&str> = character["controls"].as_array().unwrap().iter().filter_map(|c| c["group"].as_str()).collect();
    let mut joined = 0;
    for slot in character["choices"]["slots"].as_array().unwrap() {
        let group = slot["group"].as_str().expect("group");
        assert!(group == slot["id"] || groups.contains(&group), "{}: {group}", slot["id"]);
        joined += usize::from(group != slot["id"]);
    }
    assert!(joined >= 4, "the makeup and tattoo slots share the group of their colour controls: {joined}");
    // Each group has its place in the customizer (WOR-1703); a pattern control's group is no feature.
    let order = |e: &serde_json::Value| e["order"].as_u64();
    let controls = character["controls"].as_array().unwrap();
    let slots = character["choices"]["slots"].as_array().unwrap();
    for entry in controls.iter().filter(|c| c["type"] != "pattern").chain(slots) {
        assert!(order(entry).is_some(), "no order: {} ({})", entry["id"], entry["group"]);
    }
    let mut folds: Vec<(u64, &str)> = controls.iter().chain(slots).filter_map(|e| Some((order(e)?, e["group"].as_str()?))).collect();
    folds.sort();
    folds.dedup();
    eprintln!("fold-outs in order: {folds:?}");
    // The game's order: the style fold-outs (hair first) come before the dye of their items.
    let first_style = slots.iter().filter(|s| s["kind"] == "item").filter_map(order).min().expect("an item slot");
    for dye in controls.iter().filter(|c| c.get("item").is_some()) {
        assert!(first_style < order(dye).unwrap(), "{} comes before the first style", dye["id"]);
    }
}
