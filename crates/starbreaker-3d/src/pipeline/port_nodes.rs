//! Hull nodes for filled item ports that the hull mesh does not carry.
//!
//! A ship can ship a second hull of the same name in a `dmg/` folder beside the
//! main one (`Exteriors/dmg/AEGS_Javelin.cga`). It can carry a port node that
//! the main hull lacks. [`add_missing_port_nodes`] copies only such nodes, so an
//! item lands on its port instead of the hull origin. A node that the main hull
//! has always keeps its own position: the two hulls can differ.
use glam::{Mat4, Vec4};
use starbreaker_p4k::MappedP4k;

use crate::nmc::{NmcNode, NodeMeshCombo};
use crate::skeleton::Bone;
use crate::types::ResolvedNode;

use super::nmc_bridge::compute_nmc_world_transforms;

/// Add a node to `hull` for each child whose port has no node or bone there.
pub(super) fn add_missing_port_nodes(
    p4k: &MappedP4k,
    hull_path: &str,
    children: &[ResolvedNode],
    bones: &[Bone],
    hull: &mut NodeMeshCombo,
) {
    let ports = missing_ports(children, bones, hull);
    if ports.is_empty() {
        return;
    }
    let damaged = damaged_hull_path(hull_path)
        .and_then(|path| super::nmc_bridge::load_nmc_for_cgf(p4k, &path));
    for port in ports {
        if damaged.as_ref().is_some_and(|damaged| copy_node(damaged, port, hull)) {
            log::info!("port '{port}': position taken from the dmg/ copy of {hull_path}");
        } else {
            log::warn!("port '{port}' has no node on {hull_path}; its item stays at the hull origin");
        }
    }
}

fn damaged_hull_path(hull_path: &str) -> Option<String> {
    let split = hull_path.rfind(['/', '\\'])? + 1;
    let (folder, file) = hull_path.split_at(split);
    Some(format!("{folder}dmg/{file}"))
}

/// Ports of children with geometry that neither the hull nodes nor its bones name.
fn missing_ports<'a>(children: &'a [ResolvedNode], bones: &[Bone], hull: &NodeMeshCombo) -> Vec<&'a str> {
    fn draws(node: &ResolvedNode) -> bool {
        node.has_geometry || node.children.iter().any(draws)
    }
    let mut ports: Vec<&str> = Vec::new();
    for child in children.iter().filter(|child| draws(child)) {
        let port = child.attachment_name.as_str();
        let known = port.is_empty()
            || find(hull, port).is_some()
            || bones.iter().any(|bone| bone.name.eq_ignore_ascii_case(port))
            || ports.iter().any(|seen| seen.eq_ignore_ascii_case(port));
        if !known {
            ports.push(port);
        }
    }
    ports
}

fn find(nmc: &NodeMeshCombo, name: &str) -> Option<usize> {
    nmc.nodes.iter().position(|node| node.name.eq_ignore_ascii_case(name))
}

/// Copy node `name` below the root of `hull`, at its place from the source origin.
fn copy_node(source: &NodeMeshCombo, name: &str, hull: &mut NodeMeshCombo) -> bool {
    let (Some(index), Some(root)) = (
        find(source, name),
        hull.nodes.iter().position(|node| node.parent_index.is_none()),
    ) else {
        return false;
    };
    let local = matrix(&hull.nodes[root].bone_to_world).inverse() * compute_nmc_world_transforms(source)[index];
    hull.nodes.push(NmcNode {
        parent_index: Some(root as u16),
        bone_to_world: rows(local),
        world_to_bone: rows(local.inverse()),
        ..source.nodes[index].clone()
    });
    true
}

pub(super) fn matrix(rows: &[[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(rows[0].into(), rows[1].into(), rows[2].into(), Vec4::W).transpose()
}

pub(super) fn rows(matrix: Mat4) -> [[f32; 4]; 3] {
    [matrix.row(0).into(), matrix.row(1).into(), matrix.row(2).into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, parent_index: Option<u16>, position: [f32; 3]) -> NmcNode {
        let local = Mat4::from_translation(position.into());
        NmcNode {
            name: name.into(),
            parent_index,
            world_to_bone: rows(local.inverse()),
            bone_to_world: rows(local),
            scale: [1.0; 3],
            geometry_type: 3,
            properties: Default::default(),
        }
    }

    fn combo(nodes: Vec<NmcNode>) -> NodeMeshCombo {
        NodeMeshCombo { nodes, material_indices: Vec::new() }
    }

    #[test]
    fn a_missing_port_node_keeps_its_place_from_the_ship_origin() {
        let damaged = combo(vec![
            node("ship", None, [0.0; 3]),
            node("Body", Some(0), [0.0, 10.0, 0.0]),
            node("hardpoint_pod", Some(1), [-70.0, 80.0, 1.0]),
        ]);
        // The main hull's Body sits elsewhere: the copy must not hang below it.
        let mut hull = combo(vec![
            node("ship", None, [0.0, 5.0, 0.0]),
            node("Body", Some(0), [0.0, -90.0, 0.0]),
        ]);
        assert!(copy_node(&damaged, "Hardpoint_Pod", &mut hull));
        let place = compute_nmc_world_transforms(&hull)[2].w_axis.truncate();
        assert_eq!(place.to_array(), [-70.0, 90.0, 1.0]);
        assert!(!copy_node(&damaged, "hardpoint_absent", &mut hull));
        assert_eq!(hull.nodes.len(), 3);
    }

    /// Copy `port` from a table whose nodes 1 and 2 have these parents.
    fn copied_x(parents: [u16; 2]) -> f32 {
        let damaged = combo(vec![
            node("ship", None, [0.0; 3]),
            node("Body", Some(parents[0]), [1.0, 0.0, 0.0]),
            node("port", Some(parents[1]), [10.0, 0.0, 0.0]),
        ]);
        let mut hull = combo(vec![node("ship", None, [0.0; 3])]);
        assert!(copy_node(&damaged, "port", &mut hull));
        hull.nodes[1].bone_to_world[0][3]
    }

    #[test]
    fn a_parent_past_the_end_of_the_node_table_is_no_parent() {
        assert_eq!(copied_x([0, 9]), 10.0);
    }

    #[test]
    fn a_parent_loop_in_the_node_table_ends() {
        assert_eq!(copied_x([0, 2]), 10.0, "a node that is its own parent");
        assert_eq!(copied_x([2, 1]), 10.0, "two nodes that are each other's parent");
    }

    #[test]
    fn the_damaged_hull_is_the_same_file_in_the_dmg_folder() {
        assert_eq!(damaged_hull_path("Objects/Ship/Hull.cga").as_deref(), Some("Objects/Ship/dmg/Hull.cga"));
        assert_eq!(damaged_hull_path("Hull.cga"), None);
    }
}
