//! Cuts relief decal faces along the host border of another object under them: a port of the
//! add-on's `relief_pom_host_foreign_cut.py` at the tag `last-material-builder`, where the rules
//! are written.
//!
//! [`Borders`] is the host border of one object in the world. [`cut_at_foreign_borders`] cuts
//! the faces of one object along the chains of those borders that cross them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::Across;
use super::arithmetic::{
    P3, V3, cross, dot, length, narrow, normalized, np_norm, orthogonal, power,
    scale, sub, wide,
};
use super::cut_path::{BoundaryPoint, Run, border_chains, cut_runs, fold_back_tracks};
use super::part::{Part, Shape, all_edges, corner_mesh};
use crate::blender_bmesh::{BMesh, Layer};
use crate::blender_bvh::BlenderBvh;
use crate::blender_mesh::polyfill;
use crate::custom_normals::{CUSTOM_NORMAL_ATTRIBUTE, encode_corner_normals};

/// A chain point nearer than this to the boundary of a decal face counts as on it, relative to
/// the size of the face.
const ON_PLANE: f64 = 1e-4;
/// The relative step of a float32 value: a cut corner is rounded by up to half of it (WOR-2522).
const FLOAT32_STEP: f64 = 1.0 / 8_388_608.0;

/// The host border of one object, in the world.
#[derive(PartialEq)]
pub(super) struct Borders {
    points: Vec<P3>,
    /// Two point numbers for each border edge.
    edges: Vec<[usize; 2]>,
    /// The unit host normal of each edge.
    normals: Vec<P3>,
    /// The edges joined to chains of point numbers.
    chains: Vec<Vec<usize>>,
    /// The chain of each edge (smaller point number first).
    chain_of: FxHashMap<[usize; 2], usize>,
}

impl Borders {
    /// `_borders`: an edge with one host face, or with host faces in different slots. Vertices at one
    /// position are one.
    pub(super) fn new(part: &Part, slots: &[bool]) -> Result<Self, String> {
        let shape = &part.shape;
        let positions = &shape.mesh.arrays.positions;
        let hosts: Vec<u32> =
            (0..part.face_count()).filter(|&face| slots.get(part.slot_of(face) as usize) == Some(&true)).collect();
        // `np.unique` numbers the positions in their order, x first.
        let mut verts: Vec<u32> = hosts.iter().flat_map(|&face| part.face_verts(face)).copied().collect();
        verts.sort_unstable();
        verts.dedup();
        // Zeros of both signs are one position.
        let order = |a: &u32, b: &u32| {
            let (a, b) = (positions[*a as usize].map(|c| c + 0.0), positions[*b as usize].map(|c| c + 0.0));
            a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2]))
        };
        verts.sort_by(order);
        let mut welded: Vec<u32> = Vec::new();
        let mut weld = vec![0u32; positions.len()];
        for &vert in &verts {
            if welded.last().is_none_or(|last| order(last, &vert).is_ne()) {
                welded.push(vert);
            }
            weld[vert as usize] = welded.len() as u32 - 1;
        }
        let mut sides: Vec<([u32; 2], u32)> = Vec::new();
        for &face in &hosts {
            let verts = part.face_verts(face);
            for (i, &vert) in verts.iter().enumerate() {
                let (a, b) = (weld[vert as usize], weld[verts[(i + 1) % verts.len()] as usize]);
                if a != b {
                    sides.push(([a.min(b), a.max(b)], face));
                }
            }
        }
        sides.sort_by_key(|(edge, _)| *edge); // stable: the normals are summed in face order
        let face_normals = if sides.is_empty() { Vec::new() } else { shape.face_normals()? };
        let (mut edges, mut normals) = (Vec::new(), Vec::new());
        for group in sides.chunk_by(|a, b| a.0 == b.0) {
            let mut sum = [0.0f64; 3];
            for (_, face) in group {
                let normal = wide(face_normals[*face as usize]);
                sum = std::array::from_fn(|i| sum[i] + normal[i]);
            }
            let normal = part.place.normal(sum);
            let norm = np_norm(normal);
            let is_border = group.len() == 1 || group.iter().any(|(_, face)| part.slot_of(*face) != part.slot_of(group[0].1));
            if is_border && norm > 0.0 {
                edges.push(group[0].0.map(|point| point as usize));
                normals.push(normal.map(|c| c / norm));
            }
        }
        let mut used: Vec<usize> = edges.iter().flatten().copied().collect();
        used.sort_unstable();
        used.dedup();
        let edges: Vec<[usize; 2]> =
            edges.into_iter().map(|edge| edge.map(|point| used.binary_search(&point).expect("a used point"))).collect();
        let chains = border_chains(&edges);
        let mut chain_of = FxHashMap::default();
        for (number, chain) in chains.iter().enumerate() {
            for pair in chain.windows(2) {
                chain_of.insert([pair[0].min(pair[1]), pair[0].max(pair[1])], number);
            }
        }
        let points = used.iter().map(|&point| part.place.point(wide(positions[welded[point] as usize]))).collect();
        Ok(Self { points, edges, normals, chains, chain_of })
    }

    /// Whether a cut along the other border is the same to the last bit. For `==` the zeros of both
    /// signs are one, but a cut can store either. `chain_of` comes from `chains`.
    pub(super) fn has_same_bits(&self, other: &Self) -> bool {
        let same = |a: &[P3], b: &[P3]| {
            a.len() == b.len() && a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| a.to_bits() == b.to_bits())
        };
        self.edges == other.edges
            && self.chains == other.chains
            && same(&self.points, &other.points)
            && same(&self.normals, &other.normals)
    }
}

