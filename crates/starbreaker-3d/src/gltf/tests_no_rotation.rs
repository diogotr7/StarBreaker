//! `noRotation` parts of a turned item: the flag drops the rotation of the port
//! helper, not that of the item the part belongs to. Both export paths are
//! checked: the bundled GLB and the decomposed `local_transform_sc`.

use super::glb_builder::GlbBuilder;
use crate::pipeline::MaterialMode;
use crate::types::EntityPayload;
use glam::{EulerRot, Mat4, Quat, Vec3};
use gltf_json as json;

const OFFSET: Vec3 = Vec3::new(0.0, 4.0, 0.0);

/// A ship with one "gun" per mount rotation. Each gun holds a turned port
/// helper; the name map knows the first gun and the newest helper, as in an export.
fn ship(mounts: &[Quat]) -> (GlbBuilder, Vec<u32>) {
    let mut builder = GlbBuilder::new();
    let add = |builder: &mut GlbBuilder, name: &str, parent: Option<u32>, local: Mat4| {
        let idx = builder.nodes_json.len() as u32;
        builder.nodes_json.push(json::Node {
            name: Some(name.into()),
            matrix: Some(local.to_cols_array()),
            ..Default::default()
        });
        if let Some(parent) = parent {
            builder.append_child_to_node(parent, idx);
        }
        idx
    };
    let root = add(&mut builder, "ship", None, Mat4::IDENTITY);
    let mut helpers = Vec::new();
    for (i, mount) in mounts.iter().enumerate() {
        let at = Vec3::new(10.0 * i as f32, 0.0, 0.0);
        let port = add(&mut builder, "mount", Some(root), Mat4::from_rotation_translation(*mount, at));
        let gun = add(&mut builder, "gun", Some(port), Mat4::IDENTITY);
        // The gun's mesh root repeats the entity name, as in the game files.
        let mesh_root = add(&mut builder, "gun", Some(gun), Mat4::IDENTITY);
        let turned = Mat4::from_rotation_translation(Quat::from_rotation_x(0.7), OFFSET);
        helpers.push(add(&mut builder, "hardpoint_bar", Some(mesh_root), turned));
        builder.node_name_to_idx.entry("gun".into()).or_insert(gun);
    }
    (builder, helpers)
}

fn barrel(parent_entity_name: &str) -> EntityPayload {
    EntityPayload {
        mesh: crate::types::Mesh::empty(),
        materials: None,
        textures: None,
        nmc: None,
        palette: None,
        geometry_path: String::new(),
        material_path: String::new(),
        bones: Vec::new(),
        skeleton_source_path: None,
        entity_name: "barrel".into(),
        entity_category: None,
        attach_def_type: None,
        thruster_anim_driver: None,
        parent_node_name: "hardpoint_bar".into(),
        parent_entity_name: parent_entity_name.into(),
        no_rotation: true,
        landing_gear_index: None,
        docking_collar_port: None,
        offset_position: [0.0; 3],
        offset_rotation: [0.0; 3],
        offset_in_owner_frame: false,
        detach_direction: [0.0; 3],
        port_flags: String::new(),
        ui_bindings: Vec::new(),
    }
}

/// World matrices of a barrel on helper `helper`: bundled GLB, then decomposed.
fn barrel_world(builder: &mut GlbBuilder, helper: u32, owner: &str) -> [Mat4; 2] {
    builder.node_name_to_idx.insert("hardpoint_bar".into(), helper);
    let scene = [json::Index::new(0)];
    let world = |builder: &GlbBuilder, idx: u32| Mat4::from_cols_array(&builder.compute_node_world_matrix(idx as usize));
    let local = crate::decomposed::no_rotation_child_local_matrix(builder, &scene, &barrel(owner));
    let decomposed = world(builder, helper) * Mat4::from_cols_array(&local);
    let idx = builder.attach_child_entity(barrel(owner), &scene, MaterialMode::None, None, &mut |_, _| None, None);
    [world(builder, idx), decomposed]
}

#[test]
fn a_part_turns_with_its_own_gun_but_not_with_the_port_helper() {
    let mounts = [
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        Quat::from_euler(EulerRot::XYZ, 0.0, std::f32::consts::PI, -1.2),
    ];
    let (mut builder, helpers) = ship(&mounts);
    for (i, mount) in mounts.iter().enumerate() {
        let place = Vec3::new(10.0 * i as f32, 0.0, 0.0) + *mount * OFFSET;
        let expected = Mat4::from_rotation_translation(*mount, place);
        for got in barrel_world(&mut builder, helpers[i], "gun") {
            assert!(got.abs_diff_eq(expected, 1e-4), "gun {i}: got {got:?}, expected {expected:?}");
        }
    }
}

#[test]
fn a_part_on_a_port_of_the_root_entity_stays_aligned_with_the_ship() {
    let (mut builder, helpers) = ship(&[Quat::from_rotation_z(1.0)]);
    let place = Quat::from_rotation_z(1.0) * OFFSET;
    for got in barrel_world(&mut builder, helpers[0], "EntityClassDefinition.ship") {
        assert!(got.abs_diff_eq(Mat4::from_translation(place), 1e-4), "got {got:?}");
    }
}
