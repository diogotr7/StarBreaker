//! The decal host split's border cut (`docs/decomposed-export-contract.md`,
//! "Decal host split"; WOR-2488). In this file "the old cut" is the one with `bmesh` that the
//! add-on once did.
//!
//! In the game a mesh decal blends per pixel over the G-buffer of the surface
//! under it, so where a POM decal face lies across the line between two host
//! materials each side shows its own host. One decal face binds to one host
//! (`decal_host::plan_split`), so a face across such a line is cut first, along
//! the line, and each part binds on its own.
//!
//! - [`split_decal_faces_at_host_borders`]: cuts the POM decal faces of a mesh
//!   along the host borders under them and re-triangulates the cut faces; the
//!   other triangles keep their order and the submesh ranges grow with their
//!   faces. Returns the part of each triangle (the polygon it was written
//!   from; `decal_host::plan_split` binds a part as one, WOR-2531) when a face
//!   was cut, else `None`. The `.blend` writers write each part back as one
//!   polygon (`polygons`, WOR-2582), so a needle triangle of a part never
//!   reaches Blender; the GLB keeps the triangles. When the asset is written as one object per node
//!   (`node_objects`), each node keeps its own space, so the faces of each
//!   node are cut only along the borders of that node's hosts (WOR-2550); a
//!   flat asset (an interior CGF baked to world space, a mesh without NMC
//!   nodes) is cut as one. Idempotent: a
//!   border that runs along a face boundary (an earlier cut) does not cut it
//!   again.
//!   A light inside one face, which no run crosses, is cut out too: the face is
//!   first cut in two through the light (WOR-3643). A light that blends (a glow
//!   card) is no host, but its border cuts too: the part of a relief over a light is drawn clear,
//!   and the relief beside it stays (WOR-3725).
//! - [`cut_decal_faces`]: the same on polygon faces (used by the tests with polygon input).
//!
//! A host border is a host edge with one host face, or with host faces of
//! different materials. Edges are matched by position: the exporter's meshes
//! hold a copy of a vertex for each side of a UV or normal seam, and a match by vertex index, as in
//! the old cut, takes every such seam for a border; on a ship hull that is most of the host edges,
//! and each one cuts. Border edges join into chains (`decal_host_cut_path`). A chain may cross a
//! decal face when one of its edges meets the face's bounding box grown by the face size: the cut
//! uses only chain points within the face size of the face plane, so an edge that crosses the face
//! there passes within that box. The face size is the face's diameter (`face_diameter`), not
//! `face_size` (the largest distance from the first corner): with that, the band changed with the
//! corner order of each cut part (WOR-2548). The old cut tested walls (each edge raised and lowered
//! along the host normal by the largest decal face size of the mesh) against the face; one large
//! decal face made those walls tall for every face, which on a ship hull (about 10^5 decal faces)
//! did not end. This set holds every chain that can cut the face, and `cut_runs` decides each.
//! Every chain stops at a junction of three or more border edges, so a junction inside a face ends
//! each chain there and none cuts; the face also tries the paths through each junction in that same
//! box (`junction_paths`, WOR-2537), after the chains. A cut vertex on an edge blends the two edge
//! ends; a cut vertex inside a face blends the corners of the part's triangle that holds it
//! (`decal_host_polygon::blend_vertex`), so the decal keeps its own UVs and its authored normals.
//!
//! Unlike in the old cut, a run that would not cut (its ends at one corner, or at the two ends of
//! one edge with no corner between) is refused before any edge is split, so no stray vertex is left
//! on the face.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::decal_host::{face_roles, face_values, plane_barycentric, SlotRole};
use super::decal_host_cut_path::{border_chains, cut_runs, fold_back_tracks, junction_paths, line_through, Run};
use super::decal_host_polygon::{
    add, blend_vertex, dot, face_diameter, face_size, length, newell_normal, plane_basis, scale, sub, triangulate,
    Vec3,
};
use super::decal_paint::is_light;
use super::nearest_triangle::TriangleTree;
use crate::mtl::MtlFile;
use crate::types::Mesh;

/// The part of the border cut that a triangle belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CutPart {
    pub id: u32,
    /// The size of the face that it was cut from; 0 when that face was not cut (`SOURCE_SIZE_LAYER`).
    pub source_size: f32,
}

