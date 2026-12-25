//! Tests of the radar holograms of `scene.blend` (`holo_volumes`) and of the marks that keep the add-on from making them again (`handoff`).

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{f32_at, i16_at, ptr_at, BlendFile, Block};

use super::package_files::PackageFiles;
use super::tests_custom_normals::scene_instance;
use super::tests_scene_materials::{file, record, slot, text_with, GRAPH, SIDECAR, TEXTURES, VARIANT};
use super::*;

const CARD_GRAPH: &str = include_str!("../../../../starbreaker-nodes/tests/fixtures/card.json");
const CARD_VARIANT: &str = "0123456789abcdef";
const CARD_SIDECAR: &str = "Data/UI/card.materials.json";
const RADAR_IMAGE: &str = "Data/UI/radar.png";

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

/// An image of 200 by 100 pixels, as far as a reader of its size goes.
fn png() -> Vec<u8> {
    let size = [&13u32.to_be_bytes()[..], b"IHDR", &200u32.to_be_bytes(), &100u32.to_be_bytes(), &[8, 6, 0, 0, 0], &[0; 4]].concat();
    [b"\x89PNG\r\n\x1a\n", &size[..], &0u32.to_be_bytes(), b"IEND", &[0; 4]].concat()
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
    radar: Vec<Value>,
    cards: Vec<Value>,
    instances: Vec<LinkedMeshInstance>,
    with_image: bool,
    /// The export has the image on disk only, as the CLI does.
    streamed: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self { radar: Vec::new(), cards: vec![card_record()], instances: vec![dashboard()], with_image: true, streamed: false }
    }
}

impl Scene {
    fn write(self) -> Vec<u8> {
        let scene = json!({
            "root_entity": {"entity_name": "Ship", "palette_id": null},
            "children": [{"entity_name": "Dashboard", "ui_bindings": self.radar}],
            "interiors": [{"name": "cabin", "parent_entity_name": null}],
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
    assert_eq!(passes(&bytes), Some(json!({"holo_volumes": 1})));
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

/// A card that the exporter cannot make stays for the add-on, with the pass.
#[test]
fn a_card_that_cannot_be_written_leaves_the_pass_open() {
    let mut decal = card_record();
    decal["shader_family"] = json!("MeshDecal");
    let mut no_sidecar = radar();
    no_sidecar["holo_volume"]["card_material_sidecar"] = json!(null);
    let scene = || Scene { radar: vec![radar()], ..Scene::default() };
    for (what, scene) in [
        ("a decal", Scene { cards: vec![decal], ..scene() }),
        ("two materials", Scene { cards: vec![card_record(), card_record()], ..scene() }),
        ("no image", Scene { with_image: false, ..scene() }),
        ("no sidecar", Scene { radar: vec![radar(), no_sidecar], ..scene() }),
    ] {
        let bytes = scene.write();
        assert!(objects(&bytes, "holo_").is_empty(), "{what}");
        assert_eq!(passes(&bytes), None, "{what}");
        assert_eq!(BlendFile::parse(&bytes).unwrap().ids(b"NT").count(), 0, "{what}: no group with no user");
    }
}

/// The dashboard with a finished leather slot, so that the file has a mark.
fn upholstered() -> LinkedMeshInstance {
    LinkedMeshInstance { material_slots: vec![slot("leather", 1)], material_sidecar: Some(SIDECAR.into()), ..dashboard() }
}

/// No card, as in the add-on: another kind of display, no radius, no helper or two of them.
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
        assert_eq!(passes(&bytes), Some(json!({"holo_volumes": 1})), "nothing is left for the add-on");
    }
}

/// The add-on opens a file with no mark as an old one, so a file with no finished work has none.
#[test]
fn a_scene_with_nothing_finished_has_no_mark() {
    assert_eq!(passes(&Scene::default().write()), None);
    let bytes = Scene { instances: vec![upholstered()], ..Scene::default() }.write();
    assert_eq!(passes(&bytes), Some(json!({"holo_volumes": 1})), "a finished slot and no pass to do");
}
