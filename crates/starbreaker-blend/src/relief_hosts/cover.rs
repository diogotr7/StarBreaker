//! Which relief decals would hide a light, a painted marking or a hole with a host clone: a port of
//! the add-on's `relief_pom_host_foreign_cover.py` at the tag `last-material-builder`, where the
//! rules and their reasons are written.
//!
//! [`Covers`] holds the lights and markings of all objects. [`Covers::hidden_faces`] gives the
//! relief faces of one object that must take no clone; the answer is one for a whole stamp (faces
//! that share corners), but a hole counts for each face.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::arithmetic::{P3, narrow, np_cross, np_dot, np_norm, np_sub, power, row_times, wide};
use super::hole::{Sample, hole_faces, mounted_on};
use super::part::Part;
use super::rays::{GRID, HostTree, LARGEST_DECAL_LIFT, Surface};
use super::{AlphaMap, Cover, Scene, slots_with};
use crate::blender_bmesh::Layer;

/// The share of what the relief covers that must be hidden (measured in WOR-3323).
const MIN_HIDDEN_SHARE: f64 = 0.03;
/// A host may lie this far (metres) over a decal cover below the relief: the smallest decal lift.
const MIN_DECAL_LIFT: f64 = 0.001;
/// Paint nearer than this (metres) under the relief is in its plane (measured in WOR-3597).
pub(super) const SAME_PLANE: f64 = 5e-6;
/// Two surfaces nearer than this (metres) are one: the ray tree holds float32 world positions.
const SAME_SURFACE: f64 = 1e-5;
/// A decal shows where it gives most of the colour.
const COVERING_ALPHA: f64 = 0.5;
/// A corner key has the position and the UV in steps of 1e-6: a cut gives both sides nearly equal floats.
const KEY_STEPS: f64 = 1e6;

/// `_triangles`: the loop triangles of one object in the world.
struct Geometry {
    points: Vec<[P3; 3]>,
    uvs: Vec<[[f64; 2]; 3]>,
    /// Twice the area long, on the drawn side.
    normals: Vec<P3>,
}

impl Geometry {
    fn new(scene: &Scene, part: &Part) -> Result<Self, String> {
        let shape = &part.shape;
        let uv = match scene.layers.first().and_then(|layer| shape.mesh.corner_layer(layer.graph)) {
            Some(Layer::Float2(uv)) => Some(uv),
            None => None,
            Some(_) => return Err("relief hosts: the UV map of the decals is not FLOAT2".to_string()),
        };
        let count = shape.triangles.corners.len();
        let points: Vec<[P3; 3]> = (0..count)
            .map(|triangle| shape.triangle_verts(triangle).map(|vert| part.place.point(wide(shape.position(vert)))))
            .collect();
        let uvs = shape
            .triangles
            .corners
            .iter()
            .map(|corners| corners.map(|corner| uv.map_or([0.0; 2], |uv| uv[corner as usize].map(f64::from))))
            .collect();
        let normals = points
            .iter()
            .map(|&[a, b, c]| {
                let normal = np_cross(np_sub(b, a), np_sub(c, a));
                if part.place.is_mirrored { normal.map(|c| -c) } else { normal }
            })
            .collect();
        Ok(Self { points, uvs, normals })
    }
}

/// A triangle of a light or of a marking.
struct CoverTriangle {
    object: u32,
    material: u32,
    points: [P3; 3],
    uvs: [[f64; 2]; 3],
    normal: P3,
    /// How far a light is lifted. A decal is lifted with the relief, so its stored place counts.
    lift: f64,
}

/// See the module text.
pub(super) struct Covers<'a> {
    scene: &'a Scene<'a>,
    parts: &'a [Part<'a>],
    tree: Option<HostTree>,
    triangles: Vec<CoverTriangle>,
}

/// How far under a point its first cover is, for each kind (metres; negative: above), infinite
/// when none is in reach.
#[derive(Clone, Copy)]
struct Gaps {
    /// The lights on the object of the decal.
    own_light: f64,
    other_light: f64,
    glow_decal: f64,
    paint: f64,
}

