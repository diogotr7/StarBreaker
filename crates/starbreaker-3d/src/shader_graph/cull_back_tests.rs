//! `alpha_config.cull_back` against the game's own techniques (WOR-1387):
//! [`ShaderGraphs::cull_back`] on real material files and on materials whose
//! flags pick the `#if` branches of the Illum cull mode. Needs `Data.p4k`
//! (found as the CLI finds it; skips when absent).

use starbreaker_p4k::MappedP4k;

use super::{ShaderGraphs, load_material_file};

fn material(xml: &str) -> crate::mtl::SubMaterial {
    crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap().materials.remove(0)
}

#[test]
fn the_cull_mode_follows_the_game_techniques() {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return;
    };
    let p4k = MappedP4k::open(found.path).expect("open p4k");
    let graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");

    // The one-sided HardSurface wall panel of WOR-1379: the engine culls it.
    let drake = load_material_file(&p4k, "Data/Materials/vehicles/manufacturer/DRAK/drak_int_master_01.mtl")
        .expect("the Drake interior material");
    let panel = drake.materials.iter().find(|s| s.name == "Panel_LF_Paint_Primary_A").expect("the wall panel");
    assert!(!panel.authored_two_sided());
    assert!(graphs.cull_back(&p4k, panel));
    // Every HardSurface submaterial: culled exactly when one-sided.
    for sub in drake.materials.iter().filter(|s| s.shader.eq_ignore_ascii_case("HardSurface")) {
        assert_eq!(graphs.cull_back(&p4k, sub), !sub.authored_two_sided(), "{}", sub.name);
    }

    // Hair cards (HairPBR, no HAIR_CAP) and legacy Hair strands: one-sided in
    // the material file, drawn on both sides by the technique.
    for path in [
        "Data/Objects/Characters/Human/heads/shared/hair/f_pixie_hair_02.mtl",
        "Data/Objects/Characters/Human/heads/shared/hair/m_messy_hair_01.mtl",
    ] {
        let mtl = load_material_file(&p4k, path).expect(path);
        let hair: Vec<_> = mtl
            .materials
            .iter()
            .filter(|s| {
                let flags = s.decoded_string_gen_mask().tokens;
                s.shader.eq_ignore_ascii_case("Hair")
                    || s.shader.eq_ignore_ascii_case("HairPBR") && !flags.iter().any(|f| f == "HAIR_CAP")
            })
            .collect();
        assert!(!hair.is_empty(), "{path}");
        for sub in hair {
            assert!(!sub.authored_two_sided(), "{path} {}", sub.name);
            assert!(!graphs.cull_back(&p4k, sub), "{path} {}", sub.name);
        }
    }

    // Illum: `CullMode = None` under %TRANSMITTANCE_LIGHTING, else Back.
    let lit = material(r#"<Material Shader="Illum" MtlFlags="0" StringGenMask="%TRANSMITTANCE_LIGHTING"/>"#);
    assert!(!graphs.cull_back(&p4k, &lit));
    let plain = material(r#"<Material Shader="Illum" MtlFlags="0"/>"#);
    assert!(graphs.cull_back(&p4k, &plain));
    let two_sided = material(r#"<Material Shader="Illum" MtlFlags="2"/>"#);
    assert!(!graphs.cull_back(&p4k, &two_sided));
}