/// The corners of a face now.
fn face_points(bm: &BMesh, face: u32) -> Vec<V3> {
    bm.face_verts(face).into_iter().map(|vert| bm.vert_position(vert)).collect()
}

/// `_face_size`: the largest distance between two corners.
fn face_size(corners: &[V3]) -> f64 {
    corners.iter().flat_map(|&a| corners.iter().map(move |&b| length(sub(a, b)))).fold(0.0, f64::max)
}

/// How near to the boundary of the face a chain point counts as on it, never finer than the
/// rounding of the stored corners (WOR-2522).
fn boundary_tolerance(corners: &[V3], size: f64) -> f64 {
    let largest = corners.iter().map(|&corner| super::arithmetic::largest(corner)).fold(0.0, f64::max);
    (ON_PLANE * size).max(power(3.0, 0.5) * FLOAT32_STEP * largest)
}

/// `_near`: position in `faces` -> the border edges whose wall meets the face. Each border edge
/// stands as a wall on the host surface, `height` to each side.
fn near_edges(faces: &[Vec<V3>], points: &[P3], edges: &[[usize; 2]], normals: &[P3], height: f64) -> BTreeMap<u32, BTreeSet<usize>> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in faces.iter().flatten() {
        for i in 0..3 {
            low[i] = low[i].min(f64::from(corner[i]));
            high[i] = high[i].max(f64::from(corner[i]));
        }
    }
    let (low, high) = (low.map(|c| c - height), high.map(|c| c + height));
    let (mut walls, mut triangles, mut rows) = (Vec::new(), Vec::new(), Vec::new());
    for (row, &[a, b]) in edges.iter().enumerate() {
        let (start, end) = (points[a], points[b]);
        if !(0..3).all(|i| start[i].max(end[i]) >= low[i] && start[i].min(end[i]) <= high[i]) {
            continue;
        }
        let rise = normals[row].map(|c| c * height);
        let first = walls.len() as u32;
        let (up, down) = (|p: P3| narrow(std::array::from_fn(|i| p[i] + rise[i])), |p: P3| narrow(std::array::from_fn(|i| p[i] - rise[i])));
        walls.extend([down(start), down(end), up(end), up(start)]);
        triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
        rows.push(row);
    }
    let mut near: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
    if rows.is_empty() {
        return near;
    }
    let tree = BlenderBvh::from_triangles(walls, triangles);
    let mut polygons = Vec::with_capacity(faces.len());
    let mut first = 0;
    for face in faces {
        polygons.push((first..first + face.len() as u32).collect::<Vec<u32>>());
        first += face.len() as u32;
    }
    let decals = BlenderBvh::from_polygons(faces.concat(), &polygons, polyfill);
    for (face, wall) in decals.overlap(&tree) {
        near.entry(face).or_default().insert(rows[wall as usize / 2]);
    }
    near
}

/// The corner of the face at a boundary point, or `None` when the edge must be split there.
fn corner_at(bm: &BMesh, verts: &[u32], at: &BoundaryPoint, eps: f64) -> Option<u32> {
    let (a, b) = (verts[at.edge], verts[(at.edge + 1) % verts.len()]);
    let length = length(sub(bm.vert_position(b), bm.vert_position(a)));
    if at.t * length <= eps {
        Some(a)
    } else if (1.0 - at.t) * length <= eps {
        Some(b)
    } else {
        None
    }
}

