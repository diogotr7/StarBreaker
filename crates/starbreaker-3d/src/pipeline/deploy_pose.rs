//! Fold-away guns stand out in an export: [`deploy_gun_ports`] poses the hull at the end of the
//! animation each gun port names in the vehicle XML.
//!
//! A port's `<ItemPort deployAnim="..." deployAnimState="Deploy">` names a Mannequin fragment and
//! its FragTag. The hull file stores such a gun folded away, or in some hulls already out. Only
//! ports that take a `Turret` item count: missile and bomb bays keep their stored pose, and so
//! does a turret whose state is not `Deploy` (a crewed one uses `Enter`). A port with no item
//! fitted keeps it too: ships that share one vehicle XML do not all use each of its ports.
use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use starbreaker_cryxml::{CryXml, CryXmlNode};
use starbreaker_datacore::{Database, loadout::LoadoutNode, types::Record};
use starbreaker_p4k::MappedP4k;

use super::port_nodes::{matrix, rows};
use crate::animation::{BonePose, apply_pose_to_skeleton, bone_name_hash};
use crate::nmc::NodeMeshCombo;
use crate::skeleton::Bone;

const GUN_ITEM_TYPE: &str = "Turret";
const DEPLOY_STATE: &str = "Deploy";

/// Pose `hull` and its `bones` with every gun port that holds one of the `fitted` items deployed.
pub(super) fn deploy_gun_ports(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    skeleton_path: &str,
    fitted: &[LoadoutNode],
    hull: Option<&mut NodeMeshCombo>,
    bones: &mut [Bone],
) {
    let mut ports = HashMap::new();
    super::vehicle_xml::visit_vehicle_xml(db, p4k, record, |xml, _| {
        collect_deploy_fragments(xml, xml.root(), &mut ports);
    });
    let fragments = fitted_fragments(ports, fitted.iter().map(|item| item.item_port_name.as_str()));
    if fragments.is_empty() {
        return;
    }
    let Some(controller) = super::query_animation_controller_source(db, record)
        .filter(|controller| !controller.animation_database.is_empty())
    else {
        log::warn!("[deploy] {skeleton_path}: gun ports name {fragments:?}, but the ship has no animation database");
        return;
    };
    let mut pose = HashMap::new();
    for fragment in &fragments {
        match crate::animation::fragment_pose::fragment_end_pose(
            p4k, skeleton_path, &controller, fragment, DEPLOY_STATE,
        ) {
            Ok(end) if end.is_empty() => log::warn!("[deploy] {skeleton_path}: no animation for {fragment}"),
            Ok(end) => pose.extend(end),
            Err(error) => log::warn!("[deploy] {skeleton_path}: {fragment}: {error}"),
        }
    }
    let nodes = hull.map_or(0, |hull| pose_nodes(hull, &pose));
    let bones = apply_pose_to_skeleton(bones, &pose);
    log::info!("[deploy] {skeleton_path}: {fragments:?} posed {nodes} node(s), {bones} bone(s)");
}

/// The fragments of the ports in `fitted`, each once: several ports can share one.
fn fitted_fragments<'a>(
    mut ports: HashMap<String, Option<String>>,
    fitted: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut fragments: Vec<String> =
        fitted.filter_map(|port| ports.remove(&port.to_ascii_lowercase()).flatten()).collect();
    fragments.sort();
    fragments.dedup();
    fragments
}

