//! LIVE regression for a material with an interior window and no room picture
//! (WOR-2577).
//!
//! `%INTERIOR_MAPPING` with an empty room slot reads the engine's default cube
//! map (one grey on all faces, so a constant) and the environment probe of the
//! planet (an export has no planet, so no light). The material has a graph.
//! Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn an_interior_window_with_no_room_picture_has_a_graph() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let mtl = load_material_file(&p4k, "Objects/Spaceships/Ships/RSI/aurora_mk2/rsi_aurora_mk2_h.mtl").unwrap();
    let sub = mtl.materials.iter().find(|s| s.name == "Panel_Main_LF_Paint_11").unwrap();
    assert!(sub.string_gen_mask.contains("INTERIOR_MAPPING"));
    graphs.material_graph(&p4k, sub).unwrap();
}
