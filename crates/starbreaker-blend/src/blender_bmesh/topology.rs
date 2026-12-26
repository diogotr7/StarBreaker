//! Elements of a BMesh, their links and the low-level edits (`bmesh_core.cc`,
//! `bmesh_structure.cc`): create, copy and kill elements, split an edge, split a face.
//!
//! Elements are slots of a [`Pool`], named by their slot number. Links are Blender's:
//! the *disk* cycle (edges around a vertex), the *radial* cycle (face corners along an
//! edge) and the corner ring of a face. They fix the order of everything that comes
//! after, down to which slots are free, so each edit keeps Blender's order of steps.

use super::layers::Layers;
use crate::blender_mesh::bmesh_face_normal;

/// No element: the null pointer of a link.
pub(super) const NONE: u32 = u32::MAX;

/// `BLI_mempool` as a list of slots. A new element takes the slot that was freed last,
/// else the next fresh one, and iteration goes in slot order. Blender's chunks do not
/// show in that: a new chunk only follows the last one when no slot is free. (Blender also
/// forgets the free slots when a pool gets empty; here the mesh keeps its elements.)
#[derive(Debug, Clone)]
pub(super) struct Pool<T> {
    slots: Vec<Option<T>>,
    free: Vec<u32>,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self { slots: Vec::new(), free: Vec::new() }
    }
}

impl<T> Pool<T> {
    fn insert(&mut self, value: T) -> u32 {
        match self.free.pop() {
            Some(slot) => {
                self.slots[slot as usize] = Some(value);
                slot
            }
            None => {
                self.slots.push(Some(value));
                self.slots.len() as u32 - 1
            }
        }
    }

    fn remove(&mut self, slot: u32) {
        self.slots[slot as usize] = None;
        self.free.push(slot);
    }

    pub(super) fn contains(&self, slot: u32) -> bool {
        self.slots.get(slot as usize).is_some_and(Option::is_some)
    }

    /// The live slots in iteration order.
    pub(super) fn live(&self) -> Vec<u32> {
        (0..self.slots.len() as u32).filter(|&slot| self.contains(slot)).collect()
    }

    /// Slot numbers in use or free: the length of an array indexed by slot.
    pub(super) fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

impl<T> std::ops::Index<u32> for Pool<T> {
    type Output = T;
    fn index(&self, slot: u32) -> &T {
        self.slots[slot as usize].as_ref().expect("a live BMesh element")
    }
}

impl<T> std::ops::IndexMut<u32> for Pool<T> {
    fn index_mut(&mut self, slot: u32) -> &mut T {
        self.slots[slot as usize].as_mut().expect("a live BMesh element")
    }
}

#[derive(Debug, Clone)]
pub(super) struct Vert {
    pub(super) co: [f32; 3],
    /// First edge of the disk cycle.
    pub(super) edge: u32,
}

#[derive(Debug, Clone)]
pub(super) struct Edge {
    pub(super) verts: [u32; 2],
    /// Disk links at each of the two vertices.
    next: [u32; 2],
    prev: [u32; 2],
    /// First corner of the radial cycle.
    pub(super) corner: u32,
    pub(super) sharp: bool,
    pub(super) seam: bool,
}

/// A face corner (`BMLoop`): the vertex and the edge from it to the next corner.
#[derive(Debug, Clone)]
pub(super) struct Corner {
    pub(super) vert: u32,
    pub(super) edge: u32,
    pub(super) face: u32,
    pub(super) next: u32,
    pub(super) prev: u32,
    pub(super) radial_next: u32,
    radial_prev: u32,
}

#[derive(Debug, Clone)]
pub(super) struct Face {
    pub(super) first: u32,
    pub(super) len: usize,
    pub(super) normal: [f32; 3],
    pub(super) material: i16,
    pub(super) sharp: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Topology {
    pub(super) verts: Pool<Vert>,
    pub(super) edges: Pool<Edge>,
    pub(super) corners: Pool<Corner>,
    pub(super) faces: Pool<Face>,
    pub(super) vert_data: Layers,
    pub(super) edge_data: Layers,
    pub(super) corner_data: Layers,
    pub(super) face_data: Layers,
}

impl Topology {
    // ---- queries ----

    /// Which end of the edge the vertex is (`bmesh_disk_edge_link_from_vert`).
    fn side(&self, edge: u32, vert: u32) -> usize {
        usize::from(self.edges[edge].verts[1] == vert)
    }

    pub(super) fn disk_next(&self, edge: u32, vert: u32) -> u32 {
        self.edges[edge].next[self.side(edge, vert)]
    }

