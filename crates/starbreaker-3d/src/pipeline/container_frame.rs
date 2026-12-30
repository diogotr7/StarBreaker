//! Finds the object containers that are drawn in the ship's frame although
//! their row names a bone, and places the brushes in them. Also says when the item
//! ports of a container place its light groups.
//!
//! No field of the container or of its row says which frame it is drawn in, so
//! the rules read authored positions that have a known partner:
//!
//! * [`drawn_in_owner_frame`]: `EntityComponentLightGroup@helper` names the hull
//!   node a light group belongs to. The frame in which the groups stand at those
//!   nodes is the frame of the container.
//! * [`part_with_origin_at`]: a bone at the origin of the hull part it hangs on
//!   keeps its container, whatever the groups say. The brushes are drawn from
//!   the origin of that part: in the ship's frame they leave their sockets.
//! * [`seat_groups_of_other_parts`]: in such a container only the group of that
//!   part is drawn in the bone's frame. A group at the node of another part
//!   stands there in the ship's frame, with the brushes its lights drive.
//! * [`seat_linked_brushes`]: a brush in such a container can still be drawn in
//!   the bone's frame. The lights that drive it (`GeomLink`) show which of the
//!   two it is.
//! * [`ports_place_groups`]: the port table of a container
//!   (`socpak::light_anchor`) counts only when it alone puts a group at its node.
//! * [`common_node_miss`]: when no frame puts a group at its node, but most nodes
//!   are missed by one vector, the lights are off by that vector.
//!
//! Checked on every LIVE vehicle container that hangs on a bone away from the
//! origin (WOR-3574, 76 pairs): the groups of 69 stand in the bone's frame, those
//! of 7 in the ship's, none is mixed. One of the 7, the MPUV-1T, has its bone at
//! the origin of a part: 7 of its 8 lamps and 20 of the 21 lights of that part fit
//! the hull better on the bone (WOR-3576), its 11 other lights and the eighth lamp
//! without it (WOR-3595). It is the only container of that kind, and its groups
//! differ in no other field. How the engine tells the frames apart is not known.
//!
//! Port tables (WOR-3585, 474 pairs of hull and container): the table alone puts
//! groups at their nodes in 4, the container alone in 35, both in 100. No node
//! decides the other 335. In 85 of those the table is up to 1.4 km off, often in
//! the frame of the file the container was built in, so it does not count there.
//!
//! Common miss (WOR-3594, 176 pairs with a node): it moves the lights of the
//! 100i, 890 Jump, M50, Blade, Defender and Constellation Phoenix, 0.1 m to 39 m,
//! and all six fit their hulls better. Only the lights: the one brush in these
//! containers (the Phoenix headlights) stands on the hull as authored, and the
//! light group that drives it stays with it.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use super::interiors::{BONE_AT_ORIGIN_EPSILON, helper_node_name_matches};
use super::nmc_bridge::{compute_nmc_world_transforms, mat4_from_array, mat4_to_array};
use crate::nmc::NodeMeshCombo;
use crate::socpak::transform_non_item_port_light;
use crate::types::{InteriorMesh, InteriorPayload, LightAttachment, LightInfo};

fn point(position: [f64; 3]) -> Vec3 {
    Vec3::from_array(position.map(|v| v as f32))
}

fn at_same_place(a: Vec3, b: Vec3) -> bool {
    a.distance(b) <= BONE_AT_ORIGIN_EPSILON
}

/// Position of node `name` (any case) in the frame of its geometry.
pub(super) fn node_position(nmc: &NodeMeshCombo, name: &str) -> Option<Vec3> {
    let index = nmc.nodes.iter().position(|node| node.name.eq_ignore_ascii_case(name))?;
    Some(compute_nmc_world_transforms(nmc)[index].w_axis.truncate())
}

/// Name of the hull node that the bone `name` hangs on, when the bone stands at
/// the origin of that node.
pub(super) fn part_with_origin_at<'a>(hull: &'a NodeMeshCombo, name: &str) -> Option<&'a str> {
    let world = compute_nmc_world_transforms(hull);
    let bone = hull.nodes.iter().position(|node| helper_node_name_matches(&node.name, name))?;
    let part = usize::from(hull.nodes[bone].parent_index?);
    (world[bone].w_axis.distance(world.get(part)?.w_axis) <= BONE_AT_ORIGIN_EPSILON)
        .then(|| hull.nodes[part].name.as_str())
}

