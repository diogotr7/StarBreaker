//! Tests of the projected decals of `scene.blend` (`projected_decals`, `projected_decal_objects`): the
//! empty, the decal mesh, its object and its material, read back from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{cstr, f32_at, i16_at, ptr_at, Block, BlendFile};

use super::tests_rig::{bones, clip};
use super::tests_scene_materials::{file, finished, instance, package_files, record, slot, text_with, GRAPH};
use super::tests_scene_state::passes;
use super::*;
use crate::types::SubMesh;

pub(super) const HULL: &str = "Data/Objects/hull.blend";
const DECAL_SIDECAR: &str = "Data/Materials/scratch.materials.json";

pub(super) fn projector(offset: u32, half_extent: Value) -> Value {
    json!({
        "source_soc": "ship/cabin.soc", "source_chunk_id": 3, "source_to_container_transform": [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]],
        "projection_box": {"half_extent": half_extent, "evidence": "direct"}, "material_sidecar": DECAL_SIDECAR, "refusals": ["projector_draw_order_unproved"],
        "authored": {"record_offset": offset, "position": [0.0, 0.0, 0.0], "rotation_xyzw": [0.0, 0.0, 0.0, 1.0], "material_path": "scratch"},
    })
}

fn decal_record() -> Value {
    json!({
        "index": 0, "shader": "Decal", "shader_family": "Decal",
        "authored_attributes": [
            {"name": "StringGenMask", "value": ""}, {"name": "Diffuse", "value": "1,1,1"}, {"name": "Specular", "value": "0.04"},
            {"name": "Opacity", "value": "1"}, {"name": "Shininess", "value": "255"}],
        "declared_param_defaults": {
            "AlphaFalloff": [4.0], "AngleFadeThreshold": [0.5], "ColorBlendFactor": [1.0], "NormalBlendFactor": [1.0], "GlossySpecularBlendFactor": [1.0],
            "AlbedoBlendMode": [0.0], "NormalBlendMode": [0.0], "SpecGlossBlendMode": [0.0], "ObjectTypeCullMask": [0.0], "IndoorCull": [0.0]},
        "texture_slots": [{"role": "base_color", "export_path": "Data/Colour.png"}],
    })
}

/// The material sidecar of [`projector`].
pub(super) fn decal_file() -> ExportedFile {
    file(DECAL_SIDECAR, json!({"submaterials": [decal_record()]}).to_string())
}

/// A room with one square hull of this record, 3 m wide around the point of the projectors.
fn room(hull: Value, projectors: Vec<Value>, has_normals: bool) -> Vec<u8> {
    room_with(hull, projectors, has_normals, &[], Vec::new())
}

/// As [`room`], with lamps. `records`: what `scene.json` says of them.
pub(super) fn room_with(hull: Value, projectors: Vec<Value>, has_normals: bool, lamps: &[ExtractedLight], records: Vec<Value>) -> Vec<u8> {
    room_in(json!({"palette_id": null}), hull, projectors, has_normals, lamps, records, Vec::new())
}

/// As [`room_with`], with this root entity and `more` files.
pub(super) fn room_in(
    root: Value, hull: Value, projectors: Vec<Value>, has_normals: bool, lamps: &[ExtractedLight], records: Vec<Value>, more: Vec<ExportedFile>,
) -> Vec<u8> {
    room_lifted(root, hull, projectors, has_normals, lamps, records, more, None, &paint_lifts::PaintLifts::default())
}

/// As [`room_in`], with the vertex groups of the hull and the decal offsets of the other paints.
#[allow(clippy::too_many_arguments)]
pub(super) fn room_lifted(
    root: Value, hull: Value, projectors: Vec<Value>, has_normals: bool, lamps: &[ExtractedLight], records: Vec<Value>, more: Vec<ExportedFile>,
    groups: Option<&Vec<VertexGroup>>, lifts: &paint_lifts::PaintLifts,
) -> Vec<u8> {
    room_of(None, root, hull, projectors, has_normals, lamps, records, more, groups, lifts, None)
}

/// As [`room_with`], with the object `Wall` that names no material file. It has the mesh and the place of the hull.
pub(super) fn room_with_wall(hull: Value, projectors: Vec<Value>, lamps: &[ExtractedLight], records: Vec<Value>) -> Vec<u8> {
    room_of(None, json!({"palette_id": null}), hull, projectors, true, lamps, records, Vec::new(), None, &paint_lifts::PaintLifts::default(), Some(None))
}

