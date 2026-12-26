//! The modifiers of an object that a projector draws on: [`Modifiers::apply`] gives the mesh that the
//! render shows, bit for bit.
//!
//! In the order of the stack: the node groups of the add-on's `importer/nodraw_faces.py` and
//! `importer/glass_panes.py` (Geometry Nodes `Delete Geometry` and `Set Position`), then those of the
//! exporter: the armature at rest and the decal offset (`Displace`).

use std::sync::Arc;

use super::rest_pose::RestPose;
use crate::blender_bmesh::{Layer, MeshArrays};
use crate::blender_mesh::{vertex_normals, vertex_normals_from_corners};
use crate::custom_normals::{CUSTOM_NORMAL_ATTRIBUTE, CornerMesh, decode_mesh_normals};
use crate::relief_hosts::Mesh;
use crate::relief_hosts::arithmetic::V3;
use crate::relief_hosts::part::{all_edges, corner_mesh};

/// The most that the Displace modifier moves a vertex (`displaceModifier_do_task`).
const MOST_DISPLACED: f32 = 10000.0;
/// How far each glass pane moves along its normal, in the space of the object (`GLASS_PANE_OFFSET`).
pub const GLASS_PANE_OFFSET: f32 = 0.0005;
/// No armature at rest moves a vertex further than this: far above the rounding of its matrices.
const MOST_AT_REST: f64 = 0.0005;

/// The decal offset modifier of an object: along the normals, with no texture and a middle level of 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Displace {
    pub strength: f32,
    /// The vertex group that it moves; `None`: the mesh has no group of that name, so all of it moves.
    pub group: Option<u32>,
}

/// The modifiers of an object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Modifiers {
    /// The slots whose faces are taken out: the game does not draw them.
    pub removed: Vec<u32>,
    /// The slots of the glass that the game draws from one side: each pane moves along its normal.
    pub panes: Vec<u32>,
    /// The armature, when no clip moves its bones.
    pub armature: Option<Arc<RestPose>>,
    pub displace: Option<Displace>,
}

/// The mesh of an object as the render shows it.
#[derive(Debug, Clone)]
pub(super) struct Shown {
    /// Without the faces that are taken out. Its positions are those before the moves.
    pub(super) mesh: Arc<Mesh>,
    pub(super) positions: Vec<V3>,
    pub(super) corner_normals: Vec<V3>,
}

fn slot(arrays: &MeshArrays, face: usize) -> i64 {
    arrays.material_index.get(face).map_or(0, |&slot| i64::from(slot))
}

/// The faces of `arrays` in one of `slots`.
fn faces_in<'a>(arrays: &'a MeshArrays, slots: &'a [u32]) -> impl Iterator<Item = bool> + 'a {
    (0..arrays.face_offsets.len() - 1).map(|face| slots.iter().any(|&wanted| i64::from(wanted) == slot(arrays, face)))
}

fn corner_normals(mesh: &Mesh, positions: &[V3]) -> Result<Vec<V3>, String> {
    let Some(Layer::Short2(custom)) = mesh.corner_layer(CUSTOM_NORMAL_ATTRIBUTE) else {
        return Err("its mesh has no authored normals".into());
    };
    decode_mesh_normals(&CornerMesh { positions, ..corner_mesh(&mesh.arrays, &all_edges(&mesh.arrays)) }, custom)
}

impl Modifiers {
    /// The most that the modifiers move a vertex in the space of the object, with room for the rounding.
    pub(super) fn reach(&self) -> f64 {
        // A weight is at most 1 and a normal has the length 1.
        let displaced = self.displace.map_or(0.0, |displace| f64::from(displace.strength.abs()));
        let moved = if self.panes.is_empty() { 0.0 } else { f64::from(GLASS_PANE_OFFSET) };
        let at_rest = if self.armature.is_some() { MOST_AT_REST } else { 0.0 };
        2.0 * (displaced + moved + at_rest)
    }

    /// The mesh without the faces that are taken out, and the positions of its vertices after the moves.
    /// An error for panes of a mesh with no authored normals: other modifiers make its normals.
    pub fn shape(&self, mesh: Arc<Mesh>) -> Result<(Arc<Mesh>, Vec<V3>), String> {
        let mesh = if faces_in(&mesh.arrays, &self.removed).any(|is_removed| is_removed) { Arc::new(without(&mesh, &self.removed)) } else { mesh };
        let mut positions = mesh.arrays.positions.clone();
        if faces_in(&mesh.arrays, &self.panes).any(|is_pane| is_pane) {
            let normals = corner_normals(&mesh, &positions)?;
            move_panes(&mesh.arrays, &self.panes, &normals, &mut positions);
        }
        if let Some(armature) = &self.armature {
            armature.apply(mesh.arrays.vertex_groups.as_deref(), &mut positions);
        }
        if let Some(displace) = self.displace.filter(|displace| displace.strength != 0.0) {
            displace.apply(&mesh.arrays, &mut positions);
        }
        Ok((mesh, positions))
    }

