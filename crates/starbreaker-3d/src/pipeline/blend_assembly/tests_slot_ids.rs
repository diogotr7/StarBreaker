//! Tests of the authored slot IDs (`slot_ids`): `scene.blend` takes each slot's
//! ID from the mesh file it links, also from a reused file of an older export.

use super::tests_5a_scene_blend::{object_block_by_name, parse_blend_blocks};
use super::tests_custom_normals::scene_instance;
use super::tests_decal_host::{mtl, scene, scene_with_authored_slots, POM};
use super::*;

fn ids(slots: &[BlendMaterialSlot]) -> Vec<Option<u32>> {
    slots.iter().map(|slot| slot.source_id).collect()
}

fn plain_mtl() -> Option<MtlFile> {
    mtl(&[("HardSurface", ""), ("HardSurface", ""), ("GlassPBR", "")])
}

#[test]
fn a_linked_mesh_gives_the_id_of_each_slot() {
    let pom = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", "")]);
    let mesh = scene_with_authored_slots();
    // The split slot repeats the decal's material, so it keeps the decal's ID.
    let bytes = mesh_to_blend("ids", &mesh, &pom, None, None, &[], &[]).unwrap();
    assert_eq!(ids(&mesh_object_refs_from_blend_bytes(&bytes)[0].material_slots), [Some(4), Some(9), Some(12), Some(9)]);

    let hosts: Vec<_> = mesh_object_refs_from_blend_bytes(&bytes)[0].material_slots.iter().map(|slot| slot.host_slot).collect();
    assert_eq!(hosts, [None, None, None, Some(0)], "the split slot has the host under it");

    // One slot with no authored ID does not take that of another slot.
    let mut partial = scene_with_authored_slots();
    partial.submeshes[1].source_material_id = None;
    let bytes = mesh_to_blend("ids", &partial, &plain_mtl(), None, None, &[], &[]).unwrap();
    assert_eq!(ids(&mesh_object_refs_from_blend_bytes(&bytes)[0].material_slots), [Some(4), None, Some(12)]);
}

#[test]
fn new_and_reused_mesh_files_have_the_same_link_data() {
    let job = BlendAssetJob {
        blend_path: "Data/link_data.blend".to_string(),
        mesh_name: "link_data".to_string(),
        blend_key: "data/link_data.blend".to_string(),
    };
    let mesh = scene_with_authored_slots();
    let vertex_count = mesh.positions.len();
    let entry = MeshDataEntry::new(mesh, plain_mtl(), None, AssetSpace::Entity);
    let map = HashMap::from([(job.blend_key.clone(), Arc::new(entry))]);
    let groups = HashMap::new();
    let new = build_native_blend_asset(&job, &map, &groups, &[], None).unwrap();

    assert_eq!(new.linked_mesh_refs.len(), 1);
    let link = &new.linked_mesh_refs[0];
    assert_eq!(link.object_name, job.mesh_name);
    assert_eq!(link.vertex_count, vertex_count);
    assert_eq!(ids(&link.material_slots), [Some(4), Some(9), Some(12)]);

    let file = new.file.as_ref().unwrap();
    let loader = |path: &str| (path == file.relative_path.as_str()).then(|| file.bytes.clone());
    let reused = build_native_blend_asset(&job, &map, &groups, &[], Some(&loader)).unwrap();
    assert!(reused.file.is_none());
    assert_eq!(reused.linked_mesh_refs, new.linked_mesh_refs);
    assert_eq!(reused.source_nodes, new.source_nodes);
}

