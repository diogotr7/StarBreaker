//! Rig parity tests for the `.blend` writers: a skinned mesh with a skeleton
//! gets an armature object and an Armature modifier bound to it; morph
//! targets become shape keys. In scene.blend each entity with a skeleton gets
//! its armature at its anchor, skins bind to the armature holding their joints
//! and NMC node objects follow their same-named bone (Copy Transforms).

use super::tests_5a_scene_blend::{BlendBlock, cstr_at, mesh_block_by_name, object_block_by_name, parse_blend_blocks};
use super::*;
use crate::mesh_rig::{MorphTarget, Skin};
use crate::skeleton::Bone;
use crate::types::{Mesh, SubMesh};
use starbreaker_blend::armature::{OB_ARMATURE, SDNA_IDX_ARMATURE_MODIFIER, SDNA_IDX_BONE};
use starbreaker_blend::shape_keys::{MESH_KEY_OFFSET, SDNA_IDX_KEY_BLOCK};

fn ptr(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(data[off..off + 8].try_into().unwrap())
}

fn bone(name: &str, parent: Option<u16>, at: [f32; 3]) -> Bone {
    Bone {
        name: name.into(),
        parent_index: parent,
        object_node_index: None,
        local_position: at,
        local_rotation: [1.0, 0.0, 0.0, 0.0],
        world_position: at,
        world_rotation: [1.0, 0.0, 0.0, 0.0],
        bind_world_position: at,
        bind_world_rotation: [1.0, 0.0, 0.0, 0.0],
    }
}

pub(super) fn bones() -> Vec<Bone> {
    vec![bone("root", None, [0.0; 3]), bone("jaw", Some(0), [0.0, 0.0, 1.0])]
}

fn triangle(skinned: bool, morphs: bool) -> Mesh {
    let mut mesh = Mesh::empty();
    mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    mesh.indices = vec![0, 1, 2];
    mesh.submeshes = vec![SubMesh { zone: None,
        material_name: Some("mat".into()),
        material_id: 0,
        source_material_id: None,
        first_index: 0,
        num_indices: 3,
        first_vertex: 0,
        num_vertices: 3,
        node_parent_index: 0,
    }];
    if skinned {
        mesh.skin = Some(Skin {
            joint_names: vec!["jaw".into(), "root".into()],
            joints: vec![[0; 8]; 3],
            weights: vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]; 3],
        });
    }
    if morphs {
        mesh.morph_targets = vec![MorphTarget { name: "bs_000".into(), position_deltas: vec![[0.0, 0.0, 0.5]; 3], normal_deltas: None }];
    }
    mesh
}

fn armature_objects<'a>(blocks: &'a [BlendBlock<'a>]) -> Vec<&'a BlendBlock<'a>> {
    blocks
        .iter()
        .filter(|b| b.code == b"OB\0\0" && i16::from_le_bytes(b.data[416..418].try_into().unwrap()) == OB_ARMATURE)
        .collect()
}

