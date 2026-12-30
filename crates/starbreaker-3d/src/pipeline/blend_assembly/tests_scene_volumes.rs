//! Tests of the fog volumes and the radar holograms of `scene.blend` (`fog_volumes`,
//! `holo_volumes`) and of their marks (`handoff`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{f32_at, i16_at, ptr_at, BlendFile, Block};

use super::package_files::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::tests_scene_state::{every_pass, png_of};
use super::tests_scene_materials::{file, finished, record, slot, text_with, GRAPH, SIDECAR, TEXTURES, VARIANT};
use super::*;

const CARD_GRAPH: &str = include_str!("../../../../starbreaker-nodes/tests/fixtures/card.json");
const CARD_VARIANT: &str = "0123456789abcdef";
const CARD_SIDECAR: &str = "Data/UI/card.materials.json";
const RADAR_IMAGE: &str = "Data/UI/radar.png";

fn fog(name: &str, volume_type: u32) -> Value {
    json!({
        "name": name, "entity_id": format!("id of {name}"), "position": [1.0, 2.0, 3.0], "rotation": [1.0, 0.0, 0.0, 0.0],
        "scale": [1.0, 1.0, 1.0],
        "params": {
            "active": true, "volumeType": volume_type, "size": {"x": 2.0, "y": 4.0, "z": 6.0}, "color": {"r": 0.25, "g": 0.5, "b": 1.0},
            "globalDensity": 1.0, "softEdges": 0.5, "densityOffset": 1.0, "densityNoiseOffset": 1.0, "rampEnd": 50.0,
        },
    })
}

fn radar() -> Value {
    json!({
        "helper_name": "Radar_Helper", "generated_image_path": RADAR_IMAGE, "default_state_is_off": true, "owner_visibility_tags": ["Vehicle"],
        "holo_volume": {
            "frame_type": "Sphere3D", "radius": 0.5, "position": [0.0, 0.0, 0.25], "orientation_deg": [-105.0, 0.0, 180.0],
            "card_material_sidecar": CARD_SIDECAR,
        },
    })
}

fn card_record() -> Value {
    let opacity = "PER_MATERIAL.MatDifColor.w * cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity";
    json!({
        "index": 0, "shader_family": "UIPlane", "activation_state": {"state": "active"}, "alpha_config": {"cull_back": false},
        "decoded_feature_flags": {"has_decal": false, "has_stencil_map": false, "has_parallax_occlusion_mapping": false},
        "shader_graph": {"variant_key": CARD_VARIANT, "values": {opacity: 0.75}, "textures": {}},
    })
}

/// An image of 200 by 100 pixels.
fn png() -> Vec<u8> {
    png_of(200, 100, |_| [255; 4])
}

/// One entity in the room `cabin`, with the helper of the radar and a leather seat.
fn dashboard() -> LinkedMeshInstance {
    let helper = LinkedSourceNode {
        name: "Radar_Helper".into(), parent_name: None, loc: [0.0; 3], quat: [1.0, 0.0, 0.0, 0.0], scale: [1.0; 3],
    };
    LinkedMeshInstance {
        entity_name: "Dashboard".into(), parent_empty_name: Some("interior_cabin_000".into()), is_interior: true, source_nodes: vec![helper],
        ..scene_instance()
    }
}

struct Scene {
    fog: Vec<Value>,
    radar: Vec<Value>,
    cards: Vec<Value>,
    instances: Vec<LinkedMeshInstance>,
    with_image: bool,
    /// The export has the image on disk only, as the CLI does.
    streamed: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self { fog: Vec::new(), radar: Vec::new(), cards: vec![card_record()], instances: vec![dashboard()], with_image: true, streamed: false }
    }
}

