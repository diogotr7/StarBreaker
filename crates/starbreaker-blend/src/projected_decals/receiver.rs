//! An object as the render shows it, and the decal meshes that projectors cut from it (`ReceiverSource`).
//!
//! The rounding is that of `numpy` in `f64`, with the result stored as `f32`. The order of each
//! addition is the one of numpy.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use super::clip::{Weights, clip_to_box};
use super::frames::{Frame, frame_of};
use super::modifiers::{Modifiers, Shown};
use crate::blender_bmesh::{Layer, MeshArrays};
use crate::blender_matrix::Mat4;
use crate::blender_mesh::check_mesh;
use crate::custom_normals::{CUSTOM_NORMAL_ATTRIBUTE, encode_corner_normals};
use crate::relief_hosts::Mesh;
use crate::relief_hosts::arithmetic::{M3, P3, V3, narrow, np_dot, np_inverse, np_norm, row_times, wide};
use crate::relief_hosts::part::corner_mesh;
use crate::relief_hosts::srgb;

/// An object that projectors can draw on.
#[derive(Debug, Clone)]
pub struct Receiver {
    mesh: Arc<Mesh>,
    /// The names of `mesh.arrays.face_layers`.
    face_names: Vec<String>,
    positions: Vec<V3>,
    corner_normals: Vec<V3>,
    world: Frame,
    bounds: Option<(P3, P3)>,
    /// What the material of each slot does with a decal mesh. A slot with no entry: [`SlotUse::default`].
    uses: Vec<SlotUse>,
    /// The layers that a decal mesh always has.
    shown: Vec<String>,
}

/// What a decal mesh can leave out in a slot, because its material does not show it.
#[derive(Debug, Clone, Default)]
pub struct SlotUse {
    /// The material hides all that is behind it.
    pub is_solid: bool,
    /// The mesh layers that the material reads. `None`: not known.
    pub layers: Option<Arc<HashSet<String>>>,
}

/// The faces of an object that lie under a decal which hides them.
type Hidden = HashSet<usize>;

/// The decal mesh of one projector on one object, in the space of the object.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub mesh: Mesh,
    /// The names of `mesh.arrays.face_layers`.
    pub face_names: Vec<String>,
    /// The slot of the object for each slot of the mesh.
    pub slots: Vec<u32>,
}

/// The faces of a cut. The corners of face `i` are `starts[i]..starts[i + 1]`.
struct Faces {
    /// The face of the object that each face comes from.
    sources: Vec<usize>,
    starts: Vec<usize>,
    /// Corner of the cut -> the first of its entries in `mixes`; the number of entries at the end.
    corners: Vec<usize>,
    /// (corner of the object, weight).
    mixes: Vec<(usize, f64)>,
}

impl Receiver {
    /// `face_names`: the names of the face layers. `matrix`: the world matrix of the object. An error for
    /// a mesh with no authored normals: other modifiers make its normals.
    pub fn new(mesh: Arc<Mesh>, face_names: &[String], matrix: &Mat4, modifiers: &Modifiers) -> Result<Self, String> {
        check_mesh(mesh.arrays.positions.len(), &mesh.arrays.corner_verts, &mesh.arrays.face_offsets)?;
        let (world, own) = (frame_of(matrix), mesh.clone());
        let Shown { mesh, positions, corner_normals } = modifiers.apply(mesh)?;
        // `Object.bound_box` is the box of the mesh with no modifier when the modifiers leave no vertex.
        let bounds = world_bounds(&positions, &world, 0.0).or_else(|| world_bounds(&own.arrays.positions, &world, 0.0));
        Ok(Self { positions, corner_normals, world, bounds, face_names: face_names.to_vec(), mesh, uses: Vec::new(), shown: Vec::new() })
    }

    /// An object in the place of the world that no modifier changes, with flat faces that look up.
    #[cfg(test)]
    pub(super) fn plain(mesh: Mesh) -> Self {
        let world = frame_of(&crate::blender_matrix::IDENTITY);
        Self {
            bounds: world_bounds(&mesh.arrays.positions, &world, 0.0), face_names: Vec::new(), positions: mesh.arrays.positions.clone(), corner_normals: vec![[0.0, 0.0, 1.0]; mesh.arrays.corner_verts.len()],
            world, uses: Vec::new(), shown: Vec::new(), mesh: Arc::new(mesh),
        }
    }

