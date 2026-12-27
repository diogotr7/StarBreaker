//! Tests of what `scene.blend` says about the whole scene: the skybox world (`scene_world`), the
//! transparent depth, and the Realistic lighting mode (its flag and `glow_sampling`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, BlendFile, Block};

use super::package_files::PackageFiles;
use super::tests_relief_hosts::relief;
use super::tests_scene_materials::{file, instance, package_files, record, slot, text_with, write_scene_of, GRAPH, VARIANT};
use super::*;
use crate::types::SubMesh;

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

/// The marks of a file in which the add-on has no pass to do that the exporter can do, for a package with no
/// mesh files: the add-on finds the hosts over other objects.
pub(super) fn every_pass() -> Value {
    json!({"area_lights": 1, "engine_glow": 1, "environment_probes": 1, "fog_volumes": 2, "game_match": 1, "holo_volumes": 1, "shared_glow": 1, "skin_media": 1, "transparent_depth": 1, "world": 1})
}

/// As [`every_pass`], for a package with its mesh files.
fn every_pass_with_meshes() -> Value {
    let mut passes = every_pass();
    passes["pom_foreign_hosts"] = json!(1);
    passes["projected_decals"] = json!(1);
    passes["raised_sheets"] = json!(1);
    passes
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
pub(super) fn number(bytes: &[u8], name: &str) -> Option<i32> {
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

/// An image whose colour in column `x` is `colour(x)`.
pub(super) fn png_of(width: u32, height: u32, colour: impl Fn(u32) -> [u8; 4]) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_fn(width, height, |x, _| image::Rgba(colour(x))).write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

/// The scene file of one panel that glows with `Colour`, whose left tenth is lit. The panel shows
/// the texture up to `width`. `change` edits the files of the package.
fn glowing_panel(width: f32, change: impl Fn(&mut Vec<ExportedFile>)) -> Vec<u8> {
    glowing_panel_of(vec![record("leather", 1)], vec![slot("leather", 1)], width, change)
}

/// As [`glowing_panel`], for a panel with these slots. Its faces are in the first one.
fn glowing_panel_of(records: Vec<Value>, slots: Vec<BlendMaterialSlot>, width: f32, change: impl Fn(&mut Vec<ExportedFile>)) -> Vec<u8> {
    let (mut files, panel) = glowing_panel_files(records, slots, width);
    change(&mut files);
    write_scene_of(&PackageFiles::new(&files, None, None, None), &[panel])
}

/// Let each material of the package glow with `Colour`, whose left tenth is lit.
pub(super) fn glow_files(files: &mut [ExportedFile]) {
    let mut graph: Value = serde_json::from_str(GRAPH).unwrap();
    graph["outputs"]["emission"] = json!({"op": "colour", "output": "color"});
    let colour = png_of(100, 4, |x| if x < 10 { [255; 4] } else { [0, 0, 0, 255] });
    for (path, bytes) in [(format!("Data/ShaderGraphs/{VARIANT}.json"), graph.to_string().into_bytes()), ("Data/Colour.png".to_string(), colour)] {
        files.iter_mut().find(|file| file.relative_path == path).expect("the package has it").bytes = bytes;
    }
}

/// The files of the package of [`glowing_panel_of`], and the panel.
pub(super) fn glowing_panel_files(records: Vec<Value>, slots: Vec<BlendMaterialSlot>, width: f32) -> (Vec<ExportedFile>, LinkedMeshInstance) {
    let mut files = package_files(GRAPH, records);
    glow_files(&mut files);
    let submesh = SubMesh {
        zone: None, material_name: None, material_id: 0, source_material_id: None, first_index: 0, num_indices: 6, first_vertex: 0,
        num_vertices: 4, node_parent_index: 0,
    };
    let mesh = Mesh {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
        indices: vec![0, 1, 2, 2, 3, 0],
        uvs: Some(vec![[0.0, 0.0], [width, 0.0], [width, 1.0], [0.0, 1.0]]),
        secondary_uvs: None, normals: None, tangents: None, colors: None,
        submeshes: vec![submesh],
        model_min: [0.0; 3], model_max: [1.0; 3], scaling_min: [0.0; 3], scaling_max: [1.0; 3],
        skin: None, morph_targets: Vec::new(),
    };
    let asset = mesh_to_blend("panel", &mesh, &None, None, None, &[], &[]).unwrap();
    let mesh_name = mesh_object_refs_from_blend_bytes(&asset)[0].mesh_name.clone();
    let panel = LinkedMeshInstance { mesh_name, ..instance(slots) };
    files.push(file(&panel.mesh_asset, asset));
    (files, panel)
}

/// `NONE` of Cycles is 0. A material with `AUTO` has no setting.
#[test]
fn a_mostly_dark_glow_is_no_mesh_light() {
    for (width, sampling) in [(0.1, None), (1.0, Some(0))] {
        let bytes = glowing_panel(width, |_| {});
        assert_eq!(number(&bytes, "emission_sampling"), sampling, "the panel shows {width} of the texture");
        assert_eq!(passes(&bytes), every_pass_with_meshes());
    }
    let blend = glowing_panel(1.0, |_| {});
    let blend = BlendFile::parse(&blend).unwrap();
    let material = blend.ids(b"MA").find(|material| material.id_name() == "seat:leather").unwrap();
    let settings = blend.block(ptr_at(material.data, layout("Material").offset("id.system_properties"))).unwrap();
    let groups = blend.list(settings.data, layout("IDProperty").offset("data.group"));
    assert_eq!(groups.iter().map(|group| cstr(group.data, layout("IDProperty").offset("name"), 64)).collect::<Vec<_>>(), ["cycles"]);
}

/// The copy of a host has faces of its own, so it can be a mesh light when its host is none (WOR-3845).
#[test]
fn a_relief_on_a_glow_has_the_sampling_of_its_own_faces() {
    for (width, is_light) in [(0.1, true), (1.0, false)] {
        let mut hull = record("hull", 1);
        hull["shader_family"] = json!("HardSurface");
        let split = BlendMaterialSlot { host_slot: Some(1), ..slot("relief", 2) };
        let bytes = glowing_panel_of(vec![hull, relief()], vec![split, slot("hull", 1)], width, |_| {});
        let blend = BlendFile::parse(&bytes).unwrap();
        let is_sampled = |start: &str| {
            let material = blend.ids(b"MA").find(|material| material.id_name().starts_with(start)).expect(start);
            ptr_at(material.data, layout("Material").offset("id.system_properties")) == 0
        };
        assert_eq!(is_sampled("seat:relief__host_relief_"), is_light, "the panel shows {width} of the texture");
        assert!(!is_sampled("seat:hull"), "it has no faces");
        assert_eq!(passes(&bytes), every_pass_with_meshes());
    }
}

/// The other paint has a glow of its own, which no slot shows. It is no mesh light, as after the pass of the add-on, which
/// samples it again at a paint change. The lit glow of the export stays one.
#[test]
fn a_glow_of_another_paint_that_no_slot_shows_is_no_mesh_light() {
    const PAINTED: &str = "Data/Objects/seat_red.materials.json";
    let bytes = glowing_panel(0.1, |files| {
        let hull = json!({"palette_id": null, "mesh_asset": "Data/Objects/hull.blend"});
        files.retain(|file| file.relative_path != "Packages/Seat/scene.json");
        let red = json!({"palette_id": "palette/red", "display_name": null, "equipped": false, "exterior_material_sidecar": PAINTED, "parts": []});
        files.extend([
            file("Packages/Seat/scene.json", json!({"root_entity": hull}).to_string()),
            file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [red]}).to_string()),
            file(PAINTED, json!({"normalized_export_relative_path": PAINTED, "submaterials": [record("red leather", 1)]}).to_string()),
        ]);
    });
    assert_eq!(super::tests_scene_materials::finished(&bytes), ["seat:leather", "seat:red leather"]);
    let blend = BlendFile::parse(&bytes).unwrap();
    let is_light = |name: &str| {
        let material = blend.ids(b"MA").find(|material| material.id_name() == name).expect(name);
        ptr_at(material.data, layout("Material").offset("id.system_properties")) == 0
    };
    assert_eq!(["seat:leather", "seat:red leather"].map(is_light), [true, false]);
    let mut marks = every_pass_with_meshes();
    marks["shared_glow"] = json!(1); // The package has a table of paints.
    assert_eq!(passes(&bytes), marks);
}

