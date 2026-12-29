//! Which relief decals would hide a painted marking (WOR-3323) or a light
//! (WOR-3597), for the decal host split (`decal_host`). A bound relief face is drawn as an opaque
//! copy of its host, which hides what lies between the two; an unbound one is its multiply overlay,
//! which does not.
//!
//! - [`DecalAlpha`]: the `TexSlot1` alpha of a decal: where it paints.
//! - [`load_decal_alpha`]: reads the maps of a mesh that has both a relief-only
//!   decal and a colour decal or a light, before the mesh entry is made. The map
//!   of a name or emblem card is made from the palette pictures of the ship.
//! - [`NodeCovers`]: the markings and lights of all nodes of a mesh asset. Each
//!   node is written as its own object, but one node's light can lie under
//!   another node's relief (WOR-3597). Test the moved corners against the
//!   receiving node's box before copying a cover.
//! - [`faces_over_paint`]: the relief faces that must keep their slot. It
//!   decides once for a stamp (one shape of the relief atlas), so one vent does
//!   not get two looks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::Arc;

use rayon::prelude::*;

use glam::{DAffine3, DMat3, DVec3};
use starbreaker_p4k::MappedP4k;

use super::decal_host::{face_values, plane_barycentric};
use super::decal_host_lookup::{is_colour_decal, surface_at};
use super::decal_host_split::face_nodes;
use super::decal_host_polygon::{add, cross, dot, face_size, length, newell_normal, scale, sub, Vec3};
use super::decal_sheets::corners;
use super::lamp_lift::lifted_lamps;
use super::nearest_triangle::TriangleTree;
use super::vertex_normals::vertex_normals;
use super::{LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::{MtlFile, ShaderFamily, SubMaterial};
use crate::nmc::NodeMeshCombo;
use crate::pipeline::textures::load_rgba_up_to;
use crate::shader_graph::relief_decal::is_relief_multiply;
use crate::types::Mesh;

#[cfg(test)]
mod tests;

/// The largest side of the mip that is read: enough to find a painted stripe
/// or ring, and 1 MB for each map.
const MAX_SIDE: u32 = 1024;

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

/// A marking nearer than this under the relief face (metres) lies in its plane:
/// the copy does not hide it, and without the copy the relief only loses its
/// edges (WOR-3597). Measured medians: 0.0002 mm for the walkway text of the
/// Hull C and the tail lights of the Javelin, which show with the copy, and
/// 0.014 mm or more for the tyre letters of the Ursa, which it hides.
const SAME_PLANE: f64 = 5e-6;

/// Two ray hits nearer than this (metres) are on one surface: the step of a
/// float32 position 10 m from the origin.
const SAME_SURFACE: f64 = 1e-6;

/// The alpha of a decal's `TexSlot1`, or the paint of a palette card: its coverage.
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

    /// The alpha at `uv` (the game's UV space, repeated).
    fn at(&self, uv: [f64; 2]) -> u8 {
        let texel = |coordinate: f64, size: u32| {
            ((coordinate.rem_euclid(1.0) * f64::from(size)) as usize).min(size as usize - 1)
        };
        let (x, y) = (texel(uv[0], self.width), texel(uv[1], self.height));
        self.alpha[y * self.width as usize + x]
    }
}

/// The alpha maps read so far, by texture path, and the maps of palette cards, by
/// all their pictures; `None` for one that does not read.
pub(super) type DecalAlphaCache = HashMap<String, Option<Arc<DecalAlpha>>>;

/// True for a decal that paints a name or emblem from the palette (`TexSlot7`).
/// Paints with other palettes share the mesh, so no one picture can decide the
/// split (WOR-3494): the card is paint where any palette of the ship has some
/// (WOR-3692), and everywhere when those palettes are not known.
pub(crate) fn is_palette_stencil(sub: &SubMaterial) -> bool {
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

/// The materials whose alpha map the split needs: the relief-only and colour
/// decals that `mesh` draws, when it draws a relief-only decal and something it
/// can hide (a colour decal, or a light: WOR-3597).
pub(super) fn alpha_materials(mesh: &Mesh, mtl: &MtlFile) -> Vec<usize> {
    let drawn = |test: fn(&SubMaterial) -> bool| {
        let mut ids = mesh.submeshes.iter().map(|submesh| submesh.material_id as usize).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|&id| mtl.materials.get(id).is_some_and(test));
        ids
    };
    let (relief, colour) = (drawn(is_relief_multiply), drawn(is_colour_decal));
    if relief.is_empty() || colour.is_empty() && drawn(is_light).is_empty() {
        return Vec::new();
    }
    relief.into_iter().chain(colour).collect()
}

