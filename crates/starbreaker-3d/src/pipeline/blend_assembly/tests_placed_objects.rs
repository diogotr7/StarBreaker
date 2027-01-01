//! Tests of `placed_objects.rs`. The last two write scenes with models of the game: one for
//! `tests/data/placed_objects_roundtrip.py`, which reads them back in Blender, and one with the objects of captured places.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use glam::{DQuat, DVec3, EulerRot, Quat};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, Block, BlendFile};
use starbreaker_nodes::{AirInside, AirPart, FogPart, GroundFog, ModelLevels, StarSurface};

use super::package_files::PackageFiles;
use super::placed_objects::PlacedScene;
use super::tests_scene_state::number;
use super::tests_scene_materials::{finished, instance, package_files, record, slot, write_scene_of, GRAPH};
use super::*;
use crate::pipeline::{export_models, ExportKind, ModelLibrary, ObjectAir};
use crate::planet::{Area, CoverLook, Detail, DetailRule, Ground, MeasuredTo, ObjectKind, ObjectModel, ObjectRules, ObjectValues, PlacedObject, PlacedObjects, Season, SoilLook, find_planet};

/// A small star: the scene that needs no image but the sky.
fn scene<'a>(body: &'a str, radius: f64, placed: Option<PlacedScene<'a>>) -> PlanetScene<'a> {
    PlanetScene {
        package: body, body, radius, body_rotation: [0.0; 3], area: None,
        surface: BodySurface::Star(StarSurface { color: [0.3, 0.25, 0.2], strength: 1.0, image: None }),
        camera: Place::default(), lens_mm: 50.0, sensor_width_mm: 36.0, clip_start: 1.0, clip_end: 1.0e6, picture: [1280, 720],
        sky: "Data/x/sky.world.exr", sky_strength: 1.0, display: None, placed,
    }
}

fn model(geometry: &str) -> ObjectModel {
    ObjectModel { geometry: geometry.into(), material: None, cover: None, detail: DetailRule::FULL }
}

fn object(kind: ObjectKind, model: u32, x: f64) -> PlacedObject {
    PlacedObject { kind, model, position: DVec3::new(x, 0.0, 5000.0), rotation: Quat::from_rotation_z(1.0), size: 0.5, values: ObjectValues::V4 { climate: CLIMATE, number: 7, season: Season::SINGLE } }
}

const CLIMATE: [u16; 2] = [1000, 2000];
const SNOW: SoilLook = SoilLook {
    ground: [0.5, 0.25, 0.0, 0.1], bedrock: [0.1, 0.2, 0.3, 0.4],
    cover: Some(CoverLook { color: [0.6, 0.7, 0.8], smoothness: 0.2, slope_limit: 0.9, falloff: 0.05, faces_up: true }),
};

