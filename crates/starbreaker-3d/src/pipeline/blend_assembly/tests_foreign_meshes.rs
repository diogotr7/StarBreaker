//! Tests of the relief pass over other objects in `scene.blend` (`foreign_hosts`, `foreign_meshes`): the new
//! mesh, its slots and its properties, read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{i16_at, i32_at, ptr_at, Block, BlendFile};

use super::tests_relief_hosts::relief;
use super::tests_scene_materials::{file, finished, instance, package_files, palette_graph, record, slot, text_with, write_scene, GRAPH};
use super::tests_scene_state::passes;
use super::*;
use crate::types::SubMesh;

const HULL: &str = "Data/Objects/hull.blend";
const DECAL: &str = "Data/Objects/decal.blend";
const CARD: &str = "Data/Objects/card.blend";

/// A square from `low` to `high` at this height that looks up.
pub(super) fn square(low: f32, high: f32, height: f32) -> Mesh {
    let mut mesh = Mesh::empty();
    mesh.positions = vec![[low, low, height], [high, low, height], [high, high, height], [low, high, height]];
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    mesh.uvs = Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    mesh.submeshes = vec![SubMesh {
        zone: None, material_name: Some("own".into()), material_id: 0, source_material_id: None, first_index: 0, num_indices: 6,
        first_vertex: 0, num_vertices: 4, node_parent_index: 0,
    }];
    mesh
}

pub(super) fn object(id: usize, name: &str, asset: &str, material: BlendMaterialSlot) -> LinkedMeshInstance {
    LinkedMeshInstance {
        scene_instance_id: id, name: name.into(), source_object_name: name.into(), mesh_name: name.into(),
        mesh_asset: asset.into(), blend_path: format!("//../../{asset}"), ..instance(vec![material])
    }
}

/// A hull with this record, a relief decal just above it in another object, and more files.
fn scene_on(graph: &str, hull: Value, more: Vec<ExportedFile>) -> Vec<u8> {
    let mut files = package_files(graph, vec![hull, relief()]);
    for (path, name, mesh) in [(HULL, "Hull", square(-1.0, 2.0, 0.0)), (DECAL, "Decal", square(0.0, 1.0, 0.0005))] {
        files.push(file(path, mesh_to_blend(name, &mesh, &None, None, None, &[], &[]).unwrap()));
    }
    files.retain(|file| more.iter().all(|new| new.relative_path != file.relative_path));
    files.extend(more);
    write_scene(&files, &[object(0, "Hull", HULL, slot("hull", 1)), object(1, "Decal", DECAL, slot("relief", 2))], None)
}

pub(super) fn solid() -> Value {
    let mut hull = record("hull", 1);
    hull["shader_family"] = json!("HardSurface");
    hull
}

fn object_named<'a>(blend: &'a BlendFile, name: &str) -> Block<'a> {
    blend.ids(b"OB").find(|object| object.id_name() == name && i16_at(object.data, 416) == 1).expect("the object")
}

/// The mesh of the decal, and the name of the material of each of its slots.
fn decal_mesh(bytes: &[u8]) -> (StoredMesh, Vec<Option<String>>) {
    mesh_of(bytes, "Decal")
}

fn mesh_of(bytes: &[u8], object: &str) -> (StoredMesh, Vec<Option<String>>) {
    let blend = BlendFile::parse(bytes).unwrap();
    let field = |name: &str| layout("Object").offset(name);
    let object = object_named(&blend, object);
    let mesh = blend.block(ptr_at(object.data, field("data"))).unwrap();
    let stored = StoredMesh::read(&blend, mesh.id_name()).unwrap();
    let pointers = blend.ptr_array(ptr_at(object.data, field("mat")));
    let links = blend.block(ptr_at(object.data, field("matbits"))).unwrap().data;
    assert_eq!(i32_at(object.data, field("totcol")) as usize, stored.materials.len());
    let slots = pointers.iter().zip(links).zip(&stored.materials).map(|((own, is_own), of_mesh)| match is_own {
        0 => of_mesh.clone(),
        _ => blend.block(*own).map(|material| material.id_name().to_string()),
    });
    let slots = slots.collect();
    (stored, slots)
}

