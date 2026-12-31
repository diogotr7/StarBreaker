//! GLB ↔ .blend parity on real game data (plan phase F): each fixture is
//! exported both ways, read back into `parity::Summary`s and diffed; every
//! difference must be a known gap in `tests/parity_allowlist.txt`, and every
//! pattern there must still match something.
//!
//! Needs `Data.p4k` (`SC_DATA_P4K`, or normal discovery). Without it nothing is
//! compared, and the log says so also when the test harness hides the output of
//! passed tests (WOR-4888).

use std::collections::{BTreeSet, HashMap};
use std::io::Write;

use starbreaker_3d::parity::{Allowlist, Summary, diff, from_blend, from_glb, normalize_name};
use starbreaker_p4k::MappedP4k;

const ALLOWLIST: &str = include_str!("parity_allowlist.txt");

fn p4k() -> Option<MappedP4k> {
    use starbreaker_common::discover::{DiscoverError, find_p4k};
    match find_p4k() {
        Ok(found) => Some(MappedP4k::open(&found.path).expect("open p4k")),
        Err(error @ DiscoverError::EnvVarNotFound { .. }) => panic!("{error}"),
        Err(error) => {
            // Not `eprintln!`: the harness captures that one and shows it only for a failed test.
            writeln!(std::io::stderr(), "\nSKIPPED glb_and_blend_exports_are_in_parity: nothing was compared. {error}").expect("stderr");
            None
        }
    }
}

/// A standalone armour `.skin`: `skin_to_glb` vs `skin_to_blend`.
fn armour(p4k: &MappedP4k) -> Vec<String> {
    let base = r"Data\Objects\Characters\Human\male_v7\armor\kap\m_kap_combat_heavy_arms_01";
    let skin = p4k.read_file(&format!("{base}.skin")).unwrap();
    let skinm = p4k.read_file(&format!("{base}.skinm")).unwrap();
    let glb = from_glb(&starbreaker_3d::skin_to_glb(&skinm, Some(&skin)).unwrap()).unwrap();
    let blend = starbreaker_3d::skin_to_blend("m_kap_combat_heavy_arms_01", &skinm, Some(&skin)).unwrap();
    let blend = from_blend(&blend, "armour.blend", &|_| None).unwrap();
    // Not vacuous: the summaries hold the skinned armour.
    assert!(blend.meshes.values().any(|m| m.joints.len() > 50 && m.vertices > 10_000), "{:?}", blend.meshes.keys());
    diff("armour", &glb, &blend)
}

/// A CHF character playing a face and a body clip: the character GLB vs the
/// package's scene.blend (linked asset files included).
fn character(p4k: &MappedP4k) -> Vec<String> {
    use starbreaker_3d::character::{HeadIdentityContext, outfit::Outfit, gender_tag, identity::MALE_T1_PU_GENDER_HASH, items, clips::{CharacterAnimation, FaceAnimation, load_body_clip}, package::export_character_package};
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let chf = p4k.read_file(r"Data\Libs\CharacterCustomizer\masculinedefault.chf").unwrap();
    let caf = p4k
        .read_file(r"Data\Animations\Characters\Human\heads\male\ai\idlesets\happy\face\ai_civ_happy_idle_02_face.caf")
        .unwrap();
    let dba_path = r"Data\Animations\Characters\Human\male_v7\character_select_screen.dba";
    let idle = load_body_clip(&p4k.read_file(dba_path).unwrap(), dba_path, Some("char_customizer_stand_idle_01")).unwrap();
    let animation = CharacterAnimation { face: Some(FaceAnimation { caf: &caf, intensity: 1.0 }), body: Some(&idle) };
    let parsed = starbreaker_chf::ChfFile::from_chf(&chf).unwrap().parse().unwrap();
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
    // The same CHF items and body the package resolves.
    let items = items::load_head_items(p4k, &items::resolve_head_items(&db, &parsed.itemport, gender_tag(parsed.dna.gender_hash)));
    let outfit = Outfit::load(p4k, &db, &parsed, &[]);
    assert!(outfit.body.is_some());
    let glb = HeadIdentityContext::load(p4k, MALE_T1_PU_GENDER_HASH)
        .unwrap()
        .build_character_glb(&parsed.dna, &items, &outfit, &animation)
        .unwrap();

    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, ..ExportOptions::default() };
    let export = export_character_package(p4k, &db, &chf, "masculinedefault", &opts, &animation, &[]).unwrap();
    let files: HashMap<String, Vec<u8>> = export.files.into_iter().map(|f| (f.relative_path, f.bytes)).collect();
    let (scene_path, scene) = files.iter().find(|(p, _)| p.ends_with("/scene.blend")).expect("scene.blend");
    let mut blend = from_blend(scene, scene_path, &|p| files.get(p).cloned()).unwrap();
    // Not vacuous: head + 3 sub-meshes + 5 items + the body, and the hair's
    // 3 head wear meshes (WOR-1601: cap, hat hair, mask hair), a rig on the
    // actor skeleton (weighted joints: body + face + items) and the one clip
    // playing face (176 facial bones, the morphs) and body (100+ bones).
    assert_eq!(blend.meshes.len(), 13, "{:?}", blend.meshes.keys());
    assert!(blend.bones.len() > 250 && blend.meshes["protos_human_male_face_t1_pu_head"].morphs.len() > 100, "{} bones", blend.bones.len());
    let clip = &blend.clips["char_customizer_stand_idle_01"];
    assert!(clip.channels.len() > 400, "{}", clip.channels.len());
    assert!(clip.channels.keys().any(|c| c.contains("Hips")) && clip.channels.keys().any(|c| c.contains("FACIAL_")), "{:?}", clip.channels.keys().take(5).collect::<Vec<_>>());
    // With no head wear the hair's head wear meshes are the covered ones.
    let mut glb = from_glb(&glb).unwrap();
    let covered = covered_out(&files, &mut glb, &mut blend);
    assert_eq!(covered.len(), 3, "{covered:?}");
    diff("character", &glb, &blend)
}

