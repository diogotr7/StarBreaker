//! Hull nodes for filled item ports that the hull mesh does not carry.
//!
//! A ship can ship a second hull of the same name in a `dmg/` folder beside the
//! main one (`Exteriors/dmg/AEGS_Javelin.cga`). It can carry a port node that
//! the main hull lacks. [`add_missing_port_nodes`] copies only such nodes, so an
//! item lands on its port instead of the hull origin. A node that the main hull
//! has always keeps its own position: the two hulls can differ.
//!
//! When neither hull has the node, a checked-in entry can give the place
//! (`data/hull_port_places.json`, provenance in `data/hull_port_places.notes.md`).
use glam::{Mat4, Vec4};
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use crate::nmc::{NmcNode, NodeMeshCombo};
use crate::skeleton::Bone;
use crate::types::ResolvedNode;

use super::nmc_bridge::compute_nmc_world_transforms;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Places {
    hulls: Vec<HullEntry>,
}

/// Ports whose place the game files do not give for `hull`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HullEntry {
    hull: String,
    /// A hull that has the same ports in a recess of the same shape. Only the live check reads it.
    #[allow(dead_code)]
    same_shape_in: String,
    #[allow(dead_code)] // for the reader of the data file
    evidence: String,
    ports: Vec<PortEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortEntry {
    name: String,
    /// Port to ship space: three rows of rotation and position in metres.
    place: [[f32; 4]; 3],
}

fn built_in() -> Places {
    serde_json::from_str(include_str!("../../data/hull_port_places.json"))
        .expect("the checked-in hull_port_places.json is valid")
}

fn stored_place(hull_path: &str, port: &str) -> Option<Mat4> {
    let hulls = built_in().hulls;
    let entry = hulls.iter().find(|entry| super::hull_parts::same_path(&entry.hull, hull_path))?;
    let port = entry.ports.iter().find(|entry| entry.name.eq_ignore_ascii_case(port))?;
    Some(matrix(&port.place))
}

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
        } else if stored_place(hull_path, port).is_some_and(|place| add_port(port, place, hull)) {
            log::info!("port '{port}': position taken from hull_port_places.json for {hull_path}");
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
    find(source, name).is_some_and(|index| {
        push_below_root(source.nodes[index].clone(), compute_nmc_world_transforms(source)[index], hull)
    })
}

/// Add a helper node `name` below the root of `hull`, at `place` from the ship origin.
fn add_port(name: &str, place: Mat4, hull: &mut NodeMeshCombo) -> bool {
    let node = NmcNode {
        name: name.into(),
        parent_index: None,
        world_to_bone: rows(place.inverse()),
        bone_to_world: rows(place),
        scale: [1.0; 3],
        geometry_type: 3, // helper
        properties: Default::default(),
    };
    push_below_root(node, place, hull)
}

