//! A hand-made graph with two stages, from its file to the blocks of a material.
//!
//! `fixtures/two_stages.plan.json` is what the add-on gives for the same graph: its test
//! `blender_addon/tests/test_graph_plan_parity.py` writes and checks it.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::{NodeTree, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::plan::{plan_graph, Source};
use starbreaker_nodes::{refusal, region_key, Library, MaterialInputs};
use starbreaker_shadergraph::{parse_graph, MeshAttribute, Ref, ShaderGraph};

fn graph() -> ShaderGraph {
    parse_graph(include_str!("fixtures/two_stages.json")).expect("the fixture is a valid graph")
}

fn values() -> Map<String, Value> {
    let Value::Object(values) = json!({"Tint": [0.25, 0.5, 1], "Tiling": 4.0}) else { unreachable!() };
    values
}

fn textures() -> FxHashMap<&'static str, String> {
    ["Mask", "Colour", "Bumps", "Table"].into_iter().map(|name| (name, format!("//../../Data/{name}.png"))).collect()
}

fn material_tree(library: &mut Library, ptrs: &mut PtrAlloc, cull_back: bool) -> NodeTree {
    let (values, textures) = (values(), textures());
    library.material_tree(ptrs, &graph(), MaterialInputs { values: &values, textures: &textures, instance_wear: 0.0, cull_back })
}

#[test]
fn the_plan_is_the_one_of_the_add_on() {
    let graph = graph();
    let plan = plan_graph(&graph);
    let source = |source: &Source| match *source {
        Source::Data(name) => json!(["data", name, 0]),
        Source::Sample(op, output) => json!(["sample", op, output]),
        Source::Stage(stage, output) => json!(["stage", stage, output]),
        Source::Uv(MeshAttribute::Uv) => json!(["attribute", "uv", 0]),
        other => panic!("the fixture has no {other:?}"),
    };
    let with_source = |mut row: Vec<Value>, from: &Source| {
        row.extend(source(from).as_array().unwrap().iter().cloned());
        row
    };
    let stages: Vec<_> = plan
        .stages
        .iter()
        .map(|stage| {
            json!({
                "ops": stage.ops.iter().map(|op| &op.id).collect::<Vec<_>>(),
                "inputs": stage.inputs.iter().map(|s| with_source(vec![json!(s.name), json!(s.value_type)], &s.source)).collect::<Vec<_>>(),
                "outputs": stage.outputs.iter().map(|s| json!([s.name, s.value_type])).collect::<Vec<_>>(),
            })
        })
        .collect();
    let golden: Value = serde_json::from_str(include_str!("fixtures/two_stages.plan.json")).unwrap();
    assert_eq!(json!(stages), golden["stages"]);
    let samples: Vec<_> = plan.samples.iter().map(|sample| with_source(vec![json!(sample.op.id)], &sample.uv)).collect();
    assert_eq!(json!(samples), golden["samples"]);
    let outputs: Map<String, Value> = plan.outputs.iter().map(|(name, value)| (name.to_string(), source(value))).collect();
    assert_eq!(json!(outputs), golden["outputs"]);
    let keys: Map<String, Value> =
        graph.regions.iter().map(|region| (region.name.clone(), json!(region_key(&graph.family, region, &graph.inputs)))).collect();
    assert_eq!(json!(keys), golden["regions"]);

    let mut library = Library::default();
    material_tree(&mut library, &mut PtrAlloc::new(0x1000), false);
    let names: Vec<_> = library.groups().iter().map(|group| group.name()).collect();
    assert_eq!(names[..3], [golden["region_names"][0].as_str().unwrap(), "SB Test 01234567 [1/2]", "SB Test 01234567 [2/2]"]);
}

