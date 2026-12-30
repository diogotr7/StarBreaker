//! Tests of the decal offset in the other paints (`paint_lifts`): the groups of a mesh, and the modifier and the row of
//! an object, read back from the bytes of `scene.blend`.

use serde_json::json;
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{i32_at, ptr_at, BlendFile};

use super::paint_lifts::{paint_groups_of, rules_by_asset, PaintLifts, Worn, NO_LIFT, PROPERTY};
use super::paint_splits::PaintSplits;
use super::paint_table::HULL as HULL_PLACE;
use super::tests_5a_scene_blend::create_test_input;
use super::tests_decal_host::mtl;
use super::tests_decal_host_split::two_nodes;
use super::tests_decal_sheets::{quads, square};
use super::tests_paint_table::Properties;
use super::tests_projected_decals::{object, projector, room_lifted, HULL};
use super::tests_scene_materials::{file, instance, record};
use super::*;
use crate::mtl::{PaintVariant, PartPaint};

const PAINT: (&str, &str) = ("HardSurface", "");
const DECAL: (&str, &str) = ("Illum", "%DECAL");
const TEXT: (&str, &str) = ("MeshDecal", "%STENCIL_MAP");
const PLAIN: (&str, &str) = ("MeshDecal", "");
/// A `MeshDecal` that stays down: wear on the surface, with no decal signal.
const WEAR: (&str, &str) = ("MeshDecal", "%USE_DAMAGE_MAP");
const NODRAW: (&str, &str) = ("NoDraw", "");

type Submaterials<'a> = &'a [(&'a str, &'a str)];

/// Three squares side by side, of the submaterials 0 to 2.
fn hull(own: Submaterials) -> HashMap<String, Arc<MeshDataEntry>> {
    let mesh = quads(&[(0, square(0.0, 0.0, 0.0)), (1, square(2.0, 0.0, 0.0)), (2, square(4.0, 0.0, 0.0))]);
    HashMap::from([("hull".to_string(), Arc::new(MeshDataEntry::new(mesh, mtl(own), None, AssetSpace::Entity)))])
}

/// The number of each paint, and the vertices with their weights of each new group.
fn lifts(own: Submaterials, paints: &[Submaterials]) -> (Vec<Option<i32>>, Vec<Vec<(usize, f32)>>) {
    let meshes = hull(own);
    let ids: Vec<String> = (0..paints.len()).map(|paint| paint.to_string()).collect();
    let files: Vec<MtlFile> = paints.iter().map(|paint| mtl(paint).unwrap()).collect();
    let worn: Vec<_> = ids.iter().zip(&files).map(|(paint, materials)| Worn { asset: "hull", place: HULL_PLACE, paint, materials }).collect();
    let mut lifts = PaintLifts::find(&meshes, &worn);
    let numbers = ids.iter().map(|id| lifts.numbers.get(&(HULL_PLACE, id.clone())).copied()).collect();
    let mut groups = HashMap::new();
    lifts.add_to(&mut groups);
    let groups = groups.remove("hull").unwrap_or_default();
    let names: Vec<_> = groups.iter().map(|group| group.name.clone()).collect();
    assert_eq!(names, (1..=groups.len()).map(|number| format!("starbreaker_decal_offset_{number}")).collect::<Vec<_>>());
    let vertices = |group: &VertexGroup| group.vertex_indices.iter().map(|vertex| (*vertex, group.weights.get(vertex).copied().unwrap_or(1.0))).collect();
    (numbers, groups.iter().map(vertices).collect())
}

fn all(vertices: std::ops::Range<usize>, weight: f32) -> Vec<(usize, f32)> {
    vertices.map(|vertex| (vertex, weight)).collect()
}

/// The skull of the Avenger Titan: `NoDraw` in the own paint, an `Illum` decal in another.
#[test]
fn a_slot_that_only_another_paint_shows_as_a_decal_gets_a_group() {
    let own = [PAINT, NODRAW, PAINT];
    let found = lifts(&own, &[&[PAINT, DECAL, PAINT], &own]);
    assert_eq!(found, (vec![Some(1), None], vec![all(4..8, 1.0)]));
}