/// `clips`: the hull is on an armature that these move. `wall`: `None` for no wall, `Some(None)` for the one of
/// [`room_with_wall`], else one with this record, which has the ID 2.
#[allow(clippy::too_many_arguments)]
fn room_of(
    clips: Option<&[crate::clip::Clip]>, root: Value, hull: Value, projectors: Vec<Value>, has_normals: bool, lamps: &[ExtractedLight],
    records: Vec<Value>, more: Vec<ExportedFile>, groups: Option<&Vec<VertexGroup>>, lifts: &paint_lifts::PaintLifts, wall: Option<Option<Value>>,
) -> Vec<u8> {
    let mut mesh = Mesh::empty();
    mesh.positions = vec![[-1.5, -1.5, 0.0], [1.5, -1.5, 0.0], [1.5, 1.5, 0.0], [-1.5, 1.5, 0.0]];
    mesh.normals = has_normals.then(|| vec![[0.0, 0.0, 1.0]; 4]);
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    mesh.uvs = Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    mesh.submeshes = vec![SubMesh {
        zone: None, material_name: Some("own".into()), material_id: 0, source_material_id: None, first_index: 0, num_indices: 6,
        first_vertex: 0, num_vertices: 4, node_parent_index: 0,
    }];
    let mut files = package_files(GRAPH, std::iter::once(hull).chain(wall.clone().flatten()).collect());
    let scene = json!({"root_entity": root, "interiors": [{"name": "cabin", "parent_entity_name": null, "projectors": projectors, "lights": records}]});
    files.retain(|file| file.relative_path != "Packages/Seat/scene.json");
    files.extend([
        file("Packages/Seat/scene.json", scene.to_string()),
        decal_file(),
        file(HULL, mesh_to_blend("Hull", &mesh, &None, None, groups, &[], &[]).unwrap()),
    ]);
    files.extend(more);
    let hull = LinkedMeshInstance {
        name: "Hull".into(), source_object_name: "Hull".into(), mesh_name: "Hull".into(), mesh_asset: HULL.into(), blend_path: format!("//../../{HULL}"),
        parent_empty_name: Some("interior_cabin_000".into()), is_interior: true, instance_glow: Some(r#"{"active": [1.0, 0.5, 0.0]}"#.into()),
        ..instance(vec![slot("hull", 1)])
    };
    let wall = wall.map(|record| LinkedMeshInstance {
        name: "Wall".into(), material_sidecar: record.as_ref().and(hull.material_sidecar.clone()),
        material_slots: vec![slot("wall", if record.is_some() { 2 } else { 1 })], ..hull.clone()
    });
    let objects: Vec<_> = std::iter::once(hull).chain(wall).collect();
    let refs = if has_normals { HashSet::from([(HULL.to_ascii_lowercase(), "Hull".to_string())]) } else { HashSet::new() };
    let key = HULL.to_ascii_lowercase();
    let (root_bones, bones_by_asset) = (bones(), HashMap::new());
    let skin_joints = HashMap::from([(key.clone(), vec!["root".to_string()])]);
    let vertex_counts = HashMap::from([((key, "Hull".to_string()), 4)]);
    let rig = clips.map(|clips| SceneRig { root_bones: &root_bones, bones_by_asset: &bones_by_asset, skin_joints: &skin_joints, vertex_counts: &vertex_counts, clips });
    create_scene_blend_and_materials(
        Vec::new(),
        "Seat", "Seat", &objects, lamps, &HashMap::new(), &HashSet::new(), lifts, &paint_splits::PaintSplits::default(), &refs, &DecalLifts::of_hull(LARGE_HULL_DECAL_LIFT), rig.as_ref(),
        Some(&package_files::PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
    .0
}

pub(super) fn object<'a>(blend: &'a BlendFile, name: &str) -> Block<'a> {
    let names: Vec<_> = blend.ids(b"OB").map(|object| object.id_name().to_string()).collect();
    blend.ids(b"OB").find(|object| object.id_name() == name).unwrap_or_else(|| panic!("no {name} in {names:?}"))
}

fn at(field: &str) -> usize {
    layout("Object").offset(field)
}

fn report(bytes: &[u8]) -> Value {
    serde_json::from_str(&text_with(bytes, "\"compatibility_rule\"").expect("a report")).unwrap()
}

#[test]
fn a_projector_draws_on_a_decal_mesh_just_above_the_object() {
    let bytes = room(record("hull", 1), vec![projector(16, json!(1.0))], true);
    assert_eq!(passes(&bytes)["projected_decals"], 1);
    let blend = BlendFile::parse(&bytes).unwrap();
    let empty = object(&blend, "projector_cabin_c3_o16");
    assert_eq!((empty.data[at("type")], empty.data[at("empty_drawtype")]), (0, 5));
    assert_eq!(blend.block(ptr_at(empty.data, at("parent"))).unwrap().id_name(), "interior_cabin_000");

    let hull = object(&blend, "Hull");
    let decal = object(&blend, "decal projector_cabin_c3_o16 Hull");
    assert_eq!(ptr_at(decal.data, at("parent")), hull.old_ptr);
    assert_eq!(i16_at(decal.data, at("restrictflag")), 256, "the hull casts the shadow");
    let mesh = blend.block(ptr_at(decal.data, at("data"))).unwrap();
    let stored = StoredMesh::read(&blend, mesh.id_name()).unwrap();
    assert_eq!(stored.materials, [Some("seat:hull + projector_cabin_c3_o16".to_string())]);
    let positions = &stored.mesh.arrays.positions;
    assert!(positions.len() >= 4, "{positions:?}");
    assert!(positions.iter().all(|[x, y, z]| x.abs() < 1.0001 && y.abs() < 1.0001 && (z - 0.001).abs() < 1e-6), "in the box, 1 mm up: {positions:?}");
    assert!(stored.mesh.corner_layer("UVMap").is_some() && stored.mesh.corner_layer("custom_normal").is_some());
    let active = blend.block(ptr_at(mesh.data, layout("Mesh").offset("active_uv_map_attribute"))).unwrap();
    assert_eq!(active.data, b"UVMap\0");

    // Both lists of the interior collection have an entry for the two new objects.
    let interior = blend.ids(b"GR").find(|group| group.id_name().ends_with("Interior")).unwrap();
    let members: Vec<u64> = blend
        .list(interior.data, layout("Collection").offset("gobject"))
        .iter()
        .map(|entry| ptr_at(entry.data, layout("CollectionObject").offset("ob")))
        .collect();
    assert!(members.contains(&empty.old_ptr) && members.contains(&decal.old_ptr));

    let report = report(&bytes);
    assert_eq!((&report["projectors"], &report["compatibility_rule"], &report["decal_meshes"], &report["refused"]), (&json!(1), &json!(1), &json!(1), &json!(0)));
    assert_eq!(report["channel_refusals"], json!({"projector_gloss_slot_empty": 1}));
    let receivers: Value = serde_json::from_str(&text_with(&bytes, "\"object\"").unwrap()).unwrap();
    assert_eq!(receivers, json!([{"object": "Hull", "materials": ["seat:hull"]}]));
}

/// The add-on does not keep a copy as a finished material of the exporter.
#[test]
fn a_decal_material_has_no_mark_of_the_exporter() {
    let marks = |projectors: Vec<Value>| {
        let bytes = room(record("hull", 1), projectors, true);
        let blend = BlendFile::parse(&bytes).unwrap();
        let marks = blend.blocks().filter(|block| block.data == b"exporter:1\0").count();
        (finished(&bytes).len(), marks)
    };
    assert_eq!(marks(Vec::new()), (1, 1));
    assert_eq!(marks(vec![projector(16, json!(1.0))]), (2, 1));
}

/// The decals of one material share its nodes: a room has tens of thousands of decal materials (WOR-4025).
#[test]
fn the_decals_of_a_material_share_its_nodes() {
    let mut second = projector(48, json!(0.5));
    second["authored"]["position"] = json!([1.0, 0.0, 0.0]);
    let bytes = room(record("hull", 1), vec![projector(16, json!(0.4)), second], true);
    let blend = BlendFile::parse(&bytes).unwrap();
    // The label and the group of each node.
    let nodes = |name: &str| -> Vec<(String, u64)> {
        let material = blend.ids(b"MA").find(|material| material.id_name() == name).unwrap_or_else(|| panic!("no {name}"));
        let tree = blend.block(ptr_at(material.data, layout("Material").offset("nodetree"))).unwrap();
        let node = layout("bNode");
        let nodes = blend.list(tree.data, layout("bNodeTree").offset("nodes"));
        nodes.iter().map(|block| (cstr(block.data, node.offset("label"), 64).to_string(), ptr_at(block.data, node.offset("id")))).collect()
    };
    let shared: Vec<u64> = blend.ids(b"NT").filter(|group| group.id_name() == "SB Receiver seat:hull").map(|group| group.old_ptr).collect();
    assert_eq!(shared.len(), 1);
    let receiver = nodes("seat:hull").len();
    for offset in [16, 48] {
        let decal = nodes(&format!("seat:hull + projector_cabin_c3_o{offset}"));
        assert!(decal.contains(&("Receiver".into(), shared[0])), "{decal:?}");
        assert!(decal.len() < receiver, "{} nodes, the receiver has {receiver}", decal.len());
    }
}

/// The later decal is above the earlier one, and has it in its material.
#[test]
fn overlapping_projectors_draw_one_above_the_other() {
    let bytes = room(record("hull", 1), vec![projector(16, json!(1.0)), projector(48, json!(0.5))], true);
    let blend = BlendFile::parse(&bytes).unwrap();
    let height = |name: &str| {
        let mesh = blend.block(ptr_at(object(&blend, name).data, at("data"))).unwrap();
        StoredMesh::read(&blend, mesh.id_name()).unwrap().mesh.arrays.positions[0][2]
    };
    let heights = [height("decal projector_cabin_c3_o16 Hull"), height("decal projector_cabin_c3_o48 Hull")];
    assert!((heights[0] - 0.001).abs() < 1e-6 && (heights[1] - 0.002).abs() < 1e-6, "{heights:?}");
    assert_eq!(report(&bytes)["assumed"], json!({"projector_draw_order_assumed": 2, "projector_instance_opacity_assumed": 2}));
}

/// The faces of the earlier decal are all under the later one, which has it in its material (WOR-4056).
#[test]
fn a_decal_under_a_larger_solid_one_has_no_mesh() {
    let bytes = room(record("hull", 1), vec![projector(16, json!(1.0)), projector(48, json!(2.0))], true);
    let blend = BlendFile::parse(&bytes).unwrap();
    let decals: Vec<String> = blend.ids(b"OB").map(|object| object.id_name().to_string()).filter(|name| name.starts_with("decal ")).collect();
    assert_eq!(decals, ["decal projector_cabin_c3_o48 Hull"]);
    // Nothing is left between the later decal and the hull, so it lies on the hull as a single decal does.
    let mesh = blend.block(ptr_at(object(&blend, decals[0].as_str()).data, at("data"))).unwrap();
    let positions = StoredMesh::read(&blend, mesh.id_name()).unwrap().mesh.arrays.positions;
    assert!(positions.iter().all(|[_, _, z]| (z - 0.001).abs() < 1e-6), "1 mm up: {positions:?}");
    // Under a smaller one, the rest of the earlier decal shows.
    let bytes = room(record("hull", 1), vec![projector(16, json!(2.0)), projector(48, json!(1.0))], true);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(blend.ids(b"OB").filter(|object| object.id_name().starts_with("decal ")).count(), 2);
}

#[test]
fn a_projector_with_no_proved_box_is_only_an_empty() {
    let mut unproved = projector(16, json!(1.0));
    unproved["projection_box"] = Value::Null;
    let bytes = room(record("hull", 1), vec![unproved], true);
    let blend = BlendFile::parse(&bytes).unwrap();
    let empty = object(&blend, "projector_cabin_c3_o16");
    assert_eq!((empty.data[at("empty_drawtype")], f32_at(empty.data, at("size"))), (2, 1.0));
    assert!(!blend.ids(b"OB").any(|object| object.id_name().starts_with("decal ")));
    assert_eq!(report(&bytes)["refusals"], json!({"projector_box_unproved": 1}));
    assert_eq!(passes(&bytes)["projected_decals"], 1);
}

/// The object has no decal then, and the pass has no mark.
#[test]
fn an_object_that_the_pass_cannot_use_leaves_it_open() {
    let mut open = record("hull", 1);
    open["record_key"] = json!("");
    for (what, bytes) in [
        ("the material is not finished", room(open, vec![projector(16, json!(1.0))], true)),
        ("other modifiers make the normals", room(record("hull", 1), vec![projector(16, json!(1.0))], false)),
    ] {
        let blend = BlendFile::parse(&bytes).unwrap();
        assert_eq!(decals_of(&blend), [""; 0], "{what}");
        object(&blend, "projector_cabin_c3_o16");
        assert_eq!(passes(&bytes).get("projected_decals"), None, "{what}");
        assert_eq!(report(&bytes)["decal_meshes"], 0, "{what}");
    }
    // Out of the box, neither of them matters.
    let far = |mut projector: Value| {
        projector["authored"]["position"] = json!([50.0, 0.0, 0.0]);
        projector
    };
    assert_eq!(passes(&room(record("hull", 1), vec![far(projector(16, json!(1.0)))], false))["projected_decals"], 1);
}

fn decals_of(blend: &BlendFile) -> Vec<String> {
    blend.ids(b"OB").map(|object| object.id_name().to_string()).filter(|name| name.starts_with("decal ")).collect()
}

/// The other objects in the box keep their decals, and the export says which slot it is (WOR-4285).
#[test]
fn a_slot_that_is_not_finished_costs_only_its_own_decals() {
    let mut open = record("wall", 2);
    open["record_key"] = json!("");
    let (bytes, warnings) = crate::test_log::warnings_of(|| {
        let (root, lifts) = (json!({"palette_id": null}), paint_lifts::PaintLifts::default());
        room_of(None, root, record("hull", 1), vec![projector(16, json!(1.0))], true, &[], Vec::new(), Vec::new(), None, &lifts, Some(Some(open)))
    });
    assert_eq!(decals_of(&BlendFile::parse(&bytes).unwrap()), ["decal projector_cabin_c3_o16 Hull"]);
    let passes = passes(&bytes);
    assert_eq!((passes.get("projected_decals"), &passes["raised_sheets"]), (None, &json!(1)));
    let slot = material_slot_name("seat", "wall", 2);
    assert!(warnings.iter().any(|warning| warning.contains("projected decal") && warning.contains("Wall") && warning.contains(&slot)), "{warnings:?}");
}

/// The exporter leaves the placeholder of an object that names no material file: there is nothing to finish (WOR-4284).
#[test]
fn an_object_with_no_material_file_takes_no_decal_and_the_others_keep_theirs() {
    let bytes = room_with_wall(record("hull", 1), vec![projector(16, json!(1.0))], &[], Vec::new());
    assert_eq!(passes(&bytes)["projected_decals"], 1);
    let blend = BlendFile::parse(&bytes).unwrap();
    object(&blend, "Wall");
    assert_eq!(decals_of(&blend), ["decal projector_cabin_c3_o16 Hull"]);
    // An object that has a file and is not finished still leaves the pass open.
    let mut open = record("hull", 1);
    open["record_key"] = json!("");
    assert_eq!(passes(&room_with_wall(open, vec![projector(16, json!(1.0))], &[], Vec::new())).get("projected_decals"), None);
}

/// A decal lies on the landing gear of a ship, which is on an armature (WOR-3996).
#[test]
fn a_decal_lies_on_a_part_whose_armature_is_at_rest() {
    let decals = |clips: &[crate::clip::Clip]| {
        let bytes = room_of(Some(clips), json!({"palette_id": null}), record("hull", 1), vec![projector(16, json!(1.0))], true, &[], Vec::new(), Vec::new(), None, &paint_lifts::PaintLifts::default(), None);
        let blend = BlendFile::parse(&bytes).unwrap();
        assert_ne!(ptr_at(object(&blend, "Hull").data, at("modifiers")), 0, "the armature modifier");
        let count = blend.ids(b"OB").filter(|object| object.id_name().starts_with("decal ")).count();
        (count, passes(&bytes).get("projected_decals").is_some())
    };
    assert_eq!(decals(&[]), (1, true), "at rest");
    assert_eq!(decals(&[clip("open")]), (0, false), "a clip moves the bones");
}
