//! A material that reads textures at a level: its mip groups and the image files in the `.blend` file.
//!
//! The graph is the case `levels` of `fixtures/emitted_groups.json`. `emit/parity.rs` compares its groups
//! with the recorded ones, and `mip_chain.rs` the bytes of the files.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat};
use rustc_hash::FxHashMap;
use serde_json::{json, Map, Value};
use starbreaker_blend::node_tree::SocketValue;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{card_refusal, refusal, Library, MaterialInputs};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

fn graph() -> ShaderGraph {
    let cases: Vec<Map<String, Value>> = serde_json::from_str(include_str!("fixtures/emitted_groups.json")).unwrap();
    let case = cases.into_iter().find(|case| case["graph"]["variant_key"] == "levels").unwrap();
    parse_graph_value(case["graph"].clone()).unwrap()
}

fn textures(graph: &ShaderGraph) -> FxHashMap<&str, Option<String>> {
    graph.inputs.iter().map(|input| (&*input.name, Some(format!("//{}.png", input.name)))).collect()
}

fn png(image: DynamicImage) -> Vec<u8> {
    let mut file = Cursor::new(Vec::new());
    image.write_to(&mut file, ImageFormat::Png).unwrap();
    file.into_inner()
}

#[test]
fn a_read_at_a_level_uses_the_mip_group_of_its_image() {
    let (graph, mut library, mut ptrs) = (graph(), Library::default(), PtrAlloc::new(0x1000));
    let textures = textures(&graph);
    assert_eq!(refusal(&graph), None);
    assert!(card_refusal(&graph).unwrap().starts_with("mip images: "), "nobody makes the mips of a hologram card");
    // Two times: a second material of the variant makes no second group.
    for _ in 0..2 {
        library.add_mips(&mut ptrs, &graph, &textures, |_| Some(png(DynamicImage::new_rgb8(8, 4)))).unwrap();
    }

    let Value::Object(values) = json!({"Bias": 1.0}) else { unreachable!() };
    let tree = library.material_tree(&mut ptrs, &graph, MaterialInputs {
        values: &values, textures: &textures, instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false, decal: None, palette: None, slots: &FxHashMap::default(), face: None,
    });
    let mip_groups = library.groups().filter(|group| group.name().starts_with("SB Mip ")).count();
    assert_eq!((mip_groups, library.images().count()), (4, 4 * 4), "four textures, each with its file and three levels");
    let names: Vec<_> = library.images().take(4).map(|image| (&*image.name, &*image.path)).collect();
    assert_eq!(names, [("Table.png (stored)", "//Table.png"), ("Table.png (stored) mip1", ""), ("Table.png (stored) mip2", ""), ("Table.png (stored) mip3", "")]);
    let find = |label: &str| tree.nodes().iter().position(|node| node.label == label).unwrap_or_else(|| panic!("no node {label}"));
    let group = |name: &str| library.groups().find(|group| group.name() == name).unwrap().ptr();
    let (map, other) = (find("The map"), find("The other"));
    assert_eq!(tree.node_ref(map).id_ptr, group("SB Mip Map.png (stored)"));
    assert_eq!(tree.node_ref(other).id_ptr, group("SB Mip Other.png (stored)"));
    // The level comes from the first stage, or is a number.
    let source = tree.links().find(|(_, to)| *to == (map, 1)).map(|((node, socket), _)| tree.node_ref(node).outputs().nth(socket).unwrap().name.to_string());
    assert_eq!(source.as_deref(), Some("The map Level"));
    assert_eq!(tree.node_ref(other).inputs().nth(1).unwrap().value, SocketValue::Float(-3.5));

    let mut out = Vec::new();
    library.write(&mut out).unwrap();
    let files = out.windows(8).filter(|bytes| *bytes == b"\x89PNG\r\n\x1a\n").count();
    assert_eq!(files, 4 * 3, "the mip levels are in the file");
}

#[test]
fn a_file_with_no_bytes_as_channels_is_refused() {
    let (graph, mut library, mut ptrs) = (graph(), Library::default(), PtrAlloc::new(0x1000));
    let textures = textures(&graph);
    let wide = |name: &str| Some(png(if name == "Map" { DynamicImage::new_rgb16(4, 4) } else { DynamicImage::new_rgb8(4, 4) }));
    let error = library.add_mips(&mut ptrs, &graph, &textures, wide).unwrap_err();
    assert_eq!(error, "mip images: texture `Map`: its channels are Rgb16, not bytes");
    assert!(library.add_mips(&mut ptrs, &graph, &textures, |_| None).unwrap_err().ends_with("cannot be read"));
}

/// A render target that no UI draws into has no file to make levels of.
#[test]
fn a_read_at_a_level_of_no_image_is_refused() {
    let (graph, mut library, mut ptrs) = (graph(), Library::default(), PtrAlloc::new(0x1000));
    let mut textures = textures(&graph);
    textures.insert("Map", None);
    let error = library.add_mips(&mut ptrs, &graph, &textures, |_| Some(png(DynamicImage::new_rgb8(4, 4)))).unwrap_err();
    assert_eq!(error, "mip images: texture `Map` has no image");
}