#[test]
fn each_kind_is_one_mesh_of_points_and_each_model_is_linked_one_time() {
    let library = ModelLibrary {
        blend: "Packages/kit/scene.blend".into(), models: vec![vec!["oak".into()], vec!["stone".into(), "moss".into()], vec!["fern".into()], vec!["far oak".into()]],
    };
    let levels = [ModelLevels { first: 3, from: vec![200.0], half: [1.0, 2.0, 3.0], ..ModelLevels::default() }, ModelLevels::default(), ModelLevels::default()];
    let placed = PlacedObjects {
        models: ["oak.cgf", "stone.cgf", "fern.cgf"].map(model).to_vec(),
        objects: vec![object(ObjectKind::Tree, 0, 1.0), object(ObjectKind::Rock, 1, 2.0), object(ObjectKind::Tree, 0, 3.0)],
        soils: [(CLIMATE, SNOW)].into(),
    };
    let place = Place { position: [1000.0, 2000.0, 3000.0], rotation: [0.25, 0.0, 0.5] };
    let on = PlacedScene { placed: &placed, library: &library, levels: &levels, origin: DVec3::new(0.0, 0.0, 5000.0), place };
    let file = BlendFile::parse(&scene("ball", 5000.0, Some(on)).write().unwrap()).unwrap();

    // No plant, so no object for them. The table is not in the scene, and the camera is last.
    let mut objects: Vec<_> = file.ids(b"OB").collect();
    assert_eq!(objects.iter().map(Block::id_name).collect::<Vec<_>>(), ["ball", "ball Model Levels", "ball Rocks", "ball Trees", "Camera"]);
    let table = objects.remove(1).old_ptr;
    let near = |name: &str, wanted: &[f32]| assert_near(&values_of(&file, "ball Model Levels"), name, wanted);
    near("starbreaker_box_half", &[1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(values_of(&file, "ball Model Levels")["starbreaker_level_1_from"], [200.0, f32::INFINITY, f32::INFINITY]);
    let numbers = |object: &Block, field: &str| [0, 4, 8].map(|at| f32_at(object.data, layout("Object").offset(field) + at));
    for points in &objects[1..3] {
        assert_eq!(["loc", "rot", "size"].map(|field| numbers(points, field)), [[1.0, 2.0, 3.0], [0.25, 0.0, 0.5], [0.001; 3]]);
    }
    let count = |object: &Block| {
        let mesh = file.block(ptr_at(object.data, layout("Object").offset("data"))).unwrap();
        i32_at(mesh.data, layout("Mesh").offset("totvert"))
    };
    assert_eq!([count(&objects[1]), count(&objects[2])], [1, 2]);

    // One library, one node group, and a collection for each model whose name starts with its number.
    let libraries: Vec<_> = file.ids(b"LI").collect();
    assert_eq!(libraries.iter().map(|block| cstr(block.data, layout("Library").offset("name"), 1024)).collect::<Vec<_>>(), ["//../../Packages/kit/scene.blend"]);
    let groups = file.ids(b"NT").filter(|group| group.id_name() == starbreaker_nodes::PLACED_OBJECTS_MODIFIER).count();
    assert_eq!(groups, 1);
    let linked: Vec<_> = file.blocks().filter(|block| block.code == *b"ID\0\0").collect();
    assert_eq!(linked.iter().map(Block::id_name).collect::<Vec<_>>(), ["oak", "stone", "moss", "fern", "far oak"]);
    let collections: Vec<_> = file.ids(b"GR").collect();
    assert_eq!(collections.iter().map(Block::id_name).collect::<Vec<_>>(), ["00000 oak", "00001 stone", "00002 fern", "00003 far oak", "ball Models"]);
    let entries = |collection: &Block, list: &str, entry: &str, field: &str| -> Vec<u64> {
        let entries = file.list(collection.data, layout("Collection").offset(list));
        entries.iter().map(|block| ptr_at(block.data, layout(entry).offset(field))).collect()
    };
    assert_eq!(entries(&collections[1], "gobject", "CollectionObject", "ob"), [linked[1].old_ptr, linked[2].old_ptr]);
    let children = entries(&collections[4], "children", "CollectionChild", "collection");
    assert_eq!(children, collections[..4].iter().map(|collection| collection.old_ptr).collect::<Vec<_>>());
    let master = file.block(ptr_at(file.ids(b"SC").next().unwrap().data, layout("Scene").offset("master_collection"))).unwrap();
    assert!(!entries(&master, "gobject", "CollectionObject", "ob").contains(&table));
    assert!(entries(&master, "children", "CollectionChild", "collection").is_empty(), "the models are not in the scene");
}

/// A ray low over thick grass passes more than 100 leaves, and Cycles ends it black at the limit (WOR-4971).
#[test]
fn a_scene_with_plants_has_the_see_through_limit_of_every_package() {
    let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["fern".into()]] };
    let placed = PlacedObjects { models: vec![model("fern.cgf")], objects: vec![object(ObjectKind::Plant, 0, 1.0)], soils: [(CLIMATE, SNOW)].into() };
    let on = PlacedScene { placed: &placed, library: &library, levels: &[ModelLevels::default()], origin: DVec3::ZERO, place: Place::default() };
    let limit = |placed| number(&scene("ball", 5000.0, placed).write().unwrap(), TRANSPARENT_DEPTH.0);
    assert_eq!([limit(Some(on)), limit(None)], [Some(1024); 2]);
}

#[test]
fn a_list_that_does_not_fit_the_models_is_an_error() {
    let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["oak".into()]] };
    let refused = |models: &[&str], number: u32| {
        let placed = PlacedObjects { models: models.iter().map(|name| model(name)).collect(), objects: vec![object(ObjectKind::Tree, number, 0.0)], soils: [(CLIMATE, SNOW)].into() };
        let on = PlacedScene { placed: &placed, library: &library, levels: &vec![ModelLevels::default(); models.len()], origin: DVec3::ZERO, place: Place::default() };
        scene("ball", 5000.0, Some(on)).write().unwrap_err().to_string()
    };
    assert!(refused(&["oak.cgf"], 1).contains("model 1 of 1"));
    assert!(refused(&["oak.cgf", "fern.cgf"], 0).contains("1 models"));
}