/// Set [`SubMaterial::decal_alpha`] on the [`alpha_materials`] of `mesh`. `pictures`:
/// the palette pictures its cards can show ([`crate::paint_art`]), when they are known.
pub(super) fn load_decal_alpha(
    p4k: &MappedP4k,
    cache: &mut DecalAlphaCache,
    mesh: &Mesh,
    materials: &mut Option<MtlFile>,
    pictures: Option<&BTreeSet<String>>,
) {
    set_decal_alpha(cache, mesh, materials, pictures, |path| load_rgba_up_to(p4k, path, MAX_SIDE));
}

/// [`load_decal_alpha`] with `read`, which gives the size and RGBA of a texture.
pub(super) fn set_decal_alpha(
    cache: &mut DecalAlphaCache,
    mesh: &Mesh,
    materials: &mut Option<MtlFile>,
    pictures: Option<&BTreeSet<String>>,
    read: impl Fn(&str) -> Option<(u32, u32, Vec<u8>)>,
) {
    let Some(mtl) = materials else { return };
    for id in alpha_materials(mesh, mtl) {
        let sub = &mut mtl.materials[id];
        if let Some(path) = alpha_source(sub).map(str::to_ascii_lowercase) {
            sub.decal_alpha = cache
                .entry(path)
                .or_insert_with_key(|path| {
                    let (width, height, rgba) = read(path)?;
                    Some(Arc::new(DecalAlpha::new(width, height, rgba.chunks_exact(4).map(|pixel| pixel[3]).collect())))
                })
                .clone();
        } else if let Some(pictures) = pictures.filter(|_| is_plain_card(sub)) {
            // No file path has a line break, so the key is not one of the above.
            let key = pictures.iter().map(|path| format!("{path}\n")).collect();
            sub.decal_alpha = cache.entry(key).or_insert_with(|| any_paint(pictures, &read).map(Arc::new)).clone();
        }
    }
}

/// True for a card that shows the palette's picture once over the UV square.
/// The map of another one is not read, so it is paint everywhere.
fn is_plain_card(sub: &SubMaterial) -> bool {
    is_palette_stencil(sub) && sub.public_param_f32(&["StencilTiling"]).is_none_or(|tiling| tiling == 1.0)
}

/// Where at least one of `pictures` has paint, in the size of the largest; `None`
/// when one does not read. Each colour channel is a mask of its own, and the
/// shader paints where a channel is above one half (`CalcStencilParams`), which
/// is [`COVERING_ALPHA`]. Without a picture there is no paint.
fn any_paint(
    pictures: &BTreeSet<String>,
    read: impl Fn(&str) -> Option<(u32, u32, Vec<u8>)>,
) -> Option<DecalAlpha> {
    let maps = pictures
        .iter()
        .map(|path| {
            let (width, height, rgba) = read(path)?;
            Some(DecalAlpha::new(width, height, rgba.chunks_exact(4).map(|pixel| pixel[0].max(pixel[1]).max(pixel[2])).collect()))
        })
        .collect::<Option<Vec<_>>>()?;
    let side = |size: fn(&DecalAlpha) -> u32| maps.iter().map(size).max().unwrap_or(1);
    let (width, height) = (side(|map| map.width), side(|map| map.height));
    let centre = |texel: u32, size: u32| (f64::from(texel) + 0.5) / f64::from(size);
    let paint = (0..height)
        .flat_map(|y| (0..width).map(move |x| [centre(x, width), centre(y, height)]))
        .map(|uv| maps.iter().map(|map| map.at(uv)).max().unwrap_or(0))
        .collect();
    Some(DecalAlpha::new(width, height, paint))
}