/// The brackets of the Greycat STV: a `MeshDecal` in both paints, and only the own one has `USE_DAMAGE_MAP`.
#[test]
fn a_mesh_decal_that_only_another_paint_lifts_gets_a_group() {
    let own = [PAINT, WEAR, PAINT];
    let found = lifts(&own, &[&[PAINT, PLAIN, PAINT], &own]);
    assert_eq!(found, (vec![Some(1), None], vec![all(4..8, 0.5)]));
}

#[test]
fn paints_with_the_same_decals_share_a_group_and_the_weight_is_that_of_the_paint() {
    let own = [PAINT, TEXT, PAINT];
    let plain: Submaterials = &[PAINT, TEXT, PLAIN];
    let found = lifts(&own, &[plain, &[PAINT, PLAIN, PAINT], plain, &[PAINT, DECAL, PAINT]]);
    let both = [all(4..8, 1.0), all(8..12, 0.5)].concat();
    // A decal of another shader with the lift of the own one needs no group.
    assert_eq!(found, (vec![Some(1), Some(2), Some(1), None], vec![both, all(4..8, 0.5)]));
}

#[test]
fn a_paint_with_no_decal_on_the_mesh_gets_no_group_and_lifts_nothing() {
    let none = Some(NO_LIFT);
    assert_eq!(lifts(&[PAINT, TEXT, PAINT], &[&[PAINT, NODRAW, PAINT], &[PAINT, PAINT, PAINT]]), (vec![none, none], vec![]));
}

#[test]
fn a_cut_keeps_the_group_numbers_when_a_paint_has_no_vertices() {
    let own = [PAINT, TEXT, PAINT];
    let meshes = hull(&own);
    let paints = [[PLAIN, PAINT, PAINT], [PAINT, PAINT, PLAIN], [PAINT, PLAIN, PAINT]];
    let files = paints.map(|paint| mtl(&paint).unwrap());
    let worn: Vec<_> = ["left", "right", "middle"].into_iter().zip(&files)
        .map(|(paint, materials)| Worn { asset: "hull", place: HULL_PLACE, paint, materials }).collect();
    let lifts = PaintLifts::find(&meshes, &worn);

    let mesh = quads(&[(0, square(0.0, 0.0, 0.0)), (1, square(2.0, 0.0, 0.0))]);
    let own = mtl(&own).unwrap();
    let cut = MeshDataEntry::new(mesh, Some(own.clone()), None, AssetSpace::Entity);
    let groups = lifts.groups_on("hull", &cut, &own);
    let names: Vec<_> = groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, [DECAL_OFFSET_GROUP_NAME, "starbreaker_decal_offset_1", "starbreaker_decal_offset_3"]);
}

#[test]
fn paint_groups_reuse_first_rules_across_batches_and_skip_no_lift_numbers() {
    let own = [PAINT, TEXT, PAINT];
    let (left, right, middle) = ([PLAIN, PAINT, PAINT], [PAINT, PAINT, PLAIN], [PAINT, PLAIN, PAINT]);
    let none = [PAINT, PAINT, PAINT];
    let both = [PLAIN, PAINT, PLAIN];
    let (numbers, groups) = lifts(&own, &[&left, &none, &right, &middle, &both, &left, &none, &own]);
    assert_eq!(numbers, [Some(1), Some(NO_LIFT), Some(2), Some(3), Some(4), Some(1), Some(NO_LIFT), None]);
    assert_eq!(groups, [all(0..4, 0.5), all(8..12, 0.5), all(4..8, 0.5), [all(0..4, 0.5), all(8..12, 0.5)].concat()]);
}

