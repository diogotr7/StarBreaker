//! The part of Blender's BMesh that cuts faces, bit-exact with 5.1 and 5.3:
//! `bm.from_mesh`, `bmesh.utils.edge_split`, `bmesh.utils.face_split` and
//! `bm.to_mesh`. Positions, vertex groups, corner values and the *order* of vertices,
//! edges, faces and corners come out as in Blender.
//!
//! [`BMesh::from_mesh`] takes a [`MeshArrays`] and [`BMesh::to_mesh`] gives one.
//! Vertices, edges and faces are numbers: at first the indices of the mesh, later the
//! slots of the element pools (a live element never changes its number, but the number is
//! not its index in the output). A cut works on one face after the other:
//!
//! 1. [`BMesh::face_verts`], [`BMesh::face_edges`], [`BMesh::vert_position`] read the face.
//! 2. [`BMesh::split_edge`] puts a vertex on an edge (in all faces of that edge).
//! 3. [`BMesh::split_face`] cuts from one corner to another, through given points.
//!
//! [`BMesh::face_normal`] is computed in `from_mesh` only. A split copies it, so each part
//! has the normal of the uncut face, also when the cut moves out of its plane.
//!
//! The corner layer that a script adds before the cut (`bm.loops.layers.float_vector.new`)
//! is one more entry of [`MeshArrays::corner_layers`] here. What `to_mesh` stores besides
//! the arrays: see [`BMesh::to_mesh`].
//!
//! Not ported: selection and hiding flags, shape keys, multires displacements.

mod layers;
#[cfg(test)]
mod tests;
mod topology;
mod weights;

pub use layers::{Layer, VertexGroups};

use crate::blender_mesh::{PlaneProjection, check_mesh, scale, sub};
use layers::Layers;
use topology::{NONE, Topology};
use weights::polygon_weights;

/// A mesh as arrays, with Blender's attribute names where they have one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshArrays {
    /// `position`.
    pub positions: Vec<[f32; 3]>,
    /// `.edge_verts`.
    pub edges: Vec<[u32; 2]>,
    /// `.corner_vert`.
    pub corner_verts: Vec<u32>,
    /// `.corner_edge`: the edge from this corner to the next one.
    pub corner_edges: Vec<u32>,
    /// `face_offset_indices`: first corner of each face, and the corner count at the end.
    pub face_offsets: Vec<i32>,
    /// `material_index`; empty when every face has material 0.
    pub material_index: Vec<i32>,
    /// `sharp_face`; empty when no face is sharp.
    pub sharp_face: Vec<bool>,
    /// `sharp_edge`; empty when no edge is sharp.
    pub sharp_edge: Vec<bool>,
    /// `uv_seam`; empty when no edge is a seam.
    pub uv_seam: Vec<bool>,
    /// Vertex groups (`MDeformVert`) of each vertex; `None` for a mesh without them.
    pub vertex_groups: Option<Vec<VertexGroups>>,
    /// Other attributes of each domain. Their order and number stay as they are.
    pub vert_layers: Vec<Layer>,
    pub edge_layers: Vec<Layer>,
    pub face_layers: Vec<Layer>,
    /// UV maps, colours, `custom_normal` and the like.
    pub corner_layers: Vec<Layer>,
}

impl MeshArrays {
    fn check(&self) -> Result<(), String> {
        check_mesh(self.positions.len(), &self.corner_verts, &self.face_offsets)?;
        let (verts, edges) = (self.positions.len(), self.edges.len());
        let (faces, corners) = (self.face_offsets.len() - 1, self.corner_verts.len());
        if let Some(edge) = self.edges.iter().find(|[a, b]| a == b || (*a).max(*b) as usize >= verts) {
            return Err(format!("bmesh: bad edge {edge:?} for {verts} vertices"));
        }
        for range in self.face_offsets.windows(2) {
            let (start, end) = (range[0] as usize, range[1] as usize);
            for corner in start..end {
                let next = if corner + 1 == end { start } else { corner + 1 };
                let (a, b) = (self.corner_verts[corner], self.corner_verts[next]);
                let edge = self.corner_edges.get(corner).and_then(|&edge| self.edges.get(edge as usize));
                if edge != Some(&[a, b]) && edge != Some(&[b, a]) {
                    return Err(format!("bmesh: corner {corner} runs from vertex {a} to {b}, its edge is {edge:?}"));
                }
            }
        }
        let optional = |len: usize, count: usize| len == 0 || len == count;
        let sizes = self.corner_edges.len() == corners
            && optional(self.material_index.len(), faces)
            && optional(self.sharp_face.len(), faces)
            && optional(self.sharp_edge.len(), edges)
            && optional(self.uv_seam.len(), edges)
            && self.vertex_groups.as_ref().is_none_or(|groups| groups.len() == verts)
            && [(&self.vert_layers, verts), (&self.edge_layers, edges), (&self.face_layers, faces)]
                .into_iter()
                .chain([(&self.corner_layers, corners)])
                .all(|(layers, count)| layers.iter().all(|layer| layer.len() == count));
        if sizes { Ok(()) } else { Err("bmesh: an attribute has the wrong number of values".to_string()) }
    }
}