impl Scene {
    fn write(self) -> Vec<u8> {
        let scene = json!({
            "root_entity": {"entity_name": "Ship", "palette_id": null},
            "children": [{"entity_name": "Dashboard", "ui_bindings": self.radar}],
            "interiors": [{"name": "cabin", "parent_entity_name": null, "fog_volumes": self.fog}],
        });
        let mut files = vec![
            file("Packages/Ship/scene.json", scene.to_string()),
            file("Packages/Ship/palettes.json", json!({"palettes": []}).to_string()),
            file(SIDECAR, json!({"submaterials": [record("leather", 1)]}).to_string()),
            file(&format!("Data/ShaderGraphs/{VARIANT}.json"), GRAPH),
            file(CARD_SIDECAR, json!({"submaterials": self.cards}).to_string()),
            file(&format!("Data/ShaderGraphs/{CARD_VARIANT}.json"), CARD_GRAPH),
        ];
        files.extend(TEXTURES.map(|texture| file(&format!("Data/{texture}.png"), Vec::new())));
        if self.with_image {
            files.push(file(RADAR_IMAGE, if self.streamed { Vec::new() } else { png() }));
        }
        let root = tempfile::tempdir().unwrap();
        let mut streamed = HashSet::new();
        if self.streamed {
            let path = root.path().join(RADAR_IMAGE);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, png()).unwrap();
            streamed.insert(RADAR_IMAGE.to_string());
        }
        create_scene_blend_package_with_instances_and_decal_offsets(
            "Ship", "Ship", &self.instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
            Some(&PackageFiles::new(&files, None, None, None).with_streamed(&streamed, Some(root.path()))),
        )
        .unwrap()
    }
}

fn object<'a>(blend: &'a BlendFile, name: &str) -> Block<'a> {
    let names = || blend.ids(b"OB").map(|object| object.id_name().to_string()).collect::<Vec<_>>();
    blend.ids(b"OB").find(|object| object.id_name() == name).unwrap_or_else(|| panic!("no object {name} in {:?}", names()))
}

/// The names of the objects that start with `prefix`.
fn objects(bytes: &[u8], prefix: &str) -> Vec<String> {
    let blend = BlendFile::parse(bytes).unwrap();
    blend.ids(b"OB").map(|object| object.id_name().to_string()).filter(|name| name.starts_with(prefix)).collect()
}

fn floats(block: Block, field: &str) -> [f32; 3] {
    let at = layout("Object").offset(field);
    [0, 4, 8].map(|step| f32_at(block.data, at + step))
}

fn near(made: [f32; 3], wanted: [f32; 3]) -> bool {
    made.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// The name of the parent, and of the collection that has the object.
fn place(blend: &BlendFile, object: Block) -> (String, String) {
    let parent = blend.block(ptr_at(object.data, layout("Object").offset("parent"))).expect("the parent is in the file");
    let member = layout("CollectionObject").offset("ob");
    let has_it = |collection: &Block| {
        blend.list(collection.data, layout("Collection").offset("gobject")).iter().any(|entry| ptr_at(entry.data, member) == object.old_ptr)
    };
    let collections: Vec<_> = blend.ids(b"GR").filter(has_it).map(|collection| collection.id_name().to_string()).collect();
    assert_eq!(collections.len(), 1, "one collection has the object");
    (parent.id_name().to_string(), collections[0].clone())
}

/// The material of the first slot of the object's mesh.
fn material<'a>(blend: &'a BlendFile, object: Block) -> Block<'a> {
    let mesh = blend.block(ptr_at(object.data, layout("Object").offset("data"))).expect("the mesh is in the file");
    let slots = blend.block(ptr_at(mesh.data, layout("Mesh").offset("mat"))).expect("the mesh has slots");
    blend.block(ptr_at(slots.data, 0)).expect("the material is in the file")
}

fn passes(bytes: &[u8]) -> Option<Value> {
    text_with(bytes, "\"passes\"").map(|text| serde_json::from_str::<Value>(&text).unwrap()["passes"].clone())
}

fn hidden_from(object: Block) -> i16 {
    i16_at(object.data, layout("Object").offset("restrictflag"))
}

