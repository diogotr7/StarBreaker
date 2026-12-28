//! `Scene.ray_cast` of Blender: the first object on a ray through a scene, [`ray_cast`].
//!
//! The exporter and the add-on (`lamp_blockers.py`) look with it for the meshes around the origin of
//! a lamp. The port follows `raycastMesh` and `iter_snap_objects` of Blender 5.1
//! (`transform_snap_object*.cc`): each object is tested in its own space, in the order of the view
//! layer, and a later object wins only when its hit is not farther than the one before. Both sides of
//! a face count, also for an object that the render or a shadow ray does not see.
//!
//! - [`RayMesh`]: the triangles of a mesh after its modifiers. Objects with one shape share it.
//! - [`RayObject`]: such a mesh in the world. [`RayObject::is_near`] tells whether a ray that starts
//!   at a point can meet it, so that most objects need no test.
//!
//! Not the same as in Blender: the box tree of a mesh has four children per branch here and two there.
//! That decides only which of two triangles of one mesh is found when both are at the same distance,
//! and the answer here names the object, not the triangle.

use std::sync::{Arc, OnceLock};

use crate::blender_bmesh::MeshArrays;
use crate::blender_bvh::BlenderBvh;
use crate::blender_matrix::{self as matrix, Mat4};
use crate::blender_mesh::{check_mesh, loop_triangles};

type V3 = [f32; 3];

/// The triangles of a mesh. The tree is made when the first ray needs it.
pub struct RayMesh {
    triangles: Vec<[u32; 3]>,
    positions: Vec<V3>,
    low: V3,
    high: V3,
    tree: OnceLock<BlenderBvh>,
}

impl RayMesh {
    /// `positions`: those of `arrays` after the modifiers. `None`: a mesh with no face stops no ray.
    pub fn new(arrays: &MeshArrays, positions: Vec<V3>) -> Result<Option<Self>, String> {
        check_mesh(positions.len(), &arrays.corner_verts, &arrays.face_offsets)?;
        if arrays.corner_verts.is_empty() {
            return Ok(None);
        }
        let corners = loop_triangles(&positions, &arrays.corner_verts, &arrays.face_offsets, None);
        let triangles = corners.into_iter().map(|corners| corners.map(|corner| arrays.corner_verts[corner as usize])).collect();
        let first = positions[0];
        let (low, high) = positions.iter().fold((first, first), |(low, high), position| {
            (std::array::from_fn(|i| low[i].min(position[i])), std::array::from_fn(|i| high[i].max(position[i])))
        });
        Ok(Some(Self { triangles, positions, low, high, tree: OnceLock::new() }))
    }

    fn tree(&self) -> &BlenderBvh {
        self.tree.get_or_init(|| BlenderBvh::from_triangles(self.positions.clone(), self.triangles.clone()))
    }
}

/// An object that can stop a ray.
pub struct RayObject {
    mesh: Arc<RayMesh>,
    world: Mat4,
    inverse: Mat4,
    /// The most that a length grows on the way into the space of the object.
    scale: f64,
}

impl RayObject {
    /// `world`: `Object.matrix_world`.
    pub fn new(mesh: Arc<RayMesh>, world: Mat4) -> Self {
        // Blender's plain inverse gives zeros for a singular matrix.
        let inverse = matrix::inverse(&world).unwrap_or([[0.0; 4]; 4]);
        let scale = inverse[..3].iter().flat_map(|axis| &axis[..3]).map(|&cell| f64::from(cell).powi(2)).sum::<f64>().sqrt();
        Self { mesh, world, inverse, scale }
    }

    /// A ray from `origin` that is `distance` long can reach the box around the object. The test has
    /// room for the rounding.
    pub fn is_near(&self, origin: V3, distance: f32) -> bool {
        let local = matrix::transform_point(&self.inverse, origin);
        let reach = f64::from(distance) * self.scale * 1.01;
        let gap = (0..3).map(|i| f64::from((self.mesh.low[i] - local[i]).max(local[i] - self.mesh.high[i]).max(0.0)).powi(2)).sum::<f64>();
        gap.sqrt() <= reach
    }