/// A mesh that can be cut. See the module text.
#[derive(Debug, Clone)]
pub struct BMesh(Topology);

impl BMesh {
    /// `bmesh.new()` and `bm.from_mesh(mesh)`. Vertex, edge and face `i` of the mesh have
    /// the number `i`. Errors on arrays that do not fit together.
    pub fn from_mesh(mesh: &MeshArrays) -> Result<Self, String> {
        mesh.check()?;
        let layers = |values: &[Layer]| Layers { values: values.to_vec(), groups: None };
        let mut out = Topology {
            vert_data: Layers { groups: mesh.vertex_groups.clone(), ..layers(&mesh.vert_layers) },
            edge_data: layers(&mesh.edge_layers),
            face_data: layers(&mesh.face_layers),
            corner_data: layers(&mesh.corner_layers),
            ..Topology::default()
        };
        for &co in &mesh.positions {
            out.new_vert(co);
        }
        for (i, &[a, b]) in mesh.edges.iter().enumerate() {
            let edge = out.new_edge(a, b);
            out.edges[edge].sharp = mesh.sharp_edge.get(i) == Some(&true);
            out.edges[edge].seam = mesh.uv_seam.get(i) == Some(&true);
        }
        for (i, range) in mesh.face_offsets.windows(2).enumerate() {
            // Corners are made in mesh order, so corner slots are mesh corners too.
            let range = range[0] as usize..range[1] as usize;
            let face = out.new_face(&mesh.corner_verts[range.clone()], &mesh.corner_edges[range]);
            // Blender stores a 16-bit material number.
            out.faces[face].material = mesh.material_index.get(i).map_or(0, |&index| index as i16);
            out.faces[face].sharp = mesh.sharp_face.get(i) == Some(&true);
            out.update_normal(face);
        }
        Ok(Self(out))
    }

    /// `[v for v in face.verts]`.
    pub fn face_verts(&self, face: u32) -> Vec<u32> {
        self.0.face_corners(face).into_iter().map(|corner| self.0.corners[corner].vert).collect()
    }

    /// `[loop.edge for loop in face.loops]`: edge `i` runs from vertex `i` to the next one.
    pub fn face_edges(&self, face: u32) -> Vec<u32> {
        self.0.face_corners(face).into_iter().map(|corner| self.0.corners[corner].edge).collect()
    }

    /// `face.normal`: of the face as it was in the mesh; zero for a face without area.
    pub fn face_normal(&self, face: u32) -> [f32; 3] {
        self.0.faces[face].normal
    }

    /// `face.material_index`.
    pub fn face_material(&self, face: u32) -> i32 {
        i32::from(self.0.faces[face].material)
    }

    /// `vert.co`.
    pub fn vert_position(&self, vert: u32) -> [f32; 3] {
        self.0.verts[vert].co
    }

    /// `vert.link_edges`, in Blender's order.
    pub fn vert_edges(&self, vert: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let first = self.0.verts[vert].edge;
        let mut edge = first;
        while edge != NONE {
            out.push(edge);
            edge = self.0.disk_next(edge, vert);
            if edge == first {
                break;
            }
        }
        out
    }

    /// `edge.verts`.
    pub fn edge_verts(&self, edge: u32) -> [u32; 2] {
        self.0.edges[edge].verts
    }

