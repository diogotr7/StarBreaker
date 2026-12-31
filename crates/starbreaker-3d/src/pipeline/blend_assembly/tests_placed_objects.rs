//! Tests of `placed_objects.rs`. The last one writes scenes with models of the game for
//! `tests/data/placed_objects_roundtrip.py`, which reads them back in Blender.

use std::path::PathBuf;

use glam::{DQuat, DVec3, EulerRot, Quat};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, Block, BlendFile};
use starbreaker_nodes::StarSurface;

use super::placed_objects::PlacedScene;
use super::*;
use crate::pipeline::{export_models, ExportKind, ModelLibrary};
use crate::planet::{ObjectKind, ObjectModel, PlacedObject, PlacedObjects};

/// A small star: the scene that needs no image but the sky.
fn scene<'a>(body: &'a str, radius: f64, placed: Option<PlacedScene<'a>>) -> PlanetScene<'a> {
    PlanetScene {
        package: body, body, radius, body_rotation: [0.0; 3], area: None,
        surface: BodySurface::Star(StarSurface { color: [0.3, 0.25, 0.2], strength: 1.0, image: None }),
        camera: Place::default(), lens_mm: 50.0, sensor_width_mm: 36.0, clip_start: 1.0, clip_end: 1.0e6, picture: [1280, 720],
        sky: "Data/x/sky.world.exr", sky_strength: 1.0, placed,
    }
}

fn model(geometry: &str) -> ObjectModel {
    ObjectModel { geometry: geometry.into(), material: None }
}

fn object(kind: ObjectKind, model: u32, x: f64) -> PlacedObject {
    PlacedObject { kind, model, position: DVec3::new(x, 0.0, 5000.0), rotation: Quat::from_rotation_z(1.0), size: 0.5 }
}

#[test]
fn each_kind_is_one_mesh_of_points_and_each_model_is_linked_one_time() {
    let library = ModelLibrary {
        blend: "Packages/kit/scene.blend".into(), models: vec![vec!["oak".into()], vec!["stone".into(), "moss".into()], vec!["fern".into()]],
    };
    let placed = PlacedObjects {
        models: ["oak.cgf", "stone.cgf", "fern.cgf"].map(model).to_vec(),
        objects: vec![object(ObjectKind::Tree, 0, 1.0), object(ObjectKind::Rock, 1, 2.0), object(ObjectKind::Tree, 0, 3.0)],
    };
    let place = Place { position: [1000.0, 2000.0, 3000.0], rotation: [0.25, 0.0, 0.5] };
    let on = PlacedScene { placed: &placed, library: &library, origin: DVec3::new(0.0, 0.0, 5000.0), place };
    let file = BlendFile::parse(&scene("ball", 5000.0, Some(on)).write().unwrap()).unwrap();

    // No plant, so no object for them. Each object is in the scene, with the camera last.
    let objects: Vec<_> = file.ids(b"OB").collect();
    assert_eq!(objects.iter().map(Block::id_name).collect::<Vec<_>>(), ["ball", "ball Rocks", "ball Trees", "Camera"]);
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
    assert_eq!(linked.iter().map(Block::id_name).collect::<Vec<_>>(), ["oak", "stone", "moss", "fern"]);
    let collections: Vec<_> = file.ids(b"GR").collect();
    assert_eq!(collections.iter().map(Block::id_name).collect::<Vec<_>>(), ["00000 oak", "00001 stone", "00002 fern", "ball Models"]);
    let entries = |collection: &Block, list: &str, entry: &str, field: &str| -> Vec<u64> {
        let entries = file.list(collection.data, layout("Collection").offset(list));
        entries.iter().map(|block| ptr_at(block.data, layout(entry).offset(field))).collect()
    };
    assert_eq!(entries(&collections[1], "gobject", "CollectionObject", "ob"), [linked[1].old_ptr, linked[2].old_ptr]);
    let children = entries(&collections[3], "children", "CollectionChild", "collection");
    assert_eq!(children, collections[..3].iter().map(|collection| collection.old_ptr).collect::<Vec<_>>());
    let master = file.block(ptr_at(file.ids(b"SC").next().unwrap().data, layout("Scene").offset("master_collection"))).unwrap();
    assert!(entries(&master, "children", "CollectionChild", "collection").is_empty(), "the models are not in the scene");
}

#[test]
fn a_list_that_does_not_fit_the_models_is_an_error() {
    let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["oak".into()]] };
    let refused = |models: &[&str], number: u32| {
        let placed = PlacedObjects { models: models.iter().map(|name| model(name)).collect(), objects: vec![object(ObjectKind::Tree, number, 0.0)] };
        let on = PlacedScene { placed: &placed, library: &library, origin: DVec3::ZERO, place: Place::default() };
        scene("ball", 5000.0, Some(on)).write().unwrap_err().to_string()
    };
    assert!(refused(&["oak.cgf"], 1).contains("model 1 of 1"));
    assert!(refused(&["oak.cgf", "fern.cgf"], 0).contains("1 models"));
}

