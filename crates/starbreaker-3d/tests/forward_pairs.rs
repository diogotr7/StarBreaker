//! LIVE regressions for the compiled two-pass UI technique and the opaque
//! lit screen pass. Paths are test subjects, never production selectors.
//! Set STARBREAKER_TEST_P4K to an archive path, or use normal discovery.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

#[test]
fn main_view_ui_and_screen_materials_use_their_compiled_passes() {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (path, family, name) in [
        ("Materials/UI/Markers/ui_interiormap_marker_geom.mtl", "UIMesh", None),
        (
            "Objects/Spaceships/Ships/AEGS/Idris_Frigate/interior/bridge/hologlobe/hologlobe_complex.mtl",
            "UIMesh",
            Some("holo_coords"),
        ),
        (
            "Objects/Spaceships/Ships/ANVL/Hornet/F7C_R/ANVL_Hornet_f7c_r.mtl",
            "DisplayScreen",
            Some("flight_HUD"),
        ),
        (
            "Objects/facility/chopshop/int/materials/chopshop_interior.mtl",
            "DisplayScreen",
            Some("display_screens"),
        ),
        (
            "Objects/facility/chemline/int/materials/chemline_facility_interior.mtl",
            "DisplayScreen",
            Some("placeholder_display_screens"),
        ),
        (
            "Objects/facility/Karnesbase/int/materials/karnesbase_facility_interior.mtl",
            "DisplayScreen",
            Some("display"),
        ),
    ] {
        let mtl = load_material_file(&p4k, path).unwrap();
        let subs: Vec<_> = mtl
            .materials
            .iter()
            .filter(|s| s.shader == family && name.is_none_or(|n| s.name == n))
            .collect();
        assert!(!subs.is_empty(), "no {family} in {path}");
        for sub in subs {
            eprintln!("{family} {} flags {}", sub.name, sub.string_gen_mask);
            let (record, files) = graphs
                .material_graph_files(&p4k, sub)
                .unwrap_or_else(|e| panic!("{path} {}: {e}", sub.name));
            let key = record["variant_key"].as_str().unwrap();
            let (_, bytes) = files
                .iter()
                .find(|(p, _)| p.ends_with(&format!("/{key}.json")))
                .unwrap();
            let graph: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            if family == "DisplayScreen" {
                assert_ne!(
                    graph["outputs"]["albedo"],
                    serde_json::json!(0.0),
                    "a lit screen must retain diffuse colour"
                );
            }
            assert_eq!(
                graph["outputs"]["lighting_type"],
                if family == "UIMesh" { "unlit" } else { "glass" }
            );
        }
    }
}
