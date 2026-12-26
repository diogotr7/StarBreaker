//! Values that Blender derives from a polygon mesh, bit-exact with 5.1 and 5.3:
//! the tessellation (`Mesh.loop_triangles`), the area and the centre of its
//! triangles, polygon normals and vertex normals.
//!
//! A mesh is `positions`, `corner_verts` (vertex of each face corner) and face
//! `offsets` with a final entry (Blender's `.corner_vert` and
//! `face_offset_indices`), faces of three or more corners. [`check_mesh`] tests
//! that; the other functions panic on a broken mesh.
//!
//! Blender has two polygon normals that differ in the last bits:
//!
//! - [`polygon_normal`]: `MeshPolygon.normal` (its own formula for a triangle and a quad).
//! - [`polygon_normals`]: `Mesh.polygon_normals` of a mesh without a `custom_normal`
//!   attribute (Newell's sum for every size). With that attribute, `Mesh.polygon_normals`
//!   and `MeshVertex.normal` come from the decoded corner normals
//!   (`custom_normals::decode_polygon_normals`): [`polygon_normals_from_corners`] and
//!   [`vertex_normals_from_corners`]. Without it, [`vertex_normals`].
//!
//! [`loop_triangles`] is `Mesh.calc_loop_triangles()`; [`triangle_area`] and
//! [`triangle_center`] are the properties of a `MeshLoopTriangle`. The rest are vector
//! helpers in Blender's order of operations; `blender_bmesh` uses them too.

#[cfg(test)]
pub(crate) mod fixture;
mod polyfill;
#[cfg(test)]
mod tests;

pub use polyfill::polyfill;

type V3 = [f32; 3];

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub(crate) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `normalize_v3`: multiplies by the reciprocal length. Zero for a tiny or NaN vector.
pub(crate) fn normalize_by_factor(v: V3) -> V3 {
    let square = dot(v, v);
    if square > 1.0e-35 { scale(v, 1.0 / square.sqrt()) } else { [0.0; 3] }
}

/// `math::normalize`: divides by the length, so it rounds otherwise than [`normalize_by_factor`].
fn normalize_by_division(v: V3) -> V3 {
    let square = dot(v, v);
    if square > 1.0e-35 {
        let length = square.sqrt();
        [v[0] / length, v[1] / length, v[2] / length]
    } else {
        [0.0; 3]
    }
}

/// `math::safe_acos_approx`.
fn acos_approx(x: f32) -> f32 {
    let f = x.abs();
    let m = if f < 1.0 { 1.0 - (1.0 - f) } else { 1.0 };
    let a = (1.0 - m).sqrt() * (std::f32::consts::FRAC_PI_2 + m * (-0.213_300_99 + m * (0.077_980_48 + m * -0.021_640_95)));
    if x < 0.0 { std::f32::consts::PI - a } else { a }
}

/// `cross_tri_v3`.
fn triangle_cross([a, b, c]: [V3; 3]) -> V3 {
    cross(sub(a, b), sub(b, c))
}