/// A chain point nearer than this to a decal face's boundary counts as on it,
/// relative to the face size (so a second run does not cut slivers along the first cut).
const ON_PLANE: f64 = 1e-4;

/// Relative step of a float32 value: a stored cut corner is rounded by up to
/// half a step on each axis, so it lies up to sqrt(3)/2 of a step (of the
/// largest coordinate) off the chain line it was cut on (WOR-2522).
const FLOAT32_STEP: f64 = 1.0 / (1u64 << 23) as f64;

/// Cut the POM decal faces of `mesh` along the host borders under them and
/// write the triangles back; return the part of each triangle, or `None` when
/// nothing was cut (each triangle is its own part). `node_objects`: the asset
/// is written as one object per NMC node, each in its node's own space.
pub(crate) fn split_decal_faces_at_host_borders(
    mesh: &mut Mesh,
    materials: &Option<MtlFile>,
    node_objects: bool,
) -> Option<Vec<CutPart>> {
    let roles = face_roles(mesh, materials);
    let with_role = |role| (0..roles.len()).filter(|&face| roles[face] == role).collect::<Vec<_>>();
    // The surfaces whose borders cut: the hosts, and the lights that blend.
    let lights = face_values(mesh, materials, false, |sub| is_light(sub) && !sub.is_decal());
    let decal = with_role(SlotRole::PomDecal);
    let host = (0..roles.len()).filter(|&face| roles[face] == SlotRole::Host || lights[face]).collect::<Vec<_>>();
    if decal.is_empty() || host.is_empty() {
        return None;
    }
    let mut face_material = vec![u32::MAX; roles.len()];
    for submesh in &mesh.submeshes {
        let start = (submesh.first_index / 3) as usize;
        let end = (start + (submesh.num_indices / 3) as usize).min(roles.len());
        face_material[start..end].fill(submesh.material_id);
    }
    let mut faces = mesh.indices.chunks_exact(3).map(<[u32]>::to_vec).collect::<Vec<_>>();
    let mut parent = (0..faces.len()).collect::<Vec<_>>();
    // Each node object is cut on its own: its positions are in its own space (WOR-2550).
    let nodes = if node_objects { face_nodes(mesh) } else { vec![0; roles.len()] };
    let mut cuts = 0;
    for node in decal.iter().map(|&face| nodes[face]).collect::<BTreeSet<_>>() {
        let of_node = |set: &[usize]| set.iter().copied().filter(|&face| nodes[face] == node).collect::<Vec<_>>();
        cuts += cut_decal_faces(mesh, &mut faces, &mut parent, &of_node(&decal), &of_node(&host), &face_material, &lights);
    }
    (cuts > 0).then(|| write_triangles(mesh, &faces, &parent))
}

/// The node of each face (its submesh's `node_parent_index`).
pub(super) fn face_nodes(mesh: &Mesh) -> Vec<u16> {
    let faces = mesh.indices.len() / 3;
    let mut nodes = vec![0; faces];
    for submesh in &mesh.submeshes {
        let start = (submesh.first_index / 3) as usize;
        let end = (start + (submesh.num_indices / 3) as usize).min(faces);
        nodes[start.min(end)..end].fill(submesh.node_parent_index);
    }
    nodes
}