/// Whether `sub` is a light: an `Illum` that glows, opaque or blended (a glow
/// card: WOR-3725), or a colour decal whose map was read. A `HardSurface` with an emittance map is no light:
/// most of it is unlit hull.
pub(super) fn is_light(sub: &SubMaterial) -> bool {
    sub.shader_family() == ShaderFamily::Illum
        && sub.emissive_factor().iter().any(|&channel| channel > 0.0)
        && (!sub.is_decal() || is_colour_decal(sub) && sub.decal_alpha.is_some())
}

/// Whether relief over `sub` must not hide it: a painted marking or a light.
pub(super) fn is_cover(sub: &SubMaterial) -> bool {
    let marks = || is_palette_stencil(sub) || sub.decal_alpha.as_ref().is_some_and(|alpha| alpha.is_marking());
    is_light(sub) || is_colour_decal(sub) && marks()
}

/// The alpha from which a decal, and not what is under it, gives most of the colour.
const COVERING_ALPHA: u8 = 128;

/// One triangle of a decal or a light: its corners, and its alpha map with the
/// corner UVs (`None`: none, or not read, so it is opaque).
#[derive(Clone)]
struct DecalTriangle<'a> {
    points: [Vec3; 3],
    /// Where the decal offset moves each corner, for a lift of 1 ([`vertex_normals`]).
    rises: [Vec3; 3],
    /// Whether it is a light ([`is_light`]) and not paint.
    light: bool,
    /// Whether the decal offset lifts it, as it lifts the relief.
    lifted: bool,
    paint: Option<(&'a DecalAlpha, [[f64; 2]; 3])>,
}

impl<'a> DecalTriangle<'a> {
    /// The triangle `face` of `mesh`, drawn with `sub`. `lamps`: the
    /// [`lifted_lamps`] of the mesh; `normals`: its [`vertex_normals`].
    fn new(mesh: &Mesh, sub: Option<&'a SubMaterial>, face: usize, lamps: &[bool], normals: &[Vec3]) -> Self {
        let corners = [0, 1, 2].map(|k| mesh.indices[face * 3 + k] as usize);
        Self {
            points: corners.map(|vertex| mesh.positions[vertex].map(f64::from)),
            rises: corners.map(|vertex| normals[vertex]),
            light: sub.is_some_and(is_light),
            lifted: lamps[face] || sub.is_some_and(SubMaterial::is_decal),
            paint: sub
                .and_then(|sub| sub.decal_alpha.as_deref())
                .zip(mesh.uvs.as_ref())
                .map(|(alpha, uvs)| (alpha, corners.map(|vertex| uvs[vertex].map(f64::from)))),
        }
    }

    /// The alpha at the barycentric `weights`.
    fn alpha(&self, weights: [f64; 3]) -> u8 {
        self.paint.map_or(u8::MAX, |(alpha, uvs)| {
            alpha.at([0, 1].map(|axis| (0..3).map(|k| weights[k] * uvs[k][axis]).sum()))
        })
    }

    /// How far a lift of 1 moves the point at the barycentric `weights` along `normal`.
    fn rise(&self, weights: [f64; 3], normal: Vec3) -> f64 {
        (0..3).map(|k| weights[k] * dot(self.rises[k], normal)).sum()
    }

    fn normal(&self) -> Vec3 {
        let [a, b, c] = self.points;
        cross(sub(b, a), sub(c, a))
    }
}

/// The place of each node in the asset, in the rest pose.
pub(super) fn node_places(nmc: &NodeMeshCombo) -> Vec<Option<DAffine3>> {
    let place = |rows: [[f32; 4]; 3]| {
        let rows = rows.map(|row| row.map(f64::from));
        DAffine3::from_mat3_translation(
            DMat3::from_cols_array_2d(&[0, 1, 2].map(|column| rows.map(|row| row[column]))),
            DVec3::from_array(rows.map(|row| row[3])),
        )
    };
    crate::nmc_world_matrices(&nmc.nodes).into_iter().map(|rows| rows.map(place)).collect()
}

/// The corners of `face` in the space of the asset: `node` stands at its entry of
/// `places` ([`node_places`]), `None` for a mesh in one space. `None` without a place.
pub(super) fn placed_corners(mesh: &Mesh, face: usize, node: u16, places: Option<&[Option<DAffine3>]>) -> Option<[Vec3; 3]> {
    let points = corners(mesh, face);
    let Some(places) = places else { return Some(points) };
    let place = places.get(node as usize).copied().flatten()?;
    let mut points = points.map(|point| place.transform_point3(point.into()).into());
    // A mirror turns the winding round.
    if place.matrix3.determinant() < 0.0 {
        points.swap(1, 2);
    }
    Some(points)
}

