//! Projects a placed skybox mesh into Blender's equirectangular pixel directions.
//!
//! The bounds tree accelerates ray intersections. [`MeshSampler::front_hits`]
//! returns every front-facing hit in draw order (brush layer, then index
//! order), each with the barycentric UV and material slot of its triangle.

use std::f64::consts::{PI, TAU};

use glam::{DVec2, DVec3};

const TRIANGLES_PER_LEAF: usize = 8;

/// Winding of a front face as the camera sees it (`CullMode = Back`).
const FRONT_FACE_COUNTER_CLOCKWISE: bool = true;

pub(super) fn equirect_direction(column: u32, row: u32, width: u32, height: u32) -> DVec3 {
    let u = (f64::from(column) + 0.5) / f64::from(width);
    let v = (f64::from(row) + 0.5) / f64::from(height);
    let (sin_a, cos_a) = ((0.5 - u) * TAU).sin_cos();
    let (sin_e, cos_e) = ((0.5 - v) * PI).sin_cos();
    DVec3::new(cos_e * cos_a, cos_e * sin_a, sin_e)
}

pub(super) struct Triangle {
    pub(super) positions: [DVec3; 3],
    pub(super) uv: [DVec2; 3],
    pub(super) material: usize,
    /// Draw position of the triangle's brush; lower layers are drawn first.
    pub(super) layer: usize,
}

struct Hit {
    uv: DVec2,
    material: usize,
    /// The triangle winds counter-clockwise as the camera sees it.
    counter_clockwise: bool,
}

impl Triangle {
    fn intersect(&self, ray: DVec3) -> Option<Hit> {
        // Shear the vertices into the ray's frame. Shared edges use the
        // same signed-area expression in both incident triangles.
        let z = ray.abs().max_position();
        let x = (z + 1) % 3;
        let y = (x + 1) % 3;
        let project = |point: DVec3| {
            DVec2::new(
                point[x] - ray[x] / ray[z] * point[z],
                point[y] - ray[y] / ray[z] * point[z],
            )
        };
        let [a, b, c] = self.positions.map(project);
        let weights = DVec3::new(b.perp_dot(c), c.perp_dot(a), a.perp_dot(b));
        if weights.min_element() < 0.0 && weights.max_element() > 0.0 {
            return None;
        }
        let sum = weights.element_sum();
        if sum == 0.0 {
            return None;
        }
        let barycentric = weights / sum;
        let depth = DVec3::new(self.positions[0][z], self.positions[1][z], self.positions[2][z]);
        let distance = barycentric.dot(depth) / ray[z];
        let normal = (self.positions[1] - self.positions[0]).cross(self.positions[2] - self.positions[0]);
        (distance > 0.0).then(|| Hit {
            counter_clockwise: normal.dot(ray) < 0.0,
            uv: self.uv[0] * barycentric.x
                + self.uv[1] * barycentric.y
                + self.uv[2] * barycentric.z,
            material: self.material,
        })
    }
}

pub(super) struct MeshSampler {
    triangles: Vec<Triangle>,
    /// Draw order of each tree-ordered triangle: (layer, input index).
    order: Vec<(usize, usize)>,
    root: Node,
}

impl MeshSampler {
    pub(super) fn new(triangles: Vec<Triangle>) -> Self {
        let mut ordered: Vec<(usize, Triangle)> = triangles.into_iter().enumerate().collect();
        let root = Node::build(&mut ordered, 0);
        let order = ordered.iter().map(|(index, triangle)| (triangle.layer, *index)).collect();
        let triangles = ordered.into_iter().map(|(_, triangle)| triangle).collect();
        Self { triangles, order, root }
    }

    /// Material and UV of every front face along `direction`, in draw order.
    pub(super) fn front_hits(&self, direction: DVec3) -> Vec<(usize, DVec2)> {
        let inverse = direction.recip();
        let mut hits = Vec::new();
        self.root.cast(&self.triangles, direction, inverse, &mut hits);
        hits.retain(|(_, hit)| hit.counter_clockwise == FRONT_FACE_COUNTER_CLOCKWISE);
        hits.sort_unstable_by_key(|(index, _)| self.order[*index]);
        hits.into_iter().map(|(_, hit)| (hit.material, hit.uv)).collect()
    }
}