#[test]
fn a_relief_over_another_object_draws_in_a_copy_of_that_surface() {
    let bytes = scene_on(GRAPH, solid(), Vec::new());
    let (mesh, slots) = decal_mesh(&bytes);
    let copy = slots[1].as_deref().unwrap();
    assert!(slots[0].as_deref() == Some("seat:relief") && copy.starts_with("seat:relief__host_relief_"), "{slots:?}");
    assert_eq!(mesh.materials[0].as_deref(), Some("Decal_mtl_own_00"), "the material of the linked mesh stays in its slot");
    let arrays = &mesh.mesh.arrays;
    assert!(!arrays.material_index.is_empty() && arrays.material_index.iter().all(|slot| *slot == 1), "{:?}", arrays.material_index);
    assert_eq!(mesh.int_properties, [("starbreaker_decal_foreign_host_slots".to_string(), IdPropValue::IntArray(vec![1]))]);
    assert!(mesh.mesh.corner_layer("starbreaker_decal_host_uv").is_some(), "{:?}", mesh.mesh.corner_names);

    assert_eq!(passes(&bytes)["pom_foreign_hosts"], 1);
    assert!(finished(&bytes).iter().any(|name| name == copy));
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(blend.ids(b"ME").count(), 1, "the hull keeps its linked mesh");
}

/// A change of the outfit can take the host of a decal away, so the source meshes stay.
#[test]
fn a_character_keeps_the_mesh_before_the_pass() {
    for is_character in [true, false] {
        let mut manifest = json!({"root_entity": {"palette_id": null}});
        if is_character {
            manifest["root_entity"]["character"] = json!({"source": "chf"});
        }
        let bytes = scene_on(GRAPH, solid(), vec![file("Packages/Seat/scene.json", manifest.to_string())]);
        assert_eq!(passes(&bytes)["pom_foreign_hosts"], 1);
        let blend = BlendFile::parse(&bytes).unwrap();
        let [_, mesh] = decal_properties(&blend);
        assert_eq!(mesh.get("starbreaker_source_mesh").map(Block::id_name), is_character.then_some("Decal"));
        assert_eq!(mesh.contains_key("starbreaker_source_mesh_shape"), is_character);
        let names = property_names(&blend, ptr_at(root(&blend).data, starbreaker_blend::ID_PROPERTIES_OFFSET));
        assert!(names.iter().any(|name| name == "starbreaker_ready"), "{names:?}");
        assert_eq!(names.iter().any(|name| name == "starbreaker_keep_source_meshes"), is_character, "{names:?}");
    }
}

fn property_names(blend: &BlendFile, group: u64) -> Vec<String> {
    let field = |name: &str| layout("IDProperty").offset(name);
    let properties = blend.list(blend.block(group).unwrap().data, field("data.group"));
    properties.iter().map(|property| starbreaker_blend::reader::cstr(property.data, field("name"), 64).to_string()).collect()
}

/// The package root: the first object of the file with properties and no parent.
fn root<'a>(blend: &'a BlendFile) -> Block<'a> {
    let is_root = |object: &Block| ptr_at(object.data, layout("Object").offset("parent")) == 0 && ptr_at(object.data, starbreaker_blend::ID_PROPERTIES_OFFSET) != 0;
    blend.ids(b"OB").find(is_root).expect("the package root")
}

/// A glow card: an `Illum` that glows and blends, so no decal can draw in a copy of it.
fn card() -> Value {
    let mut card = record("card", 3);
    card["emissive"] = json!({"color": [1.0, 1.0, 1.0], "strength": 4.0});
    card["authored_attributes"] = json!([{"name": "Opacity", "value": "0.5"}]);
    card
}

/// The hull is too far below for the decal, and the card is just below it.
#[test]
fn a_relief_over_a_glow_card_draws_nothing() {
    let mut files = package_files(GRAPH, vec![solid(), relief(), card()]);
    for (path, name, mesh) in [
        (HULL, "Hull", square(-1.0, 2.0, -0.01)), (CARD, "Card", square(-1.0, 2.0, 0.0)), (DECAL, "Decal", square(0.0, 1.0, 0.0005)),
    ] {
        files.push(file(path, mesh_to_blend(name, &mesh, &None, None, None, &[], &[]).unwrap()));
    }
    let objects = [
        object(0, "Hull", HULL, slot("hull", 1)), object(1, "Card", CARD, slot("card", 3)), object(2, "Decal", DECAL, slot("relief", 2)),
    ];
    let bytes = write_scene(&files, &objects, None);
    let (_, slots) = decal_mesh(&bytes);
    assert_eq!(slots.last().unwrap().as_deref(), Some("seat:relief__host_over_light"));
    assert_eq!(text_with(&bytes, "relief_pom_clear_v1").as_deref(), Some("relief_pom_clear_v1"));
}