/// The skinned mesh's first modifier is an Armature modifier bound to the
/// file's armature object, whose armature carries one bone per skeleton bone.
#[test]
fn skinned_flat_mesh_binds_an_armature_modifier() {
    let bytes = mesh_to_blend("head", &triangle(true, false), &None, None, None, &bones(), &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let rigs = armature_objects(&blocks);
    assert_eq!(rigs.len(), 1, "one armature object");
    let rig = rigs[0];
    let mesh_object = object_block_by_name(&blocks, "head");
    let first_modifier = ptr(mesh_object.data, 656);
    let modifier = blocks.iter().find(|b| b.old_ptr == first_modifier).expect("first modifier block");
    assert_eq!(modifier.sdna, SDNA_IDX_ARMATURE_MODIFIER, "the Armature modifier comes first");
    assert_eq!(ptr(modifier.data, 128), rig.old_ptr, "bound to the armature object");
    assert_ne!(ptr(modifier.data, 0), 0, "the existing modifiers follow");
    let bone_names: Vec<&str> = blocks.iter().filter(|b| b.sdna == SDNA_IDX_BONE).map(|b| cstr_at(b.data, 64, 64)).collect();
    assert_eq!(bone_names, vec!["root", "jaw"]);
}

/// Bones without a skinned mesh still become an armature (the glTF writer
/// emits them as nodes too), but nothing gets an Armature modifier.
#[test]
fn unskinned_mesh_gets_no_armature_modifier() {
    let bytes = mesh_to_blend("prop", &triangle(false, false), &None, None, None, &bones(), &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    assert_eq!(armature_objects(&blocks).len(), 1);
    assert!(!blocks.iter().any(|b| b.sdna == SDNA_IDX_ARMATURE_MODIFIER));
    let plain = mesh_to_blend("plain", &triangle(false, false), &None, None, None, &[], &[]).unwrap();
    assert!(armature_objects(&parse_blend_blocks(&plain)).is_empty(), "no skeleton, no armature");
}

/// Morph targets become relative shape keys: Basis + one block per target,
/// referenced from `Mesh.key`.
#[test]
fn morph_targets_become_shape_keys() {
    let bytes = mesh_to_blend("head", &triangle(false, true), &None, None, None, &[], &[]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let mesh = mesh_block_by_name(&blocks, "head");
    let key = blocks.iter().find(|b| b.code == b"KE\0\0").expect("Key block");
    assert_eq!(ptr(mesh.data, MESH_KEY_OFFSET), key.old_ptr);
    assert_eq!(ptr(key.data, 480), mesh.old_ptr, "Key.from");
    let names: Vec<&str> = blocks.iter().filter(|b| b.sdna == SDNA_IDX_KEY_BLOCK).map(|b| cstr_at(b.data, 48, 64)).collect();
    assert_eq!(names, vec!["Basis", "bs_000"]);
}

fn scene_instance(id: usize, name: &str, parent: Option<&str>, asset: &str) -> LinkedMeshInstance {
    LinkedMeshInstance {
        scene_instance_id: id,
        landing_gear_index: None,
        ui_bindings: Vec::new(),
        entity_name: name.to_string(),
        parent_entity_name: parent.map(str::to_string),
        parent_empty_name: None,
        parent_empty_parent_entity_name: None,
        parent_empty_parent_node_name: None,
        parent_empty_loc: [0.0; 3],
        parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
        parent_empty_scale: [1.0; 3],
        is_interior: false,
        source_object_name: name.to_string(),
        name: name.to_string(),
        mesh_name: name.to_string(),
        material_slots: Vec::new(),
        material_sidecar: None,
        palette_id: None,
        source_ancestors: Vec::new(),
        source_nodes: Vec::new(),
        source_loc: [0.0; 3],
        source_quat: [1.0, 0.0, 0.0, 0.0],
        source_scale: [1.0; 3],
        source_parent_name: None,
        parent_node_name: None,
        blend_path: format!("//../../{asset}"),
        mesh_asset: asset.to_string(),
        position: [0.0; 3],
        rotation: [1.0, 0.0, 0.0, 0.0],
        scale: [1.0; 3],
        hidden: false,
        missile_without_offset: false,
        instance_glow: None,
    }
}

/// scene.blend gets one armature for the package skeleton; every skinned
/// mesh object (root and children) binds to it, unskinned ones do not.
#[test]
fn scene_blend_binds_skinned_objects_to_one_armature() {
    let instances = [
        scene_instance(0, "head", None, "Data/Objects/head.blend"),
        scene_instance(1, "teeth", Some("head"), "Data/Objects/teeth.blend"),
        scene_instance(2, "prop", Some("head"), "Data/Objects/prop.blend"),
    ];
    let joints: &[&str] = &["jaw", "root"];
    let bytes = scene_rig_bytes(
        &instances,
        bones(),
        &[],
        &[("Data/Objects/head.blend", joints), ("Data/Objects/teeth.blend", joints)],
    );
    let blocks = parse_blend_blocks(&bytes);
    let rigs = armature_objects(&blocks);
    assert_eq!(rigs.len(), 1);
    let head = object_block_by_name(&blocks, "head");
    assert_eq!(ptr(rigs[0].data, 496), ptr(head.data, 496), "armature shares the root mesh's parent");
    let first_modifier_sdna = |name: &str| {
        let first = ptr(object_block_by_name(&blocks, name).data, 656);
        let modifier = blocks.iter().find(|b| b.old_ptr == first).unwrap();
        (modifier.sdna, ptr(modifier.data, 128))
    };
    assert_eq!(first_modifier_sdna("head"), (SDNA_IDX_ARMATURE_MODIFIER, rigs[0].old_ptr));
    assert_eq!(first_modifier_sdna("teeth"), (SDNA_IDX_ARMATURE_MODIFIER, rigs[0].old_ptr));
    assert_ne!(first_modifier_sdna("prop").0, SDNA_IDX_ARMATURE_MODIFIER);
    let collected = blocks
        .iter()
        .filter(|b| b.sdna == starbreaker_blend::SDNA_IDX_COLLECTION_OBJECT)
        .any(|b| ptr(b.data, 16) == rigs[0].old_ptr);
    assert!(collected, "the armature is in a collection");
}

pub(super) fn clip(name: &str) -> crate::clip::Clip {
    use crate::clip::{BoneTrack, Keys, ScalarTrack};
    crate::clip::Clip {
        name: name.into(),
        bones: vec![BoneTrack {
            bone: "jaw".into(),
            rotation: Some(Keys { times: vec![0.0, 2.0], values: vec![[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]] }),
            translation: None,
        }],
        morphs: vec![ScalarTrack { name: "bs_000".into(), keys: Keys { times: vec![0.0, 1.0], values: vec![0.0, 1.0] } }],
        material_params: Vec::new(),
    }
}

/// Clips become actions: bone tracks on the armature object, morph tracks
/// on the mesh's shape-key Key, each assigned through `AnimData`; extra
/// clips are kept with a fake user; the scene plays to the last key.
#[test]
fn clips_become_assigned_actions() {
    use starbreaker_blend::action::{ID_ADT_OFFSET, SDNA_IDX_ANIM_DATA};
    let bytes = mesh_to_blend("head", &triangle(true, true), &None, None, None, &bones(), &[clip("smile"), clip("blink")]).unwrap();
    let blocks = parse_blend_blocks(&bytes);
    let actions: Vec<&BlendBlock> = blocks.iter().filter(|b| b.code == b"AC\0\0").collect();
    let names: Vec<&str> = actions.iter().map(|a| cstr_at(a.data, 42, 64)).collect();
    assert_eq!(names, vec!["smile", "blink", "smile_shapes", "blink_shapes"]);
    let rig = armature_objects(&blocks)[0];
    let adt = blocks.iter().find(|b| b.old_ptr == ptr(rig.data, ID_ADT_OFFSET)).expect("armature AnimData");
    assert_eq!(adt.sdna, SDNA_IDX_ANIM_DATA);
    assert_eq!(ptr(adt.data, 0), actions[0].old_ptr, "first clip assigned");
    let key = blocks.iter().find(|b| b.code == b"KE\0\0").unwrap();
    let key_adt = blocks.iter().find(|b| b.old_ptr == ptr(key.data, ID_ADT_OFFSET)).expect("key AnimData");
    assert_eq!(ptr(key_adt.data, 0), actions[2].old_ptr);
    let fake_user = |a: &BlendBlock| i16::from_le_bytes(a.data[298..300].try_into().unwrap()) & (1 << 9) != 0;
    assert!(!fake_user(actions[0]) && fake_user(actions[1]) && fake_user(actions[3]));
    let scene = blocks.iter().find(|b| b.code == b"SC\0\0").unwrap();
    assert_eq!(i32::from_le_bytes(scene.data[1040..1044].try_into().unwrap()), 49, "2 s at 24 fps from frame 1");
}

/// Each mesh object with three vertices.
fn vertex_counts(instances: &[LinkedMeshInstance]) -> HashMap<(String, String), usize> {
    instances.iter().map(|instance| ((instance.mesh_asset.to_ascii_lowercase(), instance.source_object_name.clone()), 3)).collect()
}

fn scene_rig_bytes(
    instances: &[LinkedMeshInstance],
    root_bones: Vec<Bone>,
    child_bones: &[(&str, Vec<Bone>)],
    skins: &[(&str, &[&str])],
) -> Vec<u8> {
    let bones_by_asset: HashMap<String, Vec<Bone>> = child_bones.iter().map(|(a, b)| (a.to_ascii_lowercase(), b.clone())).collect();
    let skin_joints: HashMap<String, Vec<String>> =
        skins.iter().map(|(a, j)| (a.to_ascii_lowercase(), j.iter().map(|s| s.to_string()).collect())).collect();
    let rig = SceneRig { root_bones: &root_bones, bones_by_asset: &bones_by_asset, skin_joints: &skin_joints, vertex_counts: &vertex_counts(instances), clips: &[] };
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Test", "ship", instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, Some(&rig), None,
    )
    .unwrap()
}

fn armature_named<'a>(blocks: &'a [BlendBlock<'a>], name: &str) -> &'a BlendBlock<'a> {
    let rig = object_block_by_name(blocks, name);
    assert_eq!(i16::from_le_bytes(rig.data[416..418].try_into().unwrap()), OB_ARMATURE, "{name} is an armature");
    rig
}

/// (subtarget, target) of an object's Copy Transforms constraint, checking
/// the local-to-local, after-full layout the link rule needs.
fn bone_link(blocks: &[BlendBlock], object: &str) -> Option<(String, u64)> {
    use starbreaker_blend::constraint::*;
    let first = ptr(object_block_by_name(blocks, object).data, OBJECT_CONSTRAINTS_OFFSET);
    if first == 0 {
        return None;
    }
    let con = blocks.iter().find(|b| b.old_ptr == first).expect("constraint block");
    assert_eq!(con.sdna, SDNA_IDX_CONSTRAINT);
    assert_eq!(i16::from_le_bytes(con.data[24..26].try_into().unwrap()), CONSTRAINT_TYPE_TRANSLIKE);
    assert_eq!((con.data[28], con.data[29]), (CONSTRAINT_SPACE_LOCAL, CONSTRAINT_SPACE_LOCAL));
    let data = blocks.iter().find(|b| b.old_ptr == ptr(con.data, 16)).expect("constraint data");
    assert_eq!(data.sdna, SDNA_IDX_TRANS_LIKE_CONSTRAINT);
    assert_eq!(data.data[12], TRANSLIKE_MIX_AFTER_FULL);
    Some((cstr_at(data.data, 16, 64).to_string(), ptr(data.data, 0)))
}

/// The bones are in entity space: the armature sits at the entity's anchor
/// with an identity local transform, not at the root mesh object (an NMC
/// node with its own offset).
#[test]
fn scene_armature_sits_at_the_entity_anchor() {
    let mut body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    body.source_loc = [0.001, 0.232, -0.443];
    let bytes = scene_rig_bytes(&[body], vec![bone("ship", None, [0.0; 3]), bone("body", Some(0), [0.001, 0.232, -0.443])], &[], &[]);
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "ship_armature");
    assert_eq!(ptr(rig.data, 496), object_block_by_name(&blocks, "body_anchor").old_ptr, "parented to the entity anchor");
    let f = |off: usize| f32::from_le_bytes(rig.data[off..off + 4].try_into().unwrap());
    assert_eq!([f(736), f(740), f(744)], [0.0; 3], "identity location");
    assert_eq!([f(820), f(824), f(828), f(832)], [1.0, 0.0, 0.0, 0.0], "identity rotation");
}

/// Each NMC node object whose node has a bone of the same name in its own
/// entity's armature follows that bone (Copy Transforms); others do not.
#[test]
fn node_objects_follow_their_same_named_bone() {
    let body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    let mut canopy = scene_instance(0, "canopy", None, "Data/Objects/ship.blend");
    canopy.source_parent_name = Some("body".into());
    let mut decal = scene_instance(0, "decal", None, "Data/Objects/ship.blend");
    decal.source_parent_name = Some("body".into());
    let ship_bones = vec![bone("ship", None, [0.0; 3]), bone("body", Some(0), [0.0; 3]), bone("canopy", Some(1), [0.0, 1.0, 0.0])];
    let bytes = scene_rig_bytes(&[body, canopy, decal], ship_bones, &[], &[]);
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "ship_armature");
    assert_eq!(bone_link(&blocks, "canopy"), Some(("canopy".to_string(), rig.old_ptr)));
    assert_eq!(bone_link(&blocks, "body"), Some(("body".to_string(), rig.old_ptr)));
    assert_eq!(bone_link(&blocks, "decal"), None, "no bone of that name");
}