/// `_cut_along`: cut the face along one run. The new face, or `None` when it cannot be cut (an edge
/// can have a new vertex even then).
fn cut_along(bm: &mut BMesh, face: u32, run: &Run, chain: &[V3], eps: f64) -> Result<Option<u32>, String> {
    let (verts, edges) = (bm.face_verts(face), bm.face_edges(face));
    let ends = [&run.start, &run.end];
    let found = ends.map(|end| corner_at(bm, &verts, end, eps));
    let [va, vb] = if found == [None, None] && run.start.edge == run.end.edge {
        // Both on one edge: split at the far point first, then at the near one on the part left.
        let (near, far) = if ends[1].t < ends[0].t { (1, 0) } else { (0, 1) };
        let a = verts[ends[far].edge];
        let (_, far_vert) = bm.split_edge(edges[ends[far].edge], a, ends[far].t as f32)?;
        let part = bm
            .vert_edges(a)
            .into_iter()
            .find(|&edge| bm.edge_verts(edge).contains(&far_vert))
            .ok_or("relief hosts: a split edge is not at its vertex")?;
        let (_, near_vert) = bm.split_edge(part, a, (ends[near].t / ends[far].t) as f32)?;
        if near == 0 { [near_vert, far_vert] } else { [far_vert, near_vert] }
    } else {
        let mut out = [0; 2];
        for i in 0..2 {
            out[i] = match found[i] {
                Some(vert) => vert,
                None => bm.split_edge(edges[ends[i].edge], verts[ends[i].edge], ends[i].t as f32)?.1,
            };
        }
        out
    };
    let (normal, origin) = (bm.face_normal(face), bm.vert_position(bm.face_verts(face)[0]));
    let points: Vec<V3> = run
        .inner
        .iter()
        .map(|&k| sub(chain[k], scale(normal, dot(normal, sub(chain[k], origin)))))
        .collect();
    let are_neighbours =
        || bm.vert_edges(va).into_iter().any(|edge| bm.edge_verts(edge).contains(&vb) && bm.edge_faces(edge).contains(&face));
    if va == vb || (points.is_empty() && are_neighbours()) {
        return Ok(None);
    }
    bm.split_face(face, va, vb, &points).map(Some)
}

/// Whether the chain is within `reach` of the plane of the face at `at`, a point index plus the
/// part of the way to the next point.
fn is_within(heights: &[f64], at: f64, reach: f64) -> bool {
    let index = (at as usize).min(heights.len() - 1);
    let part = at - index as f64;
    let height = if part == 0.0 { heights[index] } else { heights[index] * (1.0 - part) + heights[index + 1] * part };
    height.abs() <= reach
}