    /// An error for a mesh with no authored normals: other modifiers make its normals.
    pub(super) fn apply(&self, mesh: Arc<Mesh>) -> Result<Shown, String> {
        let (mesh, positions) = self.shape(mesh)?;
        Ok(Shown { corner_normals: corner_normals(&mesh, &positions)?, mesh, positions })
    }
}

/// `Set Position` with the vertex normal as offset. A vertex moves when one of its faces is a pane.
fn move_panes(arrays: &MeshArrays, panes: &[u32], corner_normals: &[V3], positions: &mut [V3]) {
    let normals = vertex_normals_from_corners(positions, &arrays.corner_verts, &arrays.face_offsets, corner_normals);
    let mut moves = vec![false; positions.len()];
    for (range, _) in arrays.face_offsets.windows(2).zip(faces_in(arrays, panes)).filter(|(_, is_pane)| *is_pane) {
        arrays.corner_verts[range[0] as usize..range[1] as usize].iter().for_each(|&vert| moves[vert as usize] = true);
    }
    for ((position, normal), _) in positions.iter_mut().zip(normals).zip(moves).filter(|(_, moves)| *moves) {
        *position = std::array::from_fn(|i| position[i] + normal[i] * GLASS_PANE_OFFSET);
    }
}

impl Displace {
    fn apply(self, arrays: &MeshArrays, positions: &mut [V3]) {
        let groups = match (self.group, &arrays.vertex_groups) {
            // It names a group, and no vertex is in one.
            (Some(_), None) => return,
            (Some(group), Some(groups)) => Some((group, groups)),
            (None, _) => None,
        };
        let normals = vertex_normals(positions, &arrays.corner_verts, &arrays.face_offsets);
        for (vert, (position, normal)) in positions.iter_mut().zip(normals).enumerate() {
            let weight = groups.map(|(group, groups)| groups[vert].iter().find(|(own, _)| *own == group).map_or(0.0, |(_, weight)| *weight));
            if weight == Some(0.0) {
                continue;
            }
            let by = weight.map_or(self.strength, |weight| self.strength * weight).clamp(-MOST_DISPLACED, MOST_DISPLACED);
            *position = std::array::from_fn(|i| position[i] + normal[i] * by);
        }
    }
}

/// `Delete Geometry` on the faces in `slots`: what is left keeps its order, and a vertex and an edge
/// with no face go too.
fn without(mesh: &Mesh, slots: &[u32]) -> Mesh {
    let arrays = &mesh.arrays;
    let faces: Vec<usize> = faces_in(arrays, slots).enumerate().filter(|(_, is_removed)| !is_removed).map(|(face, _)| face).collect();
    let range = |face: usize| arrays.face_offsets[face] as usize..arrays.face_offsets[face + 1] as usize;
    let corners: Vec<usize> = faces.iter().flat_map(|&face| range(face)).collect();
    // The places that stay, and the new number of each.
    let used = |count: usize, of_corners: &[u32]| {
        let mut is_used = vec![false; count];
        corners.iter().for_each(|&corner| is_used[of_corners[corner] as usize] = true);
        let stay: Vec<usize> = (0..count).filter(|&place| is_used[place]).collect();
        let mut numbers = vec![u32::MAX; count];
        (0..).zip(&stay).for_each(|(number, &place)| numbers[place] = number);
        (stay, numbers)
    };
    let (verts, vert_numbers) = used(arrays.positions.len(), &arrays.corner_verts);
    let (edges, edge_numbers) = used(arrays.edges.len(), &arrays.corner_edges);
    fn pick<T: Clone>(values: &[T], places: &[usize]) -> Vec<T> {
        // An attribute that is not there has no value.
        if values.is_empty() { Vec::new() } else { places.iter().map(|&place| values[place].clone()).collect() }
    }
    let layers = |layers: &[Layer], places: &[usize]| layers.iter().map(|layer| layer.at(places.iter().copied())).collect();
    let mut face_offsets = vec![0];
    face_offsets.extend(faces.iter().scan(0, |end, &face| {
        *end += range(face).len() as i32;
        Some(*end)
    }));
    let arrays = MeshArrays {
        positions: pick(&arrays.positions, &verts),
        edges: pick(&arrays.edges, &edges).into_iter().map(|edge| edge.map(|vert| vert_numbers[vert as usize])).collect(),
        corner_verts: corners.iter().map(|&corner| vert_numbers[arrays.corner_verts[corner] as usize]).collect(),
        corner_edges: corners.iter().map(|&corner| edge_numbers[arrays.corner_edges[corner] as usize]).collect(),
        face_offsets,
        material_index: pick(&arrays.material_index, &faces),
        sharp_face: pick(&arrays.sharp_face, &faces),
        sharp_edge: pick(&arrays.sharp_edge, &edges),
        uv_seam: pick(&arrays.uv_seam, &edges),
        vertex_groups: arrays.vertex_groups.as_ref().map(|groups| pick(groups, &verts)),
        vert_layers: layers(&arrays.vert_layers, &verts),
        edge_layers: layers(&arrays.edge_layers, &edges),
        face_layers: layers(&arrays.face_layers, &faces),
        corner_layers: layers(&arrays.corner_layers, &corners),
    };
    Mesh { arrays, vert_names: mesh.vert_names.clone(), corner_names: mesh.corner_names.clone() }
}