    /// `edge.link_faces`, in Blender's order.
    pub fn edge_faces(&self, edge: u32) -> Vec<u32> {
        self.0.edge_corners(edge).into_iter().map(|corner| self.0.corners[corner].face).collect()
    }

    /// `bmesh.utils.edge_split(edge, vert, fac)`: a vertex on the edge at the part `fac`
    /// (0 to 1) of the way from `vert` to the other end. The new edge runs from `vert` to
    /// it, the old edge from it to the other end. Returns the new edge and vertex.
    pub fn split_edge(&mut self, edge: u32, vert: u32, fac: f32) -> Result<(u32, u32), String> {
        let mesh = &mut self.0;
        if !mesh.edges.contains(edge) || !mesh.edges[edge].verts.contains(&vert) {
            return Err(format!("edge_split: vertex {vert} is not in edge {edge}"));
        }
        let fac = fac.clamp(0.0, 1.0);
        let other = mesh.other_vert(edge, vert);
        let (new_vert, new_edge) = mesh.split_edge(vert, edge);
        let (from, to) = (mesh.verts[vert].co, mesh.verts[other].co);
        let step = scale(sub(to, from), fac);
        mesh.verts[new_vert].co = [from[0] + step[0], from[1] + step[1], from[2] + step[2]];

        // `BM_data_interp_face_vert_edge`: each face mixes its own two corners, the far one first.
        for corner in mesh.edge_corners(edge) {
            let at = &mesh.corners[corner];
            let (far, new, near) = if at.vert == other {
                (corner, at.next, mesh.corners[at.next].next)
            } else {
                (at.next, corner, at.prev)
            };
            mesh.corner_data.interpolate(&[far, near], &[fac, 1.0 - fac], new);
        }
        // `BM_data_interp_from_verts`.
        if fac <= 0.0 {
            mesh.vert_data.copy(vert, new_vert);
        } else if fac >= 1.0 {
            mesh.vert_data.copy(other, new_vert);
        } else {
            mesh.vert_data.interpolate(&[vert, other], &[1.0 - fac, fac], new_vert);
        }
        Ok((new_edge, new_vert))
    }

    /// `bmesh.utils.face_split(face, a, b, coords=points)`: cut the face from vertex `a` to
    /// vertex `b` through `points`. The new face, which is returned, has the corners from `b`
    /// on to `a`, then back along the cut; the old face keeps the rest. The values at a point
    /// are the mix of all corners of the old face at that place (not of the neighbours in the
    /// cut). Errors where Blender raises: a vertex that is not in the face, `a` equal to `b`,
    /// neighbours without points between them. Also errors for points in a face without a
    /// normal, where Blender takes some other plane (not ported).
    pub fn split_face(&mut self, face: u32, a: u32, b: u32, points: &[[f32; 3]]) -> Result<u32, String> {
        let mesh = &mut self.0;
        if !mesh.faces.contains(face) {
            return Err(format!("face_split: no face {face}"));
        }
        let corners = mesh.face_corners(face);
        let at = |vert: u32| corners.iter().copied().find(|&corner| mesh.corners[corner].vert == vert);
        let (Some(from), Some(to)) = (at(a), at(b)) else {
            return Err(format!("face_split: vertex {a} or {b} is not in face {face}"));
        };
        if a == b {
            return Err(format!("face_split: both ends are vertex {a}"));
        }
        if points.is_empty() {
            if mesh.corners[from].next == to || mesh.corners[from].prev == to {
                return Err(format!("face_split: vertices {a} and {b} are neighbours in face {face}"));
            }
            return Ok(mesh.split_face(face, from, to, true).0);
        }
        if mesh.faces[face].normal == [0.0; 3] {
            return Err(format!("face_split: face {face} has no normal"));
        }

        // `BM_face_split_n`. The copy of the old face takes free vertex slots for a while,
        // which fixes the slots (so the order) of the new vertices.
        let source = Source::new(mesh, face);
        let (new_face, new_corner) = mesh.split_face(face, from, to, false);
        let mut edge = mesh.corners[new_corner].edge;
        for &point in points {
            let (vert, new_edge) = mesh.split_edge(b, edge);
            // The new edge runs from `b`; the old one keeps the end at `a`.
            mesh.verts[vert].co = point;
            let weights = source.weights(point);
            for corner in [edge, new_edge].into_iter().flat_map(|e| mesh.edge_corners(e)).collect::<Vec<_>>() {
                if mesh.corners[corner].vert == vert {
                    mesh.corner_data.interpolate(&source.corners, &weights, corner);
                }
            }
            mesh.vert_data.interpolate(&source.verts, &weights, vert);
            edge = new_edge;
        }
        mesh.kill_face_with_verts(source.face);
        Ok(new_face)
    }

