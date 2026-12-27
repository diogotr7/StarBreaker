//! A part of a decal face while the host borders cut it (`decal_host_split`),
//! with what holds for it as long as its polygon stays the same.
//!
//! - [`FlatFace`]: a face polygon in its own plane, with the boundary tolerance
//!   of its cuts; puts border points into that plane.
//! - [`FacePart`]: a part, its [`FlatFace`], and the border that did not cut it.
//!   Each cut makes the caller try the same border on all parts again. A try
//!   that cuts nothing changes nothing and reads only the part's polygon, the
//!   border and vertex positions (which no cut changes), so on the same polygon
//!   it cuts nothing again: the part is skipped, and the border is not put into
//!   its plane again (WOR-4159).

use super::decal_host_cut_path::{line_through, Point};
use super::decal_host_polygon::{add, dot, face_diameter, length, newell_normal, plane_basis, scale, sub, Vec3};

/// A chain point nearer than this to a decal face's boundary counts as on it,
/// relative to the face size (so a second run does not cut slivers along the first cut).
const ON_PLANE: f64 = 1e-4;

/// Relative step of a float32 value: a stored cut corner is rounded by up to
/// half a step on each axis, so it lies up to sqrt(3)/2 of a step (of the
/// largest coordinate) off the chain line it was cut on (WOR-2522).
const FLOAT32_STEP: f64 = 1.0 / (1u64 << 23) as f64;

/// A face polygon in its own plane.
pub(super) struct FlatFace {
    pub normal: Vec3,
    pub origin: Vec3,
    axes: (Vec3, Vec3),
    size: f64,
    pub polygon: Vec<Point>,
    /// The boundary tolerance of a border run across the face.
    pub eps: f64,
}

impl FlatFace {
    /// `None` for a degenerate polygon (it has no plane).
    fn new(points: &[Vec3]) -> Option<Self> {
        let normal = newell_normal(points);
        if length(normal) == 0.0 {
            return None;
        }
        let size = face_diameter(points);
        let largest = points.iter().flatten().fold(0.0f64, |m, c| m.max(c.abs()));
        let eps = (ON_PLANE * size).max(3f64.sqrt() * FLOAT32_STEP * largest);
        let mut face = Self { normal, origin: points[0], axes: plane_basis(normal), size, polygon: Vec::new(), eps };
        face.polygon = points.iter().map(|&p| face.flat(p)).collect();
        Some(face)
    }

    fn flat(&self, p: Vec3) -> Point {
        let from_origin = sub(p, self.origin);
        [dot(from_origin, self.axes.0), dot(from_origin, self.axes.1)]
    }

    /// The border `chain` in the plane of the face; `None` for a point further from the plane than the face size.
    pub fn path(&self, chain: &[Vec3]) -> Vec<Option<Point>> {
        chain
            .iter()
            .map(|&p| (dot(self.normal, sub(p, self.origin)).abs() <= self.size).then(|| self.flat(p)))
            .collect()
    }

    /// The ends of a line across the face through the closed border `chain`,
    /// when it lies in the face (`line_through`): no run of the chain cuts the
    /// face then, but one cuts each of the two parts the line leaves.
    pub fn line_through_loop(&self, chain: &[Vec3]) -> Option<[Vec3; 2]> {
        let path = self.path(chain).into_iter().collect::<Option<Vec<_>>>()?;
        let ends = line_through(&self.polygon, &path, ON_PLANE * self.size)?;
        let (u, v) = self.axes;
        Some(ends.map(|[x, y]| add(self.origin, add(scale(u, x), scale(v, y)))))
    }
}

/// How a border cuts a part: along the border itself, or along a line through a closed one.
#[derive(Debug, Clone, Copy)]
pub(super) enum Way {
    Along,
    Through,
}