/// The lamps of the Terrapin Medic (WOR-4186): the own paint lifts the part on the first node and the other paint does not.
/// The part on the second node is a decal in both.
#[test]
fn a_part_that_only_the_own_paint_lifts_stays_down_in_the_other() {
    let own = mtl(&[TEXT, TEXT, PAINT]).unwrap();
    let mut mesh = hull(&[TEXT, TEXT, PAINT]).remove("hull").unwrap().mesh.clone();
    for submesh in &mut mesh.submeshes {
        submesh.node_parent_index = u16::from(submesh.material_id > 0);
    }
    let meshes = HashMap::from([("hull".to_string(), Arc::new(MeshDataEntry::new(mesh, Some(own.clone()), Some(two_nodes()), AssetSpace::Entity)))]);
    let numbers = |painted: Submaterials| {
        let painted = mtl(painted).unwrap();
        let mut lifts = PaintLifts::find(&meshes, &[Worn { asset: "hull", place: HULL_PLACE, paint: "red", materials: &painted }]);
        let groups = lifts.groups_on("hull", &meshes["hull"], &own);
        let bytes = mesh_asset_blend("Hull", &meshes["hull"], Some(&groups), &[]).unwrap();
        let linked = mesh_object_refs_from_blend_bytes(&bytes);
        let blend = BlendFile::parse(&bytes).unwrap();
        for linked in &linked {
            assert_eq!(paint_groups_of(&StoredMesh::read(&blend, &linked.mesh_name).unwrap()), linked.paint_lifts, "a split is read in the same way");
        }
        let objects: Vec<_> = linked.iter().map(|linked| LinkedMeshInstance {
            source_object_name: linked.object_name.clone(), mesh_name: linked.mesh_name.clone(), mesh_asset: "hull".into(), ..instance(Vec::new())
        }).collect();
        lifts.set_objects(&HashMap::from([("hull".to_string(), linked)]));
        let of_object = |object| lifts.of_object(object, Some(HULL_PLACE), true, &PaintSplits::default(), ["red"].into_iter());
        objects.iter().map(of_object).collect::<Vec<_>>()
    };
    let down = Some(vec![0, NO_LIFT]);
    assert_eq!(numbers(&[PAINT, TEXT, PAINT]), [down.clone(), None]);
    assert_eq!(numbers(&[PAINT, PAINT, PAINT]), [down.clone(), down]);
}

/// `decal_central_left` of the X1 Force (WOR-4135): in the `.mtl` of a paint it is `NoDraw`, and another slot with the same name
/// is a decal. An export with the paint lifts the same faces as a change to it.
#[test]
fn a_slot_with_the_name_of_a_decal_slot_stays_down() {
    let named = |materials: Submaterials| {
        let mut file = mtl(materials).unwrap();
        file.materials.iter_mut().for_each(|sub| sub.name = "--".into());
        file
    };
    let entry = |own: &MtlFile| {
        let mut mesh = hull(&[PAINT; 3])["hull"].mesh.clone();
        mesh.submeshes.iter_mut().for_each(|submesh| submesh.material_name = Some("--".into()));
        MeshDataEntry::new(mesh, Some(own.clone()), None, AssetSpace::Entity)
    };
    let vertices = |groups: Vec<VertexGroup>| groups.into_iter().map(|group| group.vertex_indices).collect::<Vec<_>>();
    let (own, paint) = (named(&[PAINT, NODRAW, NODRAW]), named(&[PAINT, TEXT, NODRAW]));

    let fresh = PaintLifts::default().groups_on("hull", &entry(&paint), &paint);
    let meshes = HashMap::from([("hull".to_string(), Arc::new(entry(&own)))]);
    let lifts = PaintLifts::find(&meshes, &[Worn { asset: "hull", place: HULL_PLACE, paint: "red", materials: &paint }]);
    let changed = lifts.groups_on("hull", &meshes["hull"], &own);
    assert_eq!((vertices(fresh), vertices(changed)), (vec![vec![4, 5, 6, 7]], vec![vec![4, 5, 6, 7]]));
}

