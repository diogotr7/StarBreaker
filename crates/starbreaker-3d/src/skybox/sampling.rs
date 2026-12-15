//! Projects a placed skybox mesh into Blender's equirectangular pixel directions.
//!
//! The bounds tree accelerates ray intersections. Each hit carries the
//! barycentric UV and material slot of the original triangle.

use std::f64::consts::{PI, TAU};

use glam::{DVec2, DVec3};

const TRIANGLES_PER_LEAF: usize = 8;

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
}

struct Hit {
    distance: f64,
    uv: DVec2,
    material: usize,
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
        (distance > 0.0).then(|| Hit {
            distance,
            uv: self.uv[0] * barycentric.x
                + self.uv[1] * barycentric.y
                + self.uv[2] * barycentric.z,
            material: self.material,
        })
    }
}

pub(super) struct MeshSampler {
    triangles: Vec<Triangle>,
    root: Node,
}

impl MeshSampler {
    pub(super) fn new(mut triangles: Vec<Triangle>) -> Self {
        let root = Node::build(&mut triangles, 0);
        Self { triangles, root }
    }

    pub(super) fn sample(&self, direction: DVec3) -> Option<(usize, DVec2)> {
        let inverse = direction.recip();
        let mut hit = None;
        self.root.cast(&self.triangles, direction, inverse, &mut hit);
        hit.map(|hit| (hit.material, hit.uv))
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
    fn build(triangles: &mut [Triangle], offset: usize) -> Self {
        let (min, max) = triangles.iter().flat_map(|triangle| triangle.positions).fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(min, max), point| (min.min(point), max.max(point)),
        );
        let contents = if triangles.len() <= TRIANGLES_PER_LEAF {
            Contents::Leaf(offset..offset + triangles.len())
        } else {
            let axis = (max - min).max_position();
            let midpoint = triangles.len() / 2;
            let center = |triangle: &Triangle| triangle.positions.iter().map(|p| p[axis]).sum::<f64>();
            triangles.select_nth_unstable_by(midpoint, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = triangles.split_at_mut(midpoint);
            Contents::Branch(Box::new((Self::build(left, offset), Self::build(right, offset + midpoint))))
        };
        Self { min, max, contents }
    }

    fn cast(&self, triangles: &[Triangle], ray: DVec3, inverse: DVec3, hit: &mut Option<Hit>) {
        let mut near = 0.0_f64;
        let mut far = hit.as_ref().map_or(f64::INFINITY, |hit| hit.distance);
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
                for triangle in &triangles[range.clone()] {
                    if let Some(candidate) = triangle.intersect(ray)
                        && hit.as_ref().is_none_or(|hit| candidate.distance < hit.distance)
                    {
                        *hit = Some(candidate);
                    }
                }
            }
            Contents::Branch(children) => {
                children.0.cast(triangles, ray, inverse, hit);
                children.1.cast(triangles, ray, inverse, hit);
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
    fn ray_uses_triangle_uv_and_the_nearest_positive_hit() {
        let triangle = |x: f64, material| Triangle {
            positions: [DVec3::new(x, -1.0, -1.0), DVec3::new(x, 1.0, -1.0), DVec3::new(x, 0.0, 1.0)],
            uv: [DVec2::ZERO, DVec2::X, DVec2::new(0.25, 0.75)],
            material,
        };
        let mesh = MeshSampler::new(vec![triangle(2.0, 1), triangle(-1.0, 2), triangle(1.0, 3)]);
        let (material, uv) = mesh.sample(DVec3::X).unwrap();
        assert_eq!(material, 3);
        assert!(uv.abs_diff_eq(DVec2::splat(0.375), 1e-12));
        assert!(mesh.sample(DVec3::Y).is_none());
    }
}