/// The markings and lights ([`is_cover`]) of a mesh asset by NMC node, each in
/// the space of its node, and the place of each node in the asset.
pub(super) struct NodeCovers<'a> {
    covers: Vec<(usize, DecalTriangle<'a>)>,
    places: Vec<Option<DAffine3>>,
}

impl<'a> NodeCovers<'a> {
    pub fn new(mesh: &Mesh, materials: &'a Option<MtlFile>, nmc: &NodeMeshCombo) -> Self {
        let subs = face_values(mesh, materials, None, Some);
        let nodes = face_nodes(mesh);
        let places = node_places(nmc);
        let lamps = lifted_lamps(mesh, materials, &nodes, Some(&places));
        let faces = (0..subs.len()).filter(|&face| subs[face].is_some_and(is_cover)).collect::<Vec<_>>();
        let normals = if faces.is_empty() { Vec::new() } else { vertex_normals(mesh) };
        let covers = faces
            .into_iter()
            .map(|face| (nodes[face] as usize, DecalTriangle::new(mesh, subs[face], face, &lamps, &normals)))
            .collect();
        Self { covers, places }
    }

    /// The covers of the other nodes that meet the box `min..max` of `node`, in its space.
    fn under(&self, node: usize, min: Vec3, max: Vec3) -> Vec<DecalTriangle<'a>> {
        let Some(own) = self.places.get(node).copied().flatten().filter(|own| own.matrix3.determinant() != 0.0) else {
            return Vec::new();
        };
        let to_node = self.places.iter().map(|place| place.map(|place| own.inverse() * place)).collect::<Vec<_>>();
        let moved = |(other, cover): &(usize, DecalTriangle<'a>)| {
            let place = to_node.get(*other).copied().flatten().filter(|_| *other != node)?;
            let points: [Vec3; 3] = cover.points.map(|point| place.transform_point3(point.into()).into());
            let meets = (0..3).all(|axis| {
                let of_axis = points.map(|point| point[axis]);
                of_axis.iter().any(|&value| value <= max[axis]) && of_axis.iter().any(|&value| value >= min[axis])
            });
            if !meets {
                return None;
            }
            let mut cover = cover.clone();
            cover.points = points;
            cover.rises = cover.rises.map(|rise| place.transform_vector3(rise.into()).into());
            // A mirror turns the winding round.
            if place.matrix3.determinant() < 0.0 {
                cover.points.swap(1, 2);
                cover.rises.swap(1, 2);
                if let Some((_, uvs)) = &mut cover.paint {
                    uvs.swap(1, 2);
                }
            }
            Some(cover)
        };
        self.covers.iter().filter_map(moved).collect()
    }
}