/// The hull is under the relief in the paint `blue`, and the ship in the export has another colour.
/// `red_hull`: the record of the hull in the paint `red`.
fn painted_scene(red_hull: Value) -> Vec<u8> {
    const RED: &str = "Data/Objects/hull_red.materials.json";
    let paint = |id: &str, sidecar: Value| json!({"palette_id": id, "equipped": false, "parts": [], "exterior_material_sidecar": sidecar});
    let palette = |id: &str, blue: f64| json!({"id": id, "primary": [0.0, 0.25, blue]});
    let neutral = json!({"id": "palette/neutral", "role": "no_palette_default", "primary": [0.5, 0.5, 0.5]});
    let more = vec![
        file("Packages/Seat/palettes.json", json!({"palettes": [palette("palette/blue", 1.0), palette("palette/red", 0.0), neutral]}).to_string()),
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint("palette/blue", Value::Null), paint("palette/red", json!(RED))]}).to_string()),
        file("Packages/Seat/scene.json", json!({"root_entity": {"mesh_asset": HULL, "palette_id": null}, "children": [{"mesh_asset": DECAL}]}).to_string()),
        file(RED, json!({"normalized_export_relative_path": RED, "submaterials": [red_hull]}).to_string()),
    ];
    scene_on(&palette_graph(), solid(), more)
}

/// The properties of the decal object, and those of its mesh.
fn decal_properties(blend: &BlendFile) -> [HashMap<String, Block<'_>>; 2] {
    let object = object_named(blend, "Decal");
    let mesh = blend.block(ptr_at(object.data, layout("Object").offset("data"))).unwrap();
    [object, mesh].map(|block| pointer_properties(blend, &block))
}

/// The data of each custom property of a datablock that has a block of its own: a text, a list, another datablock.
pub(super) fn pointer_properties<'a>(blend: &'a BlendFile, of: &Block) -> HashMap<String, Block<'a>> {
    let field = |name: &str| layout("IDProperty").offset(name);
    let root = blend.block(ptr_at(of.data, starbreaker_blend::ID_PROPERTIES_OFFSET)).unwrap();
    let named = |property: Block<'a>| {
        let data = blend.block(ptr_at(property.data, field("data.pointer")))?;
        Some((starbreaker_blend::reader::cstr(property.data, field("name"), 64).to_string(), data))
    };
    blend.list(root.data, field("data.group")).into_iter().filter_map(named).collect()
}

pub(super) fn numbers(block: &Block) -> Vec<i32> {
    (0..block.data.len() / 4).map(|place| i32_at(block.data, 4 * place)).collect()
}

/// The object of the decal changes only by its host: its rows have the copy of the hull in each paint.
#[test]
fn paints_with_the_same_cuts_share_the_mesh_and_each_has_its_material() {
    let mut red_hull = solid();
    red_hull["blender_material_name"] = json!("seat:red hull");
    let bytes = painted_scene(red_hull);
    let header: Value = serde_json::from_str(&text_with(&bytes, "\"paints\"").expect("a paint table")).unwrap();
    assert_eq!((&header["hosts"], &header["slots"]), (&json!(true), &json!(3)));
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(blend.ids(b"ME").count(), 1, "one mesh for the three paints");
    let [object, mesh] = decal_properties(&blend);
    assert_eq!(numbers(&object["starbreaker_paint_meshes"]), [0, 0, 0]);
    assert!(object["starbreaker_paint_mesh_0"].id_name() == "Decal" && !object.contains_key("starbreaker_paint_mesh_1"));
    let rows = [0, 1, 2].map(|paint| numbers(&object[&format!("starbreaker_paint_slots_{paint}")]));
    assert!(rows.iter().all(|row| row.len() == 2 && row[0] == -3 && row[1] >= 0), "no paint changes the own slot: {rows:?}");
    assert!(rows[0][1] != rows[1][1] && rows[1][1] != rows[2][1] && rows[0][1] != rows[2][1], "{rows:?}");
    // For a mesh that the user edited (`runtime/source_mesh.py`).
    let source = &mesh["starbreaker_source_mesh"];
    assert_eq!((&source.code[..2], source.id_name()), (&b"ID"[..], "Decal"), "a linked mesh");
    assert_eq!(mesh["starbreaker_source_mesh_shape"].data.len(), 41, "a SHA-1");
}

/// In the paint `red` the hull is no surface that a decal can draw on: the decal keeps its linked mesh.
#[test]
fn a_paint_with_another_result_has_another_mesh() {
    let mut glass = solid();
    glass["shader_family"] = json!("GlassPBR");
    let bytes = painted_scene(glass);
    let blend = BlendFile::parse(&bytes).unwrap();
    let [object, _] = decal_properties(&blend);
    assert_eq!(numbers(&object["starbreaker_paint_meshes"]), [0, 0, 1]);
    let kinds = [0, 1].map(|place| object[&format!("starbreaker_paint_mesh_{place}")].code[..2].to_vec());
    assert_eq!(kinds, [b"ME".to_vec(), b"ID".to_vec()], "the new mesh and the linked one");
    let lengths = [0, 1, 2].map(|paint| numbers(&object[&format!("starbreaker_paint_slots_{paint}")]).len());
    assert_eq!(lengths, [2, 2, 1]);
}

