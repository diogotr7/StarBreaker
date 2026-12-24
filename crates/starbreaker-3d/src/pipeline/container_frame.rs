//! Finds the object containers that are drawn in the ship's frame although
//! their row names a bone, and places the brushes in them.
//!
//! No field of the container or of its row says which frame it is drawn in, so
//! the rules read authored positions that have a known partner:
//!
//! * [`drawn_in_owner_frame`]: `EntityComponentLightGroup@helper` names the hull
//!   node a light group belongs to. The frame in which the groups stand at those
//!   nodes is the frame of the container.
//! * [`stands_at_part_origin`]: a bone at the origin of the hull part it hangs on
//!   keeps its container, whatever the groups say. The brushes are drawn from
//!   the origin of that part: in the ship's frame they leave their sockets.
//! * [`seat_linked_brushes`]: a brush in such a container can still be drawn in
//!   the bone's frame. The lights that drive it (`GeomLink`) show which of the
//!   two it is.
//!
//! Checked on every LIVE vehicle container that hangs on a bone away from the
//! origin (WOR-3574, 76 pairs): the groups of 69 stand in the bone's frame, those
//! of 7 in the ship's, none is mixed. One of the 7, the MPUV-1T, has its bone at
//! the origin of a part: 7 of its 8 lamps fit the hull better on the bone
//! (WOR-3576). How the engine tells the frames apart is not known.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use super::interiors::{BONE_AT_ORIGIN_EPSILON, helper_node_name_matches};
use super::nmc_bridge::{compute_nmc_world_transforms, mat4_from_array, mat4_to_array};
use crate::nmc::NodeMeshCombo;
use crate::types::{InteriorMesh, InteriorPayload, LightInfo};

fn point(position: [f64; 3]) -> Vec3 {
    Vec3::from_array(position.map(|v| v as f32))
}

/// Position of node `name` (any case) in the frame of its geometry.
pub(super) fn node_position(nmc: &NodeMeshCombo, name: &str) -> Option<Vec3> {
    let index = nmc.nodes.iter().position(|node| node.name.eq_ignore_ascii_case(name))?;
    Some(compute_nmc_world_transforms(nmc)[index].w_axis.truncate())
}

/// Whether the bone `name` stands at the origin of the hull node it hangs on.
pub(super) fn stands_at_part_origin(hull: &NodeMeshCombo, name: &str) -> bool {
    let world = compute_nmc_world_transforms(hull);
    hull.nodes
        .iter()
        .position(|node| helper_node_name_matches(&node.name, name))
        .and_then(|bone| Some((world[bone], world.get(usize::from(hull.nodes[bone].parent_index?))?)))
        .is_some_and(|(bone, part)| bone.w_axis.distance(part.w_axis) <= BONE_AT_ORIGIN_EPSILON)
}

/// Whether the light groups of a container on `bone` stand at their helper
/// nodes in the frame of the hull, and none of them in the frame of the bone.
/// `false` when no group stands at its node: then nothing decides.
pub(super) fn drawn_in_owner_frame(lights: &[LightInfo], hull: &NodeMeshCombo, bone: Mat4) -> bool {
    let world = compute_nmc_world_transforms(hull);
    let nodes: HashMap<String, Vec3> = hull
        .nodes
        .iter()
        .zip(world)
        .map(|(node, world)| (node.name.to_ascii_lowercase(), world.w_axis.truncate()))
        .collect();
    let (mut in_owner_frame, mut on_bone) = (false, false);
    for attachment in lights.iter().filter_map(|light| light.attachment.as_ref()) {
        let (Some(helper), Some(origin)) = (attachment.helper.as_ref(), attachment.group_position) else {
            continue;
        };
        let Some(node) = nodes.get(&helper.to_ascii_lowercase()) else { continue };
        let origin = point(origin);
        let as_authored = origin.distance(*node);
        let under_bone = bone.transform_point3(origin).distance(*node);
        if as_authored.min(under_bone) <= BONE_AT_ORIGIN_EPSILON {
            in_owner_frame |= as_authored < under_bone;
            on_bone |= as_authored >= under_bone;
        }
    }
    in_owner_frame && !on_bone
}

