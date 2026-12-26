//! NMC (NodeMeshCombo) transform helpers and mesh-bone bridging.
//!
//! Resolves the parent of each NMC node with no loops (`nmc_parents`), computes
//! per-node world transforms from an NMC (`compute_nmc_world_transforms`),
//! synthesizes an NMC from a skeleton's bones (`synthesize_nmc_from_bones`), bakes
//! NMC transforms directly into mesh vertex positions (`bake_nmc_into_mesh`),
//! flattens the node tree of an interior mesh (`flatten_interior_nodes`), and
//! loads NMC data paired with an MTL file (`load_nmc_for_cgf`).
//! Also contains mat4 helpers (`mat4_from_array`, `mat4_to_array`, `mat3x4_from_mat4`),
//! `bone_world_transform`, and `compose_helper_transform`.

use starbreaker_p4k::MappedP4k;

use super::datacore_path_to_p4k;


/// The parent of each NMC node, `None` for a root. A walk up these parents always ends.
///
/// A node whose parent is itself or past the end of the table is a root. In a
/// damaged table with a loop of parents, the walk from the first node that leads
/// into the loop ends when it meets the loop again, and the last new node counts
/// as the root.
pub(crate) fn nmc_parents(nodes: &[crate::nmc::NmcNode]) -> Vec<Option<usize>> {
    let mut parents: Vec<Option<usize>> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| node.parent_index.map(usize::from).filter(|&parent| parent < nodes.len() && parent != i))
        .collect();
    // The start of the walk that first met each node.
    let mut met_by: Vec<Option<usize>> = vec![None; nodes.len()];
    for start in 0..nodes.len() {
        let mut next = Some(start);
        while let Some(i) = next.filter(|&i| met_by[i].is_none()) {
            met_by[i] = Some(start);
            if parents[i].is_some_and(|parent| met_by[parent] == Some(start)) {
                log::warn!("node '{}': its parents form a loop", nodes[i].name);
                parents[i] = None;
            }
            next = parents[i];
        }
    }
    parents
}

/// Compute world-space transforms for each NMC node by walking the parent chain
/// ([`nmc_parents`]).
pub(crate) fn compute_nmc_world_transforms(nmc: &crate::nmc::NodeMeshCombo) -> Vec<glam::Mat4> {
    let local: Vec<glam::Mat4> = nmc
        .nodes
        .iter()
        .map(|n| {
            let m = &n.bone_to_world;
            glam::Mat4::from_cols_array(&[
                m[0][0], m[1][0], m[2][0], 0.0,
                m[0][1], m[1][1], m[2][1], 0.0,
                m[0][2], m[1][2], m[2][2], 0.0,
                m[0][3], m[1][3], m[2][3], 1.0,
            ])
        })
        .collect();

    let parents = nmc_parents(&nmc.nodes);
    let mut world: Vec<Option<glam::Mat4>> = vec![None; nmc.nodes.len()];
    for start in 0..nmc.nodes.len() {
        let mut chain = Vec::new();
        let mut next = Some(start);
        while let Some(i) = next.filter(|&i| world[i].is_none()) {
            chain.push(i);
            next = parents[i];
        }
        let mut parent_world = next.and_then(|i| world[i]);
        for i in chain.into_iter().rev() {
            let own = parent_world.map_or(local[i], |parent| parent * local[i]);
            world[i] = Some(own);
            parent_world = Some(own);
        }
    }

    world.into_iter().flatten().collect()
}


/// Convert a column-major 4x4 array into a glam::Mat4.
pub(crate) fn mat4_from_array(m: &[[f32; 4]; 4]) -> glam::Mat4 {
    glam::Mat4::from_cols_array_2d(m)
}


/// Convert a glam::Mat4 back to the column-major array form used in placements.
pub(crate) fn mat4_to_array(m: glam::Mat4) -> [[f32; 4]; 4] {
    m.to_cols_array_2d()
}