    /// Leave out of the decal meshes what the materials do not show. `uses`: by slot. `shown`: the layers that
    /// stay also when no material names them.
    pub fn with_uses(mut self, uses: Vec<SlotUse>, shown: Vec<String>) -> Self {
        (self.uses, self.shown) = (uses, shown);
        self
    }

    /// The bounds of the object in the world, from the box around it in its own space. `None` for a mesh with no vertex.
    pub fn bounds(&self) -> Option<(P3, P3)> {
        self.bounds
    }

    /// The decal mesh of each projector: the faces in `slots` that reach its box, cut to it and moved along their
    /// normals. `None`: it has no such face. `projectors`: the box and the depth. One with a larger depth draws over
    /// the others, and has them in its material.
    ///
    /// So a mesh does not have a face under a higher solid decal. And it lies one `step` (metres in the world) above
    /// the highest mesh that still has one of its faces. More would open a gap at each edge of the object, with
    /// nothing in it (WOR-4056). All of a mesh has one height: the object can have surfaces closer together than a
    /// step, and they must keep their order.
    pub fn cuts(&self, projectors: &[(&Frame, u32)], slots: &[u32], step: f64) -> Result<Vec<Option<Cut>>, String> {
        let mut from_top: Vec<usize> = (0..projectors.len()).collect();
        from_top.sort_by_key(|&projector| std::cmp::Reverse(projectors[projector].1));
        let mut hidden = Hidden::default();
        let mut faces: Vec<Option<Faces>> = projectors.iter().map(|_| None).collect();
        for &projector in &from_top {
            faces[projector] = self.faces_inside(projectors[projector].0, slots, &mut hidden);
        }
        // Face of the object -> the steps to the highest mesh that has it.
        let mut tops: HashMap<usize, u32> = HashMap::new();
        let mut cuts: Vec<Option<Cut>> = projectors.iter().map(|_| None).collect();
        from_top.reverse();
        // The boxes of one depth do not overlap, so none of them lies on another.
        for level in from_top.chunk_by(|&a, &b| projectors[a].1 == projectors[b].1) {
            let mut made = Vec::new();
            for &projector in level {
                let Some(faces) = &faces[projector] else { continue };
                let steps = 1 + faces.sources.iter().filter_map(|face| tops.get(face)).max().copied().unwrap_or_default();
                cuts[projector] = Some(self.cut(faces, f64::from(steps) * step)?);
                made.extend(faces.sources.iter().map(|&face| (face, steps)));
            }
            for (face, steps) in made {
                let top = tops.entry(face).or_default();
                *top = steps.max(*top);
            }
        }
        Ok(cuts)
    }