/// The CHF character in the marine heavy armour loadout, playing a body
/// clip: `chf_to_character_glb` vs the package.
fn armoured(p4k: &MappedP4k) -> Vec<String> {
    use starbreaker_3d::character::chf_to_character_glb;
    use starbreaker_3d::character::clips::{CharacterAnimation, load_body_clip};
    use starbreaker_3d::character::loadout::parse_loadout;
    use starbreaker_3d::character::package::export_character_package;
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let chf = p4k.read_file(r"Data\Libs\CharacterCustomizer\masculinedefault.chf").unwrap();
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
    let loadout = parse_loadout(&p4k.read_file(r"Data\Scripts\Loadouts\Character\Human\Armor\NPC\UEE\marine_Armor_Heavy.xml").unwrap()).unwrap();
    let dba_path = r"Data\Animations\Characters\Human\male_v7\character_select_screen.dba";
    let idle = load_body_clip(&p4k.read_file(dba_path).unwrap(), dba_path, Some("char_customizer_stand_idle_01")).unwrap();
    let animation = CharacterAnimation { face: None, body: Some(&idle) };
    let glb = chf_to_character_glb(&chf, p4k, &db, &animation, &loadout).unwrap();

    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, ..ExportOptions::default() };
    let export = export_character_package(p4k, &db, &chf, "masculinedefault", &opts, &animation, &loadout).unwrap();
    let files: HashMap<String, Vec<u8>> = export.files.into_iter().map(|f| (f.relative_path, f.bytes)).collect();
    let (scene_path, scene) = files.iter().find(|(p, _)| p.ends_with("/scene.blend")).expect("scene.blend");
    let mut blend = from_blend(scene, scene_path, &|p| files.get(p).cloned()).unwrap();
    // Not vacuous: head + 3 sub-meshes + 5 items + the body + 5 garments
    // (the package keeps the body the undersuit covers) + the hair's 3 head
    // wear meshes (WOR-1601), animated by the body clip.
    assert_eq!(blend.meshes.len(), 18, "{:?}", blend.meshes.keys());
    assert!(blend.meshes.keys().any(|m| m.starts_with("m_cds_heavy_armor_01_core")));
    assert!(blend.clips["char_customizer_stand_idle_01"].channels.len() > 100);
    let mut glb = from_glb(&glb).unwrap();
    let covered = covered_out(&files, &mut glb, &mut blend);
    assert!(covered.contains("m_body"), "the undersuit covers the body: {covered:?}");
    diff("armoured", &glb, &blend)
}