/// Cut the polygon faces `decal` along the borders of the polygon faces `host`
/// (material `face_material[face]`; `lights[face]`: it is a light). A new part is appended to `faces` with its
/// original face in `parent`; new vertices are appended to `mesh` (only its
/// vertex data is read and grown, not its indices). Returns the number of cuts.
pub(super) fn cut_decal_faces(
    mesh: &mut Mesh,
    faces: &mut Vec<Vec<u32>>,
    parent: &mut Vec<usize>,
    decal: &[usize],
    host: &[usize],
    face_material: &[u32],
    lights: &[bool],
) -> usize {
    if decal.is_empty() || host.is_empty() {
        return 0;
    }
    let position = |mesh: &Mesh, vertex: u32| mesh.positions[vertex as usize].map(f64::from);
    let borders = host_borders(mesh, faces, host, face_material);
    if borders.is_empty() {
        return 0;
    }
    let chains = border_chains(&borders);
    let mut chain_of_edge = HashMap::new();
    for (index, chain) in chains.iter().enumerate() {
        for pair in chain.windows(2) {
            chain_of_edge.insert((pair[0].min(pair[1]), pair[0].max(pair[1])), index);
        }
    }
    let chain_of = borders.iter().map(|&(a, b)| chain_of_edge[&(a.min(b), a.max(b))]).collect::<Vec<_>>();
    // The junction paths come after the chains, so a face tries them last.
    let junctions = junction_paths(&chains);
    let chain_points = chains
        .iter()
        .chain(junctions.iter().map(|(_, path)| path))
        .map(|chain| fold_back_tracks(&chain.iter().map(|&v| position(mesh, v)).collect::<Vec<_>>()))
        .collect::<Vec<_>>();
    // The closed borders of the lights: a face that holds one is cut through it (WOR-3643).
    let light_corners = host
        .iter()
        .filter(|&&face| lights.get(face) == Some(&true))
        .flat_map(|&face| faces[face].iter().map(|&v| position(mesh, v).map(f64::to_bits)))
        .collect::<HashSet<_>>();
    let is_loop = |points: &[Vec3]| {
        points.len() > 3 && points.first() == points.last() && points.iter().all(|p| light_corners.contains(&p.map(f64::to_bits)))
    };
    let light_loops = chain_points.iter().map(|points| is_loop(points)).collect::<Vec<_>>();

    let mut decal = decal.to_vec();
    decal.sort_unstable();
    // A border edge as a flat triangle, so the tree holds its bounding box; a junction as a point.
    let edges = TriangleTree::new(borders.iter().map(|&(a, b)| [position(mesh, a), position(mesh, b), position(mesh, b)]).collect());
    let points = TriangleTree::new(junctions.iter().map(|&(v, _)| [position(mesh, v); 3]).collect());
    let near = decal
        .iter()
        .map(|&face| {
            let points_of_face = faces[face].iter().map(|&v| position(mesh, v)).collect::<Vec<_>>();
            let size = face_diameter(&points_of_face);
            let min = [0, 1, 2].map(|axis| points_of_face.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min) - size);
            let max = [0, 1, 2].map(|axis| points_of_face.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max) + size);
            let mut near = edges.overlapping(min, max).into_iter().map(|edge| chain_of[edge]).collect::<BTreeSet<_>>();
            near.extend(points.overlapping(min, max).into_iter().map(|junction| chains.len() + junction));
            near
        })
        .collect::<Vec<_>>();
    let mut cutter = Cutter::new(mesh, faces, parent, &decal);
    let mut cuts = 0;
    for (index, &face) in decal.iter().enumerate() {
        let mut parts = vec![face];
        let mut pending = near[index].iter().copied().collect::<VecDeque<_>>();
        while let Some(&chain) = pending.front() {
            let cut = parts.iter().enumerate().find_map(|(i, &part)| {
                cutter.cut_once(part, &chain_points[chain]).map(|other| (i, other))
            });
            let through = |cutter: &mut Cutter| {
                parts.iter().enumerate().find_map(|(i, &part)| {
                    let line = cutter.line_through_loop(part, &chain_points[chain])?;
                    cutter.cut_once(part, &line).map(|other| (i, other))
                })
            };
            let cut = cut.or_else(|| light_loops[chain].then(|| through(&mut cutter)).flatten());
            match cut {
                Some((i, other)) => {
                    let part = parts.remove(i);
                    parts.extend([part, other]);
                    cuts += 1;
                }
                None => {
                    pending.pop_front();
                }
            }
        }
    }
    cuts
}

