//! Interior CGA rig tests (WOR-1540): an interior `.cga` placement (an
//! `SCItemDoor` leaf) keeps its NMC nodes in its native `.blend` asset, so a
//! door clip finds the node it moves by name; the hierarchy is turned to scene
//! axes (where an interior CGF turns its vertices) by an `<asset>_scene_axes`
//! node below the wrapper, which stays identity because the add-on resets an
//! interior template's root (WOR-1569). An interior CGA asset left on disk by
//! an older export (flat, or with no scene-axes node) is written again.

use super::*;
use crate::pipeline::{ExportFormat, ExportKind};
use crate::nmc::NmcNode;
use crate::types::{Mesh, SubMesh};

fn node(name: &str, parent_index: Option<u16>, translation: [f32; 3]) -> NmcNode {
    let [x, y, z] = translation;
    NmcNode {
        name: name.to_string(),
        parent_index,
        world_to_bone: [[1.0, 0.0, 0.0, -x], [0.0, 1.0, 0.0, -y], [0.0, 0.0, 1.0, -z]],
        bone_to_world: [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]],
        scale: [1.0, 1.0, 1.0],
        geometry_type: 0,
        properties: HashMap::new(),
    }
}

/// A door asset as the game authors one: a root wrapper node named as the
/// file, and the moving leaf under it carrying the geometry.
fn door_entry(space: AssetSpace) -> MeshDataEntry {
    let mesh = Mesh {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        indices: vec![0, 1, 2],
        uvs: None,
        secondary_uvs: None,
        normals: None,
        tangents: None,
        colors: None,
        submeshes: vec![SubMesh {
            zone: None,
            material_name: Some("mat".to_string()),
            material_id: 0,
            source_material_id: None,
            first_index: 0,
            num_indices: 3,
            first_vertex: 0,
            num_vertices: 3,
            node_parent_index: 1,
        }],
        model_min: [0.0, 0.0, 0.0],
        model_max: [1.0, 1.0, 0.0],
        scaling_min: [0.0, 0.0, 0.0],
        scaling_max: [1.0, 1.0, 0.0],
        skin: None,
        morph_targets: Vec::new(),
    };
    let nmc = NodeMeshCombo {
        nodes: vec![node("door_asset", None, [0.0; 3]), node("leaf", Some(0), [1.0, 2.0, 3.0])],
        material_indices: vec![0],
    };
    MeshDataEntry { mesh, materials: None, nmc: Some(nmc), space, parts: None }
}

fn build(space: AssetSpace) -> BuiltBlendAsset {
    let job = BlendAssetJob {
        blend_path: "Data/door_asset_LOD0.blend".to_string(),
        mesh_name: "door_asset_LOD0".to_string(),
        blend_key: "data/door_asset_lod0.blend".to_string(),
    };
    let map = HashMap::from([(job.blend_key.clone(), door_entry(space))]);
    build_native_blend_asset(&job, &map, &HashMap::new(), &[], None).unwrap()
}

#[test]
fn interior_cga_asset_keeps_the_node_a_clip_moves() {
    let built = build(AssetSpace::InteriorRig);
    let leaf = built
        .linked_mesh_refs
        .iter()
        .find(|r| r.object_name == "leaf")
        .expect("the clip target node is an object of the asset");
    assert_eq!(leaf.object_loc, [1.0, 2.0, 3.0], "the node keeps its local transform (its bind pose)");

    // The add-on's import_package resets the root of an interior template, so
    // the wrapper stays identity and a node below it turns the hierarchy to
    // scene axes, as the flat path turns its vertices: (x, y, z) -> (x, -z, y).
    let names = leaf.ancestors.iter().map(|a| a.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["door_asset", "door_asset_scene_axes", "door_asset_mesh"]);
    let quat = |q: [f32; 4]| glam::Quat::from_xyzw(q[1], q[2], q[3], q[0]);
    let wrapper = &leaf.ancestors[0];
    assert_eq!(wrapper.loc, [0.0; 3]);
    assert!(quat(wrapper.quat).abs_diff_eq(glam::Quat::IDENTITY, 1e-6), "wrapper: {:?}", wrapper.quat);
    // World position below the (reset) wrapper.
    let world = leaf.ancestors[1..].iter().rev().fold(glam::Vec3::from(leaf.object_loc), |p, a| {
        glam::Vec3::from(a.loc) + quat(a.quat) * (glam::Vec3::from(a.scale) * p)
    });
    assert!(world.abs_diff_eq(glam::Vec3::new(1.0, -3.0, 2.0), 1e-5), "leaf in scene axes: {world}");
}

#[test]
fn interior_cgf_asset_stays_one_flat_mesh() {
    let built = build(AssetSpace::InteriorFlat);
    assert_eq!(built.linked_mesh_refs.len(), 1);
    assert_eq!(built.linked_mesh_refs[0].object_name, "leaf");
    assert!(built.linked_mesh_refs[0].ancestors.is_empty());
}

#[test]
fn decomposed_export_keeps_the_rig_of_an_interior_cga_in_every_mesh_format() {
    for format in [ExportFormat::Blend, ExportFormat::Glb] {
        let opts = ExportOptions { kind: ExportKind::Decomposed, format, ..ExportOptions::default() };
        assert!(crate::pipeline::interior_keeps_rig(&opts, "Objects/door/drak_door.CGA"), "{format:?}");
        assert!(!crate::pipeline::interior_keeps_rig(&opts, "Objects/wall/drak_wall.cgf"), "{format:?}");
    }
    let bundled = ExportOptions { kind: ExportKind::Bundled, ..ExportOptions::default() };
    assert!(!crate::pipeline::interior_keeps_rig(&bundled, "Objects/door/drak_door.cga"));
}

#[test]
fn an_interior_cga_asset_on_disk_without_its_scene_axes_node_is_written_again() {
    let job = BlendAssetJob {
        blend_path: "Data/door_asset_LOD0.blend".to_string(),
        mesh_name: "door_asset_LOD0".to_string(),
        blend_key: "data/door_asset_lod0.blend".to_string(),
    };
    let stored = |space| build(space).file.expect("a new asset").bytes;
    // A rig asset written before WOR-1569: the hierarchy with no scene-axes
    // node (WOR-1540 turned it at the wrapper, which the add-on resets).
    let entry = door_entry(AssetSpace::InteriorRig);
    let wrapper_turned = mesh_to_blend_hierarchy(
        &job.mesh_name,
        &entry.mesh,
        &entry.materials,
        entry.nmc.as_ref().unwrap(),
        None,
        None,
    )
    .unwrap();
    let map = HashMap::from([(job.blend_key.clone(), entry)]);
    for (label, bytes, reused) in [
        ("flat", stored(AssetSpace::InteriorFlat), false),
        ("rig, no scene-axes node", wrapper_turned, false),
        ("rig", stored(AssetSpace::InteriorRig), true),
    ] {
        let loader = |path: &str| (path == job.blend_path).then(|| bytes.clone());
        let built = build_native_blend_asset(&job, &map, &HashMap::new(), &[], Some(&loader)).unwrap();
        assert_eq!(built.file.is_none(), reused, "{label} on disk");
    }
}