/// A relief triangle and what the tests ask about it.
struct Relief {
    face: u32,
    corners: [P3; 3],
    uvs: [[f64; 2]; 3],
    /// Twice its area.
    area: f64,
    normal: P3,
    reach: f64,
    /// The cover triangles near it.
    near: Vec<u32>,
}

impl<'a> Covers<'a> {
    pub(super) fn new(scene: &'a Scene<'a>, parts: &'a [Part<'a>]) -> Result<Self, String> {
        let slots = slots_with(scene, parts, |_, material| material.cover.is_some());
        let tree = HostTree::new(parts, &slots, false)?;
        let mut triangles = Vec::new();
        for owners in tree.iter().flat_map(|tree| tree.owners.chunk_by(|a, b| a.object == b.object)) {
            let part = &parts[owners[0].object as usize];
            let geometry = Geometry::new(scene, part)?;
            for owner in owners {
                let (material, triangle) = (part.material_of(owner.slot), owner.triangle as usize);
                let is_light = scene.materials[material as usize].cover == Some(Cover::Light);
                triangles.push(CoverTriangle {
                    object: owner.object,
                    material,
                    points: geometry.points[triangle],
                    uvs: geometry.uvs[triangle],
                    normal: geometry.normals[triangle],
                    lift: if is_light { part.light_lift(part.shape.triangle_verts(triangle)[0]) } else { 0.0 },
                });
            }
        }
        Ok(Self { scene, parts, tree, triangles })
    }

    fn cover(&self, material: u32) -> Option<Cover> {
        self.scene.materials[material as usize].cover
    }

    /// `_near`: the cover triangles that face a relief triangle and meet the prism from `lift` above it
    /// to `reach` below it, by their extents.
    fn near(&self, corners: &[P3; 3], normal: P3, reach: f64, lift: f64) -> Vec<u32> {
        let Some(tree) = &self.tree else { return Vec::new() };
        let centre: P3 = std::array::from_fn(|i| (0.0 + corners[0][i] + corners[1][i] + corners[2][i]) / 3.0);
        let radius = corners.iter().map(|&corner| np_norm(np_sub(corner, centre))).fold(0.0, f64::max);
        // A cover further from the centre than this is outside the prism.
        let radius = power(power(radius, 2.0) + power(reach.max(lift), 2.0), 0.5);
        let centre = narrow(centre);
        if !tree.is_near(centre, radius) {
            return Vec::new();
        }
        let side = np_sub(corners[1], corners[0]);
        let axes = [side, np_cross(normal, side), normal];
        let extents = |corners: &[P3; 3]| {
            let own = corners.map(|corner| axes.map(|axis| np_dot(corner, axis)));
            let of = |pick: fn(f64, f64) -> f64| -> P3 { std::array::from_fn(|i| pick(pick(own[0][i], own[1][i]), own[2][i])) };
            (of(f64::min), of(f64::max))
        };
        let (mut low, mut high) = extents(corners);
        low[2] -= reach;
        high[2] += lift;
        let mut rows = tree.within(centre, radius);
        rows.retain(|&row| {
            let cover = &self.triangles[row as usize];
            let (from, to) = extents(&cover.points);
            np_dot(cover.normal, normal) > 0.0 && (0..3).all(|i| from[i] <= high[i] && to[i] >= low[i])
        });
        rows
    }

    /// Whether a material of a cover slot is a cover here, with its map.
    fn as_cover(&self, material: u32) -> Option<(Cover, Option<Arc<AlphaMap>>)> {
        let cover = self.cover(material)?;
        let map = if cover == Cover::Light { None } else { self.scene.map_of(material) };
        let is_cover = match cover {
            Cover::Light | Cover::Marking => true,
            Cover::Decal { glows } => map.as_ref().is_some_and(|map| glows || map.is_marking()),
        };
        is_cover.then_some((cover, map))
    }

    /// `_gaps` for each of `points`.
    fn gaps(&self, number: u32, points: &[P3], relief: &Relief, lift: f64) -> Vec<Gaps> {
        let none = f64::INFINITY;
        let mut out = vec![Gaps { own_light: none, other_light: none, glow_decal: none, paint: none }; points.len()];
        let mut known: FxHashMap<u32, Option<(Cover, Option<Arc<AlphaMap>>)>> = FxHashMap::default();
        for &row in &relief.near {
            let triangle = &self.triangles[row as usize];
            let Some((cover, map)) = known.entry(triangle.material).or_insert_with(|| self.as_cover(triangle.material)) else {
                continue;
            };
            let [a, b, c] = triangle.points;
            let (side, last) = (np_sub(b, a), np_sub(c, a));
            let plane = np_cross(side, last);
            let area = np_dot(plane, plane);
            let slope = np_dot(plane, relief.normal);
            let least = if *cover == Cover::Light { SAME_PLANE - lift } else { SAME_PLANE };
            for (point, gaps) in points.iter().zip(&mut out) {
                let offset = np_sub(*point, a);
                let gap = np_dot(offset, plane) / slope;
                let hit: P3 = std::array::from_fn(|i| offset[i] - gap * relief.normal[i]);
                let gap = gap - triangle.lift; // where it is drawn
                let second = np_dot(np_cross(hit, last), plane) / area;
                let third = np_dot(np_cross(side, hit), plane) / area;
                let weights = [1.0 - second - third, second, third];
                if !(weights.iter().all(|&weight| weight >= -1e-9) && gap > least && gap <= relief.reach) {
                    continue;
                }
                if let Some(map) = map
                    && map.at(row_times(weights, &triangle.uvs)) < COVERING_ALPHA as f32
                {
                    continue;
                }
                let nearest = match cover {
                    Cover::Light if triangle.object == number => &mut gaps.own_light,
                    Cover::Light => &mut gaps.other_light,
                    Cover::Decal { glows: true } => &mut gaps.glow_decal,
                    Cover::Decal { glows: false } | Cover::Marking => &mut gaps.paint,
                };
                *nearest = nearest.min(gap);
            }
        }
        out
    }

    /// The relief faces (of `decals`: face -> decal material) of each stamp of object `number` that has
    /// a face of `over` and would hide a cover, and each face of `over` that would close a hole.
    pub(super) fn hidden_faces(
        &self,
        number: u32,
        decals: &BTreeMap<u32, u32>,
        over: &BTreeMap<u32, (u32, u32)>,
        hosts: &HostTree,
    ) -> BTreeSet<u32> {
        let part = &self.parts[number as usize];
        let geometry = Geometry::new(self.scene, part).expect("the layers were read before");
        let lift = part.lift();
        let largest_lift = LARGEST_DECAL_LIFT * part.place.scale;
        let mounted = mounted_on(self.parts.iter().map(|part| &part.object.items[..]), &part.object.items);
        let hidden = stamps(part, decals, &geometry)
            .into_par_iter()
            .filter(|stamp| stamp.iter().any(|face| over.contains_key(face)))
            .map(|stamp| {
                self.hidden_of_stamp(number, &stamp, decals[&stamp[0]], &geometry, over, hosts, (lift, largest_lift, &mounted))
            })
            .collect::<Vec<_>>();
        hidden.into_iter().flatten().collect()
    }

    /// The work of [`Self::hidden_faces`] for one stamp, of one decal material.
    #[allow(clippy::too_many_arguments)]
    fn hidden_of_stamp(
        &self,
        number: u32,
        stamp: &[u32],
        decal: u32,
        geometry: &Geometry,
        over: &BTreeMap<u32, (u32, u32)>,
        hosts: &HostTree,
        (lift, largest_lift, mounted): (f64, f64, &BTreeSet<u32>),
    ) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        let part = &self.parts[number as usize];
        let source_size = part.source_sizes();
        let of_stamp: Vec<(u32, usize)> = stamp
            .iter()
            .flat_map(|&face| {
                let corners = part.face_corners(face);
                let first = corners.start - 2 * face as usize;
                (first..first + corners.len() - 2).map(move |triangle| (face, triangle))
            })
            .collect();
        let triangles: Vec<Relief> = of_stamp
            .into_par_iter()
            .filter_map(|(face, triangle)| {
                let (corners, area) = (geometry.points[triangle], np_norm(geometry.normals[triangle]));
                if area <= 0.0 {
                    return None;
                }
                let normal = geometry.normals[triangle].map(|c| c / area);
                let source = part.place.scale * source_size(face);
                let reach = corners.iter().map(|&corner| np_norm(np_sub(corner, corners[0]))).fold(source, f64::max);
                let near = self.near(&corners, normal, reach, lift);
                Some(Relief { face, corners, uvs: geometry.uvs[triangle], area, normal, reach, near })
            })
            .collect();
        // How far under a point its host is, with the object and the material of the host.
        let hosts_over = |relief: &Relief| hosts.over(relief.corners.map(narrow), narrow(relief.normal), relief.reach, lift);
        let host_of = |surface: Option<Surface>| {
            surface.map_or((f64::INFINITY, None), |surface| {
                let owner = hosts.owner(surface);
                (surface.depth, Some((owner.object, self.parts[owner.object as usize].material_of(owner.slot))))
            })
        };
        let is_deep = triangles.par_iter().filter(|relief| over.contains_key(&relief.face)).any(|relief| {
            let [a, b, c] = relief.corners;
            let centre: P3 = std::array::from_fn(|i| (0.0 + a[i] + b[i] + c[i]) / 3.0);
            let (depth, host) = host_of(hosts.top_host(narrow(centre), narrow(relief.normal), relief.reach, lift));
            largest_lift < depth && host.is_some_and(|(object, _)| mounted.contains(&object))
        });
        if !is_deep && triangles.iter().all(|relief| relief.near.is_empty()) {
            return out;
        }
        // The alpha of the relief at the grid of each triangle.
        let map = self.scene.map_of(decal);
        let alphas: Option<Vec<Vec<f32>>> = map.as_ref().map(|map| {
            triangles.par_iter().map(|relief| GRID.iter().map(|&weights| map.at(row_times(weights, &relief.uvs))).collect()).collect()
        });
        let strongest = alphas.iter().flatten().flatten().copied().fold(0.0f32, f32::max);
        let shows = COVERING_ALPHA.min(0.5 * f64::from(strongest)) as f32;
        if alphas.is_some() && shows == 0.0 {
            return out; // a clear stamp draws nothing
        }
        let alpha_at = |triangle: usize, sample: usize| alphas.as_ref().map(|alphas| alphas[triangle][sample]);
        if is_deep {
            let samples: Vec<Vec<Sample>> = triangles
                .par_iter()
                .enumerate()
                .map(|(place, relief)| {
                    let surfaces = hosts_over(relief);
                    let shown = (0..GRID.len()).filter(|&sample| alpha_at(place, sample).is_none_or(|alpha| alpha >= shows));
                    shown
                        .map(|sample| {
                            let point = row_times(GRID[sample], &relief.corners);
                            let (depth, host) = host_of(surfaces.top_host(narrow(point)));
                            Sample { face: relief.face, area: relief.area, depth, host }
                        })
                        .collect()
                })
                .collect();
            let closing = hole_faces(samples.into_iter().flatten(), mounted, lift, largest_lift, MIN_HIDDEN_SHARE);
            out.extend(closing.into_iter().filter(|face| over.contains_key(face)));
        }
        // The samples of a triangle that are covered and hidden: for the lights, the paint, and either of
        // them under strong relief.
        let count_of = |(place, relief): (usize, &Relief)| {
            let samples: Vec<(P3, bool, bool)> = GRID
                .iter()
                .enumerate()
                .filter_map(|(sample, &weights)| {
                    let point = || row_times(weights, &relief.corners);
                    match alpha_at(place, sample) {
                        None => Some((point(), true, true)),
                        Some(alpha) if alpha > 0.0 => Some((point(), alpha >= shows, alpha >= COVERING_ALPHA as f32)),
                        Some(_) => None,
                    }
                })
                .collect();
            let count = |is_counted: fn(&(P3, bool, bool)) -> bool| samples.iter().filter(|s| is_counted(s)).count();
            let covered = [samples.len(), count(|sample| sample.1), count(|sample| sample.2)];
            let mut hidden = [0; 3];
            if relief.near.is_empty() || samples.is_empty() {
                return (covered, hidden);
            }
            let own_margin = if over.contains_key(&relief.face) { SAME_SURFACE } else { -SAME_SURFACE };
            let surfaces = hosts_over(relief);
            let points: Vec<P3> = samples.iter().map(|sample| sample.0).collect();
            for (gaps, &(point, is_shown, is_strong)) in self.gaps(number, &points, relief, lift).iter().zip(&samples) {
                if gaps.own_light.min(gaps.other_light).min(gaps.glow_decal).min(gaps.paint) == f64::INFINITY {
                    continue;
                }
                let (depth, _) = host_of(surfaces.top_host(narrow(point)));
                let under = depth + if depth < 0.0 { lift } else { MIN_DECAL_LIFT };
                let is_light =
                    gaps.own_light < depth + own_margin || gaps.other_light < depth + SAME_SURFACE || gaps.glow_decal < under;
                let is_painted = gaps.paint < under;
                hidden[0] += usize::from(is_light);
                hidden[1] += usize::from(is_painted && is_shown);
                hidden[2] += usize::from((is_light || is_painted) && is_strong);
            }
            (covered, hidden)
        };
        let counts: Vec<([usize; 3], [usize; 3])> = triangles.par_iter().enumerate().map(count_of).collect();
        // The sums in the order of that file, which adds the area of a hidden sample each time.
        let (mut covered, mut hidden) = ([0.0f64; 3], [0.0f64; 3]);
        for (relief, (of_covered, of_hidden)) in triangles.iter().zip(counts) {
            for kind in 0..3 {
                covered[kind] += relief.area * of_covered[kind] as f64;
                for _ in 0..of_hidden[kind] {
                    hidden[kind] += relief.area;
                }
            }
        }
        if hidden.iter().zip(covered).any(|(&hidden, covered)| hidden > 0.0 && hidden >= MIN_HIDDEN_SHARE * covered) {
            out.extend(stamp);
        }
        out
    }
}