    /// The decal mesh with these faces, moved `lift` metres (in the world) along their normals.
    fn cut(&self, faces: &Faces, lift: f64) -> Result<Cut, String> {
        let arrays = &self.mesh.arrays;
        let count = faces.corners.len() - 1;
        let position = |corner: usize| wide(self.positions[arrays.corner_verts[corner] as usize]);
        let mut positions = faces.interpolate(position);
        self.lift(faces, &mut positions, lift);
        let normals: Vec<V3> = faces
            .interpolate(|corner| wide(self.corner_normals[corner]))
            .into_iter()
            .map(|normal| narrow(normal.map(|c| c / np_norm(normal).max(1e-12))))
            .collect();

        let slot_of = |face: &usize| arrays.material_index.get(*face).map_or(0, |&slot| slot);
        let of_faces: Vec<i32> = faces.sources.iter().map(slot_of).collect();
        let mut used = of_faces.clone();
        used.sort_unstable();
        used.dedup();
        let numbers = 0..count as u32;
        let mut new = MeshArrays {
            positions: positions.into_iter().map(narrow).collect(),
            // Each corner has its own vertex, so each edge is of one corner.
            edges: faces
                .ranges()
                .flat_map(|face| face.clone().map(move |corner| [corner, if corner + 1 == face.end { face.start } else { corner + 1 }]))
                .map(|edge| edge.map(|end| end as u32))
                .collect(),
            corner_verts: numbers.clone().collect(),
            corner_edges: numbers.collect(),
            face_offsets: faces.starts.iter().map(|&start| start as i32).collect(),
            material_index: of_faces.iter().map(|slot| used.binary_search(slot).expect("a slot of the list") as i32).collect(),
            // `from_pydata` makes flat faces.
            sharp_face: vec![true; faces.sources.len()],
            ..MeshArrays::default()
        };
        let custom = encode_corner_normals(&corner_mesh(&new, &vec![false; count]), None, &normals)?;
        new.sharp_edge = custom.sharp_edges;

        let is_copied = |name: &str, layer: &Layer| {
            let is_read = |slot: &i32| self.use_of(*slot).and_then(|slot| slot.layers.as_ref()).is_none_or(|layers| layers.contains(name));
            is_copied(name, layer) && (self.shown.iter().any(|shown| shown == name) || used.iter().any(is_read))
        };
        let mut cut = Cut { mesh: Mesh::default(), face_names: Vec::new(), slots: used.iter().map(|&slot| slot as u32).collect() };
        for (name, layer) in self.mesh.vert_names.iter().zip(&arrays.vert_layers).filter(|(name, layer)| is_copied(name, layer)) {
            cut.mesh.vert_names.push(name.clone());
            new.vert_layers.push(faces.mix_layer(layer, |corner| arrays.corner_verts[corner] as usize));
        }
        for (name, layer) in self.mesh.corner_names.iter().zip(&arrays.corner_layers).filter(|(name, layer)| is_copied(name, layer)) {
            cut.mesh.corner_names.push(name.clone());
            new.corner_layers.push(faces.mix_layer(layer, |corner| corner));
        }
        for (name, layer) in self.face_names.iter().zip(&arrays.face_layers).filter(|(name, layer)| is_copied(name, layer)) {
            cut.face_names.push(name.clone());
            new.face_layers.push(layer.at(faces.sources.iter().copied()));
        }
        cut.mesh.corner_names.push(CUSTOM_NORMAL_ATTRIBUTE.to_string());
        new.corner_layers.push(Layer::Short2(custom.data));
        cut.mesh.arrays = new;
        Ok(cut)
    }

    fn use_of(&self, slot: i32) -> Option<&SlotUse> {
        self.uses.get(usize::try_from(slot).ok()?)
    }

    /// The faces in `slots` that reach the box and are not `hidden`. First those inside it, then those that it cuts.
    /// Hides those inside it that are solid.
    fn faces_inside(&self, projector: &Frame, slots: &[u32], hidden: &mut Hidden) -> Option<Faces> {
        let arrays = &self.mesh.arrays;
        let to_box = np_times(&np_inverse(projector), &self.world);
        let local: Vec<P3> = self
            .positions
            .iter()
            .map(|&position| std::array::from_fn(|row| np_dot(wide(position), [to_box[row][0], to_box[row][1], to_box[row][2]]) + to_box[row][3]))
            .collect();
        let codes: Vec<u8> = local.iter().map(outcode).collect();
        let (mut whole, mut crossing) = (Vec::new(), Vec::new());
        for (face, range) in arrays.face_offsets.windows(2).enumerate() {
            let range = range[0] as usize..range[1] as usize;
            let slot = arrays.material_index.get(face).map_or(0, |&slot| slot);
            if hidden.contains(&face) || range.len() < 3 || !slots.iter().any(|&allowed| i64::from(allowed) == i64::from(slot)) {
                continue;
            }
            let (shared, either) = arrays.corner_verts[range.clone()].iter().fold((u8::MAX, 0), |(shared, either), &vert| {
                let code = codes[vert as usize];
                (shared & code, either | code)
            });
            if either == 0 {
                if self.use_of(slot).is_some_and(|slot| slot.is_solid) {
                    hidden.insert(face);
                }
                whole.push((face, range));
            } else if shared == 0 {
                crossing.push((face, range));
            }
        }
        let mut faces = Faces { sources: Vec::new(), starts: vec![0], corners: vec![0], mixes: Vec::new() };
        for (face, range) in whole {
            faces.add(face, range.map(|corner| (corner, [(0, 1.0)].to_vec())));
        }
        for (face, range) in crossing {
            let points: Vec<P3> = arrays.corner_verts[range.clone()].iter().map(|&vert| local[vert as usize]).collect();
            let corners = clip_to_box(&points);
            if !corners.is_empty() {
                faces.add(face, corners.into_iter().map(|weights| (range.start, weights)));
            }
        }
        (!faces.sources.is_empty()).then_some(faces)
    }

