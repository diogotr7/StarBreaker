//! Tests of the decal host split in the other paints (`paint_splits`): the mesh and the slots of each paint, read back from
//! the bytes of `scene.blend`.

use serde_json::json;
use starbreaker_blend::dna::layout;
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::{cstr, ptr_at, Block, BlendFile};

use super::decal_paint::DecalAlpha;
use super::paint_lifts::{group_name, PaintLifts, Worn};
use super::paint_splits::{PaintSplits, Starts};
use super::paint_table::HULL as HULL_PLACE;
use super::tests_decal_host::{mtl, POM};
use super::tests_decal_host_split::two_nodes;
use super::tests_decal_sheets::{quads, square};
use super::tests_paint_table::Properties;
use super::tests_relief_hosts::relief;
use super::tests_scene_materials::{file, instance, package_files, record, GRAPH};
use super::*;

const HULL: &str = "Data/Objects/hull.blend";
const KEY: &str = "data/objects/hull.blend";
const PAINT: (&str, &str) = ("HardSurface", "");
const RELIEF: (&str, &str) = ("MeshDecal", POM);
const NODRAW: (&str, &str) = ("NoDraw", "");
const GLASS: (&str, &str) = ("GlassPBR", "");
const FLOWERS: (&str, &str) = ("Illum", "%DECAL");

type Submaterials<'a> = &'a [(&'a str, &'a str)];

/// Two reliefs (submaterial 1): one over the hull (0) with the submaterial 3 between them, one over the submaterial 2.
fn uncut() -> Mesh {
    let at = |x: f32, height: f32| square(x, height, height);
    let mut mesh = quads(&[(0, at(0.0, 0.0)), (1, at(0.0, 0.0005)), (3, at(0.0, 0.0002)), (2, at(4.0, 0.0)), (1, at(4.0, 0.0005))]);
    mesh.uvs = Some([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].repeat(5));
    for submesh in &mut mesh.submeshes {
        submesh.source_material_id = Some(submesh.material_id);
    }
    mesh
}

/// Every colour decal is paint all over.
fn opaque_paint(_: &Mesh, materials: &mut Option<MtlFile>, _: &MtlFile) {
    for sub in materials.iter_mut().flat_map(|file| &mut file.materials).filter(|sub| sub.shader == "Illum") {
        sub.decal_alpha = Some(std::sync::Arc::new(DecalAlpha::new(1, 1, vec![255])));
    }
}

fn records(materials: Submaterials, colour: &str) -> Vec<serde_json::Value> {
    let record = |(index, (family, _)): (u32, &(&str, &str))| {
        let mut record = if *family == "MeshDecal" { relief() } else { record(&format!("{colour}{index}"), index) };
        record["index"] = json!(index);
        record["shader_family"] = json!(family);
        record
    };
    (0..).zip(materials).map(record).collect()
}

