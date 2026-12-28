//! What the pass writes on an object: a face with a host moves to the slot of the clone, its corners
//! get the values of the host ([`Part::bind`]), a face that must take no clone goes back to the slot
//! of its decal ([`Part::unbind`]), and a face without a clone that lies over a light goes to a slot
//! that draws nothing ([`Part::clear_over_lights`]).
//!
//! Ported from the add-on's `relief_pom_host_foreign.py`, `relief_pom_host.py` and
//! `relief_pom_over_light.py` at the tag `last-material-builder`.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;

use super::arithmetic::{P3, V3, add, matrix_inverse, matrix_mul, mix, negated, np_sub, scale, transform, wide};
use super::cover::SAME_PLANE;
use super::part::Part;
use super::rays::{FaceRay, GRID, HostTree, face_rays};
use super::{Mesh, Scene, Slot, Variant, srgb};
use crate::blender_bmesh::Layer;

/// `_corner_values`: a graph layer on another mesh, read for each corner. A layer that the mesh does not
/// have reads as zero, as Blender gives its material; a point colour is read at the vertex.
struct CornerValues<'a> {
    layer: Option<&'a Layer>,
    /// The vertex of each corner, for a point colour.
    verts: Option<&'a [u32]>,
}

impl<'a> CornerValues<'a> {
    fn new(mesh: &'a Mesh, name: &str, is_color: bool) -> Result<Self, String> {
        let of_corners = mesh.corner_layer(name);
        let of_points = if of_corners.is_none() && is_color { mesh.vert_layer(name) } else { None };
        let layer = of_corners.or(of_points);
        if layer.is_some_and(|layer| !matches!(layer, Layer::Float2(_) | Layer::FloatColor(_) | Layer::ByteColor(_))) {
            return Err("relief hosts: a graph layer is no UV map and no colour".to_string());
        }
        Ok(Self { layer, verts: of_points.map(|_| &mesh.arrays.corner_verts[..]) })
    }

    /// The `color` or `uv` at a corner.
    fn at(&self, corner: u32) -> [f32; 4] {
        let place = self.verts.map_or(corner, |verts| verts[corner as usize]) as usize;
        match self.layer {
            Some(Layer::Float2(values)) => [values[place][0], values[place][1], 0.0, 0.0],
            Some(Layer::FloatColor(values)) => values[place],
            Some(Layer::ByteColor(values)) => srgb::from_bytes(values[place]),
            _ => [0.0; 4],
        }
    }
}

/// `plane_barycentric`: the weights of a point in the plane of a triangle, not clamped. `None` for a
/// triangle without area.
fn plane_weights(point: P3, [a, b, c]: [P3; 3]) -> Option<P3> {
    let dot = |a: P3, b: P3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2, d) = (np_sub(b, a), np_sub(c, a), np_sub(point, a));
    let (d11, d12, d22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let det = d11 * d22 - d12 * d12;
    if det <= 1e-12 * d11 * d22 || det == 0.0 {
        return None;
    }
    let (d1, d2) = (dot(d, e1), dot(d, e2));
    let v = (d22 * d1 - d12 * d2) / det;
    let w = (d11 * d2 - d12 * d1) / det;
    Some([1.0 - v - w, v, w])
}

/// A graph layer of a mesh that has a host layer beside it.
struct Pair {
    graph: String,
    /// The place of the host layer in `corner_layers`.
    host: usize,
    is_color: bool,
    /// The graph layer holds bytes, which are 0 to 1.
    is_bytes: bool,
}

/// `_layers`: the graph layers of `mesh` with their host layers. A missing host layer is made as a
/// copy: a corner that binds nothing repeats its own value.
fn host_layers(scene: &Scene, mesh: &mut Mesh) -> Vec<Pair> {
    let mut out = Vec::new();
    for layer in scene.layers {
        let Some(graph) = mesh.corner_layer(layer.graph).cloned() else { continue };
        let is_bytes = matches!(graph, Layer::ByteColor(_));
        let host = mesh.corner_names.iter().position(|name| name == layer.host).unwrap_or_else(|| {
            mesh.corner_names.push(layer.host.to_string());
            mesh.arrays.corner_layers.push(graph);
            mesh.corner_names.len() - 1
        });
        out.push(Pair { graph: layer.graph.to_string(), host, is_color: layer.is_color, is_bytes });
    }
    out
}