    /// Move each face `lift` metres in the world along its normal.
    fn lift(&self, faces: &Faces, positions: &mut [P3], lift: f64) {
        let axes: M3 = std::array::from_fn(|row| std::array::from_fn(|column| self.world[row][column]));
        let inverse = np_inverse(&axes);
        for face in faces.ranges() {
            let corners = &positions[face.clone()];
            // Newell's normal. `np.add.reduceat` adds the first term to the sum of the others.
            let terms: Vec<P3> = (0..corners.len())
                .map(|i| {
                    let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
                    [(a[1] - b[1]) * (a[2] + b[2]), (a[2] - b[2]) * (a[0] + b[0]), (a[0] - b[0]) * (a[1] + b[1])]
                })
                .collect();
            let normal = std::array::from_fn(|axis| terms[0][axis] + pairwise_sum(&terms[1..], axis));
            let normal = row_times(normal, &inverse);
            let length = np_norm(normal);
            if length > 0.0 {
                let normal = normal.map(|c| c / length.max(1e-30) * lift);
                let lift: P3 = std::array::from_fn(|row| np_dot(normal, inverse[row]));
                for position in &mut positions[face] {
                    *position = std::array::from_fn(|i| position[i] + lift[i]);
                }
            }
        }
    }
}

/// The bounds in the world of the box around `positions`, which is `margin` larger on each side.
fn world_bounds(positions: &[V3], world: &Frame, margin: f64) -> Option<(P3, P3)> {
    let first = *positions.first()?;
    let (low, high) = positions.iter().fold((first, first), |(low, high), position| {
        (std::array::from_fn(|i| low[i].min(position[i])), std::array::from_fn(|i| high[i].max(position[i])))
    });
    let (low, high): (P3, P3) = (wide(low).map(|c| c - margin), wide(high).map(|c| c + margin));
    let corners = (0..8).map(|corner| -> P3 {
        let p: P3 = std::array::from_fn(|i| if corner >> i & 1 == 0 { low[i] } else { high[i] });
        std::array::from_fn(|row| world[row][0] * p[0] + world[row][1] * p[1] + world[row][2] * p[2] + world[row][3])
    });
    corners.map(|corner| (corner, corner)).reduce(|(low, high), (corner, _)| {
        (std::array::from_fn(|i| low[i].min(corner[i])), std::array::from_fn(|i| high[i].max(corner[i])))
    })
}

/// Bounds that hold the object also after its modifiers: what no projector box touches, needs no
/// [`Receiver`]. `None` for a mesh with no vertex.
pub fn safe_bounds(mesh: &Mesh, matrix: &Mat4, modifiers: &Modifiers) -> Option<(P3, P3)> {
    world_bounds(&mesh.arrays.positions, &frame_of(matrix), modifiers.reach())
}

/// Whether the cut has the attribute of the object. The others are made again, or are of the editor.
fn is_copied(name: &str, layer: &Layer) -> bool {
    !name.starts_with('.') && !matches!(layer, Layer::Short2(_))
}

/// One bit for each plane of the box that the point is beyond.
fn outcode(point: &P3) -> u8 {
    (0..3).fold(0, |code, axis| code | u8::from(point[axis] > 1.0) << (2 * axis) | u8::from(point[axis] < -1.0) << (2 * axis + 1))
}