/// The numbers of each attribute of the points of an object.
fn values_of(file: &BlendFile, object: &str) -> HashMap<String, Vec<f32>> {
    let points = file.ids(b"OB").find(|found| found.id_name() == object).unwrap();
    let mesh = file.block(ptr_at(points.data, layout("Object").offset("data"))).unwrap();
    let heads = file.block(ptr_at(mesh.data, layout("Mesh").offset("attribute_storage.dna_attributes"))).unwrap();
    let data = |ptr: u64| file.block(ptr).unwrap().data;
    heads.data.chunks(layout("Attribute").size).map(|head| {
        let (name, array) = (data(ptr_at(head, 0)), data(ptr_at(head, 16)));
        let numbers = data(ptr_at(array, 0));
        (cstr(name, 0, name.len()).to_owned(), (0..numbers.len() / 4).map(|index| f32_at(numbers, 4 * index)).collect())
    }).collect()
}

fn assert_near(values: &HashMap<String, Vec<f32>>, name: &str, wanted: &[f32]) {
    let found = &values[name];
    assert!(found.len() == wanted.len() && found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-3), "{name}: {found:?}");
}

/// The materials of the models have the haze of their planet, and nothing else of the file changes.
#[test]
fn the_models_of_a_planet_are_behind_its_air() {
    let files = package_files(GRAPH, vec![record("bark", 1), record("leaf", 2)]);
    let write = |air: Option<&ObjectAir>| write_scene_of(&PackageFiles::new(&files, None, None, None).with_object_air(air), &[instance(vec![slot("bark", 1), slot("leaf", 2)])]);
    let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
    let air = AirInside { light: "", sky: "", ground_radius: 5.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] };
    let (plain, hazy) = (write(None), write(Some(&ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit: 1.0, shadow_texel: 3.0 })));
    assert_eq!(hazy, write(Some(&ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit: 1.0, shadow_texel: 3.0 })), "the file is the same each time");

    let [plain, hazy] = [&plain, &hazy].map(|bytes| BlendFile::parse(bytes).unwrap());
    let names = |file: &BlendFile, code: &[u8; 2]| file.ids(code).map(|block| block.id_name().to_owned()).collect::<Vec<_>>();
    let images = |file: &BlendFile| file.ids(b"IM").filter(|image| cstr(image.data, layout("Image").offset("name"), 1024) == "//../../Data/x/inside.exr").count();
    assert_eq!([images(&plain), images(&hazy)], [0, 1]);
    let mut groups = names(&hazy, b"NT");
    groups.retain(|name| !names(&plain, b"NT").contains(name));
    groups.sort();
    assert_eq!(groups, ["SB Air In Front", "SB Air In Front Of Object", "SB Air On Way", "SB Air Step"]);
    assert_eq!([names(&plain, b"MA"), names(&plain, b"OB")], [names(&hazy, b"MA"), names(&hazy, b"OB")]);
    // The map of the low fog is that of the package.
    let mist = FogPart { length: 0.001, doublings: 10.0, scatter: [1.0; 3], extinction: [1.0; 3] };
    let fog = GroundFog { map: "", bottom: 0.0, height: 0.001, rayleigh: Some(mist), mie: None, mie_g: 0.5, loss: None, dims_sun: false, sky_tint: None, sun_axes: [0; 3], body_axes: [[0.0; 3]; 3] };
    let in_fog = ObjectAir { image: "Data/x/inside.exr".into(), fog_map: Some("Data/x/fog.exr".into()), air: AirInside { fog: Some(fog), ..air }, meters_per_unit: 1.0, shadow_texel: 3.0 };
    let in_fog = write(Some(&in_fog));
    let in_fog = BlendFile::parse(&in_fog).unwrap();
    let path = |image: &str| in_fog.ids(b"IM").any(|block| cstr(block.data, layout("Image").offset("name"), 1024) == format!("//../../Data/x/{image}"));
    assert!(path("fog.exr") && path("inside.exr") && names(&in_fog, b"NT").contains(&"SB Ground Fog".to_owned()));
    // Cycles does not take a leaf with haze for a lamp.
    let sampling = |file: &BlendFile| {
        let name = layout("IDProperty").offset("name");
        file.blocks().filter(|block| block.sdna == starbreaker_blend::SDNA_IDX_IDPROPERTY && block.data[name..].starts_with(b"emission_sampling\0")).count()
    };
    assert_eq!(sampling(&hazy), 2);
}