/// (start vertex, end vertex) of each host border edge, in first-seen order
/// over the host faces. Edges are matched by position, not vertex index: the
/// exporter's meshes split a vertex into copies at UV and normal seams, and a
/// seam inside one host material is no border (on the Aurora Mk2 nose about
/// 84% of the index borders are such seams). A border edge names the first
/// host vertex at each end position. An edge whose host faces' normals sum to
/// zero (two faces back to back) is no border.
fn host_borders(mesh: &Mesh, faces: &[Vec<u32>], host: &[usize], face_material: &[u32]) -> Vec<(u32, u32)> {
    // The first host vertex at each position stands for every copy there.
    let mut first_at: HashMap<[u32; 3], u32> = HashMap::new();
    let mut same = |v: u32| *first_at.entry(mesh.positions[v as usize].map(|c| (c + 0.0).to_bits())).or_insert(v);
    let mut order = Vec::new();
    let mut sides: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for &face in host {
        let poly = faces[face].iter().map(|&v| same(v)).collect::<Vec<_>>();
        for (i, &a) in poly.iter().enumerate() {
            let b = poly[(i + 1) % poly.len()];
            if a == b {
                continue;
            }
            sides
                .entry((a.min(b), a.max(b)))
                .or_insert_with(|| {
                    order.push((a, b));
                    Vec::new()
                })
                .push(face);
        }
    }
    let normal_of = |face: usize| {
        newell_normal(&faces[face].iter().map(|&v| mesh.positions[v as usize].map(f64::from)).collect::<Vec<_>>())
    };
    order
        .into_iter()
        .filter_map(|(a, b)| {
            let faces = &sides[&(a.min(b), a.max(b))];
            if faces.len() > 1 && faces.iter().all(|&face| face_material[face] == face_material[faces[0]]) {
                return None;
            }
            let normal = faces.iter().fold([0.0; 3], |sum, &face| add(sum, normal_of(face)));
            (length(normal) != 0.0).then_some((a, b))
        })
        .collect()
}

/// The polygon faces being cut, with the faces of each decal vertex (a vertex
/// list may hold faces that no longer use the vertex: each use checks).
struct Cutter<'a> {
    mesh: &'a mut Mesh,
    faces: &'a mut Vec<Vec<u32>>,
    parent: &'a mut Vec<usize>,
    faces_of: HashMap<u32, Vec<usize>>,
}

impl<'a> Cutter<'a> {
    fn new(mesh: &'a mut Mesh, faces: &'a mut Vec<Vec<u32>>, parent: &'a mut Vec<usize>, decal: &[usize]) -> Self {
        let mut faces_of: HashMap<u32, Vec<usize>> =
            decal.iter().flat_map(|&face| faces[face].iter().map(|&v| (v, Vec::new()))).collect();
        for (face, poly) in faces.iter().enumerate() {
            for v in poly {
                if let Some(list) = faces_of.get_mut(v) {
                    list.push(face);
                }
            }
        }
        Self { mesh, faces, parent, faces_of }
    }

    fn position(&self, vertex: u32) -> Vec3 {
        self.mesh.positions[vertex as usize].map(f64::from)
    }

    /// Cut face `part` along the first run of `chain` across it; return the new part.
    fn cut_once(&mut self, part: usize, chain: &[Vec3]) -> Option<usize> {
        let points = self.faces[part].iter().map(|&v| self.position(v)).collect::<Vec<_>>();
        let normal = newell_normal(&points);
        if length(normal) == 0.0 {
            return None;
        }
        let (origin, size) = (points[0], face_diameter(&points));
        let (u, v) = plane_basis(normal);
        let flat = |p: Vec3| [dot(sub(p, origin), u), dot(sub(p, origin), v)];
        let polygon = points.iter().map(|&p| flat(p)).collect::<Vec<_>>();
        let path = chain.iter().map(|&p| (dot(normal, sub(p, origin)).abs() <= size).then(|| flat(p))).collect::<Vec<_>>();
        let largest = points.iter().flatten().fold(0.0f64, |m, c| m.max(c.abs()));
        let eps = (ON_PLANE * size).max(3f64.sqrt() * FLOAT32_STEP * largest);
        cut_runs(&polygon, &path, eps)
            .iter()
            .find_map(|run| self.cut_along(part, run, chain, normal, origin, eps))
    }

