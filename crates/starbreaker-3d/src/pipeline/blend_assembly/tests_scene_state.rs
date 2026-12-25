//! Tests of what `scene.blend` says about the whole scene: the skybox world (`scene_world`) and the
//! transparent depth.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, BlendFile, Block};

use super::package_files::PackageFiles;
use super::tests_scene_materials::{file, instance, package_files, record, slot, text_with, write_scene_of, GRAPH};
use super::*;

const SKY: &str = "Data/ObjectContainers/sky.world.exr";

/// The scene file of a package with one leather seat and this `world` in `scene.json`.
fn scene_with(world: Option<Value>, files: Vec<ExportedFile>) -> Vec<u8> {
    let mut package = package_files(GRAPH, vec![record("leather", 1)]);
    let mut scene = json!({"root_entity": {"palette_id": null}});
    if let Some(world) = world {
        scene["world"] = world;
    }
    package[0] = file("Packages/Seat/scene.json", scene.to_string());
    package.extend(files);
    write_scene_of(&PackageFiles::new(&package, None, None, None), &[instance(vec![slot("leather", 1)])])
}

fn sky(strength: Value) -> Value {
    json!({"kind": "skybox", "projection": "equirectangular", "environment": SKY, "strength": strength})
}

/// The marks of a file in which the add-on has no pass to do that the exporter can do.
pub(super) fn every_pass() -> Value {
    json!({"fog_volumes": 1, "holo_volumes": 1, "skin_media": 1, "transparent_depth": 1, "world": 1})
}

pub(super) fn passes(bytes: &[u8]) -> Value {
    serde_json::from_str::<Value>(&text_with(bytes, "\"passes\"").unwrap()).unwrap()["passes"].clone()
}

fn only<'a>(blend: &'a BlendFile, code: &'static [u8; 2]) -> Block<'a> {
    let blocks: Vec<_> = blend.ids(code).collect();
    assert_eq!(blocks.len(), 1);
    blocks[0]
}

fn scene_world(bytes: &[u8]) -> String {
    let blend = BlendFile::parse(bytes).unwrap();
    let world = only(&blend, b"WO");
    assert_eq!(ptr_at(only(&blend, b"SC").data, layout("Scene").offset("world")), world.old_ptr);
    world.id_name().to_string()
}

/// The number property with this name.
fn number(bytes: &[u8], name: &str) -> Option<i32> {
    let blend = BlendFile::parse(bytes).unwrap();
    let properties = blend.blocks().filter(|block| block.sdna == SDNA_IDX_IDPROPERTY);
    let mut found = properties.filter(|property| cstr(property.data, layout("IDProperty").offset("name"), 64) == name);
    found.next().map(|property| i32_at(property.data, layout("IDProperty").offset("data.val")))
}

/// The maximum of Cycles: hair cards stack deeper than its default of 8 (WOR-2059).
#[test]
fn a_ray_goes_through_every_transparent_surface() {
    let bytes = scene_with(None, Vec::new());
    assert_eq!(number(&bytes, "transparent_max_bounces"), Some(1024));
    assert_eq!(passes(&bytes)["transparent_depth"], 1);
    assert_eq!(number(&bytes, "samples"), Some(512), "the settings before it stay");
}

#[test]
fn a_skybox_is_the_world_of_the_scene() {
    let bytes = scene_with(Some(sky(json!(0.25))), vec![file(SKY, Vec::new())]);
    assert_eq!(scene_world(&bytes), "Seat Skybox");
    assert_eq!(passes(&bytes)["world"], 1);
    assert_eq!(text_with(&bytes, SKY).as_deref(), Some(SKY), "the add-on finds the world by its file");

    let blend = BlendFile::parse(&bytes).unwrap();
    let image = blend.ids(b"IM").find(|image| image.id_name() == "sky.world.exr").expect("the image is in the file");
    assert_eq!(cstr(image.data, 416, 1024), format!("//../../{SKY}"));
    assert_eq!(image.data[layout("Image").offset("alpha_mode")], 1);

    let tree = blend.block(ptr_at(only(&blend, b"WO").data, layout("World").offset("nodetree"))).unwrap();
    assert_eq!(tree.id_name(), "World Nodetree");
    let nodes = blend.list(tree.data, layout("bNodeTree").offset("nodes"));
    let names: Vec<_> = nodes.iter().map(|node| cstr(node.data, layout("bNode").offset("name"), 64)).collect();
    assert_eq!(names, ["Background", "World Output", "Texture Coordinate", "StarBreaker Skybox Rotation", "StarBreaker Skybox Environment"]);
    assert_eq!(ptr_at(nodes[4].data, layout("bNode").offset("id")), image.old_ptr);
    let strength = &blend.list(nodes[0].data, layout("bNode").offset("inputs"))[1];
    let value = blend.block(ptr_at(strength.data, layout("bNodeSocket").offset("default_value"))).unwrap();
    assert_eq!(f32_at(value.data, layout("bNodeSocketValueFloat").offset("value")), 0.25);
    assert_eq!(blend.list(tree.data, layout("bNodeTree").offset("links")).len(), 4);
}

#[test]
fn a_package_with_no_skybox_keeps_the_sky_and_has_no_world_to_do() {
    for world in [None, Some(json!({"kind": "planet"}))] {
        let bytes = scene_with(world, Vec::new());
        assert_eq!(scene_world(&bytes), "World");
        assert_eq!(passes(&bytes)["world"], 1);
    }
}

#[test]
fn a_skybox_that_cannot_be_written_stays_for_the_add_on() {
    let outside = json!({"kind": "skybox", "projection": "equirectangular", "environment": "Data/../sky.exr", "strength": 1.0});
    for (what, world, files) in [
        ("no file", sky(json!(1.0)), Vec::new()),
        ("no strength", sky(Value::Null), vec![file(SKY, Vec::new())]),
        ("a file outside of Data", outside, Vec::new()),
    ] {
        let bytes = scene_with(Some(world), files);
        assert_eq!(scene_world(&bytes), "World", "{what}");
        assert_eq!(passes(&bytes).get("world"), None, "{what}");
    }
}
