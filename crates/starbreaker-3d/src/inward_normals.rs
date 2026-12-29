//! Parts whose stored normals all look into the part (WOR-4498).
//!
//! Some game meshes hold a mirrored part with the mirror bit of its tangent
//! frames unflipped: tangent and bitangent follow the UVs, but every normal
//! (`tangent x bitangent * bit`) points inward, so the part renders black. The
//! right wing mount of the F8C is such a part; the left one is right.
//!
//! - [`turn_inward_part_normals`]: the step for a loaded mesh
//!   (`pipeline::entity_export::load_mesh_with_binding`). It runs before the
//!   steps that take the normals as the outside, such as
//!   [`crate::reversed_faces`].
//!
//! A backward face (all three normals against its corner order) alone does not
//! show which of the two is wrong. A closed part does: when its corner order
//! gives it a positive volume, the order looks out. A part is the faces of one
//! node that hang together by position. It is closed when each of its edges is
//! used as often in one direction as in the other, and its volume must be more
//! than its area times one step of the file's positions (a flat double sheet
//! has no inside). A closed part with only backward faces is proven to look in.
//!
//! An open part has no inside to measure: a room wall seen from within looks
//! the same. It turns only with its node: when the node has a proven part, and
//! most of its closed surface is backward, the whole node was mirrored.
//!
//! Normals turn by piece, the faces that hang together by shared vertices, so
//! no face gets a normal that swings through it. A piece turns when most of its
//! area is backward faces that may turn; the rest is slivers.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::decal_normals::{against_normals, area_vector};
use crate::dequant::position_step;
use crate::types::Mesh;

/// The bits of a position; `-0.0` counts as `0.0`.
type Place = [u32; 3];

struct Face {
    corners: [u32; 3],
    area: f64,
    backward: bool,
    /// Whether its normals may turn.
    turns: bool,
}

/// The faces of one node that hang together by position.
#[derive(Default)]
struct Part {
    /// Indices in the node's faces.
    faces: Vec<usize>,
    /// How much more often each edge is used in one direction than the other.
    edges: HashMap<(Place, Place), i32>,
}

/// Turn the normals of the parts that look in (see the module docs), with the
/// bitangent signs of their tangents. Returns the number of faces turned.
pub fn turn_inward_part_normals(mesh: &mut Mesh) -> usize {
    let Some(normals) = mesh.normals.as_mut() else { return 0 };
    let positions = &mesh.positions;
    let vertices = positions.len().min(normals.len());
    let mut nodes: HashMap<u16, Vec<Face>> = HashMap::new();
    for submesh in &mesh.submeshes {
        let start = (submesh.first_index as usize).min(mesh.indices.len());
        let end = (start + submesh.num_indices as usize).min(mesh.indices.len());
        let faces = mesh.indices[start..end].chunks_exact(3).filter(|t| t.iter().all(|&i| (i as usize) < vertices));
        nodes.entry(submesh.node_parent_index).or_default().extend(faces.map(|tri| Face {
            corners: [tri[0], tri[1], tri[2]],
            area: area_vector(positions, tri).map_or(0.0, |n| glam::Vec3::from(n).as_dvec3().length() / 2.0),
            backward: against_normals(positions, normals, tri),
            turns: false,
        }));
    }
    if !nodes.values().flatten().any(|f| f.backward) {
        return 0;
    }
    let mut pieces: Vec<u32> = (0..vertices as u32).collect();
    for face in nodes.values().flatten() {
        join(&mut pieces, face.corners);
    }
    let step = f64::from(position_step(&mesh.scaling_min, &mesh.scaling_max));
    let mut found = false;
    for faces in nodes.values_mut() {
        found |= mark_inward(positions, faces, &mut pieces, step);
    }
    if !found {
        return 0;
    }
    // By piece: the area that may turn less the area that is right as it is.
    let mut balance: HashMap<u32, f64> = HashMap::new();
    for face in nodes.values().flatten() {
        let area = if face.turns && face.backward { face.area } else { -face.area };
        *balance.entry(root(&mut pieces, face.corners[0])).or_default() += area;
    }
    let mut turns = |vertex: u32| balance.get(&root(&mut pieces, vertex)).is_some_and(|&b| b > 0.0);
    for vertex in 0..vertices {
        if turns(vertex as u32) {
            normals[vertex] = normals[vertex].map(|x| -x);
            if let Some(tangent) = mesh.tangents.as_mut().and_then(|t| t.get_mut(vertex)) {
                tangent[3] = -tangent[3];
            }
        }
    }
    nodes.values().flatten().filter(|f| turns(f.corners[0])).count()
}