#[test]
fn a_reused_mesh_file_gives_its_own_ids() {
    let job = BlendAssetJob {
        blend_path: "Data/ids.blend".to_string(),
        mesh_name: "ids".to_string(),
        blend_key: "data/ids.blend".to_string(),
    };
    // The mesh of this export has the IDs 4, 9 and 12.
    let entry = MeshDataEntry {
        mesh: scene_with_authored_slots(), materials: plain_mtl(), nmc: None, space: AssetSpace::Entity, parts: None, cut_time: std::time::Duration::ZERO,
    };
    let map = HashMap::from([(job.blend_key.clone(), Arc::new(entry))]);
    let reused_ids = |stored: &Mesh| {
        let bytes = mesh_to_blend("ids", stored, &plain_mtl(), None, None, &[], &[]).unwrap();
        let loader = move |_: &str| Some(bytes.clone());
        let built = build_native_blend_asset(&job, &map, &HashMap::new(), &[], Some(&loader)).unwrap();
        assert!(built.file.is_none(), "the stored file is reused");
        ids(&built.linked_mesh_refs[0].material_slots)
    };
    let mut other = scene_with_authored_slots();
    for (submesh, id) in other.submeshes.iter_mut().zip([1, 2, 3]) {
        submesh.source_material_id = Some(id);
    }
    assert_eq!(reused_ids(&other), [Some(1), Some(2), Some(3)]);
    // A file written before the exporter had IDs: no guess from the new list.
    assert_eq!(reused_ids(&scene()), [None, None, None]);
}

/// The int array property `starbreaker_source_material_ids` of the scene object.
fn object_slot_ids(slots: Vec<BlendMaterialSlot>) -> Option<Vec<i32>> {
    let instance = LinkedMeshInstance { material_slots: slots, ..scene_instance() };
    let bytes = create_scene_blend_with_instances("Ids", &[instance], &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let block = |ptr: u64| blocks.iter().find(|block| block.old_ptr == ptr).unwrap();
    let ptr_at = |data: &[u8], at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let object = object_block_by_name(&blocks, "HullMesh");
    let mut next = ptr_at(block(ptr_at(object.data, 344)).data, 96);
    while next != 0 {
        let property = block(next).data;
        if property[20..].starts_with(b"starbreaker_source_material_ids\0") {
            let values = block(ptr_at(property, 88)).data;
            return Some(values.chunks_exact(4).map(|v| i32::from_le_bytes(v.try_into().unwrap())).collect());
        }
        next = ptr_at(property, 0);
    }
    None
}

#[test]
fn the_scene_object_holds_the_id_of_each_slot() {
    let slot = |name: &str, source_id| BlendMaterialSlot { name: name.to_string(), source_id, host_slot: None, is_cards: false };
    // Two slots share a name (and so a placeholder) but not an ID.
    let slots = vec![slot("hull_mtl_trim_01", Some(4)), slot("hull_mtl_trim_01", Some(9)), slot("glass", None)];
    assert_eq!(object_slot_ids(slots), Some(vec![4, 9, -1]));
    assert_eq!(object_slot_ids(vec![slot("old", None)]), None, "an older mesh file has no IDs");
}

/// The mark of a slot with the cards of a far plant is in the mesh file, and a file of an older export, with no mark, is written again.
#[test]
fn a_mesh_file_says_which_slot_draws_the_cards_of_a_far_plant() {
    use crate::picture_cards::tests::{card, materials, mesh};
    let of = |sheets: &[[[f32; 3]; 4]], materials: Option<MtlFile>| {
        let job = BlendAssetJob { blend_path: "Data/far.blend".into(), mesh_name: "far".into(), blend_key: "data/far.blend".into() };
        let entry = MeshDataEntry::new(mesh(sheets, 0), materials, None, AssetSpace::Entity);
        (HashMap::from([(job.blend_key.clone(), Arc::new(entry))]), job)
    };
    let build = |(map, job): &(HashMap<String, Arc<MeshDataEntry>>, BlendAssetJob), stored: Option<Vec<u8>>| {
        let loader = move |_: &str| stored.clone();
        build_native_blend_asset(job, map, &HashMap::new(), &[], Some(&loader)).unwrap()
    };
    let marks = |built: &BuiltBlendAsset| built.linked_mesh_refs[0].material_slots.iter().map(|slot| slot.is_cards).collect::<Vec<_>>();
    let crossed = [card(0.0, 3.0, 0.0), card(90.0, 3.0, 0.0)];
    let cards = of(&crossed, Some(materials()));
    let new = build(&cards, None);
    assert_eq!([marks(&new), marks(&build(&of(&crossed[..1], Some(materials())), None))], [[true], [false]]);

    let reused = build(&cards, Some(new.file.unwrap().bytes));
    assert!(reused.file.is_none() && marks(&reused) == [true]);
    let old = build(&of(&crossed, None), None).file.unwrap().bytes;
    let again = build(&cards, Some(old));
    assert!(again.file.is_some() && marks(&again) == [true]);
}
