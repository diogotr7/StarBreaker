//! The node group of a palette is the one that the old add-on made, and a material reads it.
//!
//! `fixtures/palette_group.json` has its groups: `blender_addon/tests/test_palette_group_parity.py`
//! at the tag `last-material-builder` wrote it.

use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, SocketSpec, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{refusal, Library, MaterialInputs, Palette};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

const TEXTURES: [&str; 4] = ["Mask", "Colour", "Bumps", "Table"];

/// The hand-made graph with the palette in place of its vertex colour.
fn graph(entry: u32, part: &str) -> ShaderGraph {
    let mut graph: Value = serde_json::from_str(include_str!("fixtures/two_stages.json")).unwrap();
    let kind = if part == "gloss" { "float" } else { "vector" };
    graph["inputs"].as_array_mut().unwrap().push(json!({"name": "Paint", "class": "palette_entry", "type": kind, "entry": entry, "part": part}));
    let ops = graph["ops"].as_array_mut().unwrap();
    let tinted = ops.iter_mut().find(|op| op["id"] == "tinted").unwrap();
    tinted["args"][1] = if part == "gloss" { json!([1.0, 1.0, 1.0]) } else { json!({"input": "Paint"}) };
    if part == "gloss" {
        ops.iter_mut().find(|op| op["id"] == "wear").unwrap()["args"][0] = json!({"input": "Paint"});
    }
    parse_graph_value(graph).expect("a valid graph")
}

fn palettes() -> Vec<(Map<String, Value>, Value)> {
    let cases: Value = serde_json::from_str(include_str!("fixtures/palette_group.json")).unwrap();
    cases.as_array().unwrap().iter().map(|case| (case["record"].as_object().unwrap().clone(), case["group"].clone())).collect()
}

fn palette(record: &Map<String, Value>) -> Palette<'_> {
    let has_file = record["decal"]["export_path"].is_string();
    Palette { package: "Test Ship", scope: "0a1b2c", record, decal: has_file.then_some(("//../../Data/decal.png", "Linear Rec.709")) }
}

/// The tree of a material with this palette, or why it cannot be built.
fn material(library: &mut Library, graph: &ShaderGraph, palette: Option<Palette>) -> Result<NodeTree, String> {
    assert_eq!(refusal(graph), None);
    let Value::Object(values) = json!({"Tint": [0.25, 0.5, 1.0], "Tiling": 4.0}) else { unreachable!() };
    let textures: FxHashMap<_, _> = TEXTURES.into_iter().map(|name| (name, Some(format!("//{name}.png")))).collect();
    let slots = FxHashMap::default();
    let inputs = MaterialInputs { values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette, slots: &slots, face: None };
    match inputs.missing(graph) {
        Some(reason) => Err(reason),
        None => Ok(library.material_tree(&mut PtrAlloc::new(0x1000), graph, inputs)),
    }
}

fn numbers(value: SocketValue) -> Value {
    // The shortest text of the f32 is the number of the record.
    let number = |v: f32| json!(v.to_string().parse::<f64>().unwrap());
    match value {
        SocketValue::Float(v) => number(v),
        SocketValue::Color(v) => Value::Array(v.map(number).to_vec()),
        other => panic!("{other:?}"),
    }
}

fn link_names(tree: &NodeTree) -> Vec<Value> {
    let name = |mut sockets: Box<dyn Iterator<Item = &SocketSpec> + '_>, index: usize| sockets.nth(index).unwrap().name.to_string();
    let nodes = tree.nodes();
    let links = tree.links().map(|((from, output), (to, input))| {
        json!([from, name(Box::new(nodes[from].outputs()), output), to, name(Box::new(nodes[to].inputs()), input)])
    });
    let mut links: Vec<_> = links.collect();
    links.sort_by_key(|link| (link[0].as_u64(), link[1].as_str().map(str::to_string), link[2].as_u64()));
    links
}