/// Mark the faces of a node whose normals may turn: those of its proven parts,
/// or all when most of its closed surface is backward. Returns whether the node
/// has a proven part.
fn mark_inward(positions: &[[f32; 3]], faces: &mut [Face], pieces: &mut [u32], step: f64) -> bool {
    // A proven part has only pieces without a right face. Few nodes have one
    // that is closed, so look there before the search through the whole node.
    let mut right: HashMap<u32, bool> = HashMap::new();
    for face in faces.iter().filter(|f| f.area > 0.0) {
        *right.entry(root(pieces, face.corners[0])).or_default() |= !face.backward;
    }
    let candidates = (0..faces.len()).filter(|&f| right.get(&root(pieces, faces[f].corners[0])) == Some(&false));
    let looks_out = |faces: &[Face], part: &Part| {
        part.edges.values().all(|&n| n == 0) && volume(positions, faces, part) > area(faces, part) * step
    };
    if !parts(positions, faces, candidates.collect()).iter().any(|p| looks_out(faces, p)) {
        return false;
    }
    let (mut closed, mut backward, mut found) = (0.0, 0.0, false);
    for part in parts(positions, faces, (0..faces.len()).collect()) {
        if !looks_out(faces, &part) {
            continue;
        }
        closed += area(faces, &part);
        backward += part.faces.iter().map(|&f| &faces[f]).filter(|f| f.backward).map(|f| f.area).sum::<f64>();
        if part.faces.iter().all(|&f| faces[f].backward || faces[f].area == 0.0) {
            found = true;
            part.faces.iter().for_each(|&f| faces[f].turns = true);
        }
    }
    if found && backward > closed / 2.0 {
        faces.iter_mut().for_each(|f| f.turns = true);
    }
    found
}

/// The root of `i` in a union-find forest.
fn root(parents: &mut [u32], mut i: u32) -> u32 {
    while parents[i as usize] != i {
        parents[i as usize] = parents[parents[i as usize] as usize];
        i = parents[i as usize];
    }
    i
}

/// Put the corners of a face in one tree of a union-find forest.
fn join(parents: &mut [u32], [a, b, c]: [u32; 3]) {
    for other in [b, c] {
        let (into, from) = (root(parents, a), root(parents, other));
        parents[from as usize] = into;
    }
}

/// The parts that the faces `of` a node make.
fn parts(positions: &[[f32; 3]], faces: &[Face], of: Vec<usize>) -> Vec<Part> {
    let place = |i: u32| -> Place { positions[i as usize].map(|x| (x + 0.0).to_bits()) };
    let mut ids: HashMap<Place, u32> = HashMap::new();
    let mut parents: Vec<u32> = Vec::new();
    let mut first_corners = Vec::with_capacity(of.len());
    for &f in &of {
        let corners = faces[f].corners.map(|i| {
            *ids.entry(place(i)).or_insert_with(|| {
                parents.push(parents.len() as u32);
                parents.len() as u32 - 1
            })
        });
        join(&mut parents, corners);
        first_corners.push(corners[0]);
    }
    let mut parts: HashMap<u32, Part> = HashMap::new();
    for (f, corner) in of.into_iter().zip(first_corners) {
        let part = parts.entry(root(&mut parents, corner)).or_default();
        part.faces.push(f);
        let places = faces[f].corners.map(place);
        for k in 0..3 {
            let (from, to) = (places[k], places[(k + 1) % 3]);
            match from.cmp(&to) {
                Ordering::Less => *part.edges.entry((from, to)).or_default() += 1,
                Ordering::Greater => *part.edges.entry((to, from)).or_default() -= 1,
                Ordering::Equal => {}
            }
        }
    }
    parts.into_values().collect()
}

fn area(faces: &[Face], part: &Part) -> f64 {
    part.faces.iter().map(|&f| faces[f].area).sum()
}

