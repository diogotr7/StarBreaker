//! LIVE regression for materials with an interior window: with no room picture
//! (WOR-2577), and with one, a cube map in the material's own slot (WOR-4623).
//!
//! `%INTERIOR_MAPPING` with an empty room slot reads the engine's default cube
//! map (one grey on all faces, so a constant) and the environment probe of the
//! planet (an export has no planet, so no light). The material has a graph.
//! Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::parse_graph;

fn open() -> Option<MappedP4k> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    path.map(|path| MappedP4k::open(path).unwrap())
}

#[test]
fn an_interior_window_with_no_room_picture_has_a_graph() {
    let Some(p4k) = open() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let mtl = load_material_file(&p4k, "Objects/Spaceships/Ships/RSI/aurora_mk2/rsi_aurora_mk2_h.mtl").unwrap();
    let sub = mtl.materials.iter().find(|s| s.name == "Panel_Main_LF_Paint_11").unwrap();
    assert!(sub.string_gen_mask.contains("INTERIOR_MAPPING"));
    graphs.material_graph(&p4k, sub).unwrap();
}

/// Each room picture is the six faces of its cube map in one image, which the
/// graph reads as a plain 2-D image. The room of each cell comes from a map
/// of packed numbers, which no filter and no smaller mip may change.
#[test]
fn an_interior_window_with_a_room_picture_reads_the_faces_of_its_cube_map() {
    let Some(p4k) = open() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (file, name) in [
        ("Objects/buildingsets/citysets/hightech/cityset_hightech_a_default.mtl", "window_a"),
        ("Objects/buildingsets/citysets/lorville/lorville_ext_city.mtl", "trim_window_a_interior"),
    ] {
        let mtl = load_material_file(&p4k, file).unwrap();
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap();
        let (graph, files) = graphs.material_graph_files(&p4k, sub).unwrap();
        let rooms: Vec<&str> = graph["textures"].as_object().unwrap().iter()
            .filter(|(input, _)| input.starts_with("RoomMap"))
            .map(|(_, path)| path.as_str().unwrap())
            .collect();
        assert!(!rooms.is_empty(), "{file}: {graph}");
        // The packed layout is an image of its own, at full size, with point reads.
        let layout = graph["textures"]["RoomLayoutMap"].as_str().unwrap();
        assert!(files.iter().any(|(path, bytes)| path == layout && !bytes.is_empty()), "{file}: no file {layout}");
        for room in rooms {
            assert!(room.ends_with(".exr"), "{file}: {room}");
            assert!(files.iter().any(|(path, bytes)| path == room && !bytes.is_empty()), "{file}: no file {room}");
        }
        // Blender can draw the graph: no value of the engine (the planet and the
        // sun, which give the time of day) is left without a source.
        let graphs: Vec<_> = files.iter().filter(|(path, _)| path.contains("ShaderGraphs/")).collect();
        assert!(!graphs.is_empty(), "{file}: no graph file");
        for (path, bytes) in graphs {
            let Ok(parsed) = parse_graph(std::str::from_utf8(bytes).unwrap()) else { panic!("{file}: {path} is not a valid graph") };
            assert_eq!(starbreaker_nodes::refusal(&parsed), None, "{file}: {path}");
        }
    }
}