    /// `raycastMesh`: the distance of the first hit and its place, both in the world.
    fn ray_cast(&self, origin: V3, direction: V3, distance: f32) -> Option<(f32, V3)> {
        let start = matrix::transform_point(&self.inverse, origin);
        let m = &self.inverse;
        let along: V3 = std::array::from_fn(|i| m[0][i] * direction[0] + m[1][i] * direction[1] + m[2][i] * direction[2]);
        let squared = along[0] * along[0] + along[1] * along[1] + along[2] * along[2];
        if squared <= 1.0e-35 {
            return None;
        }
        let scale = squared.sqrt();
        let hit = self.mesh.tree().ray_cast_along(start, along.map(|cell| cell / scale), distance * scale)?;
        let found = hit.distance / scale;
        (found <= distance).then(|| (found, matrix::transform_point(&self.world, hit.location)))
    }
}

/// `Scene.ray_cast(origin, direction, distance)`: the place in `objects` of the first one on the ray,
/// and where the ray meets it. `objects` have the order of the view layer.
pub fn ray_cast<'a>(objects: impl IntoIterator<Item = &'a RayObject>, origin: V3, direction: V3, distance: f32) -> Option<(usize, V3)> {
    let squared = direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2];
    let direction = direction.map(|cell| cell * (1.0 / squared.sqrt()));
    let (mut limit, mut found) = (distance, None);
    for (place, object) in objects.into_iter().enumerate() {
        if let Some((distance, location)) = object.ray_cast(origin, direction, limit) {
            limit = distance.min(limit);
            found = Some((place, location));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of 2 m at the height `z`, moved by `x` and made `scale` times as large.
    fn square(z: f32, x: f32, scale: f32) -> RayObject {
        let arrays = MeshArrays { corner_verts: vec![0, 1, 2, 3], face_offsets: vec![0, 4], ..MeshArrays::default() };
        let positions = vec![[-1.0, -1.0, z], [1.0, -1.0, z], [1.0, 1.0, z], [-1.0, 1.0, z]];
        let mesh = RayMesh::new(&arrays, positions).unwrap().unwrap();
        RayObject::new(Arc::new(mesh), [[scale, 0.0, 0.0, 0.0], [0.0, scale, 0.0, 0.0], [0.0, 0.0, scale, 0.0], [x, 0.0, 0.0, 1.0]])
    }

    const UP: V3 = [0.0, 0.0, 1.0];

    #[test]
    fn the_nearest_object_stops_the_ray_in_any_order() {
        let (near, far) = (square(1.0, 0.0, 1.0), square(2.0, 0.0, 1.0));
        assert_eq!(ray_cast([&far, &near], [0.5, 0.25, 0.0], UP, 5.0), Some((1, [0.5, 0.25, 1.0])));
        assert_eq!(ray_cast([&near, &far], [0.5, 0.25, 0.0], UP, 5.0), Some((0, [0.5, 0.25, 1.0])));
        assert_eq!(ray_cast([&near, &far], [0.5, 0.25, 3.0], [0.0, 0.0, -7.0], 5.0), Some((1, [0.5, 0.25, 2.0])), "from behind, any length");
    }

    #[test]
    fn of_two_objects_at_one_place_the_first_stays() {
        assert_eq!(ray_cast([&square(1.0, 0.0, 1.0), &square(1.0, 0.0, 1.0)], [0.5, 0.25, 0.0], UP, 5.0).unwrap().0, 0);
    }

    #[test]
    fn a_distance_is_one_of_the_world() {
        let large = square(1.0, 0.0, 4.0); // at 4 m
        assert_eq!(ray_cast([&large], [3.0, 0.0, 0.0], UP, 3.9), None);
        assert_eq!(ray_cast([&large], [3.0, 0.0, 0.0], UP, 4.1), Some((0, [3.0, 0.0, 4.0])));
        assert_eq!(ray_cast([&large], [5.0, 0.0, 0.0], UP, 9.0), None, "beside it");
    }

    #[test]
    fn an_object_out_of_reach_is_not_near() {
        let object = square(1.0, 10.0, 0.5);
        assert!(object.is_near([10.0, 0.0, 0.0], 0.51));
        assert!(!object.is_near([10.0, 0.0, 0.0], 0.1));
        assert!(object.is_near([10.0, 0.0, 0.5], 0.01), "in the plane of its box");
    }

    #[test]
    fn a_mesh_with_no_face_stops_nothing() {
        let arrays = MeshArrays { face_offsets: vec![0], ..MeshArrays::default() };
        assert!(RayMesh::new(&arrays, vec![[0.0; 3]]).unwrap().is_none());
    }
}