    pub(super) fn other_vert(&self, edge: u32, vert: u32) -> u32 {
        self.edges[edge].verts[1 - self.side(edge, vert)]
    }

    /// The corners of a face from its first one.
    pub(super) fn face_corners(&self, face: u32) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.faces[face].len);
        let first = self.faces[face].first;
        let mut corner = first;
        loop {
            out.push(corner);
            corner = self.corners[corner].next;
            if corner == first {
                return out;
            }
        }
    }

    /// The corners along an edge, from its first one.
    pub(super) fn edge_corners(&self, edge: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let first = self.edges[edge].corner;
        let mut corner = first;
        while corner != NONE {
            out.push(corner);
            corner = self.corners[corner].radial_next;
            if corner == first {
                break;
            }
        }
        out
    }

    /// `BM_edge_exists`: walks both disk cycles in step, so with double edges the
    /// nearer one wins.
    fn edge_between(&self, a: u32, b: u32) -> Option<u32> {
        let (first_a, first_b) = (self.verts[a].edge, self.verts[b].edge);
        if first_a == NONE || first_b == NONE {
            return None;
        }
        let (mut at_a, mut at_b) = (first_a, first_b);
        loop {
            if self.edges[at_a].verts.contains(&b) {
                return Some(at_a);
            }
            if self.edges[at_b].verts.contains(&a) {
                return Some(at_b);
            }
            at_a = self.disk_next(at_a, a);
            if at_a == first_a {
                return None;
            }
            at_b = self.disk_next(at_b, b);
            if at_b == first_b {
                return None;
            }
        }
    }

    // ---- cycles ----

    /// `bmesh_disk_edge_append`.
    fn disk_append(&mut self, edge: u32, vert: u32) {
        let side = self.side(edge, vert);
        let first = self.verts[vert].edge;
        if first == NONE {
            self.verts[vert].edge = edge;
            self.edges[edge].next[side] = edge;
            self.edges[edge].prev[side] = edge;
            return;
        }
        let first_side = self.side(first, vert);
        let last = self.edges[first].prev[first_side];
        self.edges[edge].next[side] = first;
        self.edges[edge].prev[side] = last;
        self.edges[first].prev[first_side] = edge;
        let last_side = self.side(last, vert);
        self.edges[last].next[last_side] = edge;
    }

    /// `bmesh_disk_edge_remove`.
    fn disk_remove(&mut self, edge: u32, vert: u32) {
        let side = self.side(edge, vert);
        let (next, prev) = (self.edges[edge].next[side], self.edges[edge].prev[side]);
        let (next_side, prev_side) = (self.side(next, vert), self.side(prev, vert));
        self.edges[prev].next[prev_side] = next;
        self.edges[next].prev[next_side] = prev;
        if self.verts[vert].edge == edge {
            self.verts[vert].edge = if next == edge { NONE } else { next };
        }
        self.edges[edge].next[side] = NONE;
        self.edges[edge].prev[side] = NONE;
    }

    /// `bmesh_radial_loop_append`: the new corner becomes the first one.
    fn radial_append(&mut self, edge: u32, corner: u32) {
        let first = self.edges[edge].corner;
        if first == NONE {
            self.corners[corner].radial_next = corner;
            self.corners[corner].radial_prev = corner;
        } else {
            let next = self.corners[first].radial_next;
            self.corners[corner].radial_prev = first;
            self.corners[corner].radial_next = next;
            self.corners[next].radial_prev = corner;
            self.corners[first].radial_next = corner;
        }
        self.edges[edge].corner = corner;
        self.corners[corner].edge = edge;
    }

    /// `bmesh_radial_loop_unlink`: does not touch the first corner of the edge.
    fn radial_unlink(&mut self, corner: u32) {
        let Corner { radial_next: next, radial_prev: prev, .. } = self.corners[corner];
        self.corners[next].radial_prev = prev;
        self.corners[prev].radial_next = next;
        self.corners[corner].radial_next = NONE;
        self.corners[corner].radial_prev = NONE;
        self.corners[corner].edge = NONE;
    }

    /// `bmesh_radial_loop_remove`.
    fn radial_remove(&mut self, edge: u32, corner: u32) {
        let next = self.corners[corner].radial_next;
        if self.edges[edge].corner == corner {
            self.edges[edge].corner = if next == corner { NONE } else { next };
        }
        self.radial_unlink(corner);
    }

    // ---- create ----

    /// A vertex without layer values: the caller sets them.
    pub(super) fn new_vert(&mut self, co: [f32; 3]) -> u32 {
        self.verts.insert(Vert { co, edge: NONE })
    }