/// Only a material that takes a cover, and only on a planet: a ship keeps its files (WOR-4925).
#[test]
fn a_rock_of_a_planet_has_smaller_textures_for_far_away() {
    let mut rock = record("rock", 1);
    rock["shader_family"] = "Organic".into();
    rock["decoded_feature_flags"]["tokens"] = serde_json::json!(["PLANET_DRIVEN_SHADING"]);
    let mut files = package_files(GRAPH, vec![rock, record("bark", 2)]);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
    files.iter_mut().filter(|file| file.relative_path.ends_with(".png")).for_each(|file| file.bytes = png.get_ref().clone());
    let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
    let air = AirInside { light: "", sky: "", ground_radius: 5.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] };
    let air = ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit: 1000.0, shadow_texel: 3.0 };
    let groups = |air: Option<&ObjectAir>, name: &str, id: u32| {
        let bytes = write_scene_of(&PackageFiles::new(&files, None, None, None).with_object_air(air), &[instance(vec![slot(name, id)])]);
        let file = BlendFile::parse(&bytes).unwrap();
        file.ids(b"NT").filter(|group| ["SB Mip ", "SB Texture Level"].iter().any(|start| group.id_name().starts_with(start))).count()
    };
    assert_eq!([groups(Some(&air), "rock", 1), groups(Some(&air), "bark", 2), groups(None, "rock", 1)], [4, 0, 0]);
}

/// The game lights a blade of grass by its normal alone. The haze changes a setting of Cycles too, and keeps this one (WOR-4917).
#[test]
fn grass_is_not_dimmed_by_the_angle_of_its_face() {
    let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
    let air = AirInside { light: "", sky: "", ground_radius: 5.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] };
    let air = ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit: 1.0, shadow_texel: 3.0 };
    let mut grass: serde_json::Value = serde_json::from_str(GRAPH).unwrap();
    grass["outputs"]["grass"] = serde_json::json!(1.0);
    for (graph, correction) in [(GRAPH, None), (&*grass.to_string(), Some(0))] {
        let files = package_files(graph, vec![record("blade", 1)]);
        let bytes = write_scene_of(&PackageFiles::new(&files, None, None, None).with_object_air(Some(&air)), &[instance(vec![slot("blade", 1)])]);
        assert_eq!(["use_bump_map_correction", "emission_sampling"].map(|name| number(&bytes, name)), [correction, Some(0)]);
    }
}

/// A material that reads its distance from the camera gets it in metres: the scene of the planet has another unit.
#[test]
fn the_models_of_a_planet_know_the_unit_of_its_scene() {
    let mut graph: serde_json::Value = serde_json::from_str(GRAPH).unwrap();
    graph["inputs"].as_array_mut().unwrap().push(serde_json::json!({"name": "view_distance", "class": "view", "type": "float"}));
    graph["ops"].as_array_mut().unwrap().push(serde_json::json!({"id": "fade", "op": "mul", "args": [{"input": "view_distance"}, 0.1]}));
    graph["outputs"]["smoothness"] = serde_json::json!({"op": "fade"});
    let files = package_files(&graph.to_string(), vec![record("leaf", 1)]);
    let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
    let air = AirInside { light: "", sky: "", ground_radius: 5.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] };
    let conversions = |meters_per_unit: f64| {
        let scene = ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit, shadow_texel: 3.0 };
        let bytes = write_scene_of(&PackageFiles::new(&files, None, None, None).with_object_air(Some(&scene)), &[instance(vec![slot("leaf", 1)])]);
        let (file, label) = (BlendFile::parse(&bytes).unwrap(), layout("bNode").offset("label"));
        file.blocks().filter(|block| block.sdna == starbreaker_blend::SDNA_IDX_BNODE && block.data[label..].starts_with(b"Metres\0")).count()
    };
    assert_eq!([conversions(1.0), conversions(1000.0)], [0, 1]);
}

