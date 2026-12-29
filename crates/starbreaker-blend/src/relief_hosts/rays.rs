//! The ray tree over the hosts of all objects, and the questions that the pass asks it: which
//! host shows at a decal point, and which decal faces lie over, or across, other objects.
//!
//! [`HostTree::top_host`] is the host at a point: the top surface under the drawn decal
//! (WOR-3163, WOR-3636), else the first one above. [`HostTree::faces_across_others`] finds the
//! faces to cut, [`HostTree::faces_over_others`] the host of each face.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use rayon::prelude::*;

use super::arithmetic::{P3, V3, add, dot, length, lerp, mix, narrow, negated, np_norm, scale, sub, transform, wide};
use super::part::Part;
use super::{Across, Slot};
use crate::blender_bvh::{Beam, BlenderBvh};
use crate::blender_mesh::{polygon_normal, triangle_area, triangle_center};

/// How far a corner sample point moves toward the point inside the face (WOR-2594).
const CORNER_INSET: f64 = 0.1;
/// As `CORNER_INSET`, for the gap at a corner (WOR-3706).
const GAP_INSET: f64 = 1e-4;
/// How far (metres) a ray starts past a back face it went through (WOR-2657).
const PAST_BACK_FACE: f64 = 1e-5;
/// The largest lift (metres) the exporter gives a decal, its `LARGE_HULL_DECAL_LIFT`: a surface
/// farther below a decal than this is not one the decal lies on (WOR-3553, WOR-3764).
pub(super) const LARGEST_DECAL_LIFT: f64 = 0.005;
/// Grid steps along each edge of a triangle: 136 points.
const SAMPLES_PER_EDGE: u32 = 16;

/// The corner weights of the centres of the upright cells of a grid over a triangle.
pub(super) static GRID: LazyLock<Vec<P3>> = LazyLock::new(|| {
    let centre = |cell: u32| (f64::from(cell) + 1.0 / 3.0) / f64::from(SAMPLES_PER_EDGE);
    (0..SAMPLES_PER_EDGE)
        .flat_map(|i| (0..SAMPLES_PER_EDGE - i).map(move |j| (i, j)))
        .map(|(i, j)| [1.0 - centre(i) - centre(j), centre(i), centre(j)])
        .collect()
});

/// Where a triangle of the tree is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Owner {
    pub(super) object: u32,
    /// Its loop triangle in the mesh of the object.
    pub(super) triangle: u32,
    pub(super) slot: u32,
}

/// A surface at a decal point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Surface {
    /// The tree triangle.
    pub(super) triangle: u32,
    /// How far under the stored point it is (metres; negative: above).
    pub(super) depth: f64,
}

/// The ray of a decal face.
#[derive(Debug, Clone, Copy)]
pub(super) struct FaceRay {
    pub(super) face: u32,
    /// A point inside the face, in the space of its object.
    pub(super) point: V3,
    /// The world normal.
    pub(super) normal: V3,
    /// How far a host can be, and how far above its stored place the decal is drawn, in the world.
    pub(super) reach: f64,
    pub(super) lift: f64,
}

/// `_face_rays`: a ray for each of the `faces`, in order.
pub(super) fn face_rays(part: &Part, faces: impl Iterator<Item = u32>) -> Vec<FaceRay> {
    let (shape, lift, source_size) = (&part.shape, part.lift(), part.source_sizes());
    faces
        .map(|face| {
            let verts = part.face_verts(face);
            // The centre of the largest triangle: the centre of a concave part can lie over the other host.
            let first = part.face_corners(face).start - 2 * face as usize;
            let mut best: Option<(f32, V3)> = None;
            for triangle in first..first + verts.len() - 2 {
                let corners = shape.triangle_verts(triangle).map(|vert| shape.position(vert));
                let area = triangle_area(corners);
                if best.is_none_or(|(largest, _)| area > largest) {
                    best = Some((area, triangle_center(corners)));
                }
            }
            let from = shape.position(verts[0]);
            let size = verts.iter().map(|&vert| length(sub(shape.position(vert), from))).fold(source_size(face), f64::max);
            FaceRay {
                face,
                point: best.expect("a face has a triangle").1,
                normal: part.place.unit_normal(polygon_normal(&shape.mesh.arrays.positions, verts)),
                reach: part.place.scale * size,
                lift,
            }
        })
        .collect()
}