    /// The ends of a line across face `part` through the closed border `chain`,
    /// when it lies in the face (`line_through`): no run of the chain cuts the
    /// face then, but one cuts each of the two parts the line leaves.
    fn line_through_loop(&self, part: usize, chain: &[Vec3]) -> Option<[Vec3; 2]> {
        let points = self.faces[part].iter().map(|&v| self.position(v)).collect::<Vec<_>>();
        let normal = newell_normal(&points);
        if length(normal) == 0.0 {
            return None;
        }
        let (origin, size) = (points[0], face_diameter(&points));
        if chain.iter().any(|&p| dot(normal, sub(p, origin)).abs() > size) {
            return None;
        }
        let (u, v) = plane_basis(normal);
        let flat = |p: Vec3| [dot(sub(p, origin), u), dot(sub(p, origin), v)];
        let polygon = points.iter().map(|&p| flat(p)).collect::<Vec<_>>();
        let path = chain.iter().map(|&p| flat(p)).collect::<Vec<_>>();
        let ends = line_through(&polygon, &path, ON_PLANE * size)?;
        Some(ends.map(|[x, y]| add(origin, add(scale(u, x), scale(v, y)))))
    }

    /// The face corner at a boundary point, or `None` when the edge must be split there.
    fn face_vertex(&self, poly: &[u32], edge: usize, t: f64, eps: f64) -> Option<u32> {
        let (a, b) = (poly[edge], poly[(edge + 1) % poly.len()]);
        let len = length(sub(self.position(b), self.position(a)));
        if t * len <= eps {
            Some(a)
        } else if (1.0 - t) * len <= eps {
            Some(b)
        } else {
            None
        }
    }

    /// Cut face `part` along one run; return the new part, or `None` (face untouched) when
    /// the run does not cut it.
    fn cut_along(&mut self, part: usize, run: &Run, chain: &[Vec3], normal: Vec3, origin: Vec3, eps: f64) -> Option<usize> {
        let poly = self.faces[part].clone();
        let n = poly.len();
        let ends = [run.start, run.end];
        let found = ends.map(|point| self.face_vertex(&poly, point.edge, point.t, eps));
        let edge_ends = |edge: usize| (poly[edge], poly[(edge + 1) % n]);
        let no_inner = run.inner.is_empty();
        let refused = match found {
            [Some(a), Some(b)] => a == b || (no_inner && adjacent(&poly, a, b)),
            [Some(c), None] | [None, Some(c)] => {
                let edge = if found[0].is_none() { ends[0].edge } else { ends[1].edge };
                let (x, y) = edge_ends(edge);
                no_inner && (c == x || c == y)
            }
            [None, None] => no_inner && ends[0].edge == ends[1].edge,
        };
        if refused {
            return None;
        }
        // The inner cut vertices, with their weights in the part's triangle that holds them.
        let triangles = triangulate(&poly, &self.mesh.positions);
        let mut inner = Vec::with_capacity(run.inner.len());
        for &k in &run.inner {
            let p = sub(chain[k], scale(normal, dot(normal, sub(chain[k], origin))));
            let (corners, weights) = triangles
                .iter()
                .filter_map(|tri| {
                    let [a, b, c] = tri.map(|v| self.position(v));
                    plane_barycentric(p, a, b, c).map(|w| (*tri, w))
                })
                .max_by(|x, y| min3(x.1).total_cmp(&min3(y.1)))?;
            inner.push((p, [0, 1, 2].map(|i| (corners[i], weights[i]))));
        }

        let [va, vb] = if found == [None, None] && ends[0].edge == ends[1].edge {
            // Both on one edge: split at the far point first, then the near one on the part left.
            let (near, far) = if ends[0].t <= ends[1].t { (0, 1) } else { (1, 0) };
            let (a, b) = edge_ends(ends[far].edge);
            let far_vertex = self.split_edge(a, b, ends[far].t);
            let near_vertex = self.split_edge(a, far_vertex, ends[near].t / ends[far].t);
            let mut out = [0; 2];
            out[near] = near_vertex;
            out[far] = far_vertex;
            out
        } else {
            let mut out = [0; 2];
            for i in 0..2 {
                out[i] = match found[i] {
                    Some(vertex) => vertex,
                    None => {
                        let (a, b) = edge_ends(ends[i].edge);
                        self.split_edge(a, b, ends[i].t)
                    }
                };
            }
            out
        };
        let inner = inner.into_iter().map(|(p, weights)| blend_vertex(self.mesh, &weights, p)).collect::<Vec<_>>();

        let poly = &self.faces[part];
        let (ia, ib) = (index_of(poly, va), index_of(poly, vb));
        let walk = |from: usize, to: usize| {
            let mut out = vec![poly[from]];
            let mut i = from;
            while i != to {
                i = (i + 1) % poly.len();
                out.push(poly[i]);
            }
            out
        };
        let mut first = walk(ia, ib);
        first.extend(inner.iter().rev());
        let mut second = walk(ib, ia);
        second.extend(inner.iter());
        let other = self.faces.len();
        for &vertex in &second {
            self.faces_of.entry(vertex).or_default().push(other);
        }
        for &vertex in &inner {
            self.faces_of.entry(vertex).or_default().push(part);
        }
        self.faces[part] = first;
        self.faces.push(second);
        self.parent.push(self.parent[part]);
        Some(other)
    }