/// The faces of each stamp: faces of one decal that share a corner (position and UV).
fn stamps(part: &Part, decals: &BTreeMap<u32, u32>, geometry: &Geometry) -> Vec<Vec<u32>> {
    let faces: Vec<u32> = decals.keys().copied().collect();
    let mut parent: Vec<usize> = (0..faces.len()).collect();
    fn root(parent: &mut [usize], mut place: usize) -> usize {
        while parent[place] != place {
            parent[place] = parent[parent[place]];
            place = parent[place];
        }
        place
    }
    // A zero of either sign is one value.
    let step = |value: f64| ((value * KEY_STEPS).round_ties_even() + 0.0).to_bits();
    let mut first: FxHashMap<(u32, [u64; 5]), usize> = FxHashMap::default();
    for (place, face) in faces.iter().enumerate() {
        let corners = part.face_corners(*face);
        let from = corners.start - 2 * *face as usize;
        for triangle in from..from + corners.len() - 2 {
            for (point, uv) in geometry.points[triangle].iter().zip(&geometry.uvs[triangle]) {
                let key = (decals[face], [point[0], point[1], point[2], uv[0], uv[1]].map(step));
                let other = *first.entry(key).or_insert(place);
                let other = root(&mut parent, other);
                let own = root(&mut parent, place);
                parent[own] = other;
            }
        }
    }
    let mut out: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for (place, &face) in faces.iter().enumerate() {
        out.entry(root(&mut parent, place)).or_default().push(face);
    }
    out.into_values().collect()
}