impl Part<'_> {
    /// The faces that draw a generated variant that `is_wanted`.
    fn faces_with(&self, is_wanted: impl Fn(&Variant) -> bool) -> BTreeSet<u32> {
        let wanted: Vec<bool> = self
            .slots
            .iter()
            .map(|slot| matches!(slot, Slot::Variant { variant, .. } if is_wanted(variant)))
            .collect();
        if !wanted.contains(&true) {
            return BTreeSet::new();
        }
        (0..self.face_count()).filter(|&face| wanted.get(self.slot_of(face) as usize) == Some(&true)).collect()
    }

    /// The slots that some face uses.
    fn used_slots(&self) -> BTreeSet<u32> {
        (0..self.face_count()).map(|face| self.slot_of(face)).collect()
    }

    fn move_face(&mut self, face: u32, slot: u32) {
        let faces = self.face_count() as usize;
        let slots = &mut self.own_mesh().arrays.material_index;
        slots.resize(faces, 0); // an empty array: every face is in slot 0
        slots[face as usize] = slot as i32;
    }

    /// `_slot_for`: the slot that draws `wanted`; else the first `free` added slot, which takes it; else a
    /// new slot.
    fn slot_for(&mut self, wanted: Slot, free: &mut Vec<u32>) -> u32 {
        if let Some(place) = self.slots.iter().position(|slot| *slot == wanted) {
            return place as u32;
        }
        if !free.is_empty() {
            let place = free.remove(0);
            self.slots[place as usize] = wanted;
            return place;
        }
        self.slots.push(wanted);
        let place = self.slots.len() as u32 - 1;
        self.added_slots.push(place);
        place
    }

    /// `_unbind`: move the `faces` that draw a generated variant to the slot of their decal.
    pub(super) fn unbind(&mut self, faces: impl Iterator<Item = u32>, decals: &BTreeMap<u32, u32>) {
        let variants: BTreeSet<u32> = (0..)
            .zip(&self.slots)
            .filter(|(_, slot)| matches!(slot, Slot::Variant { .. }))
            .map(|(place, _)| place)
            .collect();
        let bound: Vec<u32> = faces.filter(|&face| variants.contains(&self.slot_of(face))).collect();
        for face in bound {
            let slot = self.slot_for(Slot::Material(decals[&face]), &mut Vec::new());
            self.move_face(face, slot);
        }
    }

    /// `_bind_object`: move the faces of `over` (face -> object and loop triangle of the host) to the
    /// clone of their host, and give their corners the values of that host. Returns the number of
    /// faces bound.
    pub(super) fn bind<'o>(
        &mut self,
        scene: &Scene,
        parts: &[Part],
        over: impl Iterator<Item = (&'o u32, &'o (u32, u32))>,
        decals: &BTreeMap<u32, u32>,
    ) -> Result<usize, String> {
        let mut plan = Vec::new();
        for (&face, &(number, triangle)) in over {
            let (other, decal) = (&parts[number as usize], decals[&face]);
            let host = other.material_of(other.slot_of(other.shape.triangles.face[triangle as usize]));
            if !scene.refused.contains(&(decal, host)) {
                plan.push((face, Slot::Variant { decal, variant: Variant::Host(host) }, other, triangle as usize));
            }
        }
        if plan.is_empty() {
            return Ok(0);
        }
        let layers = host_layers(scene, self.own_mesh());
        // The slots added earlier that hold none of the wanted clones, and no face that stays: one that the plan does not
        // move (WOR-4186), or one of a clear slot.
        let clear = self.faces_with(|variant| *variant == Variant::Clear);
        let planned: BTreeSet<u32> = plan.iter().map(|(face, ..)| *face).collect();
        let stays = |face: &u32| clear.contains(face) || !planned.contains(face);
        let in_use: BTreeSet<u32> = (0..self.face_count()).filter(stays).map(|face| self.slot_of(face)).collect();
        let is_free = |&slot: &u32| {
            self.slots.get(slot as usize).is_some_and(|draws| plan.iter().all(|(_, clone, _, _)| clone != draws))
                && !in_use.contains(&slot)
        };
        let mut free: Vec<u32> = self.added_slots.iter().copied().filter(is_free).collect();

        let to_local = matrix_inverse(&self.object.matrix).ok_or("relief hosts: an object with a flat matrix")?;
        let mut sources: BTreeMap<*const Mesh, Vec<CornerValues>> = BTreeMap::new();
        let mut bound = 0;
        for (face, clone, other, triangle) in plan {
            let matrix = matrix_mul(&to_local, &other.object.matrix);
            let positions = other.shape.triangle_verts(triangle).map(|vert| wide(transform(&matrix, other.shape.position(vert))));
            let corners = self.face_corners(face);
            let weights: Option<Vec<P3>> =
                self.face_verts(face).iter().map(|&vert| plane_weights(wide(self.shape.position(vert)), positions)).collect();
            let Some(weights) = weights else { continue }; // a host triangle without area binds nothing
            let source = std::sync::Arc::as_ptr(&other.shape.mesh);
            if let std::collections::btree_map::Entry::Vacant(entry) = sources.entry(source) {
                let values = layers.iter().map(|pair| CornerValues::new(&other.shape.mesh, &pair.graph, pair.is_color));
                entry.insert(values.collect::<Result<_, _>>()?);
            }
            let from = other.shape.triangles.corners[triangle];
            for (pair, values) in layers.iter().zip(&sources[&source]) {
                let [a, b, c] = from.map(|corner| values.at(corner).map(f64::from));
                for (corner, w) in corners.clone().zip(&weights) {
                    let value: [f64; 4] = std::array::from_fn(|i| w[0] * a[i] + w[1] * b[i] + w[2] * c[i]);
                    let value = if pair.is_bytes { value.map(|c| c.max(0.0).min(1.0)) } else { value }.map(|c| c as f32);
                    match &mut self.own_mesh().arrays.corner_layers[pair.host] {
                        Layer::Float2(host) => host[corner] = [value[0], value[1]],
                        Layer::FloatColor(host) => host[corner] = value,
                        Layer::ByteColor(host) => host[corner] = srgb::to_bytes(value),
                        _ => return Err("relief hosts: a host layer is no UV map and no colour".to_string()),
                    }
                }
            }
            let slot = self.slot_for(clone, &mut free);
            self.move_face(face, slot);
            bound += 1;
        }
        let used = self.used_slots();
        for slot in free {
            if !used.contains(&slot) {
                self.slots[slot as usize] = Slot::Empty; // an added slot that no face uses keeps no old clone
            }
        }
        Ok(bound)
    }

    /// `_clear_over_lights`: move the relief faces without a clone that lie over a light to a slot that
    /// draws nothing, and the faces of such a slot that lie over none to the slot of their decal. Returns
    /// the faces that moved, with their new slots. `light_hosts`: the host slots that are lights;
    /// `blended`: the lights that blend, where they are drawn.
    pub(super) fn clear_over_lights(
        &mut self,
        decals: &BTreeMap<u32, u32>,
        hosts: &HostTree,
        light_hosts: &[Vec<bool>],
        blended: Option<&HostTree>,
    ) -> BTreeMap<u32, u32> {
        // Whether the surface that shows at a point is a light; `None` without one.
        let light_at = |point: V3, normal: V3, reach: f64, lift: f64| {
            let host = hosts.top_host(point, normal, reach, lift);
            // A card in the plane of the drawn decal is lifted with it, and lies over it.
            let top = lift - 2.0 * SAME_PLANE;
            let card =
                blended.and_then(|blended| blended.first_front(add(point, scale(normal, top)), normal, negated(normal), top + reach));
            if let Some((_, distance)) = card
                && host.is_none_or(|host| distance - top < host.depth)
            {
                return Some(true); // it lies between the drawn decal and the host
            }
            host.map(|host| {
                let owner = hosts.owner(host);
                light_hosts[owner.object as usize][owner.slot as usize]
            })
        };
        let was_clear = self.faces_with(|variant| *variant == Variant::Clear);
        let mut over = BTreeSet::new();
        if blended.is_some() || light_hosts.iter().flatten().any(|&is_light| is_light) {
            let bound = self.faces_with(|variant| matches!(variant, Variant::Host(_)));
            let is_over = |&FaceRay { face, point, normal, reach, lift }: &FaceRay| {
                if light_at(transform(&self.place.matrix, point), normal, reach, lift) != Some(true) {
                    return false; // most faces: one ray
                }
                let (mut light, mut other) = (0.0, 0.0);
                for (corners, area) in self.face_triangles(face) {
                    for &weights in GRID.iter() {
                        match light_at(mix(corners, weights), normal, reach, lift) {
                            Some(true) => light += area,
                            Some(false) => other += area,
                            None => {}
                        }
                    }
                }
                light > other
            };
            let rays = face_rays(self, decals.keys().copied().filter(|face| !bound.contains(face)));
            over = rays.into_par_iter().filter(is_over).map(|ray| ray.face).collect::<Vec<_>>().into_iter().collect();
        }
        let back: Vec<u32> = was_clear.difference(&over).copied().collect();
        self.unbind(back.iter().copied(), decals);
        let new: Vec<u32> = over.difference(&was_clear).copied().collect();
        if !new.is_empty() {
            let used = self.used_slots();
            let mut free: Vec<u32> = self.added_slots.iter().copied().filter(|slot| !used.contains(slot)).collect();
            for &face in &new {
                let slot = self.slot_for(Slot::Variant { decal: decals[&face], variant: Variant::Clear }, &mut free);
                self.move_face(face, slot);
            }
        }
        back.into_iter().chain(new).map(|face| (face, self.slot_of(face))).collect()
    }
}
