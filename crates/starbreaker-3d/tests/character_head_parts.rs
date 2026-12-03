//! Head parts the CDF places without a material: the engine binds them as
//! items of the head entity's default loadout, whose gendered sub-geometry
//! names the `.mtl` (`PU_Protos_Head` → `head_default.xml` →
//! `Head_Eyedetail` on `Eyedetail_ItemPort`).
//!
//! Gated on `Data.p4k` being accessible; skips gracefully when absent.

use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    starbreaker_p4k::open_p4k().map_err(|e| eprintln!("Data.p4k not found ({e}), skipping")).ok()
}

/// The eye-details `.skin` names no material and the CDF gives it none; the
/// character GLB still writes it with the head loadout item's `.mtl`
/// (its submaterials), not empty materials.
#[test]
fn eye_details_take_the_head_loadout_material() {
    use starbreaker_3d::character::chf_to_character_glb;
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    for name in ["masculinedefault", "femininedefault"] {
        let chf = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
        let glb = chf_to_character_glb(&chf, &p4k, &db, &Default::default(), &[]).unwrap();
        assert_eye_details_material(name, &glb);
    }
}

/// The app's head preview and export path (`HeadIdentityContext`, one per
/// gender): bound from the default CHF's head items, `build_glb` with
/// sub-meshes gives the eye details the same `.mtl`.
#[test]
fn head_context_eye_details_take_the_head_loadout_material() {
    use starbreaker_3d::character::{gender_tag, items::default_loadout_parts, HeadIdentityContext};
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    for name in ["masculinedefault", "femininedefault"] {
        let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
        let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        let mut ctx = HeadIdentityContext::load(&p4k, chf.dna.gender_hash).unwrap();
        let parts = default_loadout_parts(&p4k, &db, &chf.itemport, gender_tag(chf.dna.gender_hash));
        ctx.bind_part_materials(&p4k, &parts).unwrap();
        assert_eye_details_material(name, &ctx.build_glb(&chf.dna, true, false).unwrap());
    }
}

/// The GLB's eye-details mesh has the three slots of the eye-details `.mtl`.
fn assert_eye_details_material(name: &str, glb: &[u8]) {
    let (doc, _, _) = gltf::import_slice(glb).unwrap();
    let mesh = doc.meshes().find(|m| m.name().is_some_and(|n| n.contains("eyedetails"))).expect("eye-details mesh");
    assert_eq!(mesh.primitives().count(), 3, "{name}: eyeWet, eyeAO, caruncle");
    for prim in mesh.primitives() {
        let mat = prim.material();
        let extras = mat.extras().as_ref().map(|e| e.get().to_owned()).unwrap_or_default();
        assert!(
            extras.contains("_eyedetails_material.mtl"),
            "{name}: material {:?} is not from the eye-details .mtl",
            mat.name()
        );
    }
    let names: Vec<&str> = mesh.primitives().filter_map(|p| p.material().name()).collect();
    // The female .mtl spells the third slot `cruncleblend_m`.
    for sub in ["eyeWet", "eyeAO", "uncle"] {
        assert!(names.iter().any(|n| n.contains(sub)), "{name}: no {sub} in {names:?}");
    }
}