/// The scenes: the name, the number of objects, and metres between two of them.
const SCENES: [(&str, u32, f64); 2] = [("placed few", 300, 5.0), ("placed many", 1_000_000, 2.6)];
/// Models of the game: two trees, two rocks, two plants. Test subjects, never production selectors.
const MODELS: [(ObjectKind, &str); 6] = [
    (ObjectKind::Tree, "flora/tree/picea_mariana_01/picea_mariana_01_a.cgf"),
    (ObjectKind::Tree, "flora/tree/populus_01/populus_01_mature_a.cgf"),
    (ObjectKind::Rock, "geology/angular_weathered_01/scatter/angular_weathered_01_bdr_a.cgf"),
    (ObjectKind::Rock, "geology/rock_02/rock_02_bld_a_0150.cgf"),
    (ObjectKind::Plant, "flora/grass/grass/grass_a.cgf"),
    (ObjectKind::Plant, "flora/grass/spinifex_01/spinifex_01_a.cgf"),
];
const RADIUS: f64 = 295_000.0;

/// Made-up places in a spiral around the north pole, on the sphere, each with another rotation and size.
fn spiral(count: u32, distance: f64) -> Vec<PlacedObject> {
    (0..count).map(|index| {
        let number = f64::from(index);
        let (sin, cos) = (number * 2.399_963).sin_cos();
        let from_axis = distance * (number / std::f64::consts::PI).sqrt();
        let model = [0, 1, 2, 3, 4, 5, 4, 5, 4, 5][index as usize % 10];
        PlacedObject {
            kind: MODELS[model].0,
            model: model as u32,
            position: DVec3::new(from_axis * cos, from_axis * sin, (RADIUS * RADIUS - from_axis * from_axis).sqrt()),
            rotation: Quat::from_euler(EulerRot::ZYX, index as f32 * 0.7, 0.1 * (index as f32 * 0.3).sin(), 0.1 * (index as f32 * 0.9).cos()),
            size: 0.75 + 0.5 * (index % 101) as f32 / 100.0,
        }
    }).collect()
}

/// Writes [`SCENES`] and what they must hold into the folder `STARBREAKER_PLACED_OUT`.
#[test]
#[ignore = "writes scenes for tests/data/placed_objects_roundtrip.py; needs Data.p4k (STARBREAKER_TEST_P4K) and STARBREAKER_PLACED_OUT"]
fn write_scenes_for_the_check_in_blender() {
    let folder = PathBuf::from(std::env::var_os("STARBREAKER_PLACED_OUT").expect("STARBREAKER_PLACED_OUT is a folder"));
    let p4k = MappedP4k::open(std::env::var_os("STARBREAKER_TEST_P4K").expect("STARBREAKER_TEST_P4K is Data.p4k")).unwrap();
    let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let put = |path: &str, bytes: &[u8]| {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };

    let models: Vec<ObjectModel> = MODELS.iter().map(|(_, path)| model(&format!("Objects/planets/{path}"))).collect();
    let options = ExportOptions {
        kind: ExportKind::Decomposed, format: crate::pipeline::ExportFormat::Blend, lod_level: 0, shader_graphs: true,
        decomposed_output_root: Some(folder.clone()), ..ExportOptions::default()
    };
    let (export, library) = export_models(&db, &p4k, "placed models", &models, &options).unwrap();
    export.files.iter().for_each(|file| put(&file.relative_path, &file.bytes));
    put("models.json", &serde_json::to_vec(&library.models).unwrap());

    let turn = DQuat::from_euler(EulerRot::ZYX, 0.4, -0.3, 0.2);
    let (z, y, x) = turn.to_euler(EulerRot::ZYX);
    let origin = DVec3::new(0.0, 0.0, RADIUS);
    let place = Place { position: (turn * origin).to_array(), rotation: [x, y, z] };
    for (name, count, distance) in SCENES {
        let placed = PlacedObjects { models: models.clone(), objects: spiral(count, distance) };
        let start = Instant::now();
        let on = PlacedScene { placed: &placed, library: &library, origin, place };
        let blend = PlanetScene { body_rotation: [x, y, z], ..scene(name, RADIUS, Some(on)) }.write().unwrap();
        println!("{name}: {count} objects, {} bytes, {:.2} s", blend.len(), start.elapsed().as_secs_f32());
        put(&format!("Packages/{name}/scene.blend"), &blend);
        // For each object 10 numbers of 64 bits: kind, model, then position, rotation (w, x, y, z) and size in the scene, in metres.
        let expected = placed.objects.iter().flat_map(|object| {
            let (position, rotation) = (turn * object.position, turn * object.rotation.as_dquat());
            let kind = ObjectKind::ALL.iter().position(|kind| *kind == object.kind).unwrap();
            [
                kind as f64, f64::from(object.model), position.x, position.y, position.z, rotation.w, rotation.x, rotation.y, rotation.z,
                f64::from(object.size),
            ]
        });
        put(&format!("Packages/{name}/expected.bin"), &expected.flat_map(f64::to_le_bytes).collect::<Vec<_>>());
    }
}