/// The nodes in the order in which the add-on makes them, which gives their names.
#[test]
fn the_tree_of_a_material_is_the_one_that_the_add_on_builds() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    let tree = material_tree(&mut library, &mut ptrs, true);
    let nodes: Vec<_> = tree.nodes().iter().map(|node| (node.name(), &*node.label)).collect();
    assert_eq!(
        nodes,
        [
            ("Group", ""),
            ("Group.001", ""),
            ("Image Texture", "Mask"),
            ("Image Texture.001", "Base colour"),
            ("Image Texture.002", "Bumps"),
            ("UV Map", ""),
            ("Group.002", ""),
            ("Material Output", ""),
            ("Group.003", "StarBreaker Backface Cull"),
        ]
    );
    let links: Vec<_> = tree
        .links()
        .map(|((from, output), (to, input))| {
            let output = tree.nodes()[from].outputs().nth(output).unwrap().name.to_string();
            let input = tree.nodes()[to].inputs().nth(input).unwrap().name.to_string();
            format!("{}.{output} -> {}.{input}", tree.nodes()[from].name(), tree.nodes()[to].name())
        })
        .collect();
    for link in [
        "Image Texture.Color -> Group.Mask Color",
        "UV Map.UV -> Image Texture.Vector",
        "Group.Base colour UV -> Image Texture.001.Vector",
        "Group.001.painted -> Group.002.Albedo",
        "Group.002.Shader -> Group.003.Shader",
        "Group.003.Shader -> Material Output.Surface",
    ] {
        assert!(links.iter().any(|made| made == link), "{link} is not in {links:#?}");
    }
    let value = |node: usize, name: &str| tree.nodes()[node].inputs().find(|socket| socket.name == name).unwrap().value;
    assert_eq!(value(0, "Tiling"), SocketValue::Float(4.0));
    assert_eq!(value(1, "Tint"), SocketValue::Vector([0.25, 0.5, 1.0]));

    let images: Vec<_> = library.images().iter().map(|image| (&*image.name, &*image.path, image.srgb)).collect();
    assert_eq!(
        images,
        [
            ("Table.png (stored)", "//../../Data/Table.png", false),
            ("Mask.png (stored)", "//../../Data/Mask.png", false),
            ("Colour.png (stored)", "//../../Data/Colour.png", true),
            ("Bumps.png (stored)", "//../../Data/Bumps.png", false),
        ]
    );
    tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");
    library.write(&mut Vec::new()).expect("the groups have no error");
}

#[test]
fn materials_of_one_variant_share_its_groups_and_images() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    material_tree(&mut library, &mut ptrs, true);
    let (groups, images) = (library.groups().len(), library.images().len());
    material_tree(&mut library, &mut ptrs, true);
    assert_eq!((library.groups().len(), library.images().len()), (groups, images));
}

#[test]
fn a_graph_that_needs_a_later_step_is_refused() {
    let supported = graph();
    assert_eq!(refusal(&supported), None);

    let changed = |change: &dyn Fn(&mut Value)| {
        let mut value = serde_json::to_value(&supported).unwrap();
        change(&mut value);
        serde_json::from_value::<ShaderGraph>(value).unwrap()
    };
    let refused = |change: &dyn Fn(&mut Value)| refusal(&changed(change)).expect("the graph is refused");
    let palette = json!({"name": "Primary", "class": "palette_entry", "type": "vector", "entry": 1, "part": "diffuse"});
    assert_eq!(refused(&|graph| graph["inputs"].as_array_mut().unwrap().push(palette.clone())), "input `Primary`");
    assert_eq!(refused(&|graph| graph["inputs"][4]["name"] = "Instance Glow".into()), "input `Instance Glow`");
    assert_eq!(refused(&|graph| graph["outputs"]["emission"] = json!([1.0, 1.0, 1.0])), "output `emission`");
    let print = refused(&|graph| graph["outputs"]["reflectance"] = json!([1.0, 1.0, 1.0]));
    assert!(print.contains("print"), "{print}");
}

#[test]
fn a_material_with_no_value_for_an_input_is_not_built() {
    let graph = graph();
    let (mut values, mut textures) = (values(), textures());
    let missing = |values: &Map<String, Value>, textures: &FxHashMap<&str, String>| {
        MaterialInputs { values, textures, instance_wear: 0.0, cull_back: false }.missing(&graph)
    };
    assert_eq!(missing(&values, &textures), None);
    textures.remove("Bumps");
    assert_eq!(missing(&values, &textures).as_deref(), Some("input `Bumps` has no value"));
    values.remove("Tiling");
    textures.insert("Bumps", String::new());
    assert_eq!(missing(&values, &textures).as_deref(), Some("input `Tiling` has no value"));
}

/// The key of a region holds its constants, so a file must give back the same number.
#[test]
fn a_constant_is_read_as_the_file_has_it() {
    let text = include_str!("fixtures/two_stages.json").replace("1e-05", "0.007874015718698502");
    let graph = parse_graph(&text).unwrap();
    assert!(matches!(graph.regions[0].ops[3].args[0], Ref::Vector([_, y, _]) if y == 0.007_874_015_718_698_502));
}
