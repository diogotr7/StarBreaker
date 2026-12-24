//! Which relief decals would hide painted markings (WOR-3323), for the decal
//! host split (`decal_host`). The add-on draws a bound relief face as an opaque
//! copy of its host, which hides a colour decal between the two; an unbound
//! one is its multiply overlay, which does not.
//!
//! - [`DecalAlpha`]: the `TexSlot1` alpha of a decal: where it paints.
//! - [`load_decal_alpha`]: reads the maps of a mesh that has both a relief-only
//!   decal and a colour decal, before the mesh entry is made.
//! - [`faces_over_paint`]: the relief faces that must keep their slot. It
//!   decides once for a stamp (one shape of the relief atlas), so one vent does
//!   not get two looks.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::sync::Arc;

use starbreaker_p4k::MappedP4k;

use super::decal_host::{face_values, plane_barycentric};
use super::decal_host_lookup::{is_colour_decal, surface_at};
use super::decal_host_polygon::{add, cross, dot, face_size, length, newell_normal, scale, sub, Vec3};
use super::nearest_triangle::TriangleTree;
use super::{LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::{MtlFile, SubMaterial};
use crate::pipeline::textures::load_rgba_up_to;
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::types::Mesh;

/// The largest side of the mip that is read: enough to find a painted stripe
/// or ring, and 1 MB for each map.
const MAX_SIDE: u32 = 1024;

/// A colour decal nearer than this to the relief face (metres) is coincident
/// with it: the tyre letters of the Ursa lie under 0.1 mm from their relief
/// sheet and show with a host (measured in WOR-3312), so such a face keeps it.
const COINCIDENT_GAP: f64 = 1e-4;

/// Grid steps along each edge of a relief triangle when it is tested for paint
/// or a host under it: 136 points.
const SAMPLES_PER_EDGE: usize = 16;

/// The corner weights of the centres of the upright cells of a grid over a triangle.
pub(super) fn grid_weights() -> impl Iterator<Item = [f64; 3]> {
    let centre = |cell: usize| (cell as f64 + 1.0 / 3.0) / SAMPLES_PER_EDGE as f64;
    (0..SAMPLES_PER_EDGE)
        .flat_map(move |i| (0..SAMPLES_PER_EDGE - i).map(move |j| [1.0 - centre(i) - centre(j), centre(i), centre(j)]))
}

/// A stamp keeps its host when it would hide paint on less than this share of
/// the area it covers. Measured in WOR-3323: the Clipper vents touch the
/// painted ring around them with 0.8 to 1.5 %, the Ursa wheel sheets cross the
/// stripes with 4.7 to 15.6 %.
const MIN_HIDDEN_SHARE: f64 = 0.03;

/// The alpha of a decal's `TexSlot1`: its coverage.
pub struct DecalAlpha {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
    is_marking: bool,
}

impl std::fmt::Debug for DecalAlpha {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DecalAlpha({} x {})", self.width, self.height)
    }
}

impl DecalAlpha {
    pub(crate) fn new(width: u32, height: u32, alpha: Vec<u8>) -> Self {
        assert_eq!(alpha.len(), width as usize * height as usize, "one alpha for each pixel");
        let visible = alpha.iter().filter(|&&alpha| alpha >= 64).count();
        let opaque = alpha.iter().filter(|&&alpha| alpha >= 224).count();
        let is_marking = visible > 0 && 2 * opaque > visible;
        Self { width, height, alpha, is_marking }
    }

    /// Whether most of what the map shows is nearly opaque, as paint is. Dirt
    /// streaks are not: relief over them keeps its host, for the loss of a
    /// streak shows less than the loss of the host's metal. A worn marking can
    /// fail this too; its relief then also keeps the host.
    pub(crate) fn is_marking(&self) -> bool {
        self.is_marking
    }

    /// Whether the decal, and not what is under it, gives most of the colour at
    /// `uv` (the game's UV space, repeated): an alpha of at least one half.
    pub(crate) fn covers(&self, uv: [f64; 2]) -> bool {
        let texel = |coordinate: f64, size: u32| {
            ((coordinate.rem_euclid(1.0) * f64::from(size)) as usize).min(size as usize - 1)
        };
        let (x, y) = (texel(uv[0], self.width), texel(uv[1], self.height));
        self.alpha[y * self.width as usize + x] >= 128
    }
}

/// The alpha maps read so far, by texture path; `None` for one that does not read.
pub(super) type DecalAlphaCache = HashMap<String, Option<Arc<DecalAlpha>>>;

/// True for a decal that paints a name or emblem from the palette (`TexSlot7`).
/// It counts as paint on its whole card (WOR-3494): ships and paints with
/// other palettes share the mesh, so no one texture can decide the split.
fn is_palette_stencil(sub: &SubMaterial) -> bool {
    sub.decoded_string_gen_mask().has_stencil_map && sub.has_virtual_input("$TintPaletteDecal")
}