/// Port name → the fragment that deploys its gun, `None` for a port without one. A later source
/// (the modification) replaces the ports it lists.
fn collect_deploy_fragments(xml: &CryXml, node: &CryXmlNode, ports: &mut HashMap<String, Option<String>>) {
    let attribute = |node, name: &str| {
        xml.node_attributes(node).find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    if xml.node_tag(node) == "Part"
        && let Some(name) = attribute(node, "name")
        && let Some(port) = xml.node_children(node).find(|child| xml.node_tag(child) == "ItemPort")
    {
        let holds_gun = xml
            .node_children(port)
            .filter(|child| xml.node_tag(child) == "Types")
            .flat_map(|types| xml.node_children(types))
            .any(|item| attribute(item, "type").is_some_and(|kind| kind.eq_ignore_ascii_case(GUN_ITEM_TYPE)));
        let deploys = attribute(port, "deployAnimState")
            .is_some_and(|state| state.eq_ignore_ascii_case(DEPLOY_STATE));
        let fragment = attribute(port, "deployAnim")
            .filter(|fragment| holds_gun && deploys && !fragment.is_empty())
            .map(str::to_owned);
        ports.insert(name.to_ascii_lowercase(), fragment);
    }
    for child in xml.node_children(node) {
        collect_deploy_fragments(xml, child, ports);
    }
}

/// Put each keyed node at its pose. Unkeyed components and the node's scale stay.
/// Returns the number of nodes set.
fn pose_nodes(hull: &mut NodeMeshCombo, pose: &HashMap<u32, BonePose>) -> usize {
    let mut posed = 0;
    for node in &mut hull.nodes {
        let Some(key) = pose.get(&bone_name_hash(&node.name)) else { continue };
        // An all-zero matrix stands for identity.
        let local = if crate::gltf::is_identity_or_zero(&node.bone_to_world) {
            Mat4::IDENTITY
        } else {
            matrix(&node.bone_to_world)
        };
        let (scale, rotation, position) = local.to_scale_rotation_translation();
        let rotation = key.rotation.map_or(rotation, |[w, x, y, z]| Quat::from_xyzw(x, y, z, w));
        let position = key.position.map_or(position, Vec3::from);
        let local = Mat4::from_scale_rotation_translation(scale, rotation, position);
        node.bone_to_world = rows(local);
        node.world_to_bone = rows(local.inverse());
        posed += 1;
    }
    posed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmc::NmcNode;

    fn ports(sources: &[&str]) -> HashMap<String, Option<String>> {
        let mut ports = HashMap::new();
        for source in sources {
            let bytes = crate::test_xml::encode(source);
            let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
            collect_deploy_fragments(&xml, xml.root(), &mut ports);
        }
        ports
    }

    fn port(name: &str, item: &str, state: &str) -> String {
        format!(
            r#"<Part name="{name}"><ItemPort deployAnim="{name}_anim" deployAnimState="{state}">
               <Types><Type type="{item}"/></Types></ItemPort></Part>"#
        )
    }

    #[test]
    fn only_gun_ports_in_the_deploy_state_unfold() {
        let hull = format!(
            "<Vehicle><Parts>{}{}{}{}</Parts></Vehicle>",
            port("gun", "Turret", "Deploy"),
            port("missiles", "MissileLauncher", "Deploy"),
            port("bombs", "BombLauncher", "Deploy"),
            port("crewed", "Turret", "Enter"),
        );
        let found = ports(&[&hull]);
        assert_eq!(found["gun"].as_deref(), Some("gun_anim"));
        assert_eq!(found.values().flatten().count(), 1);
    }

    #[test]
    fn a_port_with_no_item_keeps_the_stored_pose() {
        let hull = format!(
            "<V>{}{}</V>",
            port("hardpoint_Nose", "Turret", "Deploy"),
            port("hardpoint_Roof", "Turret", "Deploy"),
        );
        let fragments = |fitted: &[&str]| fitted_fragments(ports(&[&hull]), fitted.iter().copied());
        assert_eq!(fragments(&["hardpoint_nose", "hardpoint_seat"]), ["hardpoint_Nose_anim"]);
        assert!(fragments(&["hardpoint_seat"]).is_empty());
    }

    #[test]
    fn a_modification_replaces_the_ports_it_lists() {
        let hull = format!("<V>{}{}</V>", port("a", "Turret", "Deploy"), port("b", "Turret", "Deploy"));
        let found = ports(&[&hull, r#"<V><Part name="A"><ItemPort minSize="1"/></Part></V>"#]);
        assert_eq!(found["a"], None);
        assert_eq!(found["b"].as_deref(), Some("b_anim"));
    }

    #[test]
    fn a_keyed_node_takes_the_pose_and_keeps_the_rest() {
        let node = |name: &str, local: Mat4| NmcNode {
            name: name.into(),
            parent_index: None,
            world_to_bone: rows(local.inverse()),
            bone_to_world: rows(local),
            scale: [1.0; 3],
            geometry_type: 3,
            properties: Default::default(),
        };
        let folded = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, -197.0, 25.0),
        );
        let mut hull = NodeMeshCombo {
            nodes: vec![node("turret", folded), node("turn_only", folded), node("other", folded)],
            material_indices: Vec::new(),
        };
        let pose = HashMap::from([
            (
                bone_name_hash("turret"),
                BonePose { rotation: Some([1.0, 0.0, 0.0, 0.0]), position: Some([0.0, -117.0, 33.0]) },
            ),
            (bone_name_hash("turn_only"), BonePose { rotation: Some([1.0, 0.0, 0.0, 0.0]), position: None }),
        ]);
        assert_eq!(pose_nodes(&mut hull, &pose), 2);
        let close = |index: usize, expected: Mat4| {
            assert!(matrix(&hull.nodes[index].bone_to_world).abs_diff_eq(expected, 1e-4), "node {index}");
        };
        let upright = |y, z| Mat4::from_scale_rotation_translation(Vec3::splat(2.0), Quat::IDENTITY, Vec3::new(0.0, y, z));
        close(0, upright(-117.0, 33.0));
        close(1, upright(-197.0, 25.0));
        close(2, folded);
    }
}
