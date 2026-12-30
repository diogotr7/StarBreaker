//! `Illum` with `%HOLOGRAPHIC_PROJECTION` on the user's own game data.
//!
//! `IlluminationPS` ends with `HoloDevice_ApplyInterference` (shader include
//! `HologramDevice`): it mixes the lit colour with two reads of the engine's
//! interference image, at the pixel's place on the screen. That place is
//! `screenProj.xy / screenProj.w * g_RenderOffsetAndScale.zw +
//! g_RenderOffsetAndScale.xy` (`frag_get_vert_inputs`, `vertexLib`), so the
//! surface needs the view input `screen_position` and the frame constants of
//! the table (WOR-3875).
//!
//! The two puzzle cubes (Wikelo Favor and Polaris Bit) are the samples.
//! Gated on `Data.p4k`, found as the CLI finds it. Skips when absent.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};

#[allow(dead_code)]
#[path = "common/illum_inputs.rs"]
mod illum_inputs;
use illum_inputs::p4k;

const CUBES: [&str; 2] = [
    "Data/Objects/buildingsets/banu/universal/prop/tchotchke/puzzle/puzzle_cube_1_b.mtl",
    "Data/Objects/buildingsets/banu/universal/prop/tchotchke/puzzle/puzzle_cube_1_c.mtl",
];

#[test]
fn a_holographic_projection_has_a_graph_with_the_interference_at_the_place_on_the_screen() {
    let Some(p4k) = p4k() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    for file in CUBES {
        let mtl = load_material_file(&p4k, file).unwrap_or_else(|| panic!("{file} loads"));
        let holograms: Vec<_> = mtl.materials.iter().filter(|s| s.string_gen_mask.contains("%HOLOGRAPHIC_PROJECTION")).collect();
        assert_eq!(holograms.len(), 1, "{file}");
        let graph = graphs.material_graph(&p4k, holograms[0]).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert!(graph.get("missing_data").is_none(), "{file}: {graph}");
        assert!(graph.to_string().contains("interference"), "{file}: the interference image is an input: {graph}");
        // The colour of the surface survives the cut of the lights: its tint,
        // its own light and the interference all reach the graph.
        let (values, sub) = (&graph["values"], holograms[0]);
        let number = |v: &serde_json::Value| v.as_f64().unwrap_or_else(|| panic!("{file}: a number in {values}")) as f32;
        for (c, part) in sub.diffuse.iter().enumerate() {
            assert!((number(&values["MatDifColor"][c]) - part).abs() < 1e-6, "{file}: the tint in {values}");
        }
        assert!((number(&values["Emission Strength"]) - 400.0 * sub.glow * sub.glow).abs() < 1e-3, "{file}: the glow in {values}");
        for name in ["HoloDeviceInterferenceContrast", "HoloDevicePulseAmount", "HoloDeviceInterferenceTiling"] {
            assert!(number(&values[name]) > 0.0, "{file}: {name} in {values}");
        }
    }
}
