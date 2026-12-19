//! LIVE regression for the Eye caruncle overlay (`%EYE_CARUNCLE_BLEND_OVERLAY`).
//!
//! Its G-buffer pass always blends onto the surface below: `EyeZPassPS` calls
//! `SetGBufferBlending(.., 0, fDiffuseBlend, 0)` and the technique blends
//! `SrcAlpha, InvSrcAlpha`. The fourth channel of each target is then an
//! opacity, not the lighting model, so the material is a blended decal (the
//! table's `decal_flag`), lit as lighting model 0 (`MaterialAttribs_Default`:
//! `LIGHTINGMODEL_DIELECTRIC`). Before, it was refused with "lighting model 0
//! has no lighting type". Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn eye_caruncle_overlay_is_a_blended_decal() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let path = "Objects/Characters/Human/heads/male/pu/protos_human_male_face_t1_pu/protos_human_male_face_t1_pu_eyedetails_material.mtl";
    let mtl = load_material_file(&p4k, path).unwrap();
    let subs: Vec<_> =
        mtl.materials.iter().filter(|s| s.shader == "Eye" && s.string_gen_mask.contains("EYE_CARUNCLE_BLEND_OVERLAY")).collect();
    assert!(!subs.is_empty(), "no caruncle overlay in {path}");
    for sub in subs {
        let (record, files) = graphs.material_graph_files(&p4k, sub).unwrap_or_else(|e| panic!("{}: {e}", sub.name));
        let key = record["variant_key"].as_str().unwrap();
        let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(&format!("/{key}.json"))).unwrap();
        let graph: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(graph["outputs"]["lighting_type"], "standard", "{}", sub.name);
        assert!(!graph["outputs"]["alpha"].is_null(), "{}: a blended decal has an alpha", sub.name);
    }
}