/// Positions of the nodes of `hull` by lower-case name.
fn node_positions(hull: &NodeMeshCombo) -> HashMap<String, Vec3> {
    hull.nodes
        .iter()
        .zip(compute_nmc_world_transforms(hull))
        .map(|(node, world)| (node.name.to_ascii_lowercase(), world.w_axis.truncate()))
        .collect()
}

/// Origin of the group of `light` and position of the hull node it names.
fn group_with_node<'a>(
    light: &'a LightInfo,
    nodes: &HashMap<String, Vec3>,
) -> Option<(&'a LightAttachment, Vec3, Vec3)> {
    let attachment = light.attachment.as_ref()?;
    let node = nodes.get(&attachment.helper.as_ref()?.to_ascii_lowercase())?;
    Some((attachment, point(attachment.group_position?), *node))
}

/// [`group_with_node`] of the lights whose group names a node of `hull`.
fn groups_with_nodes<'a>(
    lights: &'a [LightInfo],
    hull: &NodeMeshCombo,
) -> impl Iterator<Item = (&'a LightAttachment, Vec3, Vec3)> {
    let nodes = node_positions(hull);
    lights.iter().filter_map(move |light| group_with_node(light, &nodes))
}

/// Whether the item ports of a container put a light group at its helper node,
/// and `owner_from_container`, the frame of the container, puts none there.
/// `false` when no group stands at its node: then the `.soc` positions stay.
pub(super) fn ports_place_groups(
    lights: &[LightInfo],
    hull: &NodeMeshCombo,
    owner_from_container: Mat4,
) -> bool {
    let (mut by_port, mut by_container) = (false, false);
    for (attachment, origin, node) in groups_with_nodes(lights, hull) {
        let Some(port) = attachment.port_position else { continue };
        by_port |= point(port).distance(node) <= BONE_AT_ORIGIN_EPSILON;
        by_container |=
            owner_from_container.transform_point3(origin).distance(node) <= BONE_AT_ORIGIN_EPSILON;
    }
    by_port && !by_container
}

/// Longest miss (m) that still counts as a group at its hull node. The lamps of
/// the Andromeda (4.4 cm) and the Freelancer MAX (4.2 cm) fit as authored; the
/// shortest miss of a container in a wrong frame is 12.3 cm (Defender, WOR-3594).
const NODE_MISS_SLACK: f32 = 5e-2;

/// The one vector, in the owner's frame, by which the light groups of a
/// container miss their hull nodes: more than half of the nodes, and at least
/// two, agree on it. `None` when a group stands at its node in the frame of the
/// container, in the owner's frame or by its item port: then that frame decides.
pub(super) fn common_node_miss(
    lights: &[LightInfo],
    hull: &NodeMeshCombo,
    owner_from_container: Mat4,
) -> Option<Vec3> {
    let mut misses: Vec<(Vec3, Vec3)> = Vec::new();
    for (attachment, origin, node) in groups_with_nodes(lights, hull) {
        let placed = owner_from_container.transform_point3(origin);
        let port = attachment.port_position.map(point);
        if [Some(placed), Some(origin), port].into_iter().flatten().any(|at| at_same_place(at, node)) {
            return None;
        }
        let miss = (node, node - placed);
        if !misses.contains(&miss) {
            misses.push(miss);
        }
    }
    // Two names for one place are one node.
    let count_nodes = |agrees: &dyn Fn(Vec3) -> bool| {
        let mut nodes: Vec<Vec3> = Vec::new();
        for (node, _) in misses.iter().filter(|(_, miss)| agrees(*miss)) {
            if !nodes.iter().any(|known| at_same_place(*known, *node)) {
                nodes.push(*node);
            }
        }
        nodes.len()
    };
    let all = count_nodes(&|_| true);
    misses
        .iter()
        .map(|(_, miss)| *miss)
        .find(|miss| {
            let agreeing = count_nodes(&|other| at_same_place(*miss, other));
            agreeing >= 2 && agreeing * 2 > all
        })
        .filter(|miss| miss.length() > NODE_MISS_SLACK)
}

