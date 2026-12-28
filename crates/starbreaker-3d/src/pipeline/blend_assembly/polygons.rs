//! The faces the `.blend` mesh writers write (WOR-2582): each part of the decal
//! host split (`decal_host_split`) as one polygon, every other triangle as it is.
//!
//! The border cut writes each cut part as triangles, and its corners can lie a
//! few micrometres apart, so a part may hold a needle triangle. Blender's
//! `StarBreaker Decal Offset` modifier moves the two near corners of a needle
//! along different normals, so the needle flips and swings the custom-normal
//! fan of its corners. So the writers keep each part as one polygon, and nothing flips. The GLB
//! path keeps the triangles.
//!
//! - [`Polygons::new`]: group runs of triangles of one part into the polygon
//!   their outer edges bound (a run that does not close into one simple loop
//!   stays triangles, with a warning). Without parts each triangle is a face.
//! - [`Polygons::offsets`] / [`Polygons::corner_verts`]: Blender's
//!   `face_offset_indices` and `.corner_vert`.
//! - [`Polygons::corners`] / [`Polygons::faces_of`]: gather a triangle-corner or
//!   triangle layer onto the polygon corners or faces. Within one part each
//!   corner of a vertex holds the same values, so any triangle corner of it
//!   stands for the polygon corner.

use std::collections::{HashMap, HashSet};

use super::decal_host_split::CutPart;

/// The polygon faces of one triangle mesh.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Polygons {
    offsets: Vec<i32>,
    corner_verts: Vec<u32>,
    /// The triangle corner (index in the triangle list) each polygon corner takes its values from.
    corner_source: Vec<usize>,
    /// The first triangle of each polygon.
    face_source: Vec<usize>,
}

impl Polygons {
    /// The faces of the triangle list `indices`, where triangle `t` belongs to
    /// part `parts[t].id` (`None`: each triangle is its own part). A part's
    /// triangles are consecutive (the border cut writes them so).
    pub fn new(indices: &[u32], parts: Option<&[CutPart]>) -> Self {
        let triangles = indices.len() / 3;
        let mut out = Self {
            offsets: vec![0],
            corner_verts: Vec::with_capacity(indices.len()),
            corner_source: Vec::with_capacity(indices.len()),
            face_source: Vec::with_capacity(triangles),
        };
        let mut start = 0;
        while start < triangles {
            let mut end = start + 1;
            if let Some(parts) = parts {
                while end < triangles && parts[end].id == parts[start].id {
                    end += 1;
                }
            }
            match (end - start > 1).then(|| outline(indices, start, end)) {
                Some(Some(corners)) => out.push(start, corners.into_iter().map(|c| (indices[c], c))),
                found => {
                    if found.is_some() {
                        log::warn!(
                            "decal host split: the {} triangles of part from triangle {start} do not bound one polygon; written as triangles",
                            end - start
                        );
                    }
                    for triangle in start..end {
                        out.push(triangle, (triangle * 3..triangle * 3 + 3).map(|c| (indices[c], c)));
                    }
                }
            }
            start = end;
        }
        out
    }

    fn push(&mut self, triangle: usize, corners: impl Iterator<Item = (u32, usize)>) {
        for (vertex, source) in corners {
            self.corner_verts.push(vertex);
            self.corner_source.push(source);
        }
        self.offsets.push(self.corner_verts.len() as i32);
        self.face_source.push(triangle);
    }

    /// The number of faces.
    pub fn faces(&self) -> usize {
        self.face_source.len()
    }

    /// The number of corners (loops).
    pub fn loops(&self) -> usize {
        self.corner_verts.len()
    }

    /// The first corner of each face, then the corner count (`faces() + 1` entries).
    pub fn offsets(&self) -> &[i32] {
        &self.offsets
    }

    /// The vertex of each corner.
    pub fn corner_verts(&self) -> &[u32] {
        &self.corner_verts
    }

    /// A layer with one value per triangle corner, on the polygon corners.
    pub fn corners<T: Copy>(&self, per_triangle_corner: &[T]) -> Vec<T> {
        self.corner_source.iter().map(|&c| per_triangle_corner[c]).collect()
    }

