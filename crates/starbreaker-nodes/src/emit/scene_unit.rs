//! The lengths from the camera are in metres (`docs/shader-graph-contract.md`), also in a scene with another unit.

use rustc_hash::FxHashMap;
use serde_json::{json, Map};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::parse_graph;

use crate::group_copy::named_input;
use crate::planet::tests::{assert_near, Reader};
use crate::{Library, MaterialInputs};

/// From the point to the camera, in metres and in the axes of the mesh: 22 m away.
const TO_CAMERA: [f64; 3] = [6.0, 12.0, 17.3205];
const DISTANCE: f64 = 22.0;
const DEPTH: f64 = 20.0;
const WINDOW: [f64; 2] = [0.25, 0.75];

/// What a graph reads from `input` in a scene with this unit. A number is in each part of the vector.
fn read(input: serde_json::Value, meters_per_unit: f64) -> [f64; 3] {
    let (name, is_vector) = (input["name"].clone(), input["type"] == "vector");
    let op = if is_vector { json!({"id": "read", "op": "vmul", "args": [{"input": name}, [1.0, 1.0, 1.0]]}) }
        else { json!({"id": "read", "op": "scale", "args": [[1.0, 1.0, 1.0], {"input": name}]}) };
    let graph = json!({
        "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Test", "variant_key": "0123456789",
        "inputs": [input, {"name": "normal", "class": "mesh_attribute", "type": "vector", "attribute": "normal"}],
        "regions": [], "ops": [op],
        "outputs": {"lighting_type": "standard", "albedo": {"op": "read"}, "smoothness": 0.5, "normal": {"input": "normal"}, "reflectance": 0.125},
    });
    let graph = parse_graph(&graph.to_string()).unwrap();
    assert_eq!(crate::refusal(&graph), None);
    let mut library = Library::with_meters_per_unit(meters_per_unit);
    let tree = library.material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
        values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
        decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    let reader = Reader {
        incoming: TO_CAMERA.map(|part| part / DISTANCE), view_distance: DISTANCE / meters_per_unit, view_depth: DEPTH / meters_per_unit,
        window: WINDOW, library: Some(&library), ..Reader::of_body(&tree, [f64::NAN; 3], &[])
    };
    let lighting = tree.nodes().iter().enumerate().find_map(|(node, _)| named_input(&tree, node, "Albedo")).unwrap();
    reader.input(lighting.0, lighting.1)
}

#[test]
fn the_lengths_from_the_camera_are_in_metres_in_every_scene() {
    let view = |name: &str, value_type: &str| json!({"name": name, "class": "view", "type": value_type});
    let [x, y, z] = TO_CAMERA;
    for (input, wanted) in [
        (json!({"name": "position", "class": "mesh_attribute", "type": "vector", "attribute": "position"}), [-x, -y, -z]),
        (view("view_distance", "float"), [DISTANCE; 3]),
        (view("view_depth", "float"), [DEPTH; 3]),
        // The game's bitangent is minus Blender's.
        (view("view_tangent", "vector"), [x, -y, z]),
        // Times the depth, by which the shader divides it.
        (view("screen_position", "vector"), [WINDOW[0] * DEPTH, (1.0 - WINDOW[1]) * DEPTH, 0.0]),
    ] {
        for meters_per_unit in [1.0, 1000.0] {
            println!("{} with {meters_per_unit} m in a unit", input["name"]);
            assert_near(read(input.clone(), meters_per_unit), wanted);
        }
    }
}