pub(crate) fn mat3x4_from_mat4(m: glam::Mat4) -> [[f32; 4]; 3] {
    let cols = m.to_cols_array_2d();
    [
        [cols[0][0], cols[1][0], cols[2][0], cols[3][0]],
        [cols[0][1], cols[1][1], cols[2][1], cols[3][1]],
        [cols[0][2], cols[1][2], cols[2][2], cols[3][2]],
    ]
}


pub(crate) fn bone_world_transform(bone: &crate::skeleton::Bone) -> glam::Mat4 {
    let rotation = glam::Quat::from_xyzw(
        bone.world_rotation[1],
        bone.world_rotation[2],
        bone.world_rotation[3],
        bone.world_rotation[0],
    );
    glam::Mat4::from_rotation_translation(rotation, glam::Vec3::from(bone.world_position))
}

fn node_mesh_combo_from_bones(bones: &[crate::skeleton::Bone]) -> Option<crate::nmc::NodeMeshCombo> {
    if bones.is_empty() {
        return None;
    }

    let world_transforms = bones.iter().map(bone_world_transform).collect::<Vec<_>>();
    let root_index = bones
        .iter()
        .enumerate()
        .find(|(index, bone)| bone.parent_index.is_none() || bone.parent_index == Some(*index as u16))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let root_inv = world_transforms[root_index].inverse();
    let nodes = bones
        .iter()
        .enumerate()
        .map(|(index, bone)| {
            let parent_index = bone
                .parent_index
                .filter(|parent| (*parent as usize) < bones.len() && *parent as usize != index);
            let relative = if parent_index.is_some() {
                glam::Mat4::from_rotation_translation(
                    glam::Quat::from_xyzw(
                        bone.local_rotation[1],
                        bone.local_rotation[2],
                        bone.local_rotation[3],
                        bone.local_rotation[0],
                    ),
                    glam::Vec3::from_array(bone.local_position),
                )
            } else {
                root_inv * world_transforms[index]
            };
            crate::nmc::NmcNode {
                name: bone.name.clone(),
                parent_index,
                world_to_bone: mat3x4_from_mat4(relative.inverse()),
                bone_to_world: mat3x4_from_mat4(relative),
                scale: [1.0, 1.0, 1.0],
                geometry_type: 0,
                properties: std::collections::HashMap::new(),
            }
        })
        .collect();

    Some(crate::nmc::NodeMeshCombo {
        nodes,
        material_indices: vec![0; bones.len()],
    })
}


pub(crate) fn synthesize_nmc_from_bones(
    mesh: &crate::types::Mesh,
    bones: &[crate::skeleton::Bone],
) -> Option<crate::nmc::NodeMeshCombo> {
    if bones.is_empty() || mesh.submeshes.is_empty() {
        return None;
    }

    let mut referenced_node_indices = std::collections::BTreeSet::new();
    for submesh in &mesh.submeshes {
        let index = submesh.node_parent_index as usize;
        if index >= bones.len() {
            return None;
        }
        referenced_node_indices.insert(index);
    }

    if referenced_node_indices.len() == 1 && referenced_node_indices.contains(&0) {
        return None;
    }

    node_mesh_combo_from_bones(bones)
}