/// The scene file of a ship with these materials, and with these others in the paint `red`.
fn scene(own: Submaterials, red: Submaterials) -> Vec<u8> {
    const RED: &str = "Data/Objects/hull_red.materials.json";
    let meshes = HashMap::from([(KEY.to_string(), Arc::new(MeshDataEntry::new(uncut(), mtl(own), None, AssetSpace::Entity)))]);
    let painted = mtl(red).unwrap();
    let worn = [Worn { asset: KEY, place: HULL_PLACE, paint: "palette/red", materials: &painted }];
    let lifts = PaintLifts::find(&meshes, &worn);
    let mut splits = PaintSplits::find(&HashMap::from([(KEY.to_string(), uncut())]), &meshes, &worn, &lifts, opaque_paint);
    splits.make_meshes(&[BlendAssetJob { blend_path: HULL.into(), mesh_name: "Hull".into(), blend_key: KEY.into() }], &[]).unwrap();

    let bytes = mesh_asset_blend("Hull", &meshes[KEY], None, &[]).unwrap();
    let linked = mesh_object_refs_from_blend_bytes(&bytes).remove(0);
    let paint = json!({"palette_id": "palette/red", "equipped": false, "parts": [], "exterior_material_sidecar": RED});
    let mut files = package_files(GRAPH, records(own, "own"));
    files.retain(|file| file.relative_path != "Packages/Seat/scene.json");
    files.extend([
        file("Packages/Seat/scene.json", json!({"root_entity": {"mesh_asset": HULL, "palette_id": null}}).to_string()),
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": [paint]}).to_string()),
        file(RED, json!({"normalized_export_relative_path": RED, "submaterials": records(red, "red")}).to_string()),
        file(HULL, bytes),
    ]);
    let hull = LinkedMeshInstance {
        name: "Hull".into(), source_object_name: linked.object_name, mesh_name: linked.mesh_name, mesh_asset: HULL.into(),
        blend_path: format!("//../../{HULL}"), ..instance(linked.material_slots)
    };
    create_scene_blend_and_materials(
        Vec::new(),
        "Seat", "Seat", &[hull], &[], &HashMap::new(), &HashSet::new(), &lifts, &splits, &HashSet::new(), &DecalLifts::of_hull(LARGE_HULL_DECAL_LIFT), None,
        Some(&package_files::PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
    .0
}

/// The slot of each square: its two triangles have the same one.
fn quad_slots(slots: &[i32]) -> Vec<i32> {
    let (squares, []) = slots.as_chunks::<2>() else { panic!("a triangle too many") };
    assert!(squares.iter().all(|[a, b]| a == b), "{squares:?}");
    squares.iter().map(|[slot, _]| *slot).collect()
}

/// What the tests look at in a mesh of the scene file.
struct SceneMesh {
    /// The slot of each face.
    slots: Vec<i32>,
    lists: HashMap<String, Vec<i32>>,
    materials: Vec<u64>,
}

fn read_scene_mesh(blend: &BlendFile, name: &str) -> SceneMesh {
    let mesh = blend.ids(b"ME").find(|block| block.id_name() == name).unwrap();
    let field = |path: &str| ptr_at(mesh.data, layout("Mesh").offset(path));
    let ints = |ptr: u64| blend.block(ptr).unwrap().data.as_chunks().0.iter().map(|bytes| i32::from_le_bytes(*bytes)).collect::<Vec<_>>();
    let text = |ptr: u64| blend.block(ptr).map(|block| cstr(block.data, 0, block.data.len()).to_string());
    let heads = blend.block(field("attribute_storage.dna_attributes")).unwrap().data;
    let head = heads.chunks_exact(starbreaker_blend::ATTRIBUTE_SIZE).find(|head| text(ptr_at(head, 0)).as_deref() == Some("material_index")).unwrap();
    let of_property = |name: &str| layout("IDProperty").offset(name);
    let root = blend.block(ptr_at(mesh.data, starbreaker_blend::ID_PROPERTIES_OFFSET)).unwrap();
    let list = |property: Block| {
        (property.data[16] == starbreaker_blend::IDP_ARRAY).then(|| (cstr(property.data, of_property("name"), 64).to_string(), ints(ptr_at(property.data, of_property("data.pointer")))))
    };
    SceneMesh {
        slots: ints(ptr_at(blend.block(ptr_at(head, 16)).unwrap().data, 0)),
        lists: blend.list(root.data, of_property("data.group")).into_iter().filter_map(list).collect(),
        materials: blend.ptr_array(field("mat")),
    }
}

/// The mesh of the paint `red` in the file. `None`: it has the one of the own paint.
fn red_mesh(blend: &BlendFile) -> Option<SceneMesh> {
    let properties = Properties { blend };
    let places = properties.numbers("Hull", "starbreaker_paint_meshes")?;
    assert_eq!(properties.pointed("Hull", &format!("starbreaker_paint_mesh_{}", places[0])).as_deref(), Some("Hull"), "the linked mesh");
    let name = properties.pointed("Hull", &format!("starbreaker_paint_mesh_{}", places[1])).unwrap();
    let object = blend.ids(b"OB").find(|object| object.id_name() == "Hull").unwrap();
    let shown = blend.block(ptr_at(object.data, layout("Object").offset("data"))).unwrap();
    assert_eq!(&shown.code[..2], b"ID", "the file shows the linked mesh");
    Some(read_scene_mesh(blend, &name))
}

/// The hull of the Shiv: `NoDraw` in the own paint, flowers in another. A bound relief is an opaque copy of the hull, so it
/// would hide them. In the same paint the glass is a solid surface.
#[test]
fn a_paint_with_other_hosts_has_the_split_of_its_own_materials() {
    let own = [PAINT, RELIEF, GLASS, NODRAW];
    let bytes = scene(&own, &[PAINT, RELIEF, PAINT, FLOWERS]);
    let blend = BlendFile::parse(&bytes).unwrap();
    let linked = StoredMesh::read(&BlendFile::parse(&mesh_asset_blend("Hull", &MeshDataEntry::new(uncut(), mtl(&own), None, AssetSpace::Entity), None, &[]).unwrap()).unwrap(), "Hull").unwrap();
    // The slots of the file: hull, relief, NoDraw, glass, and the relief over the hull.
    assert_eq!(quad_slots(&linked.mesh.arrays.material_index), [0, 4, 2, 3, 1]);

    let mesh = red_mesh(&blend).expect("a mesh of its own");
    assert_eq!(quad_slots(&mesh.slots), [0, 1, 2, 3, 5], "the relief over the flowers has no host, the other one has");
    assert_eq!(mesh.lists["starbreaker_decal_host_slots"], [-1, -1, -1, -1, 0, 3]);
    assert_eq!(mesh.lists["starbreaker_decal_host_material_ids"], [-1, -1, -1, -1, 0, 2]);
    assert_eq!(mesh.lists["starbreaker_decal_foreign_host_slots"], [5], "the add-on takes it for no slot of the object");

    let slots = |paint: usize| Properties { blend: &blend }.numbers("Hull", &format!("starbreaker_paint_slots_{paint}")).unwrap();
    assert_eq!((slots(0).len(), slots(1).len()), (5, 6));
    let copy = blend.block(mesh.materials[5]).unwrap().id_name().to_string();
    assert!(copy.starts_with("seat:relief") && copy.contains("__host_relief_"), "{copy}");
}

#[test]
fn a_paint_with_the_same_split_keeps_the_linked_mesh() {
    let own: Submaterials = &[PAINT, RELIEF, GLASS, NODRAW];
    for red in [own, &[("Metal", ""), RELIEF, GLASS, NODRAW], &[PAINT, RELIEF, ("UIMesh", ""), NODRAW]] {
        let bytes = scene(own, red);
        let blend = BlendFile::parse(&bytes).unwrap();
        assert!(red_mesh(&blend).is_none() && blend.ids(b"ME").count() == 0, "{red:?}");
    }
}

/// The glow at the hatch of the Sabre Raven (WOR-4186): opaque in the own paint, a card that blends in another. Only there it
/// goes up over the relief, and then with the lift of the relief. The object in the file has no such group.
#[test]
fn the_decal_offset_of_a_paint_is_that_of_its_own_split() {
    let materials = |opacity: &str| {
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="hull" Shader="HardSurface" Opacity="1"/><Material Name="relief" Shader="MeshDecal" Opacity="1" StringGenMask="{POM}"/><Material Name="glow" Shader="Illum" Glow="0.05" Opacity="{opacity}"/></SubMaterials></Material>"#
        );
        crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap()
    };
    let mut mesh = quads(&[(0, square(0.0, -0.02, -0.02)), (1, square(0.0, 0.01, 0.01)), (2, square(0.0, 0.001, 0.001))]);
    mesh.uvs = Some([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].repeat(3));
    let (own, painted) = (materials("1"), materials("0.19"));
    let meshes = HashMap::from([(KEY.to_string(), Arc::new(MeshDataEntry::new(mesh.clone(), Some(own.clone()), Some(two_nodes()), AssetSpace::Entity)))]);
    let worn = [Worn { asset: KEY, place: HULL_PLACE, paint: "palette/red", materials: &painted }];
    let mut lifts = PaintLifts::find(&meshes, &worn);
    let mut splits = PaintSplits::find(&HashMap::from([(KEY.to_string(), mesh)]), &meshes, &worn, &lifts, opaque_paint);
    splits.make_meshes(&[BlendAssetJob { blend_path: HULL.into(), mesh_name: "Hull".into(), blend_key: KEY.into() }], &[]).unwrap();

    let groups = lifts.groups_on(KEY, &meshes[KEY], &own);
    let bytes = mesh_asset_blend("Hull", &meshes[KEY], Some(&groups), &[]).unwrap();
    let linked = mesh_object_refs_from_blend_bytes(&bytes);
    assert!(linked[0].paint_lifts.is_empty(), "in the mesh of the file the glow is under the relief in both paints");
    let hull = LinkedMeshInstance {
        source_object_name: linked[0].object_name.clone(), mesh_name: linked[0].mesh_name.clone(), mesh_asset: HULL.into(), ..instance(Vec::new())
    };
    lifts.set_objects(&HashMap::from([(KEY.to_string(), linked)]));

    let split = splits.of_object(&hull, Some(HULL_PLACE), ["palette/red"].into_iter()).unwrap()[1].unwrap();
    assert!(split.group_names.contains(&group_name(1).unwrap()), "{:?}", split.group_names);
    let numbers = |splits: &PaintSplits| lifts.of_object(&hull, Some(HULL_PLACE), true, splits, ["palette/red"].into_iter());
    assert_eq!(numbers(&splits), Some(vec![0, 1]));
    assert_eq!(numbers(&PaintSplits::default()), None, "a paint that shows the mesh of the file has only its groups");
}

/// The heights of the squares that a vertex group lifts. `None`: the mesh has no such group.
fn lifted(names: &[String], mesh: &starbreaker_blend::relief_hosts::Mesh, group: &str) -> Option<Vec<f32>> {
    let number = names.iter().position(|name| name == group)? as u32;
    let groups = mesh.arrays.vertex_groups.iter().flatten().zip(&mesh.arrays.positions);
    let mut heights: Vec<f32> = groups.filter(|(groups, _)| groups.iter().any(|(own, _)| *own == number)).map(|(_, position)| position[2]).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    Some(heights)
}

/// `component_hatch_l` of the Sabre Raven EX (WOR-4165). A glow card lies under a relief. Where it glows it goes up over the relief,
/// and gets the lift too. In the paint `red` it does not glow and stays, so there both decal groups have the relief only.
#[test]
fn a_split_in_which_two_decal_groups_are_equal_names_the_own_group() {
    let card = |attributes: &str| {
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="hull" Shader="HardSurface" Opacity="1"/><Material Name="relief" Shader="MeshDecal" Opacity="1" StringGenMask="{POM}"/><Material Name="card" {attributes}/></SubMaterials></Material>"#
        );
        crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap()
    };
    let (own, red) = (card(r#"Shader="Illum" Opacity="0.19" Glow="0.05""#), card(r#"Shader="HardSurface" Opacity="1""#));
    let uncut = quads(&[(0, square(0.0, -0.02, -0.02)), (1, square(0.0, 0.01, 0.01)), (2, square(0.0, 0.005, 0.005))]);
    let node = crate::nmc::NmcNode {
        name: "hatch".into(), parent_index: None, world_to_bone: crate::NMC_IDENTITY, bone_to_world: crate::NMC_IDENTITY, scale: [1.0; 3],
        geometry_type: 0, properties: HashMap::new(),
    };
    let nmc = NodeMeshCombo { nodes: vec![node], material_indices: vec![0; 3] };
    let meshes = HashMap::from([(KEY.to_string(), Arc::new(MeshDataEntry::new(uncut.clone(), Some(own.clone()), Some(nmc), AssetSpace::Entity)))]);
    let worn = [Worn { asset: KEY, place: HULL_PLACE, paint: "red", materials: &red }];
    let mut lifts = PaintLifts::find(&meshes, &worn);
    let mut splits = PaintSplits::find(&HashMap::from([(KEY.to_string(), uncut)]), &meshes, &worn, &lifts, opaque_paint);
    splits.make_meshes(&[BlendAssetJob { blend_path: HULL.into(), mesh_name: "Hull".into(), blend_key: KEY.into() }], &[]).unwrap();

    let decals = identify_meshes_with_decals(&[(KEY.to_string(), super::paint_lifts::decal_sources(&own))]).unwrap().remove(0);
    let mut groups = HashMap::from([(KEY.to_string(), super::paint_lifts::decal_vertex_groups(&meshes[KEY], &Some(own), &decals).unwrap())]);
    lifts.add_to(&mut groups);
    let bytes = mesh_asset_blend("Hull", &meshes[KEY], groups.get(KEY), &[]).unwrap();
    let linked = mesh_object_refs_from_blend_bytes(&bytes).remove(0);
    let mut library = StoredMesh::read(&BlendFile::parse(&bytes).unwrap(), &linked.mesh_name).unwrap();
    let arrays = std::mem::take(&mut library.mesh);
    const OWN: &str = "starbreaker_decal_offset";
    const RED: &str = "starbreaker_decal_offset_1";
    let of_file = |group: &str| lifted(&library.group_names, &arrays, group).unwrap();
    assert_eq!((of_file(OWN).len(), of_file(RED)), (2, vec![0.01]), "the own paint lifts the card too");

    let hatch = LinkedMeshInstance {
        source_object_name: linked.object_name.clone(), mesh_name: linked.mesh_name.clone(), mesh_asset: HULL.into(), ..instance(linked.material_slots.clone())
    };
    let of_paints = splits.of_object(&hatch, Some(HULL_PLACE), std::iter::once("red")).unwrap();
    let split = of_paints[1].unwrap();
    let library = (std::sync::Arc::new(arrays), std::sync::Arc::new(library));
    let start = Starts::default().of(split, &library).unwrap().expect("a mesh of its own");
    let of_start = |group: &str| lifted(&start.stored.group_names, &start.mesh, group);
    assert_eq!((of_start(OWN), of_start(RED)), (Some(vec![0.01]), None), "the group of the paint repeats the own one");
    lifts.set_objects(&HashMap::from([(KEY.to_string(), vec![linked])]));
    let numbers = |splits: &PaintSplits| lifts.of_object(&hatch, Some(HULL_PLACE), true, splits, std::iter::once("red"));
    assert_eq!(numbers(&splits), None, "so the paint names the own group");
    assert_eq!(numbers(&PaintSplits::default()), Some(vec![0, 1]), "on the mesh of the file it has its own");
}