#[test]
fn a_fog_volume_is_a_finished_object_under_its_interior() {
    let bytes = Scene { fog: vec![fog("Mist", 0), fog("Mist", 1)], ..Scene::default() }.write();
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(objects(&bytes, "fog_"), ["fog_Mist", "fog_Mist.001"]);
    assert_eq!(finished(&bytes), ["SB Fog Volume Mist", "SB Fog Volume Mist.001"]);
    let volumes = [
        ("fog_Mist", "SB Fog Volume Mist", 512, [1.0, 2.0, 3.0]),
        ("fog_Mist.001", "SB Fog Volume Mist.001", 6, [1.0001, 2.0001, 3.0001]),
    ];
    for (name, material_name, faces, half) in volumes {
        let fog = object(&blend, name);
        assert_eq!(place(&blend, fog), ("interior_cabin_000".into(), "StarBreaker Ship Interior".into()));
        assert_eq!(material(&blend, fog).id_name(), material_name);
        // The engine's Y and Z in the empty's axes, and half of the size (the second one: `FOG_FACE_STEP`).
        assert!(near(floats(fog, "loc"), [1.0, -3.0, 2.0]) && near(floats(fog, "size"), half));
        assert!(near(floats(fog, "rot"), [std::f32::consts::FRAC_PI_2, 0.0, 0.0]));
        assert_eq!(hidden_from(fog), 304, "hidden from diffuse, glossy and shadow rays");
        let mesh = blend.block(ptr_at(fog.data, layout("Object").offset("data"))).unwrap();
        assert_eq!(starbreaker_blend::reader::i32_at(mesh.data, layout("Mesh").offset("totpoly")), faces);
    }
    assert!(text_with(&bytes, "0:id of Mist").is_some(), "the add-on finds the volume by its mark");
    assert_eq!(passes(&bytes), Some(every_pass()));

    let report: Value = serde_json::from_str(&text_with(&bytes, "\"lighting_mode\"").unwrap()).unwrap();
    assert_eq!((&report["built"], &report["lighting_mode"], &report["skipped"]), (&json!(2), &json!("realistic"), &json!({})));
    assert_eq!(report["volumes"][1], json!({
        "name": "Mist", "interior": "cabin", "skip": null, "shape": "box", "size": [2.0, 4.0, 6.0], "scale": [1.0, 1.0, 1.0],
        "density": 1.0, "color": [0.25, 0.5, 1.0], "medium": {"density": 0.1, "offset": 0.001, "inv_soft_edge": 2.0, "noise_offset": 1.0},
        "not_modelled": {"rampEnd": 50.0}, "object": "fog_Mist.001",
    }));
}

/// Cycles skips one of two faces at the same distance, so no two volumes can have a face in one
/// plane: not where two boxes touch, and not the tops of two equal boxes side by side (WOR-4181).
#[test]
fn no_two_fog_volumes_have_a_face_in_one_plane() {
    let at = |name: &str, x: f64, scale: f64| {
        let mut record = fog(name, 1);
        (record["position"], record["scale"]) = (json!([x, 0.0, 0.0]), json!([scale, scale, -scale]));
        record["params"]["size"] = json!({"x": 2.0 / scale, "y": 2.0 / scale, "z": 2.0 / scale});
        record
    };
    let mut skipped = at("Off", 0.0, 1.0);
    skipped["params"]["active"] = json!(false);
    let bytes = Scene { fog: vec![at("A", 0.0, 1.0), skipped, at("B", 2.0, 1.0), at("C", 4.0, 2.0)], ..Scene::default() }.write();
    let blend = BlendFile::parse(&bytes).unwrap();
    let placed = ["fog_A", "fog_B", "fog_C"].map(|name| (floats(object(&blend, name), "loc")[0], floats(object(&blend, name), "size")));
    // The sides that touch, and the tops, in metres. A skipped record has no number.
    for (number, (x, half)) in placed.into_iter().enumerate() {
        let wanted = 1.0 + 1e-4 * number as f32;
        assert!((x - 2.0 * number as f32).abs() < 1e-6 && half.iter().all(|edge| (edge.abs() - wanted).abs() < 1e-6), "{number}: {half:?}");
    }
}