#[test]
fn a_submesh_takes_the_material_of_its_number_in_the_file() {
    let mut meshes = hull(&[PAINT, PAINT, PAINT]);
    let submeshes = &mut Arc::make_mut(meshes.get_mut("hull").unwrap()).mesh.submeshes;
    submeshes[2].source_material_id = Some(5);
    let paint = mtl(&[PAINT, PAINT, PAINT, PAINT, PAINT, DECAL]).unwrap();
    let mut lifts = PaintLifts::find(&meshes, &[Worn { asset: "hull", place: 3, paint: "red", materials: &paint }]);
    assert_eq!(lifts.numbers, HashMap::from([((3, "red".to_string()), 1)]));
    let mut groups = HashMap::new();
    lifts.add_to(&mut groups);
    assert_eq!(groups["hull"][0].vertex_indices, [8, 9, 10, 11]);
}

/// The end of the name of a mesh file: that of a hull, or of the only part of a ship, with these paints.
fn file_name(part: bool, own: Submaterials, paints: &[Submaterials]) -> String {
    let mut input = create_test_input("ship", 1);
    let mesh = hull(own).remove("hull").unwrap().mesh.clone();
    if part {
        (input.children[0].mesh, input.children[0].materials) = (mesh, mtl(own));
    } else {
        (input.root_mesh, input.root_materials) = (mesh, mtl(own));
    }
    input.paint_variants = paints.iter().enumerate().map(|(number, paint)| {
        let part_paint = || PartPaint { child: 0, material_path: String::new(), materials: mtl(paint), palette: None };
        PaintVariant {
            subgeometry_tag: String::new(), palette_id: Some(number.to_string()), palette: None, display_name: None,
            material_path: None, materials: mtl(paint).filter(|_| !part), parts: part.then(part_paint).into_iter().collect(),
            is_equipped: false,
        }
    }).collect();
    let rules = rules_by_asset(&input, "hull", &["part".to_string()]);
    let rules = rules.get(if part { "part" } else { "hull" });
    crate::decomposed::native_layout_suffix("a.mtl", mtl(own).as_ref(), false, false, &Default::default(), None, false, rules)
}

/// Two ships can share a mesh and its own material and not the paints: the groups of one must not be in the file of the other (WOR-4052).
#[test]
fn paints_that_give_other_groups_give_another_file() {
    let own: Submaterials = &[PAINT, TEXT, PAINT];
    let (one, two): (Submaterials, Submaterials) = (&[PAINT, TEXT, PLAIN], &[PAINT, PLAIN, PAINT]);
    let no_decal: Submaterials = &[PAINT, NODRAW, PAINT];
    for part in [false, true] {
        let name = |paints: &[Submaterials]| file_name(part, own, paints);
        // The number of a group follows the order of the paints.
        let names = [name(&[]), name(&[one]), name(&[two]), name(&[one, two]), name(&[two, one])];
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len(), "{names:?}");
        // A paint that adds no group changes no name.
        assert_eq!(name(&[own, no_decal]), names[0]);
        assert_eq!(name(&[no_decal, one, own, one]), names[1]);
    }
}

/// A node of the asset with the own decals only has no group of the paint, and so keeps the own one.
#[test]
fn a_part_of_the_mesh_that_is_the_same_in_the_paint_has_only_the_own_group() {
    let group = |name: &str, vertex_indices: &[usize]| VertexGroup { name: name.into(), vertex_indices: vertex_indices.to_vec(), weights: HashMap::new() };
    let groups = vec![group("starbreaker_decal_offset", &[0, 1]), group("starbreaker_decal_offset_1", &[0, 1, 5])];
    let names = |vertices: std::ops::Range<u32>| {
        let old_to_new = vertices.clone().zip(0..).collect();
        remap_vertex_groups(Some(&groups), &old_to_new).into_iter().flatten().map(|group| group.name).collect::<Vec<_>>()
    };
    assert_eq!(names(0..3), ["starbreaker_decal_offset"]);
    assert_eq!(names(3..6), ["starbreaker_decal_offset_1"]);
    assert_eq!(names(0..6), ["starbreaker_decal_offset", "starbreaker_decal_offset_1"]);
}