    /// A smooth edge without layer values: the caller sets them.
    pub(super) fn new_edge(&mut self, a: u32, b: u32) -> u32 {
        let edge = self.edges.insert(Edge {
            verts: [a, b],
            next: [NONE; 2],
            prev: [NONE; 2],
            corner: NONE,
            sharp: false,
            seam: false,
        });
        self.disk_append(edge, a);
        self.disk_append(edge, b);
        edge
    }

    fn copy_vert(&mut self, vert: u32) -> u32 {
        let new = self.new_vert(self.verts[vert].co);
        self.vert_data.copy(vert, new);
        new
    }

    /// An edge from `a` to `b` with the values of `example`.
    fn new_edge_like(&mut self, a: u32, b: u32, example: u32) -> u32 {
        let edge = self.new_edge(a, b);
        let Edge { sharp, seam, .. } = self.edges[example];
        self.edges[edge].sharp = sharp;
        self.edges[edge].seam = seam;
        self.edge_data.copy(example, edge);
        edge
    }

    fn new_corner(&mut self, vert: u32, edge: u32, face: u32) -> u32 {
        self.corners.insert(Corner {
            vert,
            edge,
            face,
            next: NONE,
            prev: NONE,
            radial_next: NONE,
            radial_prev: NONE,
        })
    }

    /// `BM_face_create`: a face without layer values, normal or material.
    pub(super) fn new_face(&mut self, verts: &[u32], edges: &[u32]) -> u32 {
        let face = self.faces.insert(Face { first: NONE, len: verts.len(), normal: [0.0; 3], material: 0, sharp: false });
        let mut last = NONE;
        for (&vert, &edge) in verts.iter().zip(edges) {
            let corner = self.new_corner(vert, edge, face);
            self.radial_append(edge, corner);
            if last == NONE {
                self.faces[face].first = corner;
            } else {
                self.corners[corner].prev = last;
                self.corners[last].next = corner;
            }
            last = corner;
        }
        let first = self.faces[face].first;
        self.corners[first].prev = last;
        self.corners[last].next = first;
        face
    }

    /// `BM_elem_attrs_copy` of a face.
    fn copy_face_values(&mut self, from: u32, to: u32) {
        let Face { normal, material, sharp, .. } = self.faces[from];
        let face = &mut self.faces[to];
        (face.normal, face.material, face.sharp) = (normal, material, sharp);
        self.face_data.copy(from, to);
    }

    /// `BM_face_copy` with new vertices and edges.
    pub(super) fn copy_face(&mut self, face: u32) -> u32 {
        let corners = self.face_corners(face);
        let verts: Vec<u32> = corners.iter().map(|&c| self.copy_vert(self.corners[c].vert)).collect();
        let mut edges = Vec::with_capacity(corners.len());
        for (i, &corner) in corners.iter().enumerate() {
            // Blender looks for the new vertex in the old edge, so the edge always runs backwards.
            edges.push(self.new_edge_like(verts[(i + 1) % verts.len()], verts[i], self.corners[corner].edge));
        }
        let copy = self.new_face(&verts, &edges);
        self.copy_face_values(face, copy);
        for (from, to) in corners.into_iter().zip(self.face_corners(copy)) {
            self.corner_data.copy(from, to);
        }
        copy
    }

    pub(super) fn update_normal(&mut self, face: u32) {
        let corners: Vec<[f32; 3]> =
            self.face_corners(face).into_iter().map(|c| self.verts[self.corners[c].vert].co).collect();
        self.faces[face].normal = bmesh_face_normal(&corners);
    }

    // ---- kill ----

    fn kill_face(&mut self, face: u32) {
        for corner in self.face_corners(face) {
            self.radial_remove(self.corners[corner].edge, corner);
            self.corners.remove(corner);
        }
        self.faces.remove(face);
    }

    fn kill_edge(&mut self, edge: u32) {
        while self.edges[edge].corner != NONE {
            self.kill_face(self.corners[self.edges[edge].corner].face);
        }
        let [a, b] = self.edges[edge].verts;
        self.disk_remove(edge, a);
        self.disk_remove(edge, b);
        self.edges.remove(edge);
    }

    /// `BM_face_verts_kill`: the face, its vertices and all that uses them.
    pub(super) fn kill_face_with_verts(&mut self, face: u32) {
        let verts: Vec<u32> = self.face_corners(face).into_iter().map(|c| self.corners[c].vert).collect();
        for vert in verts {
            while self.verts[vert].edge != NONE {
                self.kill_edge(self.verts[vert].edge);
            }
            self.verts.remove(vert);
        }
    }