#[test]
fn a_fog_record_that_cannot_be_drawn_is_skipped_with_its_reason() {
    let change = |field: &str, value: Value| {
        let mut record = fog(&format!("{field} {value}"), 1);
        record["params"][field] = value;
        record
    };
    let records = vec![
        change("active", json!(false)), change("volumeType", json!(7)), change("size", json!({"x": 0.0, "y": 1.0, "z": 1.0})),
        change("size", json!(null)), change("color", json!(null)), change("globalDensity", json!(null)), change("globalDensity", json!(0.0)),
        fog("Mist", 1),
    ];
    let bytes = Scene { fog: records, ..Scene::default() }.write();
    assert_eq!(objects(&bytes, "fog_"), ["fog_Mist"]);
    let report: Value = serde_json::from_str(&text_with(&bytes, "\"lighting_mode\"").unwrap()).unwrap();
    let reasons: Vec<_> = report["volumes"].as_array().unwrap().iter().map(|row| row["skip"].as_str().unwrap_or("built")).collect();
    assert_eq!(
        reasons,
        ["inactive", "volume_type_unknown:7", "zero_size", "size_missing", "color_missing", "density_missing", "zero_density", "built"]
    );

    let bytes = Scene { fog: vec![fog("Mist", 1)], instances: vec![scene_instance()], ..Scene::default() }.write();
    assert_eq!(objects(&bytes, "fog_"), Vec::<String>::new(), "the interior has no empty");
}

#[test]
fn a_radar_is_a_finished_card_at_its_helper() {
    let bytes = Scene { radar: vec![radar()], ..Scene::default() }.write();
    let blend = BlendFile::parse(&bytes).unwrap();
    let card = object(&blend, "holo_Radar_Helper");
    assert_eq!(place(&blend, card), ("HullMesh_0_Radar_Helper".into(), "StarBreaker Ship Interior".into()));
    assert!(near(floats(card, "loc"), [0.0, 0.0, 0.25]) && near(floats(card, "size"), [1.0; 3]));
    assert_eq!(hidden_from(card), 256, "hidden from shadow rays");

    let shown = material(&blend, card);
    assert_eq!(shown.id_name(), "SB Holo Volume Radar_Helper");
    let field = |name: &str| shown.data[layout("Material").offset(name)];
    assert_eq!((field("surface_render_method"), field("blend_method"), field("blend_flag")), (1, 5, 64));
    let groups: Vec<_> = blend.ids(b"NT").map(|group| group.id_name().to_string()).collect();
    assert!(groups.contains(&"SB Test 01234567 Radar_Helper".to_string()), "{groups:?}");
    assert_eq!(blend.ids(b"IM").map(|image| image.id_name().to_string()).collect::<Vec<_>>(), ["radar.png"]);

    assert_eq!(text_with(&bytes, "|holo:"), Some(format!("{CARD_SIDECAR}|holo:Radar_Helper")));
    assert_eq!(text_with(&bytes, "exporter:").as_deref(), Some("exporter:1"));
    assert_eq!(passes(&bytes), Some(every_pass()));
    assert!(text_with(&bytes, "\"translated\": 1}").is_some(), "the card is in the count of the materials");
    for mark in ["starbreaker_holo_volume_id", "starbreaker_ui_default_state_is_off", "starbreaker_ui_pilot_view_only"] {
        assert!(bytes.windows(mark.len()).any(|part| part == mark.as_bytes()), "{mark}");
    }
}

/// The width of the card is two times the radius. Its height comes from the shape of the image.
#[test]
fn a_card_has_the_shape_of_its_image() {
    for streamed in [false, true] {
        let bytes = Scene { radar: vec![radar()], streamed, ..Scene::default() }.write();
        let blend = BlendFile::parse(&bytes).unwrap();
        let corner = [-0.5f32, -0.25, 0.0].map(f32::to_le_bytes).concat();
        assert!(blend.blocks().any(|block| block.data.len() == 48 && block.data.starts_with(&corner)), "streamed: {streamed}");
    }
}