/// The `TexSlot1` file of a decal; `None` for a virtual input or one with a
/// `TexMod`, whose map is not read.
fn alpha_source(sub: &SubMaterial) -> Option<&str> {
    let slot = sub.texture_slots.iter().find(|slot| slot.slot == "TexSlot1" && !slot.is_virtual)?;
    let moved = sub
        .authored_textures
        .iter()
        .any(|texture| texture.slot == "TexSlot1" && texture.child_blocks.iter().any(|block| block.tag == "TexMod"));
    (!moved).then_some(slot.path.as_str())
}

/// Set [`SubMaterial::decal_alpha`] on the relief-only and colour decals that
/// `mesh` draws, when it draws both kinds.
pub(super) fn load_decal_alpha(p4k: &MappedP4k, cache: &mut DecalAlphaCache, mesh: &Mesh, materials: &mut Option<MtlFile>) {
    let Some(mtl) = materials else { return };
    let drawn = |mtl: &MtlFile, test: fn(&SubMaterial) -> bool| {
        let mut ids = mesh.submeshes.iter().map(|submesh| submesh.material_id as usize).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|&id| mtl.materials.get(id).is_some_and(test));
        ids
    };
    let (relief, colour) = (drawn(mtl, is_relief_multiply), drawn(mtl, is_colour_decal));
    if relief.is_empty() || colour.is_empty() {
        return;
    }
    for id in relief.into_iter().chain(colour) {
        let sub = &mut mtl.materials[id];
        let Some(path) = alpha_source(sub).map(str::to_ascii_lowercase) else { continue };
        sub.decal_alpha = cache
            .entry(path)
            .or_insert_with_key(|path| {
                let (width, height, rgba) = load_rgba_up_to(p4k, path, MAX_SIDE)?;
                Some(Arc::new(DecalAlpha::new(width, height, rgba.chunks_exact(4).map(|pixel| pixel[3]).collect())))
            })
            .clone();
    }
}

/// One decal triangle: its corners, and its alpha map with the corner UVs
/// (`None`: not read, so it covers everywhere).
struct DecalTriangle<'a> {
    points: [Vec3; 3],
    paint: Option<(&'a DecalAlpha, [[f64; 2]; 3])>,
}

impl DecalTriangle<'_> {
    /// Whether the decal covers the point at the barycentric `weights`.
    fn covers(&self, weights: [f64; 3]) -> bool {
        self.paint.is_none_or(|(alpha, uvs)| {
            alpha.covers([0, 1].map(|axis| (0..3).map(|k| weights[k] * uvs[k][axis]).sum()))
        })
    }

    fn normal(&self) -> Vec3 {
        let [a, b, c] = self.points;
        cross(sub(b, a), sub(c, a))
    }
}

/// Whether each face is a relief-only decal that must keep its slot, because
/// its stamp would hide painted markings under it with a copy of its host.
/// `hosts` holds the `host_triangles`; `part_of` gives the cut part of a face.
pub(super) fn faces_over_paint(
    mesh: &Mesh,
    materials: &Option<MtlFile>,
    hosts: &TriangleTree,
    host_triangles: &[[Vec3; 3]],
    part_of: impl Fn(usize) -> usize,
) -> Vec<bool> {
    let subs = face_values(mesh, materials, None, Some);
    let faces_where = |test: &dyn Fn(&SubMaterial) -> bool| {
        (0..subs.len()).filter(|&face| subs[face].is_some_and(test)).collect::<Vec<_>>()
    };
    let relief = faces_where(&is_relief_multiply);
    let markings = faces_where(&|sub| {
        is_colour_decal(sub)
            && (is_palette_stencil(sub) || sub.decal_alpha.as_ref().is_some_and(|alpha| alpha.is_marking()))
    });
    let mut over_paint = vec![false; subs.len()];
    if relief.is_empty() || markings.is_empty() {
        return over_paint;
    }
    let corners = |face: usize| [0, 1, 2].map(|k| mesh.indices[face * 3 + k] as usize);
    let triangle = |face: usize| DecalTriangle {
        points: corners(face).map(|vertex| mesh.positions[vertex].map(f64::from)),
        paint: subs[face]
            .and_then(|sub| sub.decal_alpha.as_deref())
            .zip(mesh.uvs.as_ref())
            .map(|(alpha, uvs)| (alpha, corners(face).map(|vertex| uvs[vertex].map(f64::from)))),
    };
    let markings = markings.into_iter().map(triangle).collect::<Vec<_>>();
    let tree = TriangleTree::new(markings.iter().map(|marking| marking.points).collect());

    // The corner of a stamp: its material, position and UV (`+ 0.0` makes -0.0 and 0.0 one).
    let corner_key = |face: usize, vertex: usize| {
        let uv = mesh.uvs.as_ref().map_or([0.0; 2], |uvs| uvs[vertex]);
        let bits = |value: f32| (value + 0.0).to_bits();
        (subs[face].map(std::ptr::from_ref), mesh.positions[vertex].map(bits), uv.map(bits))
    };
    let stamps = stamps(&relief, |face| corners(face).map(|vertex| corner_key(face, vertex)), part_of);
    for stamp in stamps {
        let (mut covered, mut hidden) = (0.0, 0.0);
        for &face in &stamp {
            let relief = triangle(face);
            let area = length(relief.normal());
            let shares = hidden_shares(&relief, &tree, &markings, hosts, host_triangles);
            covered += area * shares.0;
            hidden += area * shares.1;
        }
        if hidden > 0.0 && hidden >= MIN_HIDDEN_SHARE * covered {
            for face in stamp {
                over_paint[face] = true;
            }
        }
    }
    over_paint
}

