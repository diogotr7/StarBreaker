//! An object at work: [`Part`] is an object of the input with its mesh and slots as they are now.
//!
//! [`Shape`] is a mesh with its triangles, shared by the objects that share the mesh. The slot of
//! a face, the triangles and the corners of a face, and the normals of Blender are here.

use std::ops::Range;
use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::arithmetic::{Place, V3, cross, length, sub, sum, transform};
use super::{Mesh, Object, SOURCE_SIZE_LAYER, Slot};
use crate::blender_bmesh::{Layer, MeshArrays};
use crate::blender_mesh::{
    check_mesh, loop_triangles, polygon_normals, polygon_normals_from_corners, vertex_normals, vertex_normals_from_corners,
};
use crate::custom_normals::{CUSTOM_NORMAL_ATTRIBUTE, CornerMesh, decode_mesh_normals};

/// `Mesh.loop_triangles`.
#[derive(Debug)]
pub(crate) struct Triangles {
    /// The three corners of each triangle.
    pub(crate) corners: Vec<[u32; 3]>,
    pub(crate) face: Vec<u32>,
}

impl Triangles {
    pub(crate) fn new(arrays: &MeshArrays) -> Result<Self, String> {
        check_mesh(arrays.positions.len(), &arrays.corner_verts, &arrays.face_offsets)?;
        let corners = loop_triangles(&arrays.positions, &arrays.corner_verts, &arrays.face_offsets, None);
        let mut face = Vec::with_capacity(corners.len());
        for (number, range) in (0..).zip(arrays.face_offsets.windows(2)) {
            face.extend(std::iter::repeat_n(number, (range[1] - range[0] - 2) as usize));
        }
        Ok(Self { corners, face })
    }
}

#[derive(Debug, Clone)]
pub(super) struct Shape {
    pub(super) mesh: Arc<Mesh>,
    pub(super) triangles: Arc<Triangles>,
}

impl Shape {
    pub(super) fn new(mesh: Arc<Mesh>) -> Result<Self, String> {
        Ok(Self { triangles: Arc::new(Triangles::new(&mesh.arrays)?), mesh })
    }

    /// The shape of each object; an empty one for an object that is not drawn.
    pub(super) fn all(objects: &[Object]) -> Result<Vec<Self>, String> {
        let mut unique: FxHashMap<*const Mesh, &Arc<Mesh>> = FxHashMap::default();
        for object in objects.iter().filter(|object| object.is_drawn) {
            unique.insert(Arc::as_ptr(&object.mesh), &object.mesh);
        }
        let shapes: FxHashMap<*const Mesh, Self> = unique
            .into_values()
            .collect::<Vec<_>>()
            .into_par_iter()
            .map(|mesh| Ok((Arc::as_ptr(mesh) as usize, Self::new(mesh.clone())?)))
            .collect::<Result<Vec<_>, String>>()?
            .into_iter()
            .map(|(place, shape)| (place as *const Mesh, shape))
            .collect();
        let empty = Self {
            mesh: Arc::new(Mesh::default()),
            triangles: Arc::new(Triangles { corners: Vec::new(), face: Vec::new() }),
        };
        let of = |object: &Object| shapes.get(&Arc::as_ptr(&object.mesh)).filter(|_| object.is_drawn).unwrap_or(&empty).clone();
        Ok(objects.iter().map(of).collect())
    }

    /// The vertices of a triangle.
    pub(super) fn triangle_verts(&self, triangle: usize) -> [u32; 3] {
        self.triangles.corners[triangle].map(|corner| self.mesh.arrays.corner_verts[corner as usize])
    }

    pub(super) fn position(&self, vert: u32) -> V3 {
        self.mesh.arrays.positions[vert as usize]
    }

    /// `Mesh.corner_normals`, for a mesh with custom normals.
    pub(super) fn corner_normals(&self) -> Result<Option<Vec<V3>>, String> {
        let arrays = &self.mesh.arrays;
        let custom = match self.mesh.corner_layer(CUSTOM_NORMAL_ATTRIBUTE) {
            None => return Ok(None),
            Some(Layer::Short2(custom)) => custom,
            Some(_) => return Err(format!("relief hosts: {CUSTOM_NORMAL_ATTRIBUTE} is not INT16_2D")),
        };
        decode_mesh_normals(&corner_mesh(arrays, &all_edges(arrays)), custom).map(Some)
    }

    /// `Mesh.polygon_normals`.
    pub(super) fn face_normals(&self) -> Result<Vec<V3>, String> {
        let arrays = &self.mesh.arrays;
        Ok(match self.corner_normals()? {
            Some(corners) => polygon_normals_from_corners(&arrays.face_offsets, &corners),
            None => polygon_normals(&arrays.positions, &arrays.corner_verts, &arrays.face_offsets),
        })
    }

    /// `MeshVertex.normal` of each vertex.
    pub(super) fn vert_normals(&self) -> Result<Vec<V3>, String> {
        let arrays = &self.mesh.arrays;
        let (positions, verts, offsets) = (&arrays.positions, &arrays.corner_verts, &arrays.face_offsets);
        Ok(match self.corner_normals()? {
            Some(corners) => vertex_normals_from_corners(positions, verts, offsets, &corners),
            None => vertex_normals(positions, verts, offsets),
        })
    }
}