/// The CHF character in a loadout with a full helmet, playing a face and a
/// body clip: the helmet hides the head's port, so the DNA head is written
/// without geometry and its eyes/teeth and the CHF hair/brows/… go, in both.
fn helmeted(p4k: &MappedP4k) -> Vec<String> {
    use starbreaker_3d::character::chf_to_character_glb;
    use starbreaker_3d::character::clips::{CharacterAnimation, FaceAnimation, load_body_clip};
    use starbreaker_3d::character::loadout::parse_loadout;
    use starbreaker_3d::character::package::export_character_package;
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    let chf = p4k.read_file(r"Data\Libs\CharacterCustomizer\masculinedefault.chf").unwrap();
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
    let loadout = parse_loadout(&p4k.read_file(r"Data\Scripts\Loadouts\Character\Human\Armor\NPC\Pirate\Pirate_Heavy_01.xml").unwrap()).unwrap();
    let caf = p4k
        .read_file(r"Data\Animations\Characters\Human\heads\male\ai\idlesets\happy\face\ai_civ_happy_idle_02_face.caf")
        .unwrap();
    let dba_path = r"Data\Animations\Characters\Human\male_v7\character_select_screen.dba";
    let idle = load_body_clip(&p4k.read_file(dba_path).unwrap(), dba_path, Some("char_customizer_stand_idle_01")).unwrap();
    let animation = CharacterAnimation { face: Some(FaceAnimation { caf: &caf, intensity: 1.0 }), body: Some(&idle) };
    let glb = chf_to_character_glb(&chf, p4k, &db, &animation, &loadout).unwrap();

    let opts = ExportOptions { kind: ExportKind::Decomposed, format: ExportFormat::Blend, ..ExportOptions::default() };
    let export = export_character_package(p4k, &db, &chf, "masculinedefault", &opts, &animation, &loadout).unwrap();
    let files: HashMap<String, Vec<u8>> = export.files.into_iter().map(|f| (f.relative_path, f.bytes)).collect();
    let (scene_path, scene) = files.iter().find(|(p, _)| p.ends_with("/scene.blend")).expect("scene.blend");
    let mut blend = from_blend(scene, scene_path, &|p| files.get(p).cloned()).unwrap();
    // Not vacuous: the 6 garments (helmet included); the package keeps the
    // head and head items the helmet covers, the face clip's bones still
    // playing.
    assert!(blend.meshes.keys().any(|m| m.starts_with("m_slaver_heavy_armor_helmet_01")), "{:?}", blend.meshes.keys());
    let clip = &blend.clips["char_customizer_stand_idle_01"];
    assert!(clip.channels.keys().any(|c| c.contains("FACIAL_")), "the face clip still moves the facial bones");
    // The helmet mesh has a slot past its .mtl: it draws with the engine
    // default material, which its sidecar carries at that slot.
    let (_, sidecar) = files
        .iter()
        .find(|(p, _)| p.to_lowercase().contains("m_slaver_heavy_armor_helmet_01_01_01_tex") && p.ends_with(".materials.json"))
        .unwrap_or_else(|| panic!("helmet sidecar: {:?}", files.keys().filter(|p| p.contains("helmet")).collect::<Vec<_>>()));
    let sidecar: serde_json::Value = serde_json::from_slice(sidecar).unwrap();
    let names: Vec<&str> = sidecar["submaterials"].as_array().unwrap().iter().filter_map(|s| s["submaterial_name"].as_str()).collect();
    assert_eq!(names.last(), Some(&"material_default"), "{names:?}");
    let mut glb = from_glb(&glb).unwrap();
    let covered = covered_out(&files, &mut glb, &mut blend);
    assert!(
        covered.iter().any(|m| m.starts_with("protos_human_male_face_t1_pu")) && covered.iter().any(|m| m.starts_with("m_hair")),
        "the helmet covers the head and its items: {covered:?}"
    );
    diff("helmeted", &glb, &blend)
}