/// Whether each face is a relief-only decal that must keep its slot, because
/// its stamp would hide a painted marking or a light under it with a copy of its
/// host. `hosts` holds the `host_triangles`; `part_of` gives the cut part of a
/// face; `nodes` has the covers of the asset and the node `mesh` is.
pub(super) fn faces_over_paint(
    mesh: &Mesh,
    materials: &Option<MtlFile>,
    hosts: &TriangleTree,
    host_triangles: &[[Vec3; 3]],
    part_of: impl Fn(usize) -> usize,
    nodes: Option<(&NodeCovers, usize)>,
) -> Vec<bool> {
    let subs = face_values(mesh, materials, None, Some);
    let faces_where = |test: &dyn Fn(&SubMaterial) -> bool| {
        (0..subs.len()).filter(|&face| subs[face].is_some_and(test)).collect::<Vec<_>>()
    };
    let relief = faces_where(&is_relief_multiply);
    let mut over_paint = vec![false; subs.len()];
    if relief.is_empty() {
        return over_paint;
    }
    // `mesh` is one object. An opaque light over a mark of another object counts as not
    // lifted here; the relief over it then takes no host, which hides nothing.
    let lamps = lifted_lamps(mesh, materials, &vec![0; subs.len()], None);
    let normals = vertex_normals(mesh);
    let triangle = |face: usize| DecalTriangle::new(mesh, subs[face], face, &lamps, &normals);
    let mut markings = faces_where(&is_cover).into_iter().map(triangle).collect::<Vec<_>>();
    if let Some((covers, node)) = nodes {
        let (mut min, mut max, mut reach) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3], 0.0f64);
        for points in relief.iter().map(|&face| triangle(face).points) {
            reach = reach.max(face_size(&points));
            for (point, axis) in points.iter().flat_map(|point| (0..3).map(move |axis| (point, axis))) {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        reach += LARGE_HULL_DECAL_LIFT;
        markings.extend(covers.under(node, min.map(|value| value - reach), max.map(|value| value + reach)));
    }
    if markings.is_empty() {
        return over_paint;
    }
    let corners = |face: usize| [0, 1, 2].map(|k| mesh.indices[face * 3 + k] as usize);
    let tree = TriangleTree::new(markings.iter().map(|marking| marking.points).collect());

    // The corner of a stamp: its material, position and UV (`+ 0.0` makes -0.0 and 0.0 one).
    let corner_key = |face: usize, vertex: usize| {
        let uv = mesh.uvs.as_ref().map_or([0.0; 2], |uvs| uvs[vertex]);
        let bits = |value: f32| (value + 0.0).to_bits();
        (subs[face].map(std::ptr::from_ref), mesh.positions[vertex].map(bits), uv.map(bits))
    };
    let stamps = stamps(&relief, |face| corners(face).map(|vertex| corner_key(face, vertex)), part_of);
    let hides_paint = |stamp: &[usize]| {
        let relief = stamp.iter().map(|&face| triangle(face)).collect::<Vec<_>>();
        let strongest = relief.iter().flat_map(|face| grid_weights().map(|weights| face.alpha(weights))).max();
        let shows = COVERING_ALPHA.min(strongest.unwrap_or(0).div_ceil(2));
        let (mut covered, mut hidden) = ([0.0; 3], [0.0; 3]);
        for face in &relief {
            let area = length(face.normal());
            let shares = hidden_shares(face, shows, &tree, &markings, hosts, host_triangles);
            for kind in 0..3 {
                covered[kind] += area * shares.0[kind];
                hidden[kind] += area * shares.1[kind];
            }
        }
        (0..3).any(|kind| hidden[kind] > 0.0 && hidden[kind] >= MIN_HIDDEN_SHARE * covered[kind])
    };
    let chunk_size = stamps.len().div_ceil(rayon::current_num_threads());
    let decisions = stamps.par_iter().with_min_len(chunk_size).map(|stamp| hides_paint(stamp)).collect::<Vec<_>>();
    for (stamp, hides) in stamps.into_iter().zip(decisions) {
        if hides {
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

/// Two shares (0..1) of the `relief` triangle, each for lights, for paint and
/// for both: what it covers, and where it would also hide one, because a point
/// of `markings` (in `tree`) lies between it and its host, below the plane of
/// the relief ([`SAME_PLANE`]).
///
/// The copy is drawn opaque wherever the alpha of the relief is above 0, so over
/// a light it covers there. Over paint it covers from the alpha `shows`: one
/// half, or half the strongest alpha of a fainter stamp. The soft rim of a
/// strong relief touches paint on 3.4 % of the large nose decals of the
/// Valkyrie, which must keep their lines (WOR-3629). For both it covers from
/// one half, so a wide faint part cannot thin out what a strong part hides.
///
/// Below means as drawn: the decal offset moves each corner along its own normal,
/// so a card with corners on bevels rises less than flat relief and can end under
/// it (WOR-3874). Instances with other lifts share the mesh, so one of the smallest
/// and the largest lift is enough.
///
/// The decal offset does not lift a light that is no decal, so it must lie over
/// the host; a glow card with relief under it, or a light with a mark under it that
/// draws its own surface, is lifted as a decal is ([`lifted_lamps`]). A light that is the host itself is not hidden: the copy
/// glows too.
///
/// The host may lie over a marking by less than
/// the lift, which draws the marking over it. For a host above the relief that
/// is the lift of [`surface_at`], or a marking under both would not count. For
/// a host below it is the smallest lift, with which [`MIN_HIDDEN_SHARE`] was
/// measured: the larger one takes long welds from their host for a marking that
/// crosses 2 to 4 % of them (WOR-3532).
fn hidden_shares(
    relief: &DecalTriangle,
    shows: u8,
    tree: &TriangleTree,
    markings: &[DecalTriangle],
    hosts: &TriangleTree,
    host_triangles: &[[Vec3; 3]],
) -> ([f64; 3], [f64; 3]) {
    let points = relief.points;
    let (normal, reach) = (newell_normal(&points), face_size(&points));
    let down = scale(normal, -1.0);
    let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
        [0, 1, 2].map(|axis| pick(pick(points[0][axis], points[1][axis]), points[2][axis]) + margin)
    };
    let near = reach + LARGE_HULL_DECAL_LIFT;
    let any_near = !tree.overlapping(edge(f64::min, -near), edge(f64::max, near)).is_empty();
    let hides = |weights: [f64; 3]| {
        let point = (0..3).fold([0.0; 3], |sum, k| add(sum, scale(points[k], weights[k])));
        // How far under the point the marking has paint (negative: above), and its rise there.
        let painted = |index: usize| {
            let marking = &markings[index];
            let [a, b, c] = marking.points;
            let facing = dot(marking.normal(), normal);
            if facing <= 0.0 {
                return None;
            }
            // Where the ray meets the plane of the marking.
            let gap = dot(marking.normal(), sub(point, a)) / facing;
            let weights = plane_barycentric(add(point, scale(down, gap)), a, b, c)?;
            (marking.alpha(weights) >= COVERING_ALPHA).then(|| (gap, marking.rise(weights, normal)))
        };
        // A light that is not lifted keeps its place, so the lifted relief covers it from the lift down.
        let lifted = add(point, scale(normal, LARGE_HULL_DECAL_LIFT));
        let light = tree
            .ray_hit(lifted, down, reach + LARGE_HULL_DECAL_LIFT, |index| !markings[index].lifted && painted(index).is_some())
            .map(|(distance, _)| distance - LARGE_HULL_DECAL_LIFT);
        // The first marking under the point as both are drawn, and how far under it is stored.
        let rise = relief.rise(weights, normal);
        let decal = |light: bool| {
            [MIN_DECAL_OFFSET_STRENGTH, LARGE_HULL_DECAL_LIFT].into_iter().find_map(|lift| {
                let drawn = |index: usize| painted(index).map(|(gap, of_marking)| gap + lift * (rise - of_marking));
                tree.ray_hit(lifted, down, reach + LARGE_HULL_DECAL_LIFT, |index| {
                    markings[index].lifted && markings[index].light == light && drawn(index).is_some_and(|gap| gap >= 0.0)
                })
                .filter(|&(_, index)| drawn(index).is_some_and(|gap| gap > SAME_PLANE))
                .map(|(distance, _)| distance - LARGE_HULL_DECAL_LIFT)
            })
        };
        let (glow, paint) = (decal(true), decal(false));
        if light.is_none() && glow.is_none() && paint.is_none() {
            return [false; 3];
        }
        let host = surface_at(hosts, host_triangles, point, normal, reach);
        let over = |gap: Option<f64>, margin: fn(f64) -> f64| {
            gap.is_some_and(|gap| host.is_none_or(|(depth, _)| gap < depth + margin(depth)))
        };
        let lift = |depth: f64| if depth < 0.0 { LARGE_HULL_DECAL_LIFT } else { MIN_DECAL_OFFSET_STRENGTH };
        let (light, paint) = (over(light, |_| -SAME_SURFACE) || over(glow, lift), over(paint, lift));
        [light, paint, light || paint]
    };
    let (mut samples, mut covered, mut hidden) = (0u32, [0u32; 3], [0u32; 3]);
    for weights in grid_weights() {
        samples += 1;
        let alpha = relief.alpha(weights);
        if alpha > 0 {
            let hides = if any_near { hides(weights) } else { [false; 3] };
            for (kind, shown) in [true, alpha >= shows, alpha >= COVERING_ALPHA].into_iter().enumerate() {
                covered[kind] += u32::from(shown);
                hidden[kind] += u32::from(shown && hides[kind]);
            }
        }
    }
    let shares = |counts: [u32; 3]| counts.map(|count| f64::from(count) / f64::from(samples));
    (shares(covered), shares(hidden))
}