/// `_cut_once`: cut the face along the first run of the chain that lies within `band` of its plane
/// where it crosses the face. The new face, or `None` when no run crosses it.
fn cut_once(bm: &mut BMesh, face: u32, chain: &[V3], band: f64) -> Result<Option<u32>, String> {
    let normal = bm.face_normal(face);
    if length(normal) == 0.0 {
        return Ok(None);
    }
    let corners = face_points(bm, face);
    let origin = corners[0];
    let u = normalized(orthogonal(normal));
    let v = cross(normal, u);
    let flat = |p: &V3| [dot(sub(*p, origin), u), dot(sub(*p, origin), v)];
    let polygon: Vec<[f64; 2]> = corners.iter().map(flat).collect();
    let eps = boundary_tolerance(&corners, face_size(&corners));
    let heights: Vec<f64> = chain.iter().map(|&p| dot(normal, sub(p, origin))).collect();
    let path: Vec<[f64; 2]> = chain.iter().map(flat).collect();
    for run in cut_runs(&polygon, &path, eps) {
        let places = run.span.into_iter().chain(run.inner.iter().map(|&k| k as f64));
        if places.into_iter().all(|at| is_within(&heights, at, band + eps))
            && let Some(other) = cut_along(bm, face, &run, chain, eps)?
        {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// `cut_at_foreign_borders`: cut the faces of `across` (faces of `part`) along the host borders of the
/// other objects under them. Returns the number of cuts, and the new shape when there is one.
/// `border_of` gives the border of another object.
pub(super) fn cut_at_foreign_borders(
    part: &Part,
    across: &BTreeMap<u32, Across>,
    border_of: &mut dyn FnMut(u32) -> Result<Arc<Borders>, String>,
) -> Result<Option<(Shape, usize)>, String> {
    let corners: BTreeMap<u32, Vec<V3>> = across
        .keys()
        .map(|&face| (face, part.face_verts(face).iter().map(|&vert| part.shape.position(vert)).collect()))
        .collect();
    // As high as `cut_once` accepts: with an even gap a wall of the bare band only touches the face.
    let height = across
        .iter()
        .map(|(face, across)| across.band + boundary_tolerance(&corners[face], face_size(&corners[face])))
        .fold(0.0, f64::max);

    // `_chains`: decal face -> the chains of the other objects whose wall meets it, in the space of `part`.
    let to_local = super::arithmetic::matrix_inverse(&part.object.matrix).ok_or("relief hosts: an object with a flat matrix")?;
    let to_local = super::arithmetic::Place::new(&to_local);
    let mut chains: BTreeMap<u32, VecDeque<Vec<V3>>> = BTreeMap::new();
    let others: BTreeSet<u32> = across.values().flat_map(|across| &across.others).copied().collect();
    for number in others {
        let border = border_of(number)?;
        let mine: Vec<u32> = across.iter().filter(|(_, across)| across.others.contains(&number)).map(|(face, _)| *face).collect();
        if border.edges.is_empty() {
            continue;
        }
        let points: Vec<P3> = border.points.iter().map(|&point| to_local.point(point)).collect();
        let normals: Vec<P3> = border
            .normals
            .iter()
            .map(|&normal| {
                let normal = to_local.normal(normal);
                let norm = np_norm(normal);
                normal.map(|c| c / norm)
            })
            .collect();
        let faces: Vec<Vec<V3>> = mine.iter().map(|face| corners[face].clone()).collect();
        for (position, rows) in near_edges(&faces, &points, &border.edges, &normals, height) {
            let found: BTreeSet<usize> = rows.iter().map(|&row| border.chain_of[&border.edges[row]]).collect();
            chains.entry(mine[position as usize]).or_default().extend(
                found.into_iter().map(|chain| fold_back_tracks(border.chains[chain].iter().map(|&point| narrow(points[point])))),
            );
        }
    }
    if chains.is_empty() {
        return Ok(None);
    }

    // The corner normals go through the cut as vectors: a mix of their stored form is no normal (WOR-2488).
    let mut arrays = part.shape.mesh.arrays.clone();
    let normals = part.shape.corner_normals()?;
    let has_normals = normals.is_some();
    arrays.corner_layers.extend(normals.map(Layer::Float3));
    let mut bm = BMesh::from_mesh(&arrays)?;
    let mut cuts = 0;
    for (face, mut pending) in chains {
        let band = across[&face].band;
        let mut parts = vec![face];
        'chains: while let Some(chain) = pending.front() {
            for place in 0..parts.len() {
                if let Some(other) = cut_once(&mut bm, parts[place], chain, band)? {
                    let part = parts.remove(place);
                    parts.extend([part, other]);
                    cuts += 1;
                    continue 'chains;
                }
            }
            pending.pop_front();
        }
    }
    if cuts == 0 {
        return Ok(None);
    }
    let mut mesh = (*part.shape.mesh).clone();
    mesh.arrays = bm.to_mesh();
    if has_normals {
        let Some(Layer::Float3(vectors)) = mesh.arrays.corner_layers.pop() else { unreachable!("the layer added above") };
        let vectors: Vec<V3> = vectors.into_iter().map(normalized).collect();
        let place = mesh.corner_names.iter().position(|name| name == CUSTOM_NORMAL_ATTRIBUTE);
        let Some(Layer::Short2(stored)) = place.map(|place| &mut mesh.arrays.corner_layers[place]) else {
            unreachable!("the normals came from this layer")
        };
        let stored_before = std::mem::take(stored);
        let encoded =
            encode_corner_normals(&corner_mesh(&mesh.arrays, &all_edges(&mesh.arrays)), Some(&stored_before), &vectors)?;
        mesh.arrays.sharp_edge = encoded.sharp_edges;
        mesh.arrays.corner_layers[place.expect("found above")] = Layer::Short2(encoded.data);
    }
    Ok(Some((Shape::new(Arc::new(mesh))?, cuts)))
}