    /// Split edge `a b` at `t` from `a`: a new vertex in every face that has the edge.
    fn split_edge(&mut self, a: u32, b: u32, t: f64) -> u32 {
        let (pa, pb) = (self.position(a), self.position(b));
        let vertex = blend_vertex(self.mesh, &[(a, 1.0 - t), (b, t)], add(pa, scale(sub(pb, pa), t)));
        let mut faces = self.faces_of.get(&a).cloned().unwrap_or_default();
        faces.sort_unstable();
        faces.dedup();
        let mut holders = Vec::new();
        for face in faces {
            let poly = &mut self.faces[face];
            let n = poly.len();
            let at = (0..n).find(|&i| {
                let (x, y) = (poly[i], poly[(i + 1) % n]);
                (x == a && y == b) || (x == b && y == a)
            });
            if let Some(i) = at {
                poly.insert(i + 1, vertex);
                holders.push(face);
            }
        }
        self.faces_of.insert(vertex, holders);
        vertex
    }
}

fn min3(w: [f64; 3]) -> f64 {
    w[0].min(w[1]).min(w[2])
}

fn index_of(poly: &[u32], vertex: u32) -> usize {
    poly.iter().position(|&v| v == vertex).expect("a cut end is a corner of the face it cuts")
}

fn adjacent(poly: &[u32], a: u32, b: u32) -> bool {
    let n = poly.len();
    (0..n).any(|i| {
        let (x, y) = (poly[i], poly[(i + 1) % n]);
        (x == a && y == b) || (x == b && y == a)
    })
}

/// Write the polygon faces back as triangles: the parts of each original face in
/// its place, an unchanged triangle as it was; the submesh ranges follow.
/// Returns the part of each triangle; its ID is the index in `faces` of the polygon it was written from.
fn write_triangles(mesh: &mut Mesh, faces: &[Vec<u32>], parent: &[usize]) -> Vec<CutPart> {
    let count = mesh.indices.len() / 3;
    let mut children = vec![Vec::new(); count];
    for (face, &origin) in parent.iter().enumerate().skip(count) {
        children[origin].push(face);
    }
    let mut indices = Vec::with_capacity(mesh.indices.len());
    let mut parts = Vec::with_capacity(mesh.indices.len() / 3);
    let mut start = Vec::with_capacity(count + 1);
    for face in 0..count {
        start.push(indices.len() as u32 / 3);
        let source = [0, 1, 2].map(|k| mesh.positions[mesh.indices[face * 3 + k] as usize].map(f64::from));
        let source_size = if children[face].is_empty() { 0.0 } else { face_size(&source) as f32 };
        for part in std::iter::once(face).chain(children[face].iter().copied()) {
            let poly = &faces[part];
            if part < count && poly[..] == mesh.indices[part * 3..part * 3 + 3] {
                indices.extend_from_slice(poly);
            } else {
                indices.extend(triangulate(poly, &mesh.positions).into_iter().flatten());
            }
            parts.resize(indices.len() / 3, CutPart { id: part as u32, source_size });
        }
    }
    start.push(indices.len() as u32 / 3);
    for submesh in &mut mesh.submeshes {
        let first = ((submesh.first_index / 3) as usize).min(count);
        let end = (first + (submesh.num_indices / 3) as usize).min(count);
        submesh.first_index = start[first] * 3;
        submesh.num_indices = (start[end] - start[first]) * 3;
    }
    mesh.indices = indices;
    parts
}