/// What the fixture has of a group.
fn summary(group: &NodeGroup) -> Value {
    let socket = |socket: &SocketSpec, side: &str| {
        let kind = match socket.value {
            SocketValue::Float(_) => "NodeSocketFloat",
            SocketValue::Color(_) => "NodeSocketColor",
            SocketValue::Vector(_) => "NodeSocketVector",
            other => panic!("{other:?}"),
        };
        json!([socket.name, side, kind])
    };
    let sockets: Vec<_> = group.outputs().map(|s| socket(s, "OUTPUT")).chain(group.inputs().map(|s| socket(s, "INPUT"))).collect();
    let nodes = group.tree.nodes().iter().map(|node| {
        let constant = matches!(node.idname(), "ShaderNodeRGB" | "ShaderNodeValue");
        let value = node.outputs().next().filter(|_| constant).map(|output| numbers(output.value));
        json!([node.idname(), node.label, value])
    });
    let converter = group.tree.nodes().iter().find(|node| node.name() == "DecalConverter");
    let tints: Vec<_> = converter.map_or(vec![], |node| node.inputs().filter(|s| s.name.ends_with("Tint")).map(|s| numbers(s.value)).collect());
    json!({"sockets": sockets, "nodes": nodes.collect::<Vec<_>>(), "tints": tints, "links": link_names(&group.tree)})
}

#[test]
fn the_group_is_the_one_that_the_add_on_makes() {
    for (record, wanted) in palettes() {
        let mut library = Library::default();
        material(&mut library, &graph(1, "diffuse"), Some(palette(&record))).unwrap();
        let group = library.groups().find(|group| wanted["name"] == group.name()).expect("the group of the palette");
        let made = summary(group);
        for part in ["sockets", "nodes", "tints", "links"] {
            assert_eq!(made[part], wanted[part], "{part} of {}", record["id"]);
        }
        let identifiers: Vec<_> = group.outputs().chain(group.inputs()).map(|socket| socket.identifier.to_string()).collect();
        assert_eq!(identifiers, (0..identifiers.len()).map(|uid| format!("Socket_{uid}")).collect::<Vec<_>>());

        let mut bytes = Vec::new();
        group.write(&mut bytes).expect("the group has no error");
        let signature = wanted["signature"].as_str().unwrap().as_bytes();
        assert!(bytes.windows(signature.len()).any(|part| part == signature), "the signature of {}", record["id"]);
    }
}

#[test]
fn a_material_reads_its_palette_through_one_node() {
    let (record, _) = &palettes()[0];
    let mut library = Library::default();
    let tree = material(&mut library, &graph(2, "specular"), Some(palette(record))).unwrap();
    let nodes: Vec<_> = tree.nodes().iter().map(|node| (node.name(), &*node.label)).collect();
    let at = nodes.iter().position(|(name, _)| *name == "STARBREAKER_PALETTE_0A1B2C").expect("the palette node");
    assert_eq!(nodes[at], ("STARBREAKER_PALETTE_0A1B2C", "StarBreaker Palette"));
    assert_eq!(nodes[at + 1], ("STARBREAKER_PALETTE_DECAL_UV", "StarBreaker Palette Decal UV"));
    let from_palette: Vec<_> = link_names(&tree).into_iter().filter(|link| link[0] == at).collect();
    assert_eq!(from_palette.len(), 1);
    assert_eq!(from_palette[0][1], "Secondary SpecColor");
    tree.write_embedded(&mut Vec::new(), 1, 2).expect("the tree has no error");

    let image = library.images().find(|image| image.path.ends_with("decal.png")).expect("the decal of the palette");
    assert_eq!((&*image.name, image.color_space), ("decal.png", "Linear Rec.709"));
    let groups = library.groups().count();
    material(&mut library, &graph(3, "decal"), Some(palette(record))).unwrap();
    assert_eq!(library.groups().filter(|group| group.name().starts_with("StarBreaker Palette ")).count(), 1, "of {groups}");
}

/// The caller then makes no material from the graph.
#[test]
fn a_palette_with_no_value_for_an_input_builds_nothing() {
    let palettes = palettes();
    let old = &palettes[1].0;
    let reason = |entry, part, palette| material(&mut Library::default(), &graph(entry, part), palette).err();
    for (entry, part) in [(1, "diffuse"), (3, "gloss"), (1, "decal"), (1, "glass"), (1, "specular")] {
        assert_eq!(reason(entry, part, Some(palette(old))), None, "{entry} {part}");
    }
    for (entry, part) in [(1, "gloss"), (2, "gloss"), (2, "specular"), (2, "decal"), (4, "diffuse")] {
        assert!(reason(entry, part, Some(palette(old))).is_some(), "{entry} {part}");
    }
    assert!(reason(1, "diffuse", None).unwrap().contains("no palette"));
}
