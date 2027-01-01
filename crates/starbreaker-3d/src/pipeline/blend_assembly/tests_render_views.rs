//! Every `.blend` that we write has the two render views of a new Blender scene (WOR-5033): a ship or interior
//! `scene.blend`, a mesh file with one object and a mesh file with a node tree. Planets: `planet_scene.rs`.

use super::*;
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, ptr_at, BlendFile, Block};

use crate::types::SubMesh;

fn triangle() -> Mesh {
    let mut mesh = Mesh::empty();
    mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    mesh.indices = vec![0, 1, 2];
    mesh.submeshes = vec![SubMesh { zone: None,
        material_name: Some("mat".to_string()),
        material_id: 0,
        source_material_id: None,
        first_index: 0,
        num_indices: 3,
        first_vertex: 0,
        num_vertices: 3,
        node_parent_index: 0,
    }];
    mesh
}

/// The names and the suffixes of the views, by the links of the list. Blender finds them only in the DATA blocks directly after the scene.
fn views(bytes: &[u8]) -> Vec<[String; 2]> {
    let file = BlendFile::parse(bytes).unwrap();
    let view = layout("SceneRenderView");
    let blocks: Vec<Block> = file.blocks().skip_while(|block| block.code != *b"SC\0\0").collect();
    let in_scene: Vec<&Block> = blocks[1..].iter().take_while(|block| block.code == *b"DATA").collect();
    let list = layout("Scene").offset("r.views");
    let [mut next, last] = [0, 8].map(|end| ptr_at(blocks[0].data, list + end));
    let (mut found, mut before) = (Vec::new(), 0);
    while next != 0 {
        let block = in_scene.iter().find(|block| block.old_ptr == next).expect("the view is in the DATA of the scene");
        assert_eq!((block.sdna, ptr_at(block.data, view.offset("prev"))), (view.sdna_index, before));
        found.push(["name", "suffix"].map(|field| cstr(block.data, view.offset(field), 64).to_owned()));
        before = next;
        next = ptr_at(block.data, view.offset("next"));
    }
    assert_eq!(last, before);
    found
}

#[test]
fn every_scene_has_the_render_views_of_a_new_blender_file() {
    let node = crate::nmc::NmcNode {
        name: "root".to_string(),
        parent_index: None,
        world_to_bone: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        bone_to_world: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        scale: [1.0; 3],
        geometry_type: 0,
        properties: HashMap::new(),
    };
    let nodes = NodeMeshCombo { nodes: vec![node], material_indices: vec![] };
    let files = [
        ("scene.blend", create_scene_blend("Ship", 1, "Data/Objects", &[]).unwrap()),
        ("mesh", mesh_to_blend("part", &triangle(), &None, None, None, &[], &[]).unwrap()),
        ("mesh with nodes", mesh_to_blend("parts_LOD0", &triangle(), &None, Some(&nodes), None, &[], &[]).unwrap()),
    ];
    let without: Vec<_> = files.iter().filter(|(_, bytes)| views(bytes) != [["left", "_L"], ["right", "_R"]]).map(|(name, _)| *name).collect();
    assert!(without.is_empty(), "no render views: {without:?}");
}
