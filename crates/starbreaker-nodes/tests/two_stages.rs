//! A hand-made graph with two stages, from its file to the blocks of a material.
//!
//! `fixtures/two_stages.plan.json` is what the old add-on gave for the same graph:
//! `blender_addon/tests/test_graph_plan_parity.py` at the tag `last-material-builder` wrote it.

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

fn textures() -> FxHashMap<&'static str, Option<String>> {
    ["Mask", "Colour", "Bumps", "Table"].into_iter().map(|name| (name, Some(format!("//../../Data/{name}.png")))).collect()
}

fn material_tree(library: &mut Library, ptrs: &mut PtrAlloc, cull_back: bool) -> NodeTree {
    let (values, textures) = (values(), textures());
    library.material_tree(ptrs, &graph(), MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back, decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    })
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
    let names: Vec<_> = library.groups().map(|group| group.name()).collect();
    assert_eq!(names[..3], [golden["region_names"][0].as_str().unwrap(), "SB Test 01234567 [1/2]", "SB Test 01234567 [2/2]"]);
}

/// The nodes in the order in which they are made, which gives their names.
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

    let images: Vec<_> = library.images().map(|image| (&*image.name, &*image.path, image.color_space)).collect();
    assert_eq!(
        images,
        [
            ("Table.png (stored)", "//../../Data/Table.png", "Non-Color"),
            ("Mask.png (stored)", "//../../Data/Mask.png", "Non-Color"),
            ("Colour.png (stored)", "//../../Data/Colour.png", "sRGB"),
            ("Bumps.png (stored)", "//../../Data/Bumps.png", "Non-Color"),
        ]
    );
    tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");
    library.write(&mut Vec::new()).expect("the groups have no error");
}

#[test]
fn materials_of_one_variant_share_its_groups_and_images() {
    let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
    material_tree(&mut library, &mut ptrs, true);
    let (groups, images) = (library.groups().count(), library.images().count());
    material_tree(&mut library, &mut ptrs, true);
    assert_eq!((library.groups().count(), library.images().count()), (groups, images));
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
    let add = |graph: &mut Value, input: &Value| graph["inputs"].as_array_mut().unwrap().push(input.clone());
    let mip = json!({"id": "mip", "op": "sample_level", "args": [{"input": "uv"}, 2.0], "texture": "Mask"});
    assert_eq!(refusal(&changed(&|graph| graph["ops"].as_array_mut().unwrap().push(mip.clone()))), None);
    let view = json!({"name": "Fog", "class": "view", "type": "float"});
    assert_eq!(refused(&|graph| add(graph, &view)), "view input `Fog` has no source");
    assert_eq!(refused(&|graph| graph["outputs"]["albedo"] = Value::Null), "lighting type Standard needs the output `albedo`");
}

/// The glow of an object is on the object: the materials of a variant share one tree for all objects.
/// The emission gate is a part of the lighting group.
#[test]
fn a_glow_goes_to_the_lighting_group_and_the_glow_of_an_object_comes_from_the_object() {
    let mut value = serde_json::to_value(graph()).unwrap();
    value["inputs"].as_array_mut().unwrap().push(json!({"name": "Instance Glow", "class": "parameter", "type": "vector"}));
    let lit = json!({"id": "lit", "op": "vmul", "args": [{"op": "painted"}, {"input": "Instance Glow"}]});
    value["ops"].as_array_mut().unwrap().push(lit);
    value["outputs"]["albedo"] = json!({"op": "lit"});
    value["outputs"]["emission"] = json!({"input": "Instance Glow"});
    let glowing = serde_json::from_value::<ShaderGraph>(value).unwrap();
    assert_eq!(refusal(&glowing), None);

    let (without, textures) = (values(), textures());
    let mut values = without.clone();
    values.insert("Instance Glow".into(), json!([1.0, 1.0, 1.0]));
    let slots = FxHashMap::default();
    let inputs = |values| MaterialInputs {
        values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &slots, face: None,
    };
    assert_eq!(inputs(&without).missing(&glowing).as_deref(), Some("input `Instance Glow` has no value"), "the add-on refuses it too");
    assert_eq!(inputs(&values).missing(&glowing), None);
    let tree = Library::default().material_tree(&mut PtrAlloc::new(0x1000), &glowing, inputs(&values));

    let nodes = tree.nodes();
    let attributes: Vec<_> = nodes.iter().enumerate().filter(|(_, node)| node.idname() == "ShaderNodeAttribute").collect();
    let [(attribute, node)] = attributes[..] else { panic!("one node for all readers, not {}", attributes.len()) };
    assert_eq!(&*node.label, "Instance Glow");
    let mut readers: Vec<_> = tree
        .links()
        .filter(|((from, _), _)| *from == attribute)
        .map(|((_, output), (to, input))| {
            (&*node.outputs().nth(output).unwrap().name, &*nodes[to].inputs().nth(input).unwrap().name)
        })
        .collect();
    readers.sort();
    assert_eq!(readers, [("Vector", "Emission"), ("Vector", "Instance Glow")]);
    let mut bytes = Vec::new();
    tree.write_embedded(&mut bytes, 1, 2).expect("the tree has no error");
    let property = b"starbreaker_instance_glow_rgb\0";
    assert!(bytes.windows(property.len()).any(|part| part == property), "the node reads the property of the object");
}