/// An asset whose root NMC node has a mesh and the asset's name is written as
/// an identity wrapper of that name with the node's object `<name>_mesh` under
/// it (`nmc_export_object_names`). The node's bone drives the `_mesh` object,
/// which sits at the node frame, not the wrapper (WOR-1625: a turned root node
/// left its bone 90° off the wrapper).
#[test]
fn renamed_root_node_object_follows_the_root_bone_not_the_wrapper() {
    let body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    let wrapper = LinkedSourceAncestor { name: "life".into(), loc: [0.0; 3], quat: [1.0, 0.0, 0.0, 0.0], scale: [1.0; 3] };
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let mut root = scene_instance(1, "life_mesh", Some("body"), "Data/Objects/life.blend");
    root.source_ancestors = vec![wrapper];
    root.source_quat = [h, 0.0, 0.0, h];
    let mut slot = scene_instance(1, "slot", Some("body"), "Data/Objects/life.blend");
    slot.source_parent_name = Some("life_mesh".into());
    let mut life_bone = bone("life", None, [0.0; 3]);
    life_bone.bind_world_rotation = [h, 0.0, 0.0, h];
    let bytes = scene_rig_bytes(
        &[body, root, slot],
        vec![bone("ship", None, [0.0; 3])],
        &[("Data/Objects/life.blend", vec![life_bone, bone("slot", Some(0), [0.0, 0.0, 1.0])])],
        &[],
    );
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "life_mesh_armature");
    assert_eq!(bone_link(&blocks, "life_mesh"), Some(("life".to_string(), rig.old_ptr)), "the node object follows its bone");
    assert_eq!(bone_link(&blocks, "life_mesh_0_life"), None, "the wrapper is not the node");
    assert_eq!(bone_link(&blocks, "slot"), Some(("slot".to_string(), rig.old_ptr)));
}