fn push_below_root(node: NmcNode, place: Mat4, hull: &mut NodeMeshCombo) -> bool {
    let Some(root) = hull.nodes.iter().position(|node| node.parent_index.is_none()) else {
        return false;
    };
    let local = matrix(&hull.nodes[root].bone_to_world).inverse() * place;
    hull.nodes.push(NmcNode {
        parent_index: Some(root as u16),
        bone_to_world: rows(local),
        world_to_bone: rows(local.inverse()),
        ..node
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
    use glam::Vec3;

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

    #[test]
    fn a_stored_place_counts_from_the_ship_origin() {
        let path = r"objects\spaceships\ships\misc\starlancer\exterior\misc_starlancer.cga";
        let port = "Hardpoint_Countermeasures_Left";
        let place = stored_place(path, port).expect("a stored place");
        let mut hull = combo(vec![node("ship", None, [0.0, 5.0, 0.0])]);
        assert!(add_port(port, place, &mut hull));
        assert_eq!(find(&hull, port), Some(1));
        assert!(compute_nmc_world_transforms(&hull)[1].abs_diff_eq(place, 1e-5));
        assert!(stored_place(path, "hardpoint_relay").is_none());
        assert!(stored_place("Objects/Ship/Hull.cga", port).is_none());
    }

    #[test]
    fn every_stored_place_is_a_rotation_and_a_position() {
        for port in built_in().hulls.iter().flat_map(|entry| &entry.ports) {
            let place = matrix(&port.place);
            assert!((place.determinant() - 1.0).abs() < 1e-3, "{}", port.name);
            for axis in [place.x_axis, place.y_axis, place.z_axis] {
                assert!((axis.length() - 1.0).abs() < 1e-3, "{}", port.name);
            }
        }
    }

    /// The drawn triangles of a hull at full detail, in ship space.
    fn hull_triangles(p4k: &MappedP4k, path: &str) -> Vec<[Vec3; 3]> {
        let opts = super::super::ExportOptions {
            material_mode: super::super::MaterialMode::Colors,
            lod_level: 0,
            ..Default::default()
        };
        let (mesh, materials, _, nodes) = super::super::entity_export::load_single_mesh(
            p4k, path, "", &opts, &mut super::super::PngCache::new(), false,
        )
        .expect("load the hull");
        let nodes = nodes.expect("hull nodes");
        let mesh = crate::decomposed::filter_mesh_geometry(&mesh, materials.as_ref(), Some(&nodes), false, false);
        let to_ship = compute_nmc_world_transforms(&nodes);
        mesh.submeshes
            .iter()
            .flat_map(|part| {
                let range = part.first_index as usize..(part.first_index + part.num_indices) as usize;
                let place = to_ship[part.node_parent_index as usize];
                let corner = |i: u32| place.transform_point3(mesh.positions[i as usize].into());
                mesh.indices[range].chunks_exact(3).map(|t| [corner(t[0]), corner(t[1]), corner(t[2])]).collect::<Vec<_>>()
            })
            .collect()
    }

    fn distance(point: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
        let normal = (b - a).cross(c - a).normalize_or_zero();
        let edges = [(a, b), (b, c), (c, a)];
        if normal != Vec3::ZERO && edges.iter().all(|(s, e)| (*e - *s).cross(point - *s).dot(normal) >= 0.0) {
            return (point - a).dot(normal).abs();
        }
        let to_edge = |(s, e): (Vec3, Vec3)| {
            let along = ((point - s).dot(e - s) / (e - s).length_squared().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
            point.distance(s + (e - s) * along)
        };
        edges.map(to_edge).into_iter().fold(f32::MAX, f32::min)
    }

    /// Distance of each point to the surface, smallest first.
    fn gaps(points: impl Iterator<Item = Vec3>, surface: &[[Vec3; 3]]) -> Vec<f32> {
        let mut gaps: Vec<f32> = points
            .map(|point| surface.iter().map(|t| distance(point, *t)).fold(f32::MAX, f32::min))
            .collect();
        gaps.sort_by(f32::total_cmp);
        gaps
    }

    /// Live check of the checked-in entries: the game files still do not give the
    /// port, and the recess of `same_shape_in` still fits the hull at the stored place.
    #[test]
    #[ignore = "requires Data.p4k; set STARBREAKER_TEST_P4K"]
    fn the_stored_places_fit_the_live_game_data() {
        /// The recess around the port.
        const REACH_M: f32 = 1.0;
        /// A recess point is at least this far from the plain skin.
        const OFF_THE_SKIN_M: f32 = 0.02;
        /// 90 % of the recess points must be this close. The hulls have other bevels: 5 mm.
        const FIT_M: f32 = 0.007;
        let path = std::env::var("STARBREAKER_TEST_P4K").expect("set STARBREAKER_TEST_P4K");
        let p4k = MappedP4k::open(std::path::Path::new(&path)).expect("open Data.p4k");
        let load = |path: &str| super::super::nmc_bridge::load_nmc_for_cgf(&p4k, path);
        for entry in built_in().hulls {
            let hull = load(&entry.hull).expect("hull nodes");
            let damaged = damaged_hull_path(&entry.hull).and_then(|path| load(&path));
            let sister = load(&entry.same_shape_in).expect("nodes of the hull with the same shape");
            let surface = hull_triangles(&p4k, &entry.hull);
            let sister_surface = hull_triangles(&p4k, &entry.same_shape_in);
            for port in &entry.ports {
                let name = &port.name;
                assert!(find(&hull, name).is_none(), "{} now has {name}: remove the entry", entry.hull);
                assert!(
                    damaged.as_ref().is_none_or(|damaged| find(damaged, name).is_none()),
                    "the dmg/ copy of {} now has {name}: remove the entry", entry.hull
                );
                let index = find(&sister, name).expect("same_shape_in has the port");
                let there = compute_nmc_world_transforms(&sister)[index];
                let near = |centre: Vec3| -> Vec<[Vec3; 3]> {
                    let reach = Vec3::splat(REACH_M * 1.5);
                    surface.iter().copied()
                        .filter(|[a, b, c]| {
                            a.min(*b).min(*c).cmple(centre + reach).all() && a.max(*b).max(*c).cmpge(centre - reach).all()
                        })
                        .collect()
                };
                let centre = there.w_axis.truncate();
                let skin = near(centre);
                let mut recess: Vec<Vec3> = sister_surface.iter().flatten().copied()
                    .filter(|point| point.distance(centre) <= REACH_M)
                    .collect();
                recess.sort_by(|a, b| a.to_array().partial_cmp(&b.to_array()).unwrap());
                recess.dedup();
                recess.retain(|point| skin.iter().all(|t| distance(*point, *t) > OFF_THE_SKIN_M));
                assert!(recess.len() > 100, "{} has no recess at {name}: {} points", entry.same_shape_in, recess.len());

                let misfit = |place: Mat4| {
                    let surface = near(place.w_axis.truncate());
                    let moved = place * there.inverse();
                    let gaps = gaps(recess.iter().map(|point| moved.transform_point3(*point)), &surface);
                    gaps[gaps.len() * 9 / 10]
                };
                let place = matrix(&port.place);
                let fit = misfit(place);
                println!("{name}: {} recess points, 90 % within {:.1} mm", recess.len(), fit * 1000.0);
                assert!(fit <= FIT_M, "{name}: the recess is no longer at the stored place: {fit} m");
                // The check must be able to fail.
                let sister_fit = misfit(there);
                println!("  at the place in same_shape_in: {:.1} mm", sister_fit * 1000.0);
                assert!(sister_fit > FIT_M, "{name}: the check accepts the place in same_shape_in");
                for step in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z] {
                    let shifted = misfit(place * Mat4::from_translation(step * 0.02));
                    println!("  2 cm along {step}: {:.1} mm", shifted * 1000.0);
                    assert!(shifted > FIT_M, "{name}: the check accepts a shift of 2 cm along {step}");
                }
            }
        }
    }
}