#[test]
fn a_glow_that_cannot_be_read_leaves_the_game_match_pass_open() {
    let replace = |path: &'static str, bytes: Vec<u8>| {
        move |files: &mut Vec<ExportedFile>| files.iter_mut().find(|file| file.relative_path == path).unwrap().bytes = bytes.clone()
    };
    for (bytes, mut others) in [
        (glowing_panel(1.0, replace("Data/Colour.png", Vec::new())), every_pass_with_meshes()),
        (glowing_panel(1.0, replace("Data/Objects/hull.blend", Vec::new())), every_pass()),
        (glowing_panel(1.0, |files| files.retain(|file| file.relative_path != "Data/Objects/hull.blend")), every_pass()),
    ] {
        assert_eq!(number(&bytes, "emission_sampling"), None);
        others.as_object_mut().unwrap().remove("game_match");
        assert_eq!(passes(&bytes), others);
    }
}

/// A material that reads one that is missing gets 0 when the add-on is off.
#[test]
fn a_scene_has_each_value_that_a_material_reads_at_render_time() {
    let bytes = scene_with(None, Vec::new());
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = blend.block(ptr_at(only(&blend, b"SC").data, layout("Scene").offset("id.properties"))).expect("the scene has properties");
    let property = |field: &str| layout("IDProperty").offset(field);
    const IDP_DOUBLE: u8 = 8;
    let written: Vec<_> = blend.list(properties.data, property("data.group")).iter().map(|value| {
        assert_eq!(value.data[property("type")], IDP_DOUBLE);
        let number = f64::from_le_bytes(value.data[property("data.val")..][..8].try_into().unwrap());
        (cstr(value.data, property("name"), 64).to_string(), number)
    }).collect();
    let wanted: Vec<_> = SceneValue::ALL.iter().map(|value| (value.property().to_string(), value.at_start())).collect();
    assert_eq!(written, wanted);
}