    /// `bm.to_mesh(mesh)`. The optional arrays (`material_index`, `sharp_face`,
    /// `sharp_edge`, `uv_seam`) are empty when no element has the value, and Blender then
    /// has no such attribute. It also adds the attributes `.uv_select_vert`,
    /// `.uv_select_edge` (corner) and `.uv_select_face` (face), all false, when the mesh
    /// has a UV map.
    pub fn to_mesh(&self) -> MeshArrays {
        let mesh = &self.0;
        let (verts, edges, faces) = (mesh.verts.live(), mesh.edges.live(), mesh.faces.live());
        let index = |slots: &[u32], count: usize| {
            let mut index = vec![NONE; count];
            for (i, &slot) in slots.iter().enumerate() {
                index[slot as usize] = i as u32;
            }
            index
        };
        let vert_index = index(&verts, mesh.verts.slot_count());
        let edge_index = index(&edges, mesh.edges.slot_count());
        let mut corners = Vec::new();
        let mut face_offsets = vec![0];
        for &face in &faces {
            corners.extend(mesh.face_corners(face));
            face_offsets.push(corners.len() as i32);
        }
        fn unless_all_default<T: Default + PartialEq>(values: Vec<T>) -> Vec<T> {
            if values.iter().all(|value| *value == T::default()) { Vec::new() } else { values }
        }
        MeshArrays {
            positions: verts.iter().map(|&v| mesh.verts[v].co).collect(),
            edges: edges.iter().map(|&e| mesh.edges[e].verts.map(|v| vert_index[v as usize])).collect(),
            corner_verts: corners.iter().map(|&c| vert_index[mesh.corners[c].vert as usize]).collect(),
            corner_edges: corners.iter().map(|&c| edge_index[mesh.corners[c].edge as usize]).collect(),
            face_offsets,
            material_index: unless_all_default(faces.iter().map(|&f| i32::from(mesh.faces[f].material)).collect()),
            sharp_face: unless_all_default(faces.iter().map(|&f| mesh.faces[f].sharp).collect()),
            sharp_edge: unless_all_default(edges.iter().map(|&e| mesh.edges[e].sharp).collect()),
            uv_seam: unless_all_default(edges.iter().map(|&e| mesh.edges[e].seam).collect()),
            vertex_groups: mesh
                .vert_data
                .groups
                .as_ref()
                .map(|groups| verts.iter().map(|&v| groups[v as usize].clone()).collect()),
            vert_layers: mesh.vert_data.gather(&verts),
            edge_layers: mesh.edge_data.gather(&edges),
            face_layers: mesh.face_data.gather(&faces),
            corner_layers: mesh.corner_data.gather(&corners),
        }
    }
}

/// The copy of a face before its cut, and its corners in its own plane
/// (`BM_loop_interp_from_face`).
struct Source {
    face: u32,
    corners: Vec<u32>,
    verts: Vec<u32>,
    projection: PlaneProjection,
    polygon: Vec<[f32; 2]>,
}

impl Source {
    fn new(mesh: &mut Topology, face: u32) -> Self {
        let face = mesh.copy_face(face);
        let corners = mesh.face_corners(face);
        let verts: Vec<u32> = corners.iter().map(|&corner| mesh.corners[corner].vert).collect();
        let projection = PlaneProjection::new(mesh.faces[face].normal);
        let polygon = verts.iter().map(|&vert| projection.project(mesh.verts[vert].co)).collect();
        Self { face, corners, verts, projection, polygon }
    }

    fn weights(&self, point: [f32; 3]) -> Vec<f32> {
        polygon_weights(&self.polygon, self.projection.project(point))
    }
}