    /// A layer with one value per triangle, on the polygon faces.
    pub fn faces_of<T: Copy>(&self, per_triangle: &[T]) -> Vec<T> {
        self.face_source.iter().map(|&t| per_triangle[t]).collect()
    }
}

/// The outer loop of triangles `start..end` as triangle corners (each the
/// corner where its outer edge starts), in their winding, or `None` when the
/// outer edges do not form one simple loop of three or more corners.
fn outline(indices: &[u32], start: usize, end: usize) -> Option<Vec<usize>> {
    let edges = (start * 3..end * 3)
        .map(|c| {
            let next = if c % 3 == 2 { c - 2 } else { c + 1 };
            (indices[c], indices[next], c)
        })
        .collect::<Vec<_>>();
    let directed = edges.iter().map(|&(a, b, _)| (a, b)).collect::<HashSet<_>>();
    if directed.len() != edges.len() {
        return None; // a repeated directed edge: overlapping or flipped triangles
    }
    let mut next_of: HashMap<u32, (u32, usize)> = HashMap::new();
    for &(a, b, c) in edges.iter().filter(|&&(a, b, _)| !directed.contains(&(b, a))) {
        if next_of.insert(a, (b, c)).is_some() {
            return None; // the outline touches itself at `a`
        }
    }
    let first = next_of.values().map(|&(_, c)| c).min()?;
    let mut corners = vec![first];
    let mut vertex = indices[first];
    loop {
        let (to, _) = next_of[&vertex];
        if to == indices[first] {
            break;
        }
        let &(_, corner) = next_of.get(&to)?;
        if corners.len() == next_of.len() {
            return None;
        }
        corners.push(corner);
        vertex = to;
    }
    (corners.len() == next_of.len() && corners.len() >= 3).then_some(corners)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts<const N: usize>(ids: [u32; N]) -> [CutPart; N] {
        ids.map(|id| CutPart { id, source_size: 0.0 })
    }

    /// A quad written as two triangles in one part is one face of four
    /// corners, in the triangles' winding; each corner reads a triangle corner
    /// of its vertex.
    #[test]
    fn a_part_of_two_triangles_is_one_quad() {
        let indices = [0, 1, 2, 0, 2, 3];
        let polys = Polygons::new(&indices, Some(&parts([5, 5])));
        assert_eq!(polys.offsets(), &[0, 4]);
        assert_eq!(polys.corner_verts(), &[0, 1, 2, 3]);
        let values = indices.map(|v| v * 10);
        assert_eq!(polys.corners(&values), vec![0, 10, 20, 30]);
        assert_eq!(polys.faces_of(&['a', 'b']), vec!['a']);
    }

    /// Without parts, and for parts of one triangle, every triangle is a face.
    #[test]
    fn single_triangles_stay_triangles() {
        let indices = [0, 1, 2, 2, 1, 3];
        for parts in [None, Some(&parts([0, 1])[..])] {
            let polys = Polygons::new(&indices, parts);
            assert_eq!(polys.offsets(), &[0, 3, 6]);
            assert_eq!(polys.corner_verts(), &indices);
        }
    }

    /// A pentagon fanned from a corner, between single triangles, keeps its
    /// outline and the triangles around it keep their place.
    #[test]
    fn a_fanned_polygon_keeps_its_outline_between_triangles() {
        let indices = [9, 8, 7, 0, 1, 2, 0, 2, 3, 0, 3, 4, 6, 5, 4];
        let polys = Polygons::new(&indices, Some(&parts([0, 1, 1, 1, 2])));
        assert_eq!(polys.offsets(), &[0, 3, 8, 11]);
        assert_eq!(polys.corner_verts(), &[9, 8, 7, 0, 1, 2, 3, 4, 6, 5, 4]);
        assert_eq!(polys.faces_of(&[0, 1, 2, 3, 4]), vec![0, 1, 4]);
    }

    /// Triangles of one part that meet only at a vertex (no simple outline)
    /// stay triangles.
    #[test]
    fn a_part_touching_itself_stays_triangles() {
        let indices = [0, 1, 2, 0, 3, 4];
        let polys = Polygons::new(&indices, Some(&parts([1, 1])));
        assert_eq!(polys.offsets(), &[0, 3, 6]);
    }
}