/// Load NMC node table for a CGF/CGA file. The metadata is bundled with the
/// .cgf itself in Ivo-format files; for split files (.cgf + .cgfm) the table
/// lives in the .cgfm sidecar.
pub(crate) fn load_nmc_for_cgf(p4k: &MappedP4k, cgf_path: &str) -> Option<crate::nmc::NodeMeshCombo> {
    let try_path = |path: &str| -> Option<crate::nmc::NodeMeshCombo> {
        let bytes = crate::socpak::read_geometry_file(p4k, &datacore_path_to_p4k(path))?;
        let (nodes, material_indices) = crate::nmc::parse_nmc_full(&bytes)?;
        Some(crate::nmc::NodeMeshCombo { nodes, material_indices })
    };
    if let Some(nmc) = try_path(cgf_path) {
        return Some(nmc);
    }
    let lower = cgf_path.to_lowercase();
    if lower.ends_with(".cgf") || lower.ends_with(".cga") {
        let sidecar = format!("{cgf_path}m");
        if let Some(nmc) = try_path(&sidecar) {
            return Some(nmc);
        }
    }
    let try_skeleton = |path: &str| -> Option<crate::nmc::NodeMeshCombo> {
        let bytes = crate::socpak::read_geometry_file(p4k, &datacore_path_to_p4k(path))?;
        let bones = crate::skeleton::parse_skeleton(&bytes)?;
        node_mesh_combo_from_bones(&bones)
    };
    if let Some(nmc) = try_skeleton(cgf_path) {
        return Some(nmc);
    }
    let lower = cgf_path.to_lowercase();
    if lower.ends_with(".cgf") || lower.ends_with(".cga") {
        let sidecar = format!("{cgf_path}m");
        if let Some(nmc) = try_skeleton(&sidecar) {
            return Some(nmc);
        }
    }
    None
}


/// Compose a child-attachment transform from a parent's NMC + named helper bone
/// + per-port `Offset` (Position + Euler-degree Rotation, CryEngine X,Y,Z order).
///
/// Returns identity if the parent NMC is unavailable, or if the helper bone
/// cannot be located. Callers should still emit the placement so the geometry
/// is not silently dropped.
pub(crate) fn compose_helper_transform(
    parent_nmc: Option<&crate::nmc::NodeMeshCombo>,
    helper_name: Option<&str>,
    offset_pos: [f32; 3],
    offset_rot_deg: [f32; 3],
) -> glam::Mat4 {
    let helper_local = if let (Some(nmc), Some(name)) = (parent_nmc, helper_name) {
        let world = compute_nmc_world_transforms(nmc);
        let lower_name = name.to_ascii_lowercase();
        match nmc
            .nodes
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(&lower_name))
        {
            Some(i) if i < world.len() => world[i],
            _ => {
                log::debug!(
                    "  loadout helper bone '{name}' not found in parent NMC ({} nodes)",
                    nmc.nodes.len()
                );
                glam::Mat4::IDENTITY
            }
        }
    } else {
        glam::Mat4::IDENTITY
    };

    let offset = if offset_pos == [0.0; 3] && offset_rot_deg == [0.0; 3] {
        glam::Mat4::IDENTITY
    } else {
        let r = glam::Mat4::from_euler(
            glam::EulerRot::XYZ,
            offset_rot_deg[0].to_radians(),
            offset_rot_deg[1].to_radians(),
            offset_rot_deg[2].to_radians(),
        );
        let t = glam::Mat4::from_translation(glam::Vec3::from(offset_pos));
        t * r
    };

    helper_local * offset
}