/// The faces of each stamp, in face order: faces of `faces` that share a corner
/// key or a part are one stamp.
fn stamps<K: Eq + Hash>(faces: &[usize], keys: impl Fn(usize) -> [K; 3], part_of: impl Fn(usize) -> usize) -> Vec<Vec<usize>> {
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let mut parent = (0..faces.len()).collect::<Vec<_>>();
    let mut join = |a: usize, b: usize| {
        let (a, b) = (root(&mut parent, a), root(&mut parent, b));
        parent[a.max(b)] = a.min(b);
    };
    let (mut by_corner, mut by_part) = (HashMap::new(), HashMap::new());
    for (index, &face) in faces.iter().enumerate() {
        for key in keys(face) {
            join(index, *by_corner.entry(key).or_insert(index));
        }
        join(index, *by_part.entry(part_of(face)).or_insert(index));
    }
    let mut stamps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, &face) in faces.iter().enumerate() {
        stamps.entry(root(&mut parent, index)).or_default().push(face);
    }
    stamps.into_values().collect()
}

/// Two shares (0..1) of the `relief` triangle: what it covers, and where it
/// would also hide paint, because a painted point of `markings` (in `tree`)
/// lies between it and its host. The host may lie over the marking by less than
/// the lift, which draws the marking over it. For a host above the relief that
/// is the lift of [`surface_at`], or a marking under both would not count. For
/// a host below it is the smallest lift, with which [`MIN_HIDDEN_SHARE`] was
/// measured: the larger one takes long welds from their host for a marking that
/// crosses 2 to 4 % of them (WOR-3532).
fn hidden_shares(
    relief: &DecalTriangle,
    tree: &TriangleTree,
    markings: &[DecalTriangle],
    hosts: &TriangleTree,
    host_triangles: &[[Vec3; 3]],
) -> (f64, f64) {
    let points = relief.points;
    let (normal, reach) = (newell_normal(&points), face_size(&points));
    let down = scale(normal, -1.0);
    let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
        [0, 1, 2].map(|axis| pick(pick(points[0][axis], points[1][axis]), points[2][axis]) + margin)
    };
    let any_near = !tree.overlapping(edge(f64::min, -reach), edge(f64::max, reach)).is_empty();
    let hides = |weights: [f64; 3]| {
        let point = (0..3).fold([0.0; 3], |sum, k| add(sum, scale(points[k], weights[k])));
        let painted = |index: usize| {
            let marking = &markings[index];
            let [a, b, c] = marking.points;
            let facing = dot(marking.normal(), normal);
            if facing <= 0.0 {
                return false;
            }
            // Where the ray meets the plane of the marking.
            let hit = add(point, scale(down, dot(marking.normal(), sub(point, a)) / facing));
            plane_barycentric(hit, a, b, c).is_some_and(|weights| marking.covers(weights))
        };
        tree.ray_hit(point, down, reach, painted).is_some_and(|(gap, _)| {
            gap > COINCIDENT_GAP
                && surface_at(hosts, host_triangles, point, normal, reach)
                    .is_none_or(|(depth, _)| {
                        let lift = if depth < 0.0 { LARGE_HULL_DECAL_LIFT } else { MIN_DECAL_OFFSET_STRENGTH };
                        gap < depth + lift
                    })
        })
    };
    let (mut samples, mut covered, mut hidden) = (0u32, 0u32, 0u32);
    for weights in grid_weights() {
        samples += 1;
        if relief.covers(weights) {
            covered += 1;
            hidden += u32::from(any_near && hides(weights));
        }
    }
    let share = |count: u32| f64::from(count) / f64::from(samples);
    (share(covered), share(hidden))
}
