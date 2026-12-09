//! LIVE regression for the `Vegetation` binding table (WOR-1130, WOR-1269).
//!
//! Every G-buffer pass can write metal (model 3) where the reflectance is
//! above 0.25 (`MaterialAttribs_WriteGBuffer` in `fragLib`), so a
//! `%DISABLE_SEASON` material was refused with "lighting model 3 has no
//! lighting type"; the table gives it `standard` and the material has a
//! graph. A material without `%DISABLE_SEASON` reads the season at the
//! camera (the low 16 bits of `g_PlanetData.y`, set by the engine for each
//! frame): since WOR-1269 it has a graph too, with the `view` input
//! `season`. Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn vegetation_season_is_a_view_input_and_every_material_has_a_graph() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let mut seen = [0, 0];
    // (file, submaterial or every Vegetation submaterial of the file)
    for (file, only) in [
        ("Objects/planets/flora/flower/thorn_flower_02/thorn_flower_02.mtl", None),
        ("Objects/planets/flora/grass/high_grass_dry_01/shrubs_mix_01.mtl", Some("high_grass_dry")),
    ] {
        let mtl = load_material_file(&p4k, file).unwrap();
        for sub in mtl.materials.iter().filter(|s| s.shader == "Vegetation" && only.is_none_or(|n| s.name == n)) {
            let (_, files) = graphs.material_graph_files(&p4k, sub).unwrap_or_else(|why| panic!("{file} {}: {why}", sub.name));
            let reads_season = files.iter().filter(|(path, _)| path.ends_with(".json")).any(|(_, bytes)| {
                let doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
                doc["inputs"].as_array().is_some_and(|inputs| {
                    inputs.iter().any(|i| i["class"] == "view" && i["name"] == "season" && i["type"] == "float")
                })
            });
            let seasonal = !sub.string_gen_mask.contains("DISABLE_SEASON");
            assert_eq!(reads_season, seasonal, "{file} {}", sub.name);
            seen[seasonal as usize] += 1;
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
}