/// `sharp_edge` with a value for each edge.
pub(crate) fn all_edges(arrays: &MeshArrays) -> Vec<bool> {
    if arrays.sharp_edge.is_empty() { vec![false; arrays.edges.len()] } else { arrays.sharp_edge.clone() }
}

pub(crate) fn corner_mesh<'a>(arrays: &'a MeshArrays, sharp_edges: &'a [bool]) -> CornerMesh<'a> {
    CornerMesh {
        positions: &arrays.positions,
        corner_verts: &arrays.corner_verts,
        corner_edges: &arrays.corner_edges,
        offsets: &arrays.face_offsets,
        sharp_edges,
        sharp_faces: &arrays.sharp_face,
    }
}

/// See the module text.
#[derive(Debug, Clone)]
pub(super) struct Part<'a> {
    pub(super) object: &'a Object,
    pub(super) shape: Shape,
    pub(super) slots: Vec<Slot>,
    pub(super) added_slots: Vec<u32>,
    pub(super) place: Arc<Place>,
}

impl<'a> Part<'a> {
    /// The objects with their `shapes`. One that is not drawn has no slots here, so nothing finds it.
    pub(super) fn of(objects: &'a [Object], shapes: &[Shape]) -> Vec<Self> {
        let part = |(object, shape): (&'a Object, &Shape)| Self {
            object,
            shape: shape.clone(),
            slots: if object.is_drawn { object.slots.clone() } else { Vec::new() },
            added_slots: object.added_slots.clone(),
            place: Arc::new(Place::new(&object.matrix)),
        };
        objects.iter().zip(shapes).map(part).collect()
    }

    pub(super) fn face_count(&self) -> u32 {
        self.shape.mesh.arrays.face_offsets.len().saturating_sub(1) as u32
    }

    /// The corners of a face.
    pub(super) fn face_corners(&self, face: u32) -> Range<usize> {
        let offsets = &self.shape.mesh.arrays.face_offsets;
        offsets[face as usize] as usize..offsets[face as usize + 1] as usize
    }

    /// The vertices of a face.
    pub(super) fn face_verts(&self, face: u32) -> &[u32] {
        &self.shape.mesh.arrays.corner_verts[self.face_corners(face)]
    }

    /// Face -> the size of the face it was cut from ([`SOURCE_SIZE_LAYER`]), in the space of the object.
    pub(super) fn source_sizes(&self) -> impl Fn(u32) -> f64 + Sync + '_ {
        let sizes = match self.shape.mesh.corner_layer(SOURCE_SIZE_LAYER) {
            Some(Layer::Float(sizes)) => Some(sizes),
            _ => None,
        };
        move |face| sizes.map_or(0.0, |sizes| f64::from(sizes[self.face_corners(face).start]))
    }

    /// `polygon.material_index`.
    pub(super) fn slot_of(&self, face: u32) -> u32 {
        self.shape.mesh.arrays.material_index.get(face as usize).map_or(0, |&slot| slot as u32)
    }

    /// The material of a slot that draws no variant.
    pub(super) fn material_of(&self, slot: u32) -> u32 {
        match self.slots[slot as usize] {
            Slot::Material(number) => number,
            slot => unreachable!("a host slot that draws {slot:?}"),
        }
    }

    /// How far above its stored faces a decal of the object is drawn, in the world.
    pub(super) fn lift(&self) -> f64 {
        self.place.scale * f64::from(self.object.decal_lift)
    }

    /// (world corners, twice the area) of each triangle of a face.
    pub(super) fn face_triangles(&self, face: u32) -> impl Iterator<Item = ([V3; 3], f64)> + '_ {
        let corners = self.face_corners(face);
        let first = corners.start - 2 * face as usize;
        (first..first + corners.len() - 2).map(|triangle| {
            let [a, b, c] =
                self.shape.triangle_verts(triangle).map(|vert| transform(&self.place.matrix, self.shape.position(vert)));
            ([a, b, c], length(cross(sub(b, a), sub(c, a))))
        })
    }

    /// `light_lifts`: how far the decal offset lifts a vertex of a light. The exporter puts a glow
    /// card that lies over relief in the group of the decals, so the two keep their order (WOR-3725).
    pub(super) fn light_lift(&self, vert: u32) -> f64 {
        let lift = self.lift();
        let (Some(group), Some(groups)) = (self.object.lift_group, &self.shape.mesh.arrays.vertex_groups) else {
            return 0.0;
        };
        if lift == 0.0 {
            return 0.0;
        }
        let weights = groups[vert as usize].iter().filter(|(own, _)| *own == group).map(|(_, weight)| f64::from(*weight));
        lift * sum(weights)
    }

    /// `_own_mesh`: the mesh to change, a copy when another object has it too.
    pub(super) fn own_mesh(&mut self) -> &mut Mesh {
        Arc::make_mut(&mut self.shape.mesh)
    }
}