/// The group is there with no vertex: it is not a repeat of the own one.
#[test]
fn a_part_of_the_mesh_with_a_decal_in_the_own_paint_only_has_an_empty_group_of_the_other() {
    let group = |name: &str, vertex_indices: &[usize]| VertexGroup { name: name.into(), vertex_indices: vertex_indices.to_vec(), weights: HashMap::new() };
    let groups = vec![group("starbreaker_decal_offset", &[0, 1]), group("starbreaker_decal_offset_1", &[5])];
    let found = |vertices: std::ops::Range<u32>| {
        let old_to_new = vertices.clone().zip(0..).collect();
        remap_vertex_groups(Some(&groups), &old_to_new).into_iter().flatten().map(|group| (group.name, group.vertex_indices.len())).collect::<Vec<_>>()
    };
    let named = |own: usize, other: usize| [("starbreaker_decal_offset".to_string(), own), ("starbreaker_decal_offset_1".to_string(), other)];
    assert_eq!(found(0..3), named(2, 0));
    assert_eq!(found(3..6), named(0, 1)[1..]);
    assert!(found(2..5).is_empty());
}

/// The room of `tests_projected_decals.rs`. Only the paint `red` has a decal on the hull.
fn painted_room(lifted: bool) -> Vec<u8> {
    const RED: &str = "Data/Objects/hull_red.materials.json";
    let mut red = record("hull", 1);
    red["blender_material_name"] = json!("seat:red hull");
    let paint = json!({"palette_id": "palette/red", "equipped": false, "parts": [], "exterior_material_sidecar": RED});
    let more = vec![
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint]}).to_string()),
        file(RED, json!({"normalized_export_relative_path": RED, "submaterials": [red]}).to_string()),
    ];
    let group = VertexGroup { name: "starbreaker_decal_offset_1".into(), vertex_indices: vec![0, 1, 2, 3], weights: HashMap::new() };
    let mut lifts = PaintLifts::default();
    if lifted {
        lifts.numbers = HashMap::from([((HULL_PLACE, "palette/red".to_string()), 1)]);
        lifts.objects = HashMap::from([((HULL.to_ascii_lowercase(), "Hull".to_string()), vec![(1, true)])]);
    }
    let root = json!({"mesh_asset": HULL, "palette_id": null});
    room_lifted(root, record("hull", 1), vec![projector(16, json!(1.0))], true, &[], Vec::new(), more, Some(&vec![group]), &lifts)
}

#[test]
fn the_object_has_the_modifier_off_and_the_table_says_which_paint_turns_it_on() {
    let bytes = painted_room(true);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(Properties { blend: &blend }.numbers("Hull", PROPERTY), Some(vec![NO_LIFT, 1]));
    let modifiers = |blend: &BlendFile| {
        let first = ptr_at(object(blend, "Hull").data, layout("Object").offset("modifiers"));
        blend.block(first).map(|modifier| i32_at(modifier.data, 20) & 3)
    };
    assert_eq!(modifiers(&blend), Some(0), "off in the viewport and in the render");

    let bytes = painted_room(false);
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!((Properties { blend: &blend }.numbers("Hull", PROPERTY), modifiers(&blend)), (None, None), "no paint needs it");
}

/// In the paint that lifts the hull, the decal of a projector lies on the lifted faces.
#[test]
fn a_projected_decal_lies_on_the_part_as_each_paint_lifts_it() {
    const DECAL_OBJECT: &str = "decal projector_cabin_c3_o16 Hull";
    let heights = |lifted: bool| {
        let bytes = painted_room(lifted);
        let blend = BlendFile::parse(&bytes).unwrap();
        let meshes = blend.ids(b"ME").map(|mesh| mesh.id_name().to_string());
        let mut heights: Vec<f32> = meshes.map(|name| StoredMesh::read(&blend, &name).unwrap().mesh.arrays.positions[0][2]).collect();
        heights.sort_by(f32::total_cmp);
        (Properties { blend: &blend }.numbers(DECAL_OBJECT, "starbreaker_paint_meshes").unwrap(), heights.iter().map(|z| (z * 1e4).round() as i32).collect::<Vec<_>>())
    };
    assert_eq!(heights(false), (vec![0, 0], vec![10]));
    assert_eq!(heights(true), (vec![0, 1], vec![10, 20]));
}