/// A second hull with a decal over it, away from the first pair. Each case leaves one slot of the first pair, or of
/// `Panel`, open (WOR-4285).
#[test]
fn a_slot_that_is_not_finished_costs_only_its_own_decal() {
    let open = |mut record: Value| {
        record["record_key"] = json!("");
        record
    };
    let named = |mut record: Value, name: &str, id: u32| {
        record["index"] = json!(id);
        record["blender_material_name"] = json!(format!("seat:{name}"));
        record["record_key"] = json!(format!("key {name}"));
        record
    };
    let (other_hull, other_decal) = (named(solid(), "other hull", 3), named(relief(), "other relief", 4));
    // The decal of `Panel` has its host in its own object.
    let split = BlendMaterialSlot { host_slot: Some(0), ..slot("other relief", 4) };
    let panel = |id: u32| (LinkedMeshInstance { material_slots: vec![slot("hull", id), split.clone()], ..object(4, "Panel", "Data/Objects/panel.blend", slot("hull", id)) }, square(20.0, 21.0, 0.0));
    // A second object with the materials of `Decal`, over the same hull.
    let twin = (object(4, "Decal3", "Data/Objects/decal3.blend", slot("relief", 2)), square(-0.9, -0.1, 0.0005));
    let cases = [
        ("the host in another object", open(solid()), relief(), None, "Decal", "seat:hull"),
        ("the host of two objects", open(solid()), relief(), Some(twin), "Decal3", "seat:hull"),
        ("the relief", solid(), open(relief()), None, "", "seat:relief"),
        ("the host in its object", open(solid()), other_decal.clone(), Some(panel(1)), "Panel", "hull"),
    ];
    for (what, hull, decal, more, left, reason) in cases {
        let mut files = package_files(GRAPH, vec![hull, decal, other_hull.clone(), other_decal.clone()]);
        let (more, more_mesh): (Vec<_>, Vec<_>) = more.into_iter().unzip();
        let mut objects = vec![
            object(0, "Hull", HULL, slot("hull", 1)), object(1, "Decal", DECAL, slot("relief", 2)),
            object(2, "Hull2", "Data/Objects/hull2.blend", slot("other hull", 3)), object(3, "Decal2", "Data/Objects/decal2.blend", slot("other relief", 4)),
        ];
        objects.extend(more);
        for (object, mesh) in objects.iter().zip([square(-1.0, 2.0, 0.0), square(0.0, 1.0, 0.0005), square(9.0, 12.0, 0.0), square(10.0, 11.0, 0.0005)].into_iter().chain(more_mesh)) {
            files.push(file(&object.mesh_asset, mesh_to_blend(&object.name, &mesh, &None, None, None, &[], &[]).unwrap()));
        }
        let (bytes, warnings) = crate::test_log::warnings_of(|| write_scene(&files, &objects, None));
        let (_, slots) = mesh_of(&bytes, "Decal2");
        assert!(slots.len() == 2 && slots[1].as_deref().unwrap().starts_with("seat:other relief__host_relief_"), "{what}: {slots:?}");
        if left.starts_with("Decal") {
            let blend = BlendFile::parse(&bytes).unwrap();
            let mesh = blend.block(ptr_at(object_named(&blend, left).data, layout("Object").offset("data"))).unwrap();
            assert_eq!(&mesh.code[..2], b"ID", "{what}: it keeps its linked mesh");
        }
        // The two passes that draw on the result lost nothing.
        let passes = passes(&bytes);
        assert_eq!((passes.get("pom_foreign_hosts"), &passes["projected_decals"], &passes["raised_sheets"]), (None, &json!(1), &json!(1)), "{what}");
        assert!(warnings.iter().any(|warning| warning.contains("relief over other objects") && warning.contains(left) && warning.contains(reason)), "{what}: {warnings:?}");
    }
}

/// The hull of the paint `red` is not finished, so the decal has no host there. The other paints have their hosts
/// (WOR-4285), and the add-on refuses the paint `red`: the hull has a slot that is not finished.
#[test]
fn a_paint_that_the_exporter_cannot_finish_costs_only_its_own_hosts() {
    let mut open = solid();
    open["record_key"] = json!("");
    let bytes = painted_scene(open);
    let header: Value = serde_json::from_str(&text_with(&bytes, "\"paints\"").unwrap()).unwrap();
    assert_eq!(header["hosts"], json!(true));
    assert_eq!(passes(&bytes).get("pom_foreign_hosts"), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let [object, mesh] = decal_properties(&blend);
    assert_eq!(numbers(&object["starbreaker_paint_meshes"]), [0, 0, 1], "the linked mesh in the paint `red`");
    assert!(mesh.contains_key("starbreaker_source_mesh"));
    let hull = pointer_properties(&blend, &object_named(&blend, "Hull"));
    assert_eq!(numbers(&hull["starbreaker_paint_slots_2"]), [-2]);
}