/// One part of the decal face being cut.
pub(super) struct FacePart {
    /// Its index in the polygon faces.
    pub face: usize,
    /// The polygon that the fields below belong to.
    poly: Vec<u32>,
    /// `None` when the polygon is degenerate.
    pub flat: Option<FlatFace>,
    /// Per [`Way`], the last border (index of its chain) that did not cut this polygon.
    uncut_by: [Option<usize>; 2],
}

impl FacePart {
    pub fn new(face: usize) -> Self {
        Self { face, poly: Vec::new(), flat: None, uncut_by: [None; 2] }
    }

    /// Take over the part's polygon as it is now. A cut of the part changes it,
    /// and so does a cut beside it that puts a corner on a shared edge.
    pub fn update(&mut self, poly: &[u32], position: impl Fn(u32) -> Vec3) {
        if self.poly != poly {
            let points = poly.iter().map(|&v| position(v)).collect::<Vec<_>>();
            *self = Self { face: self.face, poly: poly.to_vec(), flat: FlatFace::new(&points), uncut_by: [None; 2] };
        }
    }

    /// Whether `border` was tried on this polygon in this way and did not cut it.
    pub fn is_uncut_by(&self, border: usize, way: Way) -> bool {
        self.uncut_by[way as usize] == Some(border)
    }

    pub fn set_uncut_by(&mut self, border: usize, way: Way) {
        self.uncut_by[way as usize] = Some(border);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square in the plane z = x, a corner in the middle of its side 1-2, and one off that side.
    const POINTS: [Vec3; 6] =
        [[0.0, 0.0, 0.0], [2.0, 0.0, 2.0], [2.0, 2.0, 2.0], [0.0, 2.0, 0.0], [2.0, 1.0, 2.0], [1.0, 1.0, 1.0]];

    fn updated(part: &mut FacePart, poly: &[u32]) {
        part.update(poly, |v| POINTS[v as usize]);
    }

    #[test]
    fn a_part_is_tried_again_only_when_its_polygon_changed() {
        let mut part = FacePart::new(7);
        updated(&mut part, &[0, 1, 2, 3]);
        assert!(!part.is_uncut_by(3, Way::Along));
        part.set_uncut_by(3, Way::Along);
        updated(&mut part, &[0, 1, 2, 3]);
        assert!(part.is_uncut_by(3, Way::Along), "the same polygon");
        assert!(!part.is_uncut_by(3, Way::Through), "the line through a light is another try");
        assert!(!part.is_uncut_by(4, Way::Along), "another border");
        // A cut beside the part puts a corner on its side: a run can now end on that corner.
        updated(&mut part, &[0, 1, 4, 2, 3]);
        assert!(!part.is_uncut_by(3, Way::Along));
        assert_eq!((part.face, part.flat.as_ref().unwrap().polygon.len()), (7, 5));
        // As many corners as before, but another one.
        part.set_uncut_by(3, Way::Along);
        updated(&mut part, &[0, 1, 5, 2, 3]);
        assert!(!part.is_uncut_by(3, Way::Along));
    }

    #[test]
    fn a_degenerate_part_has_no_plane() {
        let mut part = FacePart::new(0);
        updated(&mut part, &[1, 4, 2]);
        assert!(part.flat.is_none());
    }

    #[test]
    fn a_tilted_face_and_its_border_keep_their_lengths_in_the_plane() {
        let face = FlatFace::new(&POINTS[..4]).unwrap();
        // The second point is off the plane, but nearer than the face size; the last is further.
        let path = face.path(&[[0.0, 1.0, 0.0], [2.0, 1.0, 1.0], [9.0, 1.0, -9.0]]);
        let far = |a: Point, b: Point| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let (a, b) = (path[0].unwrap(), path[1].unwrap());
        // (2, 1, 1) lies over (1.5, 1, 1.5) of the plane.
        assert!((far(a, b) - 4.5f64.sqrt()).abs() < 1e-12, "{a:?} {b:?}");
        assert!((far(face.polygon[0], face.polygon[1]) - 8f64.sqrt()).abs() < 1e-12);
        assert_eq!(path[2], None);
    }
}