/// What one object gives to a [`HostTree`].
struct Triangles {
    /// In the world.
    points: Vec<V3>,
    triangles: Vec<[u32; 3]>,
    owners: Vec<Owner>,
}

impl Triangles {
    fn new(part: &Part, object: u32, slots: &[bool], lifted: bool) -> Result<Self, String> {
        let shape = &part.shape;
        let (mut verts_of, mut owners) = (Vec::new(), Vec::new());
        for (triangle, &face) in (0..).zip(&shape.triangles.face) {
            let slot = part.slot_of(face);
            if slots.get(slot as usize) == Some(&true) {
                verts_of.push(shape.triangle_verts(triangle as usize));
                owners.push(Owner { object, triangle, slot });
            }
        }
        let mut used: Vec<u32> = verts_of.iter().flatten().copied().collect();
        used.sort_unstable();
        used.dedup();
        let lifts: Vec<f64> = if lifted { used.iter().map(|&vert| part.light_lift(vert)).collect() } else { Vec::new() };
        let normals = if lifts.iter().any(|&lift| lift != 0.0) { Some(shape.vert_normals()?) } else { None };
        let mut place_of = vec![0; shape.mesh.arrays.positions.len()];
        let mut points = Vec::with_capacity(used.len());
        for (place, &vert) in used.iter().enumerate() {
            place_of[vert as usize] = place as u32;
            let mut point = part.place.point(wide(shape.position(vert)));
            if let Some(normals) = &normals {
                let normal = part.place.normal(wide(normals[vert as usize]));
                let norm = np_norm(normal);
                point = std::array::from_fn(|i| point[i] + normal[i] / norm * lifts[place]);
            }
            points.push(narrow(point));
        }
        let turned = |verts: [u32; 3]| {
            let [a, b, c] = verts.map(|vert| place_of[vert as usize]);
            if part.place.is_mirrored { [c, b, a] } else { [a, b, c] }
        };
        Ok(Self { points, triangles: verts_of.into_iter().map(turned).collect(), owners })
    }
}

/// Many decal points on one triangle, all with one normal, reach and lift: [`HostTree::over`].
pub(super) struct Over<'a> {
    hosts: &'a HostTree,
    normal: V3,
    reach: f64,
    lift: f64,
    /// The rays down from the drawn decal and up from the stored one.
    beams: [Beam; 2],
}

impl Over<'_> {
    /// [`HostTree::top_host`] at a point of the triangle.
    pub(super) fn top_host(&self, point: V3) -> Option<Surface> {
        self.hosts.top_host_in(Some(&self.beams), point, self.normal, self.reach, self.lift)
    }
}

/// A world-space ray tree over the triangles of some slots of every object.
pub(super) struct HostTree {
    tree: BlenderBvh,
    pub(super) owners: Vec<Owner>,
}

impl HostTree {
    /// `_world_host_tree`: the triangles in the `slots` of each object, with their normals on the
    /// side that the game draws. `lifted`: they are lights, each where the decal offset draws it.
    /// `None` without a triangle.
    pub(super) fn new(parts: &[Part], slots: &[Vec<bool>], lifted: bool) -> Result<Option<Self>, String> {
        let numbers: Vec<u32> = (0..).zip(slots).filter(|(_, slots)| slots.contains(&true)).map(|(number, _)| number).collect();
        let all: Vec<Triangles> = numbers
            .par_iter()
            .map(|&number| Triangles::new(&parts[number as usize], number, &slots[number as usize], lifted))
            .collect::<Result<_, _>>()?;
        let (mut points, mut triangles, mut owners) = (Vec::new(), Vec::new(), Vec::new());
        for own in all {
            let base = points.len() as u32;
            points.extend(own.points);
            triangles.extend(own.triangles.into_iter().map(|corners| corners.map(|corner| base + corner)));
            owners.extend(own.owners);
        }
        Ok((!triangles.is_empty()).then(|| Self { tree: BlenderBvh::from_triangles(points, triangles), owners }))
    }

    /// The tree triangles nearer to a point than `radius`, in no useful order.
    pub(super) fn within(&self, centre: V3, radius: f64) -> Vec<u32> {
        self.tree.find_nearest_range(centre, radius as f32).into_iter().map(|hit| hit.index).collect()
    }