    // ---- split ----

    /// `bmesh_kernel_split_edge_make_vert`: a new vertex, a copy of `vert`, on the edge.
    /// The new edge runs from `vert` to it; the old edge keeps the other end. Each new
    /// corner is a copy of the corner before it. Returns the new vertex and edge.
    pub(super) fn split_edge(&mut self, vert: u32, edge: u32) -> (u32, u32) {
        let new_vert = self.copy_vert(vert);
        let new_edge = self.new_edge_like(vert, new_vert, edge);
        self.disk_remove(new_edge, vert);
        self.disk_remove(new_edge, new_vert);

        self.disk_remove(edge, vert);
        let side = self.side(edge, vert);
        self.edges[edge].verts[side] = new_vert;
        self.disk_append(edge, new_vert);
        self.disk_append(new_edge, new_vert);
        self.disk_append(new_edge, vert);

        let along = self.edge_corners(edge);
        self.edges[edge].corner = NONE;
        for corner in along {
            self.radial_unlink(corner);
            let Corner { face, next, .. } = self.corners[corner];
            self.faces[face].len += 1;
            let new_corner = self.new_corner(new_vert, NONE, face);
            self.corner_data.copy(corner, new_corner);
            self.corners[new_corner].prev = corner;
            self.corners[new_corner].next = next;
            self.corners[corner].next = new_corner;
            self.corners[next].prev = new_corner;
            let ends = self.edges[edge].verts;
            let after = if ends.contains(&self.corners[next].vert) { edge } else { new_edge };
            self.radial_append(after, new_corner);
            self.radial_append(if after == edge { new_edge } else { edge }, corner);
        }
        (new_vert, new_edge)
    }

    /// `bmesh_kernel_split_face_make_edge`: a new face from corner `a` to corner `b`
    /// with an edge between them (an existing one with `use_existing`). The rest stays the
    /// old face. Both have the values and the *normal* of the old one. Returns the new
    /// face and its corner on the new edge, at the vertex of `a`.
    pub(super) fn split_face(&mut self, face: u32, a: u32, b: u32, use_existing: bool) -> (u32, u32) {
        let (vert_a, vert_b) = (self.corners[a].vert, self.corners[b].vert);
        let existing = if use_existing { self.edge_between(vert_a, vert_b) } else { None };
        let edge = existing.unwrap_or_else(|| {
            let edge = self.new_edge(vert_a, vert_b);
            self.edge_data.set_default(edge);
            edge
        });
        let new_face =
            self.faces.insert(Face { first: NONE, len: 0, normal: [0.0; 3], material: 0, sharp: false });
        self.copy_face_values(face, new_face);
        let old_side = self.new_corner(vert_b, edge, face);
        self.corner_data.copy(b, old_side);
        let new_side = self.new_corner(vert_a, edge, new_face);
        self.corner_data.copy(a, new_side);

        let (before_a, before_b) = (self.corners[a].prev, self.corners[b].prev);
        self.corners[old_side].prev = before_b;
        self.corners[new_side].prev = before_a;
        self.corners[before_b].next = old_side;
        self.corners[before_a].next = new_side;
        self.corners[old_side].next = a;
        self.corners[new_side].next = b;
        self.corners[a].prev = old_side;
        self.corners[b].prev = new_side;

        // The face that keeps the old first corner keeps it; the other one starts at a
        // corner as near to the cut as that one.
        let first = self.faces[face].first;
        let similar = |mesh: &Self, on_cut: u32, other_cut: u32| {
            if mesh.corners[first].prev == on_cut {
                mesh.corners[other_cut].prev
            } else if mesh.corners[first].next == on_cut {
                mesh.corners[other_cut].next
            } else {
                other_cut
            }
        };
        if self.ring_contains(old_side, first) {
            self.faces[new_face].first = similar(self, old_side, new_side);
        } else {
            self.faces[new_face].first = first;
            self.faces[face].first = similar(self, new_side, old_side);
        }

        let new_corners = self.face_corners(new_face);
        for &corner in &new_corners {
            self.corners[corner].face = new_face;
        }
        self.radial_append(edge, old_side);
        self.radial_append(edge, new_side);
        self.faces[new_face].len = new_corners.len();
        self.faces[face].len = self.face_corners(face).len();
        (new_face, new_side)
    }

    fn ring_contains(&self, start: u32, wanted: u32) -> bool {
        let mut corner = start;
        loop {
            if corner == wanted {
                return true;
            }
            corner = self.corners[corner].next;
            if corner == start {
                return false;
            }
        }
    }
}