/// Each point has the values that the materials read, by name. Two models with the same objects link them one time.
#[test]
fn a_point_has_what_its_material_takes_from_the_ground() {
    let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["stone".into()], vec!["stone".into()]] };
    let bare = PlacedObject { values: ObjectValues::V4 { climate: [3, 4], number: 255, season: Season::GROUND_COVER }, ..object(ObjectKind::Rock, 1, 0.0) };
    let mut placed = PlacedObjects {
        models: vec![model("stone.cgf"); 2], objects: vec![object(ObjectKind::Rock, 0, 0.0), bare],
        soils: [(CLIMATE, SNOW), ([3, 4], SoilLook { ground: [1.0; 4], cover: None, ..SNOW })].into(),
    };
    // A quarter turn around X: up is -Y in the scene.
    let place = Place { rotation: [std::f64::consts::FRAC_PI_2, 0.0, 0.0], ..Place::default() };
    let write = |placed: &PlacedObjects| scene("ball", 5000.0, Some(PlacedScene { placed, library: &library, levels: &vec![ModelLevels::default(); 2], origin: DVec3::Z * 5000.0, place })).write();
    let bytes = write(&placed).unwrap();
    let file = BlendFile::parse(&bytes).unwrap();
    assert_eq!(file.blocks().filter(|block| block.code == *b"ID\0\0").count(), 1);

    let values = values_of(&file, "ball Rocks");
    let near = |name: &str, wanted: &[f32]| assert_near(&values, name, wanted);
    near("starbreaker_ground_color", &[0.5, 0.25, 0.0, 1.0, 1.0, 1.0]);
    near("starbreaker_ground_color_srgb", &[0.7354, 0.5371, 0.0, 1.0, 1.0, 1.0]);
    near("starbreaker_ground_gloss", &[0.1, 1.0]);
    near("starbreaker_bedrock_color", &[0.1, 0.2, 0.3, 0.1, 0.2, 0.3]);
    near("starbreaker_bedrock_gloss", &[0.4, 0.4]);
    near("starbreaker_up_direction", &[0.0, -1.0, 0.0, 0.0, -1.0, 0.0]);
    near("starbreaker_cover_color", &[0.6, 0.7, 0.8, 0.0, 0.0, 0.0]);
    for (name, value) in [("smoothness", 0.2), ("slope_limit", 0.9), ("falloff", 0.05), ("faces_up", 1.0)] {
        near(&format!("starbreaker_cover_{name}"), &[value, 0.0]);
    }
    near("starbreaker_object_number", &[7.0, 255.0]);
    near("starbreaker_season_offset", &[0.498, 0.498]);
    near("starbreaker_health", &[0.0, 1.0]);

    placed.soils.remove(&[3, 4]);
    assert!(write(&placed).unwrap_err().to_string().contains("[3, 4]"));
}

/// An object of a body of planet tech V5 brings its own look. It has the values of the older one, and two more.
#[test]
fn a_point_on_a_v5_body_has_its_tint_health_season_and_ground() {
    let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["stone".into()]] };
    let of = |x: f64, health| PlacedObject { values: ObjectValues::V5 { health, season: -0.3, ground_height: 1700.5, number: 63.75, look: SNOW }, ..object(ObjectKind::Rock, 0, x) };
    let mut placed = PlacedObjects { models: vec![model("stone.cgf")], objects: vec![of(0.0, None), of(1.0, Some(0.8))], soils: HashMap::new() };
    let write = |placed: &PlacedObjects| scene("ball", 5000.0, Some(PlacedScene { placed, library: &library, levels: &[ModelLevels::default()], origin: DVec3::Z * 5000.0, place: Place::default() })).write();
    let bytes = write(&placed).unwrap();
    let values = values_of(&BlendFile::parse(&bytes).unwrap(), "ball Rocks");
    assert_near(&values, "starbreaker_health", &[0.0, 0.8]);
    assert_near(&values, "starbreaker_place_season", &[-0.3, -0.3]);
    assert_near(&values, "starbreaker_ground_height", &[1700.5, 1700.5]);
    assert_near(&values, "starbreaker_up_direction", &[0.0, 0.0, 1.0, 0.0002, 0.0, 1.0]);
    // The shader adds the season itself, and this offset less a half.
    assert_near(&values, "starbreaker_season_offset", &[0.2, 0.2]);
    assert_near(&values, "starbreaker_object_number", &[63.75, 63.75]);
    assert_near(&values, "starbreaker_ground_color", &[0.5, 0.25, 0.0, 0.5, 0.25, 0.0]);
    assert_near(&values, "starbreaker_bedrock_color", &[0.1, 0.2, 0.3, 0.1, 0.2, 0.3]);
    // `Illum` takes the tint, not the soil.
    assert_near(&values, "starbreaker_ground_color_srgb", &[0.3492, 0.4845, 0.5838, 0.3492, 0.4845, 0.5838]);
    assert_near(&values, "starbreaker_cover_color", &[0.6, 0.7, 0.8, 0.6, 0.7, 0.8]);

    placed.objects.push(object(ObjectKind::Tree, 0, 2.0));
    placed.soils = [(CLIMATE, SNOW)].into();
    assert!(write(&placed).unwrap_err().to_string().contains("two planet techs"));
}