/// Bake NMC node transforms into mesh vertex positions.
///
/// When `use_root_inv` is true, transforms are made root-relative by factoring
/// out the root node's world transform (used for instanced geometry where scaling
/// bbox = model bbox). When false, absolute world transforms are used (for
/// interior CGFs where scaling bbox ≠ model bbox).
pub(crate) fn bake_nmc_into_mesh(
    mut mesh: crate::types::Mesh,
    nmc: Option<&crate::nmc::NodeMeshCombo>,
    use_root_inv: bool,
) -> crate::types::Mesh {
    let nmc = match nmc {
        Some(n) if !n.nodes.is_empty() => n,
        _ => return mesh,
    };

    let world_transforms = compute_nmc_world_transforms(nmc);

    let root_inv = if use_root_inv {
        let root_idx = nmc.nodes.iter().position(|n| n.parent_index.is_none());
        root_idx
            .map(|i| world_transforms[i].inverse())
            .unwrap_or(glam::Mat4::IDENTITY)
    } else {
        glam::Mat4::IDENTITY
    };

    let mut vert_node: Vec<Option<usize>> = vec![None; mesh.positions.len()];
    for sub in &mesh.submeshes {
        let node_idx = sub.node_parent_index as usize;
        if node_idx >= world_transforms.len() {
            continue;
        }
        let start = sub.first_index as usize;
        let end = (start + sub.num_indices as usize).min(mesh.indices.len());
        for &idx in &mesh.indices[start..end] {
            let vi = idx as usize;
            if vi < vert_node.len() && vert_node[vi].is_none() {
                vert_node[vi] = Some(node_idx);
            }
        }
    }

    for (vi, node_opt) in vert_node.iter().enumerate() {
        let Some(node_idx) = node_opt else { continue };
        let xform = root_inv * world_transforms[*node_idx];
        if xform == glam::Mat4::IDENTITY {
            continue;
        }
        let v = xform.transform_point3(glam::Vec3::from(mesh.positions[vi]));
        mesh.positions[vi] = v.into();
        if let Some(ref mut normals) = mesh.normals {
            if vi < normals.len() {
                let normal_mat = xform.inverse().transpose();
                let n = normal_mat
                    .transform_vector3(glam::Vec3::from(normals[vi]))
                    .normalize();
                normals[vi] = n.into();
            }
        }
    }

    mesh
}

/// True when the quantisation box and the model box of a mesh differ.
fn boxes_differ(mesh: &crate::types::Mesh) -> bool {
    mesh.scaling_min
        .iter()
        .zip(&mesh.model_min)
        .chain(mesh.scaling_max.iter().zip(&mesh.model_max))
        .any(|(s, m)| (s - m).abs() > 0.01)
}