/// Newell's sum over the corners, first the edge from the last corner to the first.
fn newell(corners: impl DoubleEndedIterator<Item = V3> + Clone) -> V3 {
    let mut sum = [0.0f32; 3];
    let Some(mut prev) = corners.clone().next_back() else { return sum };
    for cur in corners {
        sum[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
        sum[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
        sum[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
        prev = cur;
    }
    sum
}

/// `BM_face_calc_normal`: the normal of a BMesh face, zero for a face without area.
pub(crate) fn bmesh_face_normal(corners: &[V3]) -> V3 {
    normalize_by_factor(match *corners {
        [a, b, c] => triangle_cross([a, b, c]),
        [a, b, c, d] => cross(sub(a, c), sub(b, d)),
        _ => newell(corners.iter().copied()),
    })
}

/// The two rows of `axis_dominant_v3_to_m3(normal)` that `mul_v2_m3v3` uses: the
/// axes of the plane of `normal`.
fn plane_axes(n: V3) -> [V3; 2] {
    let square = n[0] * n[0] + n[1] * n[1];
    if square > f32::EPSILON {
        let d = 1.0 / square.sqrt();
        let u = [n[1] * d, -n[0] * d, 0.0];
        [u, [-n[2] * u[1], n[2] * u[0], n[0] * u[1] - n[1] * u[0]]]
    } else {
        [[if n[2] < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0], [0.0, 1.0, 0.0]]
    }
}

/// Projection of 3D points to the plane of a normal (`axis_dominant_v3_to_m3`, `mul_v2_m3v3`).
pub(crate) struct PlaneProjection([V3; 2]);

impl PlaneProjection {
    pub(crate) fn new(normal: V3) -> Self {
        Self(plane_axes(normal))
    }

    pub(crate) fn project(&self, p: V3) -> [f32; 2] {
        [dot(self.0[0], p), dot(self.0[1], p)]
    }
}

/// An error for a mesh that the functions here (and `blender_bmesh`) cannot read.
pub fn check_mesh(vertex_count: usize, corner_verts: &[u32], offsets: &[i32]) -> Result<(), String> {
    let covered = offsets.first() == Some(&0)
        && offsets.last().is_some_and(|&last| last as usize == corner_verts.len())
        && offsets.windows(2).all(|w| w[1] - w[0] >= 3);
    if !covered {
        return Err(format!("mesh: offsets do not cover {} corners in faces of 3 or more", corner_verts.len()));
    }
    match corner_verts.iter().find(|&&vert| vert as usize >= vertex_count) {
        Some(vert) => Err(format!("mesh: corner vertex {vert} out of range for {vertex_count} vertices")),
        None => Ok(()),
    }
}

fn faces(offsets: &[i32]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    offsets.windows(2).map(|w| w[0] as usize..w[1] as usize)
}

/// `is_quad_flip_v3_first_third_fast`: the diagonal from the first to the third
/// corner lies outside the quad (or the quad is folded over it).
fn quad_flips([a, b, c, d]: [V3; 4]) -> bool {
    let diagonal = sub(c, a);
    dot(cross(sub(b, a), diagonal), cross(sub(d, a), diagonal)) > 0.0
}

/// `Mesh.calc_loop_triangles()`: the corners of each triangle, in face order; a
/// face of `n` corners has `n - 2` triangles in a row.
///
/// `face_normals` is `None` for a mesh whose `polygon_normals` nobody has read
/// since its last change. Blender takes the cached `polygon_normals` when they are
/// there to project a face of five or more corners: the same result for
/// [`polygon_normals`], but maybe not for [`polygon_normals_from_corners`].
pub fn loop_triangles(
    positions: &[V3],
    corner_verts: &[u32],
    offsets: &[i32],
    face_normals: Option<&[V3]>,
) -> Vec<[u32; 3]> {
    let mut triangles = Vec::with_capacity(corner_verts.len().saturating_sub(2 * (offsets.len() - 1)));
    for (face, range) in faces(offsets).enumerate() {
        let first = range.start as u32;
        let at = |i: usize| positions[corner_verts[range.start + i] as usize];
        match range.len() {
            3 => triangles.push([first, first + 1, first + 2]),
            4 if quad_flips([at(0), at(1), at(2), at(3)]) => {
                triangles.extend([[first, first + 1, first + 3], [first + 1, first + 2, first + 3]]);
            }
            4 => triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]),
            len => {
                let normal = match face_normals {
                    Some(normals) => normals[face],
                    None => newell_normal(positions, &corner_verts[range.clone()]),
                };
                // Flipped: the triangulation wants a clockwise polygon.
                let projection = PlaneProjection::new(normal.map(|x| -x));
                let flat: Vec<[f32; 2]> = (0..len).map(|i| projection.project(at(i))).collect();
                triangles.extend(polyfill(&flat, 1).into_iter().map(|t| t.map(|corner| first + corner)));
            }
        }
    }
    triangles
}

/// `MeshLoopTriangle.area`.
pub fn triangle_area(corners: [[f32; 3]; 3]) -> f32 {
    let n = triangle_cross(corners);
    dot(n, n).sqrt() * 0.5
}

/// `MeshLoopTriangle.center` (Python code: a sum of `Vector`s, divided by 3).
pub fn triangle_center([a, b, c]: [[f32; 3]; 3]) -> [f32; 3] {
    scale(add(add(a, b), c), 1.0 / 3.0)
}

/// `normal_calc_ngon`: Newell's normal, +Z for a face without area.
fn newell_normal(positions: &[V3], face: &[u32]) -> V3 {
    let sum = newell(face.iter().map(|&vert| positions[vert as usize]));
    let normal = normalize_by_factor(sum);
    if dot(sum, sum) > 1.0e-35 { normal } else { [0.0, 0.0, 1.0] }
}

/// `MeshPolygon.normal` of one face (`face`: its corner vertices).
pub fn polygon_normal(positions: &[[f32; 3]], face: &[u32]) -> [f32; 3] {
    let at = |i: usize| positions[face[i] as usize];
    let normal = match face.len() {
        3 => normalize_by_division(triangle_cross([at(0), at(1), at(2)])),
        4 => normalize_by_factor(cross(sub(at(0), at(2)), sub(at(1), at(3)))),
        _ => newell_normal(positions, face),
    };
    if normal == [0.0; 3] { [0.0, 0.0, 1.0] } else { normal }
}

/// `Mesh.polygon_normals` of a mesh without custom normals.
pub fn polygon_normals(positions: &[[f32; 3]], corner_verts: &[u32], offsets: &[i32]) -> Vec<[f32; 3]> {
    faces(offsets).map(|face| newell_normal(positions, &corner_verts[face])).collect()
}

/// `Mesh.polygon_normals` of a mesh with custom normals: the mean direction of
/// the corner normals. Zero when they cancel out.
pub fn polygon_normals_from_corners(offsets: &[i32], corner_normals: &[[f32; 3]]) -> Vec<[f32; 3]> {
    faces(offsets)
        .map(|face| normalize_by_division(corner_normals[face].iter().fold([0.0; 3], |sum, &n| add(sum, n))))
        .collect()
}

/// `MeshVertex.normal` of a mesh without custom normals.
pub fn vertex_normals(positions: &[[f32; 3]], corner_verts: &[u32], offsets: &[i32]) -> Vec<[f32; 3]> {
    let normals = polygon_normals(positions, corner_verts, offsets);
    mix_to_vertices(positions, corner_verts, offsets, |face, _| normals[face])
}

/// `MeshVertex.normal` of a mesh with custom normals, from its corner normals.
pub fn vertex_normals_from_corners(
    positions: &[[f32; 3]],
    corner_verts: &[u32],
    offsets: &[i32],
    corner_normals: &[[f32; 3]],
) -> Vec<[f32; 3]> {
    mix_to_vertices(positions, corner_verts, offsets, |_, corner| corner_normals[corner])
}

/// Mean of `normal(face, corner)` over the faces of each vertex in face order,
/// weighted by the angle of the face at the vertex. A vertex without a face gets
/// the direction of its position. A face that has a vertex twice counts twice, each
/// time with its first corner there (as Blender does).
fn mix_to_vertices(
    positions: &[V3],
    corner_verts: &[u32],
    offsets: &[i32],
    normal: impl Fn(usize, usize) -> V3,
) -> Vec<V3> {
    let mut sums = vec![[0.0f32; 3]; positions.len()];
    let mut used = vec![false; positions.len()];
    for (face, range) in faces(offsets).enumerate() {
        let verts = &corner_verts[range.clone()];
        for (i, &vert) in verts.iter().enumerate() {
            let corner = verts[..i].iter().position(|&v| v == vert).unwrap_or(i);
            let origin = positions[vert as usize];
            let direction = |k: usize| normalize_by_division(sub(positions[verts[k % verts.len()] as usize], origin));
            let angle = acos_approx(dot(direction(corner + verts.len() - 1), direction(corner + 1)));
            let sum = &mut sums[vert as usize];
            *sum = add(*sum, scale(normal(face, range.start + corner), angle));
            used[vert as usize] = true;
        }
    }
    let pick = |vert: usize| if used[vert] { sums[vert] } else { positions[vert] };
    (0..positions.len()).map(|vert| normalize_by_division(pick(vert))).collect()
}