/// `matrix @ matrix` of numpy, by rows.
fn np_times(a: &Frame, b: &Frame) -> Frame {
    std::array::from_fn(|row| std::array::from_fn(|column| (0..4).fold(0.0, |sum, k| sum + a[row][k] * b[k][column])))
}

/// `pairwise_sum` of numpy.
fn pairwise_sum(terms: &[P3], axis: usize) -> f64 {
    if terms.len() < 8 {
        return terms.iter().fold(0.0, |sum, term| sum + term[axis]);
    }
    if terms.len() > 128 {
        let half = terms.len() / 2;
        let (first, second) = terms.split_at(half - half % 8);
        return pairwise_sum(first, axis) + pairwise_sum(second, axis);
    }
    let blocks = terms.chunks_exact(8);
    let rest = blocks.remainder();
    let r: [f64; 8] = blocks.map(|block| std::array::from_fn(|i| block[i][axis])).reduce(|sum: [f64; 8], block: [f64; 8]| std::array::from_fn(|i| sum[i] + block[i])).expect("eight terms");
    let sum = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
    rest.iter().fold(sum, |sum, term| sum + term[axis])
}

impl Faces {
    /// `corners`: for each corner of the new face, the corner of the object that its weights count from.
    fn add(&mut self, source: usize, corners: impl Iterator<Item = (usize, Weights)>) {
        for (first, weights) in corners {
            self.mixes.extend(weights.into_iter().map(|(corner, weight)| (first + corner as usize, weight)));
            self.corners.push(self.mixes.len());
        }
        self.sources.push(source);
        self.starts.push(self.corners.len() - 1);
    }

    fn ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.starts.windows(2).map(|range| range[0]..range[1])
    }

    /// The sources of each corner.
    fn mixes(&self) -> impl Iterator<Item = &[(usize, f64)]> + '_ {
        self.corners.windows(2).map(|range| &self.mixes[range[0]..range[1]])
    }

    /// `np.add.at` on zeros.
    fn interpolate<const N: usize>(&self, value: impl Fn(usize) -> [f64; N]) -> Vec<[f64; N]> {
        self.mixes()
            .map(|mix| {
                mix.iter().fold([0.0; N], |sum, &(corner, weight)| {
                    let value = value(corner);
                    std::array::from_fn(|i| sum[i] + value[i] * weight)
                })
            })
            .collect()
    }

    /// The value of the source with the largest weight, the first of equals.
    fn dominant<T: Copy>(&self, value: impl Fn(usize) -> T) -> Vec<T> {
        self.mixes().map(|mix| value(mix.iter().copied().reduce(|best, next| if next.1 > best.1 { next } else { best }).expect("a corner has a source").0)).collect()
    }

    /// The values of the corners. `place`: a corner of the object -> its value in the layer.
    fn mix_layer(&self, layer: &Layer, place: impl Fn(usize) -> usize) -> Layer {
        fn round<const N: usize>(values: Vec<[f64; N]>) -> Vec<[f32; N]> {
            values.into_iter().map(|value| value.map(|c| c as f32)).collect()
        }
        match layer {
            Layer::Float(values) => Layer::Float(round(self.interpolate(|corner| [f64::from(values[place(corner)])])).into_iter().map(|[value]| value).collect()),
            Layer::Float2(values) => Layer::Float2(round(self.interpolate(|corner| values[place(corner)].map(f64::from)))),
            Layer::Float3(values) => Layer::Float3(round(self.interpolate(|corner| values[place(corner)].map(f64::from)))),
            Layer::FloatColor(values) => Layer::FloatColor(round(self.interpolate(|corner| values[place(corner)].map(f64::from)))),
            Layer::ByteColor(values) => {
                let colors = round(self.interpolate(|corner| srgb::from_bytes(values[place(corner)]).map(f64::from)));
                Layer::ByteColor(colors.into_iter().map(srgb::to_bytes).collect())
            }
            Layer::Int(values) => Layer::Int(self.dominant(|corner| values[place(corner)])),
            Layer::Bool(values) => Layer::Bool(self.dominant(|corner| values[place(corner)])),
            Layer::Short2(_) => unreachable!("a layer that is not copied"),
        }
    }
}