/// Only the ASSET WRAPPER's name is renamed to `<name>_mesh`: a node `X` with
/// an ordinary NMC child `X_mesh` deeper in the tree (Clipper nacelles) keeps
/// both links by their own names.
#[test]
fn a_deep_name_mesh_child_is_not_a_renamed_root() {
    let body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    let ancestor = |name: &str| LinkedSourceAncestor { name: name.into(), loc: [0.0; 3], quat: [1.0, 0.0, 0.0, 0.0], scale: [1.0; 3] };
    let mut nacelle = scene_instance(1, "nacelle_mesh", Some("body"), "Data/Objects/pod.blend");
    nacelle.source_ancestors = vec![ancestor("pod"), ancestor("nacelle")];
    nacelle.source_parent_name = Some("nacelle".into());
    let bytes = scene_rig_bytes(
        &[body, nacelle],
        vec![bone("ship", None, [0.0; 3])],
        &[("Data/Objects/pod.blend", vec![bone("pod", None, [0.0; 3]), bone("nacelle", Some(0), [0.0; 3]), bone("nacelle_mesh", Some(1), [0.0; 3])])],
        &[],
    );
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "nacelle_mesh_armature");
    assert_eq!(bone_link(&blocks, "nacelle_mesh"), Some(("nacelle_mesh".to_string(), rig.old_ptr)));
    assert_eq!(bone_link(&blocks, "nacelle_mesh_1_nacelle"), Some(("nacelle".to_string(), rig.old_ptr)));
}