/// The scenes: the name, the number of objects, and metres between two of them.
const SCENES: [(&str, u32, f64); 2] = [("placed few", 300, 5.0), ("placed many", 1_000_000, 2.6)];
/// Models of the game: two trees, two rocks, two plants and an iceberg. Test subjects, never production selectors.
const MODELS: [(ObjectKind, &str); 7] = [
    (ObjectKind::Tree, "flora/tree/picea_mariana_01/picea_mariana_01_a.cgf"),
    (ObjectKind::Tree, "flora/tree/populus_01/populus_01_mature_a.cgf"),
    (ObjectKind::Rock, "geology/angular_weathered_01/scatter/angular_weathered_01_bdr_a.cgf"),
    (ObjectKind::Rock, "geology/rock_02/rock_02_bld_a_0150.cgf"),
    (ObjectKind::Plant, "flora/grass/grass/grass_a.cgf"),
    (ObjectKind::Plant, "flora/grass/spinifex_01/spinifex_01_a.cgf"),
    (ObjectKind::Other, "terrain_extension/iceberg_01/iceberg_01.cgf"),
];
const RADIUS: f64 = 295_000.0;

/// Made-up places in a spiral around the north pole, on the sphere, each with another rotation and size.
fn spiral(count: u32, distance: f64) -> Vec<PlacedObject> {
    (0..count).map(|index| {
        let number = f64::from(index);
        let (sin, cos) = (number * 2.399_963).sin_cos();
        let from_axis = distance * (number / std::f64::consts::PI).sqrt();
        let model = [0, 1, 2, 3, 4, 5, 4, 5, 4, 6][index as usize % 10];
        PlacedObject {
            kind: MODELS[model].0,
            model: model as u32,
            position: DVec3::new(from_axis * cos, from_axis * sin, (RADIUS * RADIUS - from_axis * from_axis).sqrt()),
            rotation: Quat::from_euler(EulerRot::ZYX, index as f32 * 0.7, 0.1 * (index as f32 * 0.3).sin(), 0.1 * (index as f32 * 0.9).cos()),
            size: 0.75 + 0.5 * (index % 101) as f32 / 100.0,
            values: ObjectValues::V4 {
                climate: CLIMATE,
                number: (index % 255 + 1) as u8,
                season: if MODELS[model].0 == ObjectKind::Plant { Season::GROUND_COVER } else { Season::SINGLE },
            },
        }
    }).collect()
}

/// The folder `STARBREAKER_PLACED_OUT` for the scenes, and the game files.
fn output() -> (PathBuf, MappedP4k) {
    let folder = PathBuf::from(std::env::var_os("STARBREAKER_PLACED_OUT").expect("STARBREAKER_PLACED_OUT is a folder"));
    (folder, MappedP4k::open(std::env::var_os("STARBREAKER_TEST_P4K").expect("STARBREAKER_TEST_P4K is Data.p4k")).unwrap())
}