/// Whether the light groups of a container on `bone` stand at their helper
/// nodes in the frame of the hull, and none of them in the frame of the bone.
/// `false` when no group stands at its node: then nothing decides.
pub(super) fn drawn_in_owner_frame(lights: &[LightInfo], hull: &NodeMeshCombo, bone: Mat4) -> bool {
    let (mut in_owner_frame, mut on_bone) = (false, false);
    for (_, origin, node) in groups_with_nodes(lights, hull) {
        let as_authored = origin.distance(node);
        let under_bone = bone.transform_point3(origin).distance(node);
        if as_authored.min(under_bone) <= BONE_AT_ORIGIN_EPSILON {
            in_owner_frame |= as_authored < under_bone;
            on_bone |= as_authored >= under_bone;
        }
    }
    in_owner_frame && !on_bone
}

/// For a container that stays on `bone`, which stands at the origin of `part`:
/// take each light group that stands at the node of another part in the ship's
/// frame off the bone, and with it the brushes that its lights drive.
pub(super) fn seat_groups_of_other_parts(
    payload: &mut InteriorPayload,
    hull: &NodeMeshCombo,
    part: &str,
    bone: Mat4,
    glow_node: impl FnMut(&str, &str) -> Option<Vec3>,
) {
    let nodes = node_positions(hull);
    let off_bone = bone.inverse();
    for light in &mut payload.lights {
        let leaves = group_with_node(light, &nodes).is_some_and(|(attachment, origin, node)| {
            origin.distance(node) <= BONE_AT_ORIGIN_EPSILON
                && !attachment.helper.as_deref().is_some_and(|helper| helper.eq_ignore_ascii_case(part))
        });
        if leaves {
            *light = transform_non_item_port_light(light.clone(), mat4_to_array(off_bone));
        }
    }
    seat_linked_brushes(payload, off_bone, glow_node);
}

/// Mean distance from the glow nodes of `mesh` to the lights that drive them,
/// with the brush as authored and with the brush under `step`. The origin of the
/// brush stands in only when no link names a node that its geometry has. `None`
/// when no light drives the brush.
fn link_distances(
    mesh: &InteriorMesh,
    lights: &[LightInfo],
    step: Mat4,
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
    let (mut as_authored, mut with_step, mut count) = (0.0, 0.0, 0.0);
    for (light, node) in driven.into_iter().filter(|(_, node)| node.is_some() || !any_node) {
        let glow = transform.transform_point3(node.unwrap_or(Vec3::ZERO));
        as_authored += glow.distance(light);
        with_step += step.transform_point3(glow).distance(light);
        count += 1.0;
    }
    (count > 0.0).then(|| (as_authored / count, with_step / count))
}