/// In an interior rig `<asset>_scene_axes` sits between the wrapper and the
/// NMC roots, so the renamed root's parent is the axes node, not the wrapper:
/// it still follows the wrapper-named bone.
#[test]
fn renamed_root_under_scene_axes_follows_the_root_bone() {
    let body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    let ancestor = |name: &str| LinkedSourceAncestor { name: name.into(), loc: [0.0; 3], quat: [1.0, 0.0, 0.0, 0.0], scale: [1.0; 3] };
    let mut root = scene_instance(1, "life_mesh", Some("body"), "Data/Objects/life.blend");
    root.source_ancestors = vec![ancestor("life"), ancestor("life_scene_axes")];
    root.source_parent_name = Some("life_scene_axes".into());
    let bytes = scene_rig_bytes(
        &[body, root],
        vec![bone("ship", None, [0.0; 3])],
        &[("Data/Objects/life.blend", vec![bone("life", None, [0.0; 3])])],
        &[],
    );
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "life_mesh_armature");
    assert_eq!(bone_link(&blocks, "life_mesh"), Some(("life".to_string(), rig.old_ptr)));
    assert_eq!(bone_link(&blocks, "life_mesh_0_life"), None, "the wrapper is not the node");
}

/// A skinned child entity whose joints are its own skeleton's (not the
/// ship's) gets its own armature at its own anchor and binds to it; the
/// child's nodes link only to bones of their own entity.
#[test]
fn skinned_child_entity_binds_to_its_own_armature() {
    let body = scene_instance(0, "body", None, "Data/Objects/ship.blend");
    let thruster = scene_instance(1, "thruster", Some("body"), "Data/Objects/thruster_skin.blend");
    let mut nozzle_named = scene_instance(2, "canopy", Some("body"), "Data/Objects/gun.blend");
    nozzle_named.source_object_name = "canopy".into();
    let ship_bones = vec![bone("ship", None, [0.0; 3]), bone("canopy", Some(0), [0.0; 3])];
    let thruster_bones = vec![bone("BONE_root", None, [0.0; 3]), bone("BONE_nozzle", Some(0), [0.0, 0.0, 1.0])];
    let bytes = scene_rig_bytes(
        &[body, thruster, nozzle_named],
        ship_bones,
        &[("Data/Objects/thruster_skin.blend", thruster_bones)],
        &[("Data/Objects/thruster_skin.blend", &["BONE_nozzle", "BONE_root"])],
    );
    let blocks = parse_blend_blocks(&bytes);
    let own = armature_named(&blocks, "thruster_armature");
    assert_eq!(ptr(own.data, 496), object_block_by_name(&blocks, "thruster_anchor").old_ptr);
    let first = ptr(object_block_by_name(&blocks, "thruster").data, 656);
    let modifier = blocks.iter().find(|b| b.old_ptr == first).unwrap();
    assert_eq!((modifier.sdna, ptr(modifier.data, 128)), (SDNA_IDX_ARMATURE_MODIFIER, own.old_ptr));
    assert_eq!(bone_link(&blocks, "canopy"), None, "the gun's 'canopy' node is not the ship's canopy bone");
}