/// The C1 rule for a character package (`Covered::Kept`): the package keeps
/// what the outfit covers (the add-on hides it), the GLB does not. The
/// package's `scene.json` (`root_entity.character.outfit`) names it: the
/// `covered_objects` (whole parts a covered port hides; the GLB has none of
/// them) and the body and garments with `covered_zones` (the GLB drops the
/// faces of those zones). Checks the rule, then takes those meshes out of
/// both summaries, with the bones and morph tracks no mesh left uses, so
/// `diff` compares what both forms must have. Returns the covered mesh
/// names.
fn covered_out(files: &HashMap<String, Vec<u8>>, glb: &mut Summary, blend: &mut Summary) -> BTreeSet<String> {
    let (_, scene) = files.iter().find(|(p, _)| p.ends_with("/scene.json")).expect("scene.json");
    let scene: serde_json::Value = serde_json::from_slice(scene).unwrap();
    let outfit = &scene["root_entity"]["character"]["outfit"];
    let names = |v: &serde_json::Value| v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let whole: BTreeSet<String> = names(&outfit["covered_objects"]).into_iter().collect();
    let zoned: BTreeSet<String> = std::iter::once(&outfit["body"])
        .chain(outfit["pieces"].as_array().into_iter().flatten())
        .filter(|p| p["covered_zones"].as_array().is_some_and(|z| !z.is_empty()))
        .filter_map(|p| p["object"].as_str().map(str::to_owned))
        .collect();
    // Entity name -> the summary's mesh name (its mesh asset's stem).
    let entities = std::iter::once(&scene["root_entity"]).chain(scene["children"].as_array().into_iter().flatten());
    let mesh_of: HashMap<String, String> = entities
        .filter_map(|e| {
            let asset = e["mesh_asset"].as_str()?;
            let stem = asset.rsplit('/').next()?.split('.').next()?;
            Some((e["entity_name"].as_str()?.to_owned(), normalize_name(stem)))
        })
        .collect();
    let mesh = |object: &String| mesh_of.get(object).cloned().unwrap_or_else(|| panic!("no scene entity {object}: {:?}", mesh_of.keys()));
    let mut covered = BTreeSet::new();
    for object in &whole {
        let m = mesh(object);
        assert!(blend.meshes.contains_key(&m), "the package keeps the covered {m}");
        assert!(!glb.meshes.contains_key(&m), "the GLB drops the covered {m}");
        covered.insert(m);
    }
    for object in zoned.difference(&whole) {
        let m = mesh(object);
        let kept = &blend.meshes[&m];
        assert!(
            glb.meshes.get(&m).is_none_or(|g| g.triangles < kept.triangles),
            "the GLB drops the covered zones of {m}, the package keeps them"
        );
        covered.insert(m);
    }
    // Both sides, the summaries' own rule over the meshes left: bones are the
    // joints some mesh weights, and morph tracks drive some mesh's targets.
    for s in [glb, blend] {
        for m in &covered {
            s.meshes.remove(m);
        }
        let joints: BTreeSet<String> = s.meshes.values().flat_map(|m| m.joints.keys().cloned()).collect();
        let morphs: BTreeSet<String> = s.meshes.values().flat_map(|m| m.morphs.iter().map(|t| format!("morph:{t}"))).collect();
        s.bones.retain(|b, _| joints.contains(b));
        for clip in s.clips.values_mut() {
            clip.channels.retain(|c, _| !c.starts_with("morph:") || morphs.contains(c));
        }
    }
    covered
}

/// A single armour piece through the entity pipeline: GLB vs package.
fn piece(p4k: &MappedP4k) -> Vec<String> {
    use starbreaker_3d::{ExportFormat, ExportKind, ExportOptions};
    use starbreaker_datacore::loadout::{EntityIndex, resolve_loadout_indexed};
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
    let index = EntityIndex::new(&db);
    let record = index.find_record("cds_armor_heavy_arms_01_01_01").unwrap();
    let tree = resolve_loadout_indexed(&index, record);
    let glb_opts = ExportOptions { geometry_tag: Some("Male".into()), lod_level: 0, ..ExportOptions::default() };
    let glb = starbreaker_3d::assemble_glb_with_loadout(&db, p4k, record, &tree, &glb_opts).unwrap();
    let pkg_opts = ExportOptions {
        kind: ExportKind::Decomposed,
        format: ExportFormat::Blend,
        geometry_tag: Some("Male".into()),
        lod_level: 0,
        ..ExportOptions::default()
    };
    let pkg = starbreaker_3d::assemble_glb_with_loadout(&db, p4k, record, &tree, &pkg_opts).unwrap();
    let files: HashMap<String, Vec<u8>> = pkg.decomposed.unwrap().files.into_iter().map(|f| (f.relative_path, f.bytes)).collect();
    let (scene_path, scene) = files.iter().find(|(p, _)| p.ends_with("/scene.blend")).expect("scene.blend");
    let blend = from_blend(scene, scene_path, &|p| files.get(p).cloned()).unwrap();
    // Not vacuous: the arms, skinned.
    assert!(blend.meshes.values().any(|m| m.joints.len() > 20 && m.vertices > 10_000), "{:?}", blend.meshes.keys());
    diff("piece", &from_glb(glb.bundled_bytes().unwrap()).unwrap(), &blend)
}

#[test]
fn glb_and_blend_exports_are_in_parity() {
    let Some(p4k) = p4k() else { return };
    let mut diffs = armour(&p4k);
    diffs.extend(character(&p4k));
    diffs.extend(armoured(&p4k));
    diffs.extend(helmeted(&p4k));
    diffs.extend(piece(&p4k));
    eprintln!("parity differences: {diffs:#?}");
    Allowlist::parse(ALLOWLIST).check(&["armour", "character", "armoured", "helmeted", "piece"], &diffs, true).unwrap();
}