/// The dielectric rule of a flat white print is in a lighting group of its own.
#[test]
fn a_full_reflectance_takes_the_lighting_group_of_a_print() {
    let mut value = serde_json::to_value(graph()).unwrap();
    value["outputs"]["reflectance"] = json!([1.0, 1.0, 1.0]);
    let print = serde_json::from_value::<ShaderGraph>(value).unwrap();
    assert_eq!(refusal(&print), None);
    let lighting_groups = |graph: &ShaderGraph| {
        let (values, textures, mut library) = (values(), textures(), Library::default());
        library.material_tree(
            &mut PtrAlloc::new(0x1000), graph, MaterialInputs {
                values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &FxHashMap::default(), face: None,
            },
        );
        let names = library.groups().map(|group| group.name().to_string());
        names.filter(|name| name.starts_with("SB To Principled")).collect::<Vec<_>>()
    };
    assert_eq!(lighting_groups(&graph()), ["SB To Principled Standard"]);
    assert_eq!(lighting_groups(&print), ["SB To Principled Standard Print"]);
}

#[test]
fn a_material_with_no_value_for_an_input_is_not_built() {
    let graph = graph();
    let (mut values, mut textures) = (values(), textures());
    let missing = |values: &Map<String, Value>, textures: &FxHashMap<&str, Option<String>>| {
        MaterialInputs { values, textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &FxHashMap::default(), face: None }.missing(&graph)
    };
    assert_eq!(missing(&values, &textures), None);
    textures.remove("Bumps");
    assert_eq!(missing(&values, &textures).as_deref(), Some("input `Bumps` has no value"));
    values.remove("Tiling");
    textures.insert("Bumps", None);
    assert_eq!(missing(&values, &textures).as_deref(), Some("input `Tiling` has no value"));
}

/// One image serves each input that has none, also a colour input. The image is no file.
#[test]
fn an_input_with_no_image_reads_zero() {
    let (values, mut textures, mut library) = (values(), textures(), Library::default());
    textures.insert("Colour", None);
    textures.insert("Mask", None);
    let slots = FxHashMap::default();
    let inputs = MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &slots, face: None,
    };
    library.material_tree(&mut PtrAlloc::new(0x1000), &graph(), inputs);
    let names: Vec<_> = library.images().map(|image| (&*image.name, &*image.path, image.color_space)).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&("SB Render Target No Image", "", "Non-Color")), "{names:?}");
}

/// The key of a region holds its constants, so a file must give back the same number.
#[test]
fn a_constant_is_read_as_the_file_has_it() {
    let text = include_str!("fixtures/two_stages.json").replace("1e-05", "0.007874015718698502");
    let graph = parse_graph(&text).unwrap();
    assert!(matches!(graph.regions[0].ops[3].args[0], Ref::Vector([_, y, _]) if y == 0.007_874_015_718_698_502));
}