/// A root without geometry has no instance: its armature sits at the entity
/// root object, and the children's skins still bind to it.
#[test]
fn rootless_package_armature_sits_at_the_entity_root() {
    let shirt = scene_instance(1, "shirt", Some("character"), "Data/Objects/shirt.blend");
    let joints: &[&str] = &["jaw", "root"];
    let bytes = scene_rig_bytes(&[shirt], bones(), &[], &[("Data/Objects/shirt.blend", joints)]);
    let blocks = parse_blend_blocks(&bytes);
    let rig = armature_named(&blocks, "ship_armature");
    assert_eq!(ptr(rig.data, 496), object_block_by_name(&blocks, "ship").old_ptr, "parented to the entity root");
    let first = ptr(object_block_by_name(&blocks, "shirt").data, 656);
    let modifier = blocks.iter().find(|b| b.old_ptr == first).unwrap();
    assert_eq!((modifier.sdna, ptr(modifier.data, 128)), (SDNA_IDX_ARMATURE_MODIFIER, rig.old_ptr));
}

/// A bone of the package skeleton is further up than the parent part: a child
/// that names one is parented to it, any other child hangs on its parent part.
#[test]
fn child_of_a_part_takes_a_package_bone_before_the_part() {
    let on = |id: usize, name: &str, node: &str| LinkedMeshInstance {
        parent_node_name: Some(node.to_string()),
        ..scene_instance(id, name, Some("turret"), "Data/Objects/gun.blend")
    };
    let bytes = scene_rig_bytes(
        &[
            scene_instance(0, "ship", None, "Data/Objects/ship.blend"),
            scene_instance(1, "turret", Some("ship"), "Data/Objects/turret.blend"),
            on(2, "gun", "JAW"),
            on(3, "ring", "no_such_node"),
        ],
        bones(),
        &[],
        &[("Data/Objects/ship.blend", &["jaw", "root"])],
    );
    let blocks = parse_blend_blocks(&bytes);
    let parent = |name: &str| ptr(object_block_by_name(&blocks, name).data, 496);
    assert_eq!(parent("gun_anchor"), armature_objects(&blocks)[0].old_ptr);
    assert_eq!(cstr_at(object_block_by_name(&blocks, "gun_anchor").data, 432, 64), "jaw");
    assert_eq!(parent("ring_anchor"), object_block_by_name(&blocks, "turret_anchor").old_ptr);
}