struct Node {
    min: DVec3,
    max: DVec3,
    contents: Contents,
}

enum Contents {
    Leaf(std::ops::Range<usize>),
    Branch(Box<(Node, Node)>),
}

impl Node {
    fn build(triangles: &mut [(usize, Triangle)], offset: usize) -> Self {
        let (min, max) = triangles.iter().flat_map(|(_, triangle)| triangle.positions).fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(min, max), point| (min.min(point), max.max(point)),
        );
        let contents = if triangles.len() <= TRIANGLES_PER_LEAF {
            Contents::Leaf(offset..offset + triangles.len())
        } else {
            let axis = (max - min).max_position();
            let midpoint = triangles.len() / 2;
            let center = |(_, triangle): &(usize, Triangle)| triangle.positions.iter().map(|p| p[axis]).sum::<f64>();
            triangles.select_nth_unstable_by(midpoint, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = triangles.split_at_mut(midpoint);
            Contents::Branch(Box::new((Self::build(left, offset), Self::build(right, offset + midpoint))))
        };
        Self { min, max, contents }
    }

    fn cast(&self, triangles: &[Triangle], ray: DVec3, inverse: DVec3, hits: &mut Vec<(usize, Hit)>) {
        let mut near = 0.0_f64;
        let mut far = f64::INFINITY;
        for axis in 0..3 {
            if ray[axis] == 0.0 {
                if self.min[axis] > 0.0 || self.max[axis] < 0.0 {
                    return;
                }
                continue;
            }
            let a = self.min[axis] * inverse[axis];
            let b = self.max[axis] * inverse[axis];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
        if near > far {
            return;
        }
        match &self.contents {
            Contents::Leaf(range) => {
                for index in range.clone() {
                    if let Some(hit) = triangles[index].intersect(ray) {
                        hits.push((index, hit));
                    }
                }
            }
            Contents::Branch(children) => {
                children.0.cast(triangles, ray, inverse, hits);
                children.1.cast(triangles, ray, inverse, hits);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_centres_match_addon_equirect_directions_in_exr_row_order() {
        // Same probes as test_env_probe_utils.py, with the EXR's row order.
        let quarter = equirect_direction(0, 0, 4, 2);
        assert!(quarter.abs_diff_eq(DVec3::new(-0.5, 0.5, 0.5_f64.sqrt()), 1e-12));
        assert!(equirect_direction(0, 0, 1, 1).abs_diff_eq(DVec3::X, 1e-12));
        assert!(equirect_direction(3, 0, 8, 4).z > 0.9);
        assert!(equirect_direction(3, 3, 8, 4).z < -0.9);
    }

    #[test]
    fn front_hits_keep_triangle_uv_cull_back_faces_and_follow_layer_order() {
        // Seen from the origin along +X, (x,1,-1) -> (x,-1,-1) -> (x,0,1) winds
        // counter-clockwise; swapping the first two vertices turns it away.
        let triangle = |x: f64, material, layer, front: bool| {
            let (a, b) = (DVec3::new(x, 1.0, -1.0), DVec3::new(x, -1.0, -1.0));
            let (a, b) = if front { (a, b) } else { (b, a) };
            Triangle {
                positions: [a, b, DVec3::new(x, 0.0, 1.0)],
                uv: [DVec2::ZERO, DVec2::X, DVec2::new(0.25, 0.75)],
                material,
                layer,
            }
        };
        let mesh = MeshSampler::new(vec![
            triangle(2.0, 1, 1, true),
            triangle(-1.0, 2, 0, true),
            triangle(1.0, 3, 0, true),
            triangle(3.0, 4, 0, false),
        ]);
        let hits = mesh.front_hits(DVec3::X);
        let materials: Vec<usize> = hits.iter().map(|(material, _)| *material).collect();
        assert_eq!(materials, [3, 1]);
        assert!(hits[0].1.abs_diff_eq(DVec2::splat(0.375), 1e-12));
        assert!(mesh.front_hits(DVec3::Y).is_empty());
    }
}