/// Mean distance from the glow nodes of `mesh` to the lights that drive them,
/// with the brush as authored and with the brush under `bone`. The origin of the
/// brush stands in only when no link names a node that its geometry has. `None`
/// when no light drives the brush.
fn link_distances(
    mesh: &InteriorMesh,
    lights: &[LightInfo],
    bone: Mat4,
    glow_node: &mut impl FnMut(&str, &str) -> Option<Vec3>,
) -> Option<(f32, f32)> {
    let key = mesh.brush_key.as_deref()?;
    let driven: Vec<(Vec3, Option<Vec3>)> = lights
        .iter()
        .filter(|light| light.geom_link_brush_key.as_deref() == Some(key))
        .map(|light| {
            let name = light.geom_link.as_ref().and_then(|link| link.sub_object.as_deref());
            (point(light.position), name.and_then(|name| glow_node(&mesh.cgf_path, name)))
        })
        .collect();
    let any_node = driven.iter().any(|(_, node)| node.is_some());
    let transform = mat4_from_array(&mesh.transform);
    let (mut as_authored, mut under_bone, mut count) = (0.0, 0.0, 0.0);
    for (light, node) in driven.into_iter().filter(|(_, node)| node.is_some() || !any_node) {
        let glow = transform.transform_point3(node.unwrap_or(Vec3::ZERO));
        as_authored += glow.distance(light);
        under_bone += bone.transform_point3(glow).distance(light);
        count += 1.0;
    }
    (count > 0.0).then(|| (as_authored / count, under_bone / count))
}