/// Move each brush by `step`, from the other frame of the container (the bone's
/// or the ship's) into the one its payload is in, when that puts its glow nodes
/// nearer to the lights that drive them. `glow_node` gives the position of a named
/// node in a geometry file. A brush that no light drives stays as authored.
pub(super) fn seat_linked_brushes(
    payload: &mut InteriorPayload,
    step: Mat4,
    mut glow_node: impl FnMut(&str, &str) -> Option<Vec3>,
) {
    for mesh in &mut payload.meshes {
        let distances = link_distances(mesh, &payload.lights, step, &mut glow_node);
        if distances.is_some_and(|(as_authored, with_step)| with_step < as_authored) {
            mesh.transform = mat4_to_array(step * mat4_from_array(&mesh.transform));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::interiors::tests::light_only_payload;
    use crate::socpak::geom_link::GeomLink;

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
    fn ports_place_the_groups_only_when_they_alone_reach_a_node() {
        let node = Vec3::new(-3.0, 1.0, 0.0);
        let ported = |origin: Vec3, port: Option<Vec3>| {
            let mut light = grouped("a", "lamp_l", origin);
            light.attachment.as_mut().unwrap().port_position = port.map(|p| p.to_array().map(f64::from));
            light
        };
        let decide =
            |lights: &[LightInfo]| ports_place_groups(lights, &hull(), Mat4::from_translation(BONE));
        let far = node + Vec3::X;
        let by_port = ported(far, Some(node));
        let by_container = ported(node - BONE, Some(far));
        assert!(decide(&[by_port.clone(), ported(far, Some(far))]));
        assert!(!decide(&[by_port, by_container]), "the container reaches a node too");
        assert!(!decide(&[ported(node - BONE, Some(node))]), "both reach it");
        assert!(!decide(&[ported(far, Some(far))]), "no group is at its node");
        assert!(!decide(&[ported(far, None)]), "no port");
        assert!(!decide(&[]));
    }

    #[test]
    fn lights_move_by_the_miss_that_most_nodes_share() {
        let (left, right) = (Vec3::new(-3.0, 1.0, 0.0), Vec3::new(3.0, 1.0, 0.0));
        let nose = Vec3::new(0.0, 5.0, 0.0);
        let mut hull = hull();
        hull.nodes.push(node("Nose", nose));
        let miss = |lights: &[LightInfo]| common_node_miss(lights, &hull, Mat4::from_translation(BONE));
        // A group whose origin is `by` short of `node` on the bone.
        let short = |helper: &str, node: Vec3, by: Vec3| grouped(helper, helper, node - BONE - by);
        let by = Vec3::new(0.0, -2.1, -1.8);
        let (a, b) = (short("lamp_l", left, by), short("lamp_r", right, by));
        let shared = miss(&[a.clone(), b.clone()]).expect("both nodes agree");
        assert!(shared.distance(by) < 1e-4, "{shared}");
        let other = short("nose", nose, Vec3::X);
        assert!(miss(&[a.clone(), other.clone(), b.clone()]).is_some(), "two of three nodes agree");
        assert_eq!(miss(&[a.clone(), other]), None, "no majority");
        assert_eq!(miss(&[a.clone(), a.clone()]), None, "one node is no proof");
        assert_eq!(miss(&[]), None);

        let slack = Vec3::new(0.0, 0.0, 0.044);
        assert_eq!(miss(&[short("lamp_l", left, slack), short("lamp_r", right, slack)]), None);
        let at_node = short("nose", nose, Vec3::ZERO);
        assert_eq!(miss(&[a.clone(), b.clone(), at_node]), None, "the container's frame decides");
        let in_owner_frame = grouped("nose", "nose", nose);
        assert_eq!(miss(&[a.clone(), b.clone(), in_owner_frame]), None, "the owner's frame decides");
        let mut at_port = short("nose", nose, by);
        at_port.attachment.as_mut().unwrap().port_position = Some(nose.to_array().map(f64::from));
        assert_eq!(miss(&[a, b, at_port]), None, "the ports decide");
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
        assert_eq!(part_with_origin_at(&hull, "at_part"), Some("Body"));
        assert_eq!(part_with_origin_at(&hull, "beside"), None);
        assert_eq!(part_with_origin_at(&hull, "Body"), None, "it hangs on no part");
        assert_eq!(part_with_origin_at(&hull, "no_such_node"), None);
    }

    /// A container with `lights` and the brush `soc#0` at `authored`.
    fn lamp_payload(authored: Vec3, lights: Vec<LightInfo>) -> InteriorPayload {
        let mut payload = light_only_payload("container", [0.0; 3]);
        payload.lights = lights;
        payload.meshes.push(InteriorMesh {
            cgf_path: "objects/synthetic/lamp.cga".into(),
            material_path: None,
            placed_material_path: None,
            transform: mat4_to_array(Mat4::from_translation(authored)),
            entity_class_guid: None,
            entity_class_name: None,
            tint_palette_name: None,
            ui_canvas_guid: None,
            ui_location_loc_key: None,
            entity: Default::default(),
            brush_key: Some("soc#0".into()),
        });
        payload
    }

    /// Where the brush `soc#0` ends up when `lights` drive it.
    fn seated(authored: Vec3, lights: Vec<LightInfo>, glow: Option<Vec3>) -> Vec3 {
        let mut payload = lamp_payload(authored, lights);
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
    fn only_groups_at_the_nodes_of_other_parts_leave_the_bone() {
        let mut hull = hull();
        hull.nodes.push(node("Body", BONE));
        let nose = Vec3::new(-3.0, 1.0, 0.0);
        let bone = Mat4::from_rotation_translation(glam::Quat::from_rotation_z(0.5), BONE);
        let seat = |helper: &str, origin: Vec3| {
            let mut lamp = grouped("a", helper, origin);
            lamp.geom_link_brush_key = Some("soc#0".into());
            let brush = origin + Vec3::X;
            let mut payload = lamp_payload(brush, vec![lamp]);
            seat_groups_of_other_parts(&mut payload, &hull, "Body", bone, |_, _| None);
            let mesh = bone * mat4_from_array(&payload.meshes[0].transform);
            let light = bone.transform_point3(point(payload.lights[0].position));
            assert!(light.distance(mesh.w_axis.truncate()) < 1e-4, "the lamp goes with its light");
            (light, bone.transform_point3(brush))
        };
        let (light, _) = seat("lamp_l", nose);
        assert!(light.distance(nose + Vec3::X) < 1e-4, "it stands in the ship's frame: {light}");
        for (helper, origin) in [("body", BONE), ("lamp_l", nose + Vec3::Y), ("no_such_node", nose)] {
            let (light, on_bone) = seat(helper, origin);
            assert!(light.distance(on_bone) < 1e-4, "{helper} stays on the bone: {light}");
        }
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

    /// Live data (skips without `Data.p4k`): the container of the MPUV-1T hangs on
    /// its bone with the lights of the `Body` group and the lamps, but the other
    /// groups and the lamp of the nose stand at their places in the ship's frame.
    #[test]
    fn live_mpuv_1t_nose_lights_leave_the_bone_and_body_lights_stay() {
        let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
        let (loaded, index) = live_container(&p4k, ".ARGO_MPUV_1T", "base_ext_lg");
        let container = &loaded.containers[index];
        assert_eq!(container.parent_node_name.as_deref(), Some("hardpoint_lights_ext"));
        let identity = mat4_to_array(Mat4::IDENTITY);
        assert_eq!(container.container_transform, identity);
        let path = r"ObjectContainers\Ships\ARGO\MPUV_1T\base_ext_lg.socpak";
        let authored = crate::socpak::load_interior_from_socpak(&p4k, path, identity, identity, &[]).unwrap();
        // `hardpoint_lights_ext` stands at the origin of `Body`.
        let bone = Vec3::new(0.0, 0.32719, 0.77387);
        let left_bone = |step: Vec3, what: &str| {
            assert!(step.length() < 1e-4 || (step + bone).length() < 1e-3, "{what}: {step}");
            step.length() > 0.1
        };
        let (mut at_nose, mut on_body) = (0, 0);
        assert_eq!(container.lights.len(), authored.lights.len());
        for (placed, authored) in container.lights.iter().zip(&authored.lights) {
            let helper = authored.attachment.as_ref().and_then(|a| a.helper.as_deref()).unwrap();
            let left = left_bone(point(placed.position) - point(authored.position), &authored.name);
            assert_eq!(left, helper != "Body", "{} of {helper}", authored.name);
            if left { at_nose += 1 } else { on_body += 1 }
        }
        assert_eq!((at_nose, on_body), (11, 21));
        let mut left_lamps = Vec::new();
        for placement in &container.placements {
            let Some(key) = placement.identity.brush_key.as_deref() else { continue };
            let mesh = authored.meshes.iter().find(|mesh| mesh.brush_key.as_deref() == Some(key)).unwrap();
            let origin = |m: &[[f32; 4]; 4]| mat4_from_array(m).w_axis.truncate();
            if left_bone(origin(&placement.transform) - origin(&mesh.transform), key) {
                left_lamps.push(loaded.unique_cgfs[placement.mesh_index].name.to_ascii_lowercase());
            }
        }
        assert_eq!(left_lamps.len(), 1, "{left_lamps:?}");
        assert!(left_lamps[0].contains("nosebottom"), "{left_lamps:?}");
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

    /// How far the lights with an item port in the container `file` of the entity
    /// `class` stand from their `.soc` positions, in metres.
    fn live_ported_light_moves(class: &str, file: &str) -> Option<Vec<f32>> {
        let p4k = starbreaker_p4k::open_p4k().ok()?;
        let suffix = file.rsplit('\\').next().unwrap().trim_end_matches(".socpak");
        let (loaded, index) = live_container(&p4k, class, suffix);
        let identity = mat4_to_array(Mat4::IDENTITY);
        let authored = crate::socpak::load_interior_from_socpak(&p4k, file, identity, identity, &[]).unwrap();
        let placed = &loaded.containers[index].lights;
        assert_eq!(placed.len(), authored.lights.len());
        let has_port = |light: &LightInfo| light.attachment.as_ref().is_some_and(|a| a.port_position.is_some());
        Some(
            placed
                .iter()
                .zip(&authored.lights)
                .filter(|(_, authored)| has_port(authored))
                .map(|(placed, authored)| point(placed.position).distance(point(authored.position)))
                .collect(),
        )
    }

    /// Live data (skips without `Data.p4k`): the port table of the MPUV-1T lamps
    /// is 12 m beside the ship, so it places no light.
    #[test]
    fn live_mpuv_1t_lights_do_not_go_to_their_ports() {
        let file = r"ObjectContainers\Ships\ARGO\MPUV_1T\base_ext_lg.socpak";
        let Some(moves) = live_ported_light_moves(".ARGO_MPUV_1T", file) else { return };
        assert!(!moves.is_empty() && moves.iter().all(|step| *step < 1.0), "{moves:?}");
    }

    /// Live data (skips without `Data.p4k`): the light groups of the Lightning F8
    /// stand at their hull nodes only by the port table, 1 m from the `.soc`.
    #[test]
    fn live_lightning_f8_lights_stand_at_their_ports() {
        let file = r"ObjectContainers\Ships\ANVL\Lightning_F8\base_ext_lg.socpak";
        let Some(moves) = live_ported_light_moves(".ANVL_Lightning_F8", file) else { return };
        assert!(!moves.is_empty() && moves.iter().all(|step| (step - 1.03).abs() < 0.05), "{moves:?}");
    }
    fn assert_live_move(class: &str, file: &str, expected: f32) {
        let Some(moves) = live_ported_light_moves(class, file) else { return };
        assert!(!moves.is_empty() && moves.iter().all(|step| (step - expected).abs() < 0.01), "{moves:?}");
    }

    /// Live data (skips without `Data.p4k`): all groups of the 100i lamps miss
    /// their nodes by one vector, on the bone and by the port table.
    #[test]
    fn live_100i_lights_move_to_their_lamps() {
        assert_live_move(".ORIG_100i", r"ObjectContainers\Ships\ORIG\100i\100i_exteror_lighting.socpak", 2.765);
    }

    /// Live data (skips without `Data.p4k`): 5 of the 9 nodes of the Phoenix agree.
    /// Its two headlights stay with the lamp mesh that one of them drives.
    #[test]
    fn live_phoenix_lights_move_to_their_lamps() {
        let file = r"ObjectContainers\Ships\RSI\Constellation_GS\Phoenix\rsi_constellation_gs_phoenix_exterior.socpak";
        let Some(moves) = live_ported_light_moves(".RSI_Constellation_Phoenix_GS", file) else { return };
        let (stay, moved): (Vec<f32>, Vec<f32>) = moves.iter().partition(|step| **step == 0.0);
        assert_eq!(stay.len(), 2, "{moves:?}");
        assert!(moved.len() > 100 && moved.iter().all(|step| (step - 3.382).abs() < 0.01), "{moves:?}");
    }

    /// Live data (skips without `Data.p4k`): 7 of the 9 nodes of the Andromeda
    /// agree on 4.4 cm, but its lights fit the lamps as authored.
    #[test]
    fn live_andromeda_lights_stay_with_their_lamps() {
        let file = r"ObjectContainers\Ships\RSI\Constellation_GS\Andromeda\rsi_constellation_gs_andromeda_exterior.socpak";
        assert_live_move(".RSI_Constellation_Andromeda_GS", file, 0.0);
    }
}
