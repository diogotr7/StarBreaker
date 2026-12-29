//! LIVE regression for materials that the wind bends (WOR-4054).
//!
//! The vertex stage of `%WIND_BENDING_MAIN` / `%WIND_BENDING_DETAIL` moves a
//! vertex by millimetres with the material's `Wind_` parameters, also with no
//! wind. The export writes the mesh unbent, so the table keeps those
//! parameters at rest (`still_uniforms`) and the material has a graph. So has
//! a material whose alpha cut-off also depends on the view angle
//! (`OpacityViewFalloff`, WOR-4065): the graph computes it from the view inputs.
//! Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn a_material_with_wind_values_has_the_graph_of_the_unbent_mesh() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let mut graph = |file: &str, name: &str| {
        let mtl = load_material_file(&p4k, file).unwrap();
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap();
        assert!(sub.string_gen_mask.contains("WIND_BENDING"), "{file} {name}");
        graphs.material_graph(&p4k, sub).map(|_| ())
    };
    graph("Objects/planets/flora/bush/dwarf_willow_01/dwarf_willow_01.mtl", "leaves").unwrap();
    graph("Objects/planets/flora/bush/corylus_02/corylus_02_dead.mtl", "atlas").unwrap();
}

/// The leaves of a plant that fades with the view angle (WOR-4065).
#[test]
fn a_material_that_fades_with_the_view_angle_has_a_graph() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (file, name) in [
        ("Objects/planets/flora/succulent/agave/agave.mtl", "billboard"),
        ("Objects/planets/flora/succulent/welwitschia/welwitschia.mtl", "billboard"),
        ("Objects/planets/flora/succulent/aloe_flower_01/aloe_flower_01.mtl", "leaves"),
    ] {
        let mtl = load_material_file(&p4k, file).unwrap();
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap();
        graphs.material_graph(&p4k, sub).unwrap_or_else(|why| panic!("{file} {name}: {why}"));
    }
}
