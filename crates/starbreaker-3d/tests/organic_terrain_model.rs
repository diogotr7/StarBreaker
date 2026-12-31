//! LIVE regression for `Organic`: lighting models 8, 11 and 13, and rocks that can carry ore.
//!
//! With `%TRANSMITTANCE_LIGHTING`, `GetMaterialAttribs` in `Organic` writes
//! model 11 (`LIGHTINGMODEL_TRANSMITTANCE`) where the transmittance alpha is
//! not 0, and model 8 (`LIGHTINGMODEL_TERRAIN`, `SubSurfaceScattering = 1`)
//! there if `UseSSS` (or, with `%MINABLE_TINT_PALETTES`, a transmittance
//! colour). For both the G-buffer holds the albedo, the smoothness and a grey
//! reflectance (`EncodeGBuffer` in `common`), as for `Illum` model 11: the
//! table gives both the lighting type `standard`. Before, they were refused
//! with "lighting model 8 has no lighting type". Since the LIVE build of
//! 19 Dec 2026 the `UseSSS` branch writes model 13 (`LIGHTINGMODEL_SNOW`,
//! packed as model 8 by `EncodeGBuffer`; WOR-2651). Paths are test subjects,
//! never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

fn live_p4k() -> Option<MappedP4k> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path))?;
    Some(MappedP4k::open(path).unwrap())
}

#[test]
fn organic_terrain_lighting_model_is_standard() {
    let Some(p4k) = live_p4k() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let path = "Objects/UI/Crafting/icons/ui_crystal_quartz_1_a.mtl";
    let mtl = load_material_file(&p4k, path).unwrap();
    let subs: Vec<_> =
        mtl.materials.iter().filter(|s| s.shader == "Organic" && s.string_gen_mask.contains("TRANSMITTANCE_LIGHTING")).collect();
    assert!(!subs.is_empty(), "no Organic transmittance material in {path}");
    for sub in subs {
        let (record, files) = graphs.material_graph_files(&p4k, sub).unwrap_or_else(|e| panic!("{}: {e}", sub.name));
        let key = record["variant_key"].as_str().unwrap();
        let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(&format!("/{key}.json"))).unwrap();
        let graph: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(graph["outputs"]["lighting_type"], "standard", "{}", sub.name);
    }
}

/// With `%MINABLE_TINT_PALETTES` the palette number of the object means ore
/// (`IsMinableTintPaletteIndex`). The table gives the number of a rock with
/// no ore, so the material has a graph, and nothing of the palette is in it
/// (WOR-4895).
#[test]
fn a_rock_that_can_carry_ore_has_the_graph_of_a_plain_rock() {
    let Some(p4k) = live_p4k() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let path = "objects/planets/geology/rock_02/bld_a_0250/rock_02_bld_a_0250.mtl";
    let mtl = load_material_file(&p4k, path).unwrap();
    let subs: Vec<_> =
        mtl.materials.iter().filter(|s| s.shader == "Organic" && s.string_gen_mask.contains("MINABLE_TINT_PALETTES")).collect();
    assert!(!subs.is_empty(), "no Organic material with an ore palette in {path}");
    for sub in subs {
        let (record, files) = graphs.material_graph_files(&p4k, sub).unwrap_or_else(|e| panic!("{}: {e}", sub.name));
        let key = record["variant_key"].as_str().unwrap();
        let (_, bytes) = files.iter().find(|(p, _)| p.ends_with(&format!("/{key}.json"))).unwrap();
        let graph: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let inputs = graph["inputs"].to_string().to_lowercase();
        assert!(!inputs.contains("palette"), "{}: {inputs}", sub.name);
    }
}