/// The other radar keeps its card, and the pass stays open (WOR-4285).
#[test]
fn a_card_that_cannot_be_written_costs_only_itself() {
    let broken = |field: &str, value: Value| {
        let mut radar = radar();
        *radar.pointer_mut(field).unwrap() = value;
        radar
    };
    for (what, broken) in [
        ("no sidecar", broken("/holo_volume/card_material_sidecar", Value::Null)),
        ("no image", broken("/generated_image_path", json!("Data/UI/missing.png"))),
        ("no number", broken("/holo_volume/radius", json!("wide"))),
    ] {
        let (bytes, warnings) = crate::test_log::warnings_of(|| Scene { radar: vec![broken, radar()], ..Scene::default() }.write());
        assert_eq!(objects(&bytes, "holo_"), ["holo_Radar_Helper"], "{what}");
        assert_eq!(passes(&bytes).unwrap().get("holo_volumes"), None, "{what}");
        assert!(warnings.iter().any(|warning| warning.contains("hologram") && warning.contains("Radar_Helper")), "{what}: {warnings:?}");
    }
}

/// When the exporter cannot make a card, the pass stays open.
#[test]
fn a_card_that_cannot_be_written_leaves_the_pass_open() {
    let mut decal = card_record();
    decal["shader_family"] = json!("MeshDecal");
    let mut no_sidecar = radar();
    no_sidecar["holo_volume"]["card_material_sidecar"] = json!(null);
    let scene = || Scene { fog: vec![fog("Mist", 0)], radar: vec![radar()], ..Scene::default() };
    for (what, scene) in [
        ("a decal", Scene { cards: vec![decal], ..scene() }),
        ("two materials", Scene { cards: vec![card_record(), card_record()], ..scene() }),
        ("no image", Scene { with_image: false, ..scene() }),
        ("no sidecar", Scene { radar: vec![no_sidecar], ..scene() }),
    ] {
        let bytes = scene.write();
        assert!(objects(&bytes, "holo_").is_empty(), "{what}");
        let mut others = every_pass();
        others.as_object_mut().unwrap().remove("holo_volumes");
        assert_eq!(passes(&bytes), Some(others), "{what}");
        assert_eq!(BlendFile::parse(&bytes).unwrap().ids(b"NT").count(), 0, "{what}: no group with no user");
    }
}

/// The dashboard with a finished leather slot, so that the file has a mark.
fn upholstered() -> LinkedMeshInstance {
    LinkedMeshInstance { material_slots: vec![slot("leather", 1)], material_sidecar: Some(SIDECAR.into()), ..dashboard() }
}

/// No card: another kind of display, no radius, no helper or two of them.
#[test]
fn a_binding_that_is_no_hologram_gives_no_card() {
    let change = |path: &str, value: Value| {
        let mut radar = radar();
        *radar.pointer_mut(path).unwrap() = value;
        Scene { radar: vec![radar], instances: vec![upholstered()], ..Scene::default() }
    };
    let two = Scene { instances: vec![upholstered(), LinkedMeshInstance { name: "Second".into(), scene_instance_id: 1, ..dashboard() }], ..change("/helper_name", json!("Radar_Helper")) };
    for scene in [
        change("/holo_volume/frame_type", json!("Ellipse2DRTT")),
        change("/holo_volume/radius", json!(0.0)),
        change("/helper_name", json!("Another_Helper")),
        two,
    ] {
        let bytes = scene.write();
        assert!(objects(&bytes, "holo_").is_empty());
        assert_eq!(passes(&bytes), Some(every_pass()), "nothing is left for the add-on");
    }
}

/// The passes that need no material are finished also in a scene with none.
#[test]
fn a_scene_with_no_finished_material_has_its_passes() {
    let bytes = Scene::default().write();
    assert_eq!(passes(&bytes), Some(every_pass()));
    assert_eq!(text_with(&bytes, "\"translated\""), None, "no material to report");
    let bytes = Scene { instances: vec![upholstered()], ..Scene::default() }.write();
    assert_eq!(passes(&bytes), Some(every_pass()), "a finished slot and no pass to do");
}