fn put(folder: &Path, path: &str, bytes: &[u8]) {
    let path = folder.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn write_models(folder: &Path, p4k: &MappedP4k, name: &str, models: &[ObjectModel], options: ExportOptions) -> ModelLibrary {
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let options = ExportOptions {
        kind: ExportKind::Decomposed, format: crate::pipeline::ExportFormat::Blend, lod_level: 0, shader_graphs: true,
        decomposed_output_root: Some(folder.to_owned()), ..options
    };
    let (export, library) = export_models(&db, p4k, name, models, &options).unwrap();
    export.files.iter().for_each(|file| put(folder, &file.relative_path, &file.bytes));
    library
}

/// Writes [`SCENES`] and what they must hold into the folder `STARBREAKER_PLACED_OUT`.
#[test]
#[ignore = "writes scenes for tests/data/placed_objects_roundtrip.py; needs Data.p4k (STARBREAKER_TEST_P4K) and STARBREAKER_PLACED_OUT"]
fn write_scenes_for_the_check_in_blender() {
    let (folder, p4k) = output();
    // Each way to measure the distance, with percentages that give every level near and far.
    let rules = [(MeasuredTo::Box, 50), (MeasuredTo::Sphere, 100), (MeasuredTo::Place, 15)].map(|(measured_to, percent)| DetailRule { percent, measured_to });
    let models: Vec<ObjectModel> = MODELS.iter().enumerate()
        .map(|(number, (_, path))| ObjectModel { detail: rules[number % 3], ..model(&format!("Objects/planets/{path}")) })
        .collect();
    let detail = Detail::of(&p4k, &models).unwrap();
    let library = write_models(&folder, &p4k, "placed models", &detail.models, ExportOptions::default());
    put(&folder, "models.json", &serde_json::to_vec(&library.models).unwrap());
    let levels: Vec<_> = detail.levels.iter()
        .map(|model| serde_json::json!({ "first": model.first, "from": model.from, "center": model.center, "half": model.half, "radius": model.radius }))
        .collect();
    put(&folder, "levels.json", &serde_json::to_vec(&levels).unwrap());

    let turn = DQuat::from_euler(EulerRot::ZYX, 0.4, -0.3, 0.2);
    let (z, y, x) = turn.to_euler(EulerRot::ZYX);
    let origin = DVec3::new(0.0, 0.0, RADIUS);
    let place = Place { position: (turn * origin).to_array(), rotation: [x, y, z] };
    for (name, count, distance) in SCENES {
        let placed = PlacedObjects { models: models.clone(), objects: spiral(count, distance), soils: [(CLIMATE, SNOW)].into() };
        let start = Instant::now();
        let on = PlacedScene { placed: &placed, library: &library, levels: &detail.levels, origin, place };
        let blend = PlanetScene { body_rotation: [x, y, z], ..scene(name, RADIUS, Some(on)) }.write().unwrap();
        println!("{name}: {count} objects, {} bytes, {:.2} s", blend.len(), start.elapsed().as_secs_f32());
        put(&folder, &format!("Packages/{name}/scene.blend"), &blend);
        // For each object 10 numbers of 64 bits: kind, model, then position, rotation (w, x, y, z) and size in the scene, in metres.
        let expected = placed.objects.iter().flat_map(|object| {
            let (position, rotation) = (turn * object.position, turn * object.rotation.as_dquat());
            let kind = ObjectKind::ALL.iter().position(|kind| *kind == object.kind).unwrap();
            [
                kind as f64, f64::from(object.model), position.x, position.y, position.z, rotation.w, rotation.x, rotation.y, rotation.z,
                f64::from(object.size),
            ]
        });
        put(&folder, &format!("Packages/{name}/expected.bin"), &expected.flat_map(f64::to_le_bytes).collect::<Vec<_>>());
    }
}

/// Places on microTech with a captured game frame (WOR-4745, WOR-4772): the name, the camera in metres in the axes of the
/// planet, how far to go from it, and the kinds of objects. Test subjects, never production selectors.
const CAPTURED: [(&str, [f64; 3], f64, &[ObjectKind]); 3] = [
    ("rocks on sand and soil", [943_078.498_17, -304_769.708, 145_672.392_7], 45.0, &[ObjectKind::Rock]),
    ("rocks on snow", [445_001.335_9, 481_553.734_6, -757_139.158_2], 55.0, &[ObjectKind::Rock]),
    ("plants of a forest", [-509_332.59, -857_421.76, -78_160.95], 45.0, &[ObjectKind::Tree, ObjectKind::Plant]),
];

/// Writes a scene with the objects around each of [`CAPTURED`], with the camera at the origin of the scene.
#[test]
#[ignore = "writes scenes to compare with a game frame; needs Data.p4k (STARBREAKER_TEST_P4K) and STARBREAKER_PLACED_OUT"]
fn write_the_objects_of_captured_places() {
    let (folder, p4k) = output();
    let planet = find_planet(&p4k, "stanton4").unwrap();
    let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
    for (name, camera, reach, kinds) in CAPTURED {
        let origin = DVec3::from(camera);
        let area = Area::new(&planet, camera, 2.0 * reach, reach).unwrap();
        let (mut placed, cover) = (rules.place(&ground, &area), rules.place_ground_cover(&ground, &area));
        let first = placed.models.len() as u32;
        placed.models.extend(cover.models);
        placed.objects.extend(cover.objects.into_iter().map(|object| PlacedObject { model: first + object.model, ..object }));
        placed.soils.extend(cover.soils);
        placed.objects.retain(|object| kinds.contains(&object.kind) && object.position.distance(origin) < reach);
        for kind in kinds {
            assert!(placed.objects.iter().any(|object| object.kind == *kind), "{name} has {}", kind.plural());
        }
        let mut models = Vec::new();
        for object in &mut placed.objects {
            let model = &placed.models[object.model as usize];
            object.model = models.iter().position(|known| known == model).unwrap_or_else(|| {
                models.push(model.clone());
                models.len() - 1
            }) as u32;
            println!("{name}: {} {:?} at {:.1} m, climate {:?}", model.geometry, model.cover, object.position.distance(origin), object.climate());
        }
        placed.models = models;
        let detail = Detail::of(&p4k, &placed.models).unwrap();
        let library = write_models(&folder, &p4k, &format!("{name} models"), &detail.models, ExportOptions { texture_mip: 0, ..ExportOptions::default() });
        let on = PlacedScene { placed: &placed, library: &library, levels: &detail.levels, origin, place: Place::default() };
        put(&folder, &format!("Packages/{name}/scene.blend"), &scene(name, f64::from(planet.radius), Some(on)).write().unwrap());
    }
}

/// Only the cards of a far tree have the shadow gap of the game: not its leaves, not a small plant, not grass, and nothing in a scene with no
/// planet (WOR-5060). The same cards get the sun on both sides of their faces, and no other setting of Cycles dims it (WOR-5061).
#[test]
fn the_cards_of_a_far_tree_have_the_light_and_the_shadow_gap_of_the_game() {
    let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
    let air = AirInside { light: "", sky: "", ground_radius: 5.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] };
    let air = ObjectAir { image: "Data/x/inside.exr".into(), fog_map: None, air, meters_per_unit: 1000.0, shadow_texel: 3.0 };
    let cards = || BlendMaterialSlot { is_cards: true, ..slot("leaf", 1) };
    let mut grass: serde_json::Value = serde_json::from_str(GRAPH).unwrap();
    grass["outputs"]["grass"] = serde_json::json!(1.0);
    let gaps_in = |folder: &str, graph: &str, air: Option<&ObjectAir>, slots: Vec<BlendMaterialSlot>| {
        let files = package_files(graph, vec![record("leaf", 1)]);
        let object = |slot| LinkedMeshInstance { mesh_asset: format!("Data/Objects/planets/flora/{folder}/x_lod4.blend"), ..instance(vec![slot]) };
        let bytes = write_scene_of(&PackageFiles::new(&files, None, None, None).with_object_air(air), &slots.into_iter().map(object).collect::<Vec<_>>());
        let (file, label) = (BlendFile::parse(&bytes).unwrap(), layout("bNode").offset("label"));
        let count = |name: &[u8]| file.blocks().filter(|block| block.sdna == starbreaker_blend::SDNA_IDX_BNODE && block.data[label..].starts_with(name)).count();
        let gaps = count(b"Shadow Gap\0");
        assert_eq!(count(b"Share, Side Of The Sun\0"), gaps, "the light goes with the gap");
        if gaps > 0 {
            assert_eq!(number(&bytes, "use_bump_map_correction"), Some(0));
        }
        (finished(&bytes).len(), gaps)
    };
    let gaps = |graph: &str, air: Option<&ObjectAir>, slots: Vec<BlendMaterialSlot>| gaps_in("tree", graph, air, slots);
    assert_eq!(gaps(GRAPH, Some(&air), vec![slot("leaf", 1)]), (1, 0));
    assert_eq!(gaps(GRAPH, Some(&air), vec![slot("leaf", 1), cards()]), (2, 1), "the leaves keep their own material");
    assert_eq!(gaps(GRAPH, None, vec![slot("leaf", 1), cards()]), (1, 0));
    assert_eq!(gaps_in("flower", GRAPH, Some(&air), vec![slot("leaf", 1), cards()]), (1, 0));
    assert_eq!(gaps(&grass.to_string(), Some(&air), vec![cards()]), (1, 0));
}