    /// Whether a triangle is nearer to a point than `radius`.
    pub(super) fn is_near(&self, point: V3, radius: f64) -> bool {
        self.tree.find_nearest(point, radius as f32).is_some()
    }

    /// `_first_front`: the first triangle along `direction` that faces the decal, and how far it is.
    /// One that faces away is the back of a surface: the ray goes on through it.
    pub(super) fn first_front(&self, point: V3, normal: V3, direction: V3, reach: f64) -> Option<(u32, f64)> {
        self.first_front_in(None, point, normal, direction, reach)
    }

    fn first_front_in(&self, beam: Option<&Beam>, point: V3, normal: V3, direction: V3, reach: f64) -> Option<(u32, f64)> {
        let (mut start, mut gone) = (point, 0.0);
        while gone < reach {
            let rest = (reach - gone) as f32;
            let hit = match beam {
                Some(beam) => self.tree.ray_cast_in(beam, start, direction, rest),
                None => self.tree.ray_cast(start, direction, rest),
            }?;
            gone += f64::from(hit.distance);
            if dot(hit.normal, normal) > 0.0 {
                return Some((hit.index, gone));
            }
            // A two-sided surface: its front lies on the back just met, and the step past that back
            // would go past the front too (WOR-3163).
            let near = self.tree.find_nearest_range(hit.location, PAST_BACK_FACE as f32);
            if let Some(front) = near.into_iter().find(|near| dot(near.normal, normal) > 0.0) {
                return Some((front.index, gone));
            }
            start = add(hit.location, scale(direction, PAST_BACK_FACE));
            gone += PAST_BACK_FACE;
        }
        None
    }

    /// `_top_host`: the host that shows at a decal point stored at `point` and drawn `lift` above
    /// it. The top one the decal is drawn over; when nothing is there, the first one above.
    pub(super) fn top_host(&self, point: V3, normal: V3, reach: f64, lift: f64) -> Option<Surface> {
        self.top_host_in(None, point, normal, reach, lift)
    }