/// Move each brush that is drawn in the frame of `bone` into the frame of the
/// container, which is the ship's: the frame that puts the glow nodes nearest to
/// the lights that drive them wins. `glow_node` gives the position of a named
/// node in a geometry file. A brush that no light drives stays as authored.
pub(super) fn seat_linked_brushes(
    payload: &mut InteriorPayload,
    bone: Mat4,
    mut glow_node: impl FnMut(&str, &str) -> Option<Vec3>,
) {
    for mesh in &mut payload.meshes {
        let distances = link_distances(mesh, &payload.lights, bone, &mut glow_node);
        if distances.is_some_and(|(as_authored, under_bone)| under_bone < as_authored) {
            mesh.transform = mat4_to_array(bone * mat4_from_array(&mesh.transform));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::interiors::tests::light_only_payload;
    use crate::socpak::geom_link::GeomLink;
    use crate::types::LightAttachment;

    // Names and numbers are synthetic, except in the LIVE test.
    const BONE: Vec3 = Vec3::new(0.0, -2.0, 0.5);

    fn node(name: &str, position: Vec3) -> crate::nmc::NmcNode {
        let rows = [
            [1.0, 0.0, 0.0, position.x],
            [0.0, 1.0, 0.0, position.y],
            [0.0, 0.0, 1.0, position.z],
        ];
        crate::nmc::NmcNode {
            name: name.into(),
            parent_index: None,
            world_to_bone: rows,
            bone_to_world: rows,
            scale: [1.0; 3],
            geometry_type: 2,
            properties: HashMap::new(),
        }
    }

    fn hull() -> NodeMeshCombo {
        NodeMeshCombo {
            nodes: vec![node("Lamp_L", Vec3::new(-3.0, 1.0, 0.0)), node("Lamp_R", Vec3::new(3.0, 1.0, 0.0))],
            material_indices: Vec::new(),
        }
    }

    fn light(position: Vec3) -> LightInfo {
        let mut light = light_only_payload("light", [0.0; 3]).lights.remove(0);
        light.position = position.to_array().map(f64::from);
        light
    }

    /// A light of the group `group` that stands at `origin` and names `helper`.
    fn grouped(group: &str, helper: &str, origin: Vec3) -> LightInfo {
        let mut light = light(origin + Vec3::X);
        light.attachment = Some(LightAttachment {
            group: group.into(),
            helper: Some(helper.into()),
            attachment_point: None,
            item_port: None,
            group_position: Some(origin.to_array().map(f64::from)),
            port_position: None,
        });
        light
    }

    fn in_owner_frame(lights: &[LightInfo]) -> bool {
        drawn_in_owner_frame(lights, &hull(), Mat4::from_translation(BONE))
    }

    #[test]
    fn groups_at_their_hull_nodes_put_the_container_in_the_owner_frame() {
        let lights = [
            grouped("a", "lamp_l", Vec3::new(-3.0, 1.0, 0.0)),
            grouped("b", "lamp_r", Vec3::new(3.0, 1.01, 0.0)),
            grouped("c", "lamp_r", Vec3::new(3.0, 1.2, 0.0)),
        ];
        assert!(in_owner_frame(&lights));
    }

    #[test]
    fn groups_at_their_nodes_under_the_bone_keep_the_container_on_the_bone() {
        let at_bone = grouped("a", "lamp_l", Vec3::new(-3.0, 1.0, 0.0) - BONE);
        assert!(!in_owner_frame(std::slice::from_ref(&at_bone)));
        let at_hull = grouped("b", "lamp_r", Vec3::new(3.0, 1.0, 0.0));
        assert!(!in_owner_frame(&[at_bone, at_hull]), "a mixed container is not decided");
    }

    #[test]
    fn a_container_without_a_deciding_group_keeps_its_bone() {
        assert!(!in_owner_frame(&[]));
        assert!(!in_owner_frame(&[light(Vec3::ZERO)]));
        assert!(!in_owner_frame(&[grouped("a", "no_such_node", Vec3::new(-3.0, 1.0, 0.0))]));
        assert!(!in_owner_frame(&[grouped("a", "lamp_l", Vec3::ZERO)]));
    }

    #[test]
    fn a_bone_at_the_origin_of_its_part_is_told_from_a_bone_beside_it() {
        let mut hull = hull();
        hull.nodes.push(node("Body", BONE));
        for (name, local) in [("at_part", Vec3::ZERO), ("beside", Vec3::new(0.0, 0.1, 0.0))] {
            let mut bone = node(name, BONE + local);
            bone.parent_index = Some(2);
            bone.bone_to_world = node(name, local).bone_to_world;
            hull.nodes.push(bone);
        }
        assert!(stands_at_part_origin(&hull, "at_part"));
        assert!(!stands_at_part_origin(&hull, "beside"));
        assert!(!stands_at_part_origin(&hull, "Body"), "it hangs on no part");
        assert!(!stands_at_part_origin(&hull, "no_such_node"));
    }

    /// Where the brush `soc#0` ends up when `lights` drive it.
    fn seated(authored: Vec3, lights: Vec<LightInfo>, glow: Option<Vec3>) -> Vec3 {
        let mut payload = light_only_payload("container", [0.0; 3]);
        payload.lights = lights;
        payload.meshes.push(InteriorMesh {
            cgf_path: "objects/synthetic/lamp.cga".into(),
            material_path: None,
            transform: mat4_to_array(Mat4::from_translation(authored)),
            entity_class_guid: None,
            entity_class_name: None,
            tint_palette_name: None,
            ui_canvas_guid: None,
            ui_location_loc_key: None,
            entity: Default::default(),
            brush_key: Some("soc#0".into()),
        });
        seat_linked_brushes(&mut payload, Mat4::from_translation(BONE), |_, _| glow);
        mat4_from_array(&payload.meshes[0].transform).w_axis.truncate()
    }

    fn driving(position: Vec3, node: Option<&str>) -> LightInfo {
        let mut light = light(position);
        light.geom_link_brush_key = Some("soc#0".into());
        light.geom_link = Some(GeomLink { brush_id: 0, sub_object: node.map(Into::into) });
        light
    }

    #[test]
    fn a_brush_goes_to_the_frame_of_the_lights_that_drive_it() {
        let glow = Vec3::new(0.0, 4.0, 0.0);
        let authored = Vec3::new(1.0, 0.0, 0.0);
        // The lights stand at the glow node only when the brush hangs on the bone.
        let under_bone = driving(BONE + authored + glow, Some("glow_a"));
        assert_eq!(seated(authored, vec![under_bone], Some(glow)), BONE + authored);
        let as_authored = driving(authored + glow, Some("glow_a"));
        assert_eq!(seated(authored, vec![as_authored], Some(glow)), authored);
    }

    #[test]
    fn without_a_glow_node_the_origin_of_the_brush_counts() {
        assert_eq!(seated(Vec3::X, vec![driving(BONE + Vec3::X, None)], None), BONE + Vec3::X);
        assert_eq!(seated(Vec3::X, vec![driving(Vec3::X, None)], None), Vec3::X);
        assert_eq!(seated(Vec3::X, vec![light(BONE + Vec3::X)], None), Vec3::X, "no light drives it");
    }

    /// The containers of the entity `class`, and the index of the one whose name
    /// ends with `suffix`.
    fn live_container(
        p4k: &starbreaker_p4k::MappedP4k,
        class: &str,
        suffix: &str,
    ) -> (crate::pipeline::LoadedInteriors, usize) {
        let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb).unwrap();
        let record = db
            .records_by_type_name("EntityClassDefinition")
            .find(|r| db.resolve_string2(r.name_offset).ends_with(class))
            .expect("entity record");
        let mut resolver = crate::socpak::light_component::LightResolver::new(&db);
        let opts = crate::pipeline::ExportOptions { include_interior: false, ..Default::default() };
        let loaded = crate::pipeline::load_interiors(&db, p4k, record, &opts, &mut resolver);
        let index = loaded
            .containers
            .iter()
            .position(|c| c.name.to_ascii_lowercase().ends_with(suffix))
            .expect("lamp container");
        (loaded, index)
    }

    /// Live data (skips without `Data.p4k`): the light groups of the MPUV-1T stand
    /// at their nodes in the ship's frame, but its lamps fit the hull on the bone.
    #[test]
    fn live_mpuv_1t_lamps_stay_on_their_bone() {
        let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
        let (loaded, index) = live_container(&p4k, ".ARGO_MPUV_1T", "base_ext_lg");
        let parent = loaded.containers[index].parent_node_name.as_deref();
        assert_eq!(parent, Some("hardpoint_lights_ext"));
    }

    /// Live data (skips without `Data.p4k`): the L-22 lamp container is drawn in
    /// the ship's frame, 2 m from its bone, and one brush in it is not.
    #[test]
    fn live_l22_lamps_do_not_move_with_their_bone() {
        let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
        let (loaded, index) = live_container(&p4k, ".KRIG_L22_AlphaWolf", "ext_lighting");
        let container = &loaded.containers[index];
        assert_eq!(container.parent_node_name, None);
        assert_eq!(mat4_from_array(&container.container_transform), Mat4::IDENTITY);
        let identity = mat4_to_array(Mat4::IDENTITY);
        let path = r"ObjectContainers\Ships\KRIG\L22_Alpha_Wolf\krig_l22_alphawolf_ext_lighting.socpak";
        let authored = crate::socpak::load_interior_from_socpak(&p4k, path, identity, identity, &[]).unwrap();
        let mut moved = Vec::new();
        for placement in &container.placements {
            let Some(key) = placement.identity.brush_key.as_deref() else { continue };
            let mesh = authored.meshes.iter().find(|mesh| mesh.brush_key.as_deref() == Some(key)).unwrap();
            let step = placement.transform[3][1] - mesh.transform[3][1];
            if step != 0.0 {
                assert!((step + 2.0).abs() < 0.01, "{key}: {step}");
                moved.push(loaded.unique_cgfs[placement.mesh_index].name.to_ascii_lowercase());
            }
        }
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("lights_body"), "{moved:?}");
    }
}