/// Flatten the node tree of an interior mesh into its vertices.
///
/// A `.cgf` with one geometry node is one static object: its vertices are
/// already in the space of the placement, and the node offset is only where the
/// part sat in the source scene. With more geometry nodes each part is stored
/// in its own node space, and only the offsets put the parts together. The
/// boxes cannot tell these apart: a moved node can stay inside the box of the
/// whole mesh. Any other file type keeps the box test.
///
/// Checked on LIVE against the box that each brush record stores for its placed
/// mesh (`IncludedObject::vector1`, `vector2`): it fits the mesh without the
/// offset for one node, and with the offsets for more.
pub(crate) fn flatten_interior_nodes(
    mesh: crate::types::Mesh,
    nmc: Option<&crate::nmc::NodeMeshCombo>,
    cgf_path: &str,
) -> crate::types::Mesh {
    let apply_offsets = if cgf_path.to_ascii_lowercase().ends_with(".cgf") {
        nmc.is_some_and(|nmc| {
            nmc.nodes.iter().filter(|node| node.geometry_type == 0).count() > 1
        })
    } else {
        boxes_differ(&mesh)
    };
    if apply_offsets {
        bake_nmc_into_mesh(mesh, nmc, false)
    } else {
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_nmc_world_transforms, flatten_interior_nodes, load_nmc_for_cgf};
    use crate::nmc::{NmcNode, NodeMeshCombo};
    use crate::types::{Mesh, SubMesh};
    use std::path::Path;
    use starbreaker_p4k::MappedP4k;

    fn geometry_node(parent_index: Option<u16>, translation: [f32; 3]) -> NmcNode {
        let [x, y, z] = translation;
        NmcNode {
            name: String::new(),
            parent_index,
            world_to_bone: [[1.0, 0.0, 0.0, -x], [0.0, 1.0, 0.0, -y], [0.0, 0.0, 1.0, -z]],
            bone_to_world: [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]],
            scale: [1.0; 3],
            geometry_type: 0,
            properties: Default::default(),
        }
    }

    /// One triangle per node, all with the same node-local corners.
    fn triangle_per_node(nodes: u16, model: [[f32; 3]; 2], scaling: [[f32; 3]; 2]) -> Mesh {
        let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        Mesh {
            positions: (0..nodes).flat_map(|_| corners).collect(),
            indices: (0..u32::from(nodes) * 3).collect(),
            uvs: None,
            secondary_uvs: None,
            normals: None,
            tangents: None,
            colors: None,
            submeshes: (0..nodes)
                .map(|node| SubMesh {
                    material_name: None,
                    material_id: 0,
                    source_material_id: None,
                    first_index: u32::from(node) * 3,
                    num_indices: 3,
                    first_vertex: u32::from(node) * 3,
                    num_vertices: 3,
                    node_parent_index: node,
                    zone: None,
                })
                .collect(),
            model_min: model[0],
            model_max: model[1],
            scaling_min: scaling[0],
            scaling_max: scaling[1],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    /// WOR-3757, the headlight cards of the L-21 Wolf: the only geometry node
    /// has an offset and the two boxes differ. The placement already holds the
    /// lamp, so the offset must not move the mesh.
    #[test]
    fn flatten_interior_nodes_ignores_the_offset_of_a_single_geometry_node() {
        let mesh = triangle_per_node(
            1,
            [[0.9, -7.1, -0.8], [1.9, -6.1, -0.8]],
            [[0.0; 3], [1.0, 1.0, 0.0]],
        );
        let before = mesh.positions.clone();
        let nmc = NodeMeshCombo {
            nodes: vec![geometry_node(None, [0.9, -7.1, -0.8])],
            material_indices: Vec::new(),
        };
        let flat = flatten_interior_nodes(mesh, Some(&nmc), "Data/lamps/headlights.CGF");
        assert_eq!(flat.positions, before);
    }

    /// WOR-3757, the rear glow cards of the Salvation: the moved node stays
    /// inside the box of the whole mesh, so the two boxes agree. Its offset
    /// must still be applied.
    #[test]
    fn flatten_interior_nodes_applies_the_offsets_of_several_geometry_nodes() {
        let boxes = [[-5.0; 3], [5.0; 3]];
        let mesh = triangle_per_node(2, boxes, boxes);
        let nmc = NodeMeshCombo {
            nodes: vec![
                geometry_node(None, [0.0; 3]),
                geometry_node(None, [0.0, 0.0, -0.5]),
            ],
            material_indices: Vec::new(),
        };
        let flat = flatten_interior_nodes(mesh, Some(&nmc), "Data/lamps/ext_lights.cgf");
        assert_eq!(flat.positions[..3], [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(flat.positions[3..], [[0.0, 0.0, -0.5], [1.0, 0.0, -0.5], [0.0, 1.0, -0.5]]);
    }

    #[test]
    #[ignore = "diagnostic real-P4K helper dump"]
    fn print_ironclad_crew_quarter_helpers() {
        let p4k_path = std::env::var("SC_DATA_P4K").expect("SC_DATA_P4K must be set");
        let p4k = MappedP4k::open(Path::new(&p4k_path)).expect("failed to open Data.p4k");
        let nmc = load_nmc_for_cgf(
            &p4k,
            "Objects/Spaceships/Ships/DRAK/Ironclad/exterior/drak_ironclad.cga",
        )
        .expect("expected Ironclad helper hierarchy");
        let world = compute_nmc_world_transforms(&nmc);
        for helper_name in [
            "helper_crew_quarter_a",
            "helper_crew_quarter_b",
            "helper_crew_quarter_c",
            "helper_crew_quarter_d",
            "helper_crew_quarter_e",
            "helper_crew_quarter_f",
        ] {
            let index = nmc
                .nodes
                .iter()
                .position(|node| node.name.eq_ignore_ascii_case(helper_name))
                .unwrap_or_else(|| panic!("missing helper node {helper_name}"));
            let (_, rotation, translation) = world[index].to_scale_rotation_translation();
            println!("{helper_name}: translation={translation:?} rotation={rotation:?}");
        }
    }
}