    /// For [`Self::top_host`] at many points of the triangle with these world corners.
    pub(super) fn over(&self, corners: [V3; 3], normal: V3, reach: f64, lift: f64) -> Over<'_> {
        let beam = |direction: V3, from: f64, to: f64| {
            let ends = corners.map(|corner| [from, to].map(|height| add(corner, scale(normal, height))));
            self.tree.beam(direction, ends.as_flattened())
        };
        Over { hosts: self, normal, reach, lift, beams: [beam(negated(normal), lift, -reach), beam(normal, 0.0, reach)] }
    }

    fn top_host_in(&self, beams: Option<&[Beam; 2]>, point: V3, normal: V3, reach: f64, lift: f64) -> Option<Surface> {
        let [down, up] = [0, 1].map(|place| beams.map(|beams| &beams[place]));
        let below = self.first_front_in(down, add(point, scale(normal, lift)), normal, negated(normal), lift + reach);
        if let Some((triangle, distance)) = below {
            return Some(Surface { triangle, depth: distance - lift });
        }
        let (triangle, distance) = self.first_front_in(up, point, normal, normal, reach)?;
        Some(Surface { triangle, depth: -distance })
    }

    /// `_nearest_host`: the surface nearest the stored point, the one the decal was made for.
    fn nearest_host(&self, point: V3, normal: V3, reach: f64, lift: f64) -> Option<Surface> {
        let below = self.first_front(point, normal, negated(normal), reach);
        let up = below.map_or(reach, |(_, distance)| if distance < lift { distance } else { lift });
        if let Some((triangle, distance)) = self.first_front(point, normal, normal, up) {
            return Some(Surface { triangle, depth: -distance });
        }
        below.map(|(triangle, depth)| Surface { triangle, depth })
    }

    pub(super) fn owner(&self, surface: Surface) -> Owner {
        self.owners[surface.triangle as usize]
    }

    /// `_faces_over_others`: decal face -> (object, loop triangle) of its host, for the faces whose
    /// host is on another object. The top surface can be a narrow part that crosses the face over the
    /// one the decal was made for: it is the host only when its material shows on at least as much of
    /// the face as that of the nearest one (WOR-3532). A host farther below than the largest lift does
    /// not replace a surface of the object itself within that lift above the face (WOR-3764).
    pub(super) fn faces_over_others(
        &self,
        parts: &[Part],
        number: u32,
        faces: impl Iterator<Item = u32>,
    ) -> BTreeMap<u32, (u32, u32)> {
        let part = &parts[number as usize];
        let largest_lift = LARGEST_DECAL_LIFT * part.place.scale;
        let material = |surface: Surface| {
            let owner = self.owner(surface);
            parts[owner.object as usize].slots[owner.slot as usize]
        };
        let host_of = |&FaceRay { face, point, normal, reach, lift }: &FaceRay| {
            let point = transform(&part.place.matrix, point);
            let mut host = self.top_host(point, normal, reach, lift)?;
            if let Some(near) = self.nearest_host(point, normal, reach, lift)
                && material(near) != material(host)
            {
                let (of_near, of_host): (Slot, Slot) = (material(near), material(host));
                let (mut area_near, mut area_top) = (0.0, 0.0);
                for (corners, area) in part.face_triangles(face) {
                    let over = self.over(corners, normal, reach, lift);
                    for &weights in GRID.iter() {
                        if let Some(shown) = over.top_host(mix(corners, weights)) {
                            let shown = material(shown);
                            area_near += if shown == of_near { area } else { 0.0 };
                            area_top += if shown == of_host { area } else { 0.0 };
                        }
                    }
                }
                if area_near > area_top {
                    host = near;
                }
            }
            let owner = self.owner(host);
            if owner.object == number {
                return None;
            }
            // Nothing lies between, so only a surface above can be nearer.
            if host.depth > largest_lift
                && let Some((above, _)) = self.first_front(point, normal, normal, largest_lift)
                && self.owners[above as usize].object == number
            {
                return None;
            }
            Some((face, (owner.object, owner.triangle)))
        };
        face_rays(part, faces).par_iter().filter_map(host_of).collect::<Vec<_>>().into_iter().collect()
    }

    /// `_faces_across_others`: the faces whose sample points (the point inside, and each corner moved
    /// a little to it) meet more than one host, at least one of them on another object. Near a light
    /// a grid of points over the face counts too, so a lamp much smaller than the face cuts it.
    pub(super) fn faces_across_others(
        &self,
        part: &Part,
        number: u32,
        faces: impl Iterator<Item = u32>,
        lights: Option<&HostTree>,
    ) -> BTreeMap<u32, Across> {
        let matrix = &part.place.matrix;
        let across = |&FaceRay { face, point, normal, reach, lift }: &FaceRay| {
            let corners: Vec<V3> = part.face_verts(face).iter().map(|&vert| part.shape.position(vert)).collect();
            let hit = |host: Surface| {
                let owner = self.owner(host);
                ((owner.object, owner.slot), host.depth.abs())
            };
            let host_at = |point: V3| self.top_host(point, normal, reach, lift).map(hit);
            let near_corners = |inset: f64| corners.iter().map(move |&corner| transform(matrix, lerp(corner, point, inset)));
            let inner = transform(matrix, point);
            let mut hits: Vec<_> =
                [inner].into_iter().chain(near_corners(CORNER_INSET)).filter_map(host_at).collect();
            // The inner point is at most `reach` from any point of the face, a light as far again.
            if lights.is_some_and(|lights| lights.is_near(inner, 2.0 * reach + lift)) {
                for (corners, _) in part.face_triangles(face) {
                    let over = self.over(corners, normal, reach, lift);
                    hits.extend(GRID.iter().filter_map(|&weights| over.top_host(mix(corners, weights)).map(hit)));
                }
            }
            let hosts: BTreeSet<(u32, u32)> = hits.iter().map(|(host, _)| *host).collect();
            let others: BTreeSet<u32> = hosts.iter().map(|(object, _)| *object).filter(|&object| object != number).collect();
            if hosts.len() < 2 || others.is_empty() {
                return None;
            }
            hits.extend(near_corners(GAP_INSET).filter_map(host_at).filter(|(host, _)| hosts.contains(host)));
            let farthest = hits.iter().map(|(_, distance)| *distance).fold(0.0, f64::max);
            Some((face, Across { others, band: farthest / part.place.scale }))
        };
        face_rays(part, faces).par_iter().filter_map(across).collect::<Vec<_>>().into_iter().collect()
    }
}