/// The volume inside a closed part by its corner order: positive when the
/// order looks out.
fn volume(positions: &[[f32; 3]], faces: &[Face], part: &Part) -> f64 {
    let point = |i: u32| glam::DVec3::from_array(positions[i as usize].map(f64::from));
    let origin = point(faces[part.faces[0]].corners[0]);
    let cone = |f: &usize| {
        let [a, b, c] = faces[*f].corners.map(|i| point(i) - origin);
        a.dot(b.cross(c)) / 6.0
    };
    part.faces.iter().map(cone).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SubMesh;

    /// The corners of a tetrahedron whose corner order looks out.
    const OUT: [[u32; 3]; 4] = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];

    /// Faces of tetrahedra, each with its own vertices and flat normals:
    /// node, offset in x, corner orders, and whether the normals go with the order.
    fn mesh(pieces: &[(u16, f32, &[[u32; 3]], bool)]) -> Mesh {
        let (mut positions, mut normals, mut submeshes) = (Vec::new(), Vec::new(), Vec::new());
        for &(node, x, faces, right) in pieces {
            let first = positions.len() as u32;
            for face in faces {
                let corners =
                    face.map(|i| [[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0], [x, 0.0, 1.0]][i as usize]);
                let n = area_vector(&corners, &[0, 1, 2]).unwrap().map(|v| if right { v } else { -v });
                positions.extend(corners);
                normals.extend([n; 3]);
            }
            submeshes.push(SubMesh {
                zone: None,
                material_name: None,
                material_id: 0,
                source_material_id: None,
                first_index: first,
                num_indices: positions.len() as u32 - first,
                first_vertex: first,
                num_vertices: positions.len() as u32 - first,
                node_parent_index: node,
            });
        }
        Mesh {
            indices: (0..positions.len() as u32).collect(),
            uvs: None,
            secondary_uvs: None,
            tangents: Some(vec![[1.0, 0.0, 0.0, 1.0]; positions.len()]),
            normals: Some(normals),
            positions,
            colors: None,
            submeshes,
            model_min: [0.0; 3],
            model_max: [1.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [1.0; 3],
            skin: None,
            morph_targets: Vec::new(),
        }
    }

    /// The submeshes whose normals and bitangent signs were turned; each must
    /// be turned as a whole.
    fn turned(before: &Mesh) -> Vec<usize> {
        let mut after = before.clone();
        let count = turn_inward_part_normals(&mut after);
        assert_eq!((&after.positions, &after.indices), (&before.positions, &before.indices));
        let (old, new) = (before.normals.as_ref().unwrap(), after.normals.as_ref().unwrap());
        let signs = after.tangents.as_ref().unwrap();
        let mut hit = Vec::new();
        for (k, s) in before.submeshes.iter().enumerate() {
            let range = s.first_index as usize..(s.first_index + s.num_indices) as usize;
            let flips: Vec<bool> = range.map(|v| {
                let flip = new[v] == old[v].map(|x| -x);
                assert!(flip || new[v] == old[v]);
                assert_eq!(signs[v][3], if flip { -1.0 } else { 1.0 });
                flip
            }).collect();
            assert!(flips.iter().all(|f| *f == flips[0]));
            if flips[0] {
                hit.push(k);
            }
        }
        assert_eq!(count, hit.iter().map(|&k| before.submeshes[k].num_indices as usize / 3).sum::<usize>());
        hit
    }

    /// A closed part turns when its order looks out and its normals look in.
    /// With the order looking in, the normals are the right ones.
    #[test]
    fn turns_a_closed_part_whose_normals_look_in() {
        let inside_out = OUT.map(|[a, b, c]| [a, c, b]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT, false)])), [0]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT, true)])), [0usize; 0]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &inside_out, false)])), [0usize; 0]);
    }

    /// An open part, a flat double sheet, and a closed part with one right
    /// face prove nothing.
    #[test]
    fn keeps_a_part_without_proof() {
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT[..3], false)])), [0usize; 0]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &[[0, 1, 2], [0, 2, 1]], false)])), [0usize; 0]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT[..3], false), (0, 0.0, &OUT[3..], true)])), [0usize; 0]);
    }

    /// An open backward part turns with its node when the proven parts are
    /// most of the node's closed surface, and never with another node.
    #[test]
    fn an_open_part_follows_the_closed_surface_of_its_node() {
        let open = &OUT[..3];
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT, false), (0, 5.0, open, false)])), [0, 1]);
        assert_eq!(turned(&mesh(&[(0, 0.0, &OUT, false), (1, 5.0, open, false)])), [0]);
        let mixed = [(0, 0.0, &OUT[..], false), (0, 5.0, open, false), (0, 9.0, &OUT[..], true)];
        assert_eq!(turned(&mesh(&mixed)), [0]);
    }

    /// A right sliver on a closed part spoils its proof, but its backward area
    /// still counts for the node, so the rest of the part turns.
    #[test]
    fn a_right_sliver_does_not_hold_a_part_back() {
        let mut before = mesh(&[(0, 0.0, &OUT, false), (0, 5.0, &OUT, false)]);
        // Cut the first face of the second part at a point close to its edge
        // from corner 12 to 13, with all three normals of the sliver right.
        let sliver = before.positions.len() as u32;
        let [a, b, c] = [12, 13, 14].map(|v| glam::Vec3::from(before.positions[v]));
        let near = (a + b) / 2.0 + (c - a) * 1e-3;
        before.positions.extend([a, b, near].map(|p| p.to_array()));
        before.positions.push(near.to_array());
        let back = before.normals.as_ref().unwrap()[12];
        before.normals.as_mut().unwrap().extend([back.map(|x| -x), back.map(|x| -x), back.map(|x| -x), back]);
        before.tangents.as_mut().unwrap().extend([[1.0, 0.0, 0.0, 1.0]; 4]);
        // The sliver shares no vertex with the two faces beside it.
        before.indices.splice(12..15, [sliver, sliver + 1, sliver + 2, 13, 14, sliver + 3, 14, 12, sliver + 3]);
        before.submeshes[1].num_indices += 6;
        let mut after = before.clone();
        assert_eq!(turn_inward_part_normals(&mut after), 9);
        let (old, new) = (before.normals.unwrap(), after.normals.unwrap());
        let kept: Vec<usize> = (0..old.len()).filter(|&v| new[v] == old[v]).collect();
        assert_eq!(kept, [24, 25, 26]);
    }
}
