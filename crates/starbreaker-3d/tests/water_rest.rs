//! LIVE regression for plants that the water moves (WOR-4424).
//!
//! The vertex stage of `%OCEAN_SWAY` and `%FLOAT_OCEAN_SURFACE` moves a vertex
//! by the water surface in the run-time texture `WaterBuffer`. The export
//! writes the mesh at rest, so the table names that texture as one that reads
//! 0 (`still_textures`) and the material has a graph that reads its colour
//! texture. One that also reads the planet's ground (`%TERRAIN_BLENDING`) gets
//! it as a value of the object (`object_values`, WOR-4759); not tested here.
//! Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn a_plant_that_moves_with_the_water_has_the_graph_of_the_mesh_at_rest() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (file, name, flag) in [
        ("Objects/planets/flora/flower/waterlillies_01/waterlillies_01.mtl", "leaves", "OCEAN_SWAY"),
        ("Objects/planets/flora/marine/seaweed/seaweed.mtl", "seaweed", "FLOAT_OCEAN_SURFACE"),
        ("Objects/planets/flora/marine/seaweed_02/seaweed_02.mtl", "bboard_a", "FLOAT_OCEAN_SURFACE"),
        ("Objects/planets/flora/aquatic/lemna_01/lemna_01.mtl", "leaves", "FLOAT_OCEAN_SURFACE"),
    ] {
        let mtl = load_material_file(&p4k, file).unwrap();
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap();
        assert!(sub.string_gen_mask.contains(flag), "{file} {name}: {}", sub.string_gen_mask);
        graphs.material_graph(&p4k, sub).unwrap_or_else(|why| panic!("{file} {name}: {why}"));
    }
}
