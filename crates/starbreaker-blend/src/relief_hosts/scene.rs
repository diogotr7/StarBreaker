//! The input of the pass: the objects and materials of one paint as plain data. See [`Scene`].

use std::collections::BTreeSet;
use std::sync::Arc;

use super::AlphaMap;
use crate::blender_bmesh::{Layer, MeshArrays};
use crate::blender_matrix::Mat4;

/// A mesh and the names of its attributes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub arrays: MeshArrays,
    /// The names of `arrays.vert_layers` and `arrays.corner_layers`.
    pub vert_names: Vec<String>,
    pub corner_names: Vec<String>,
}

impl Mesh {
    /// The corner layer of that name.
    pub fn corner_layer(&self, name: &str) -> Option<&Layer> {
        let place = self.corner_names.iter().position(|own| own == name)?;
        self.arrays.corner_layers.get(place)
    }

    /// The vertex layer of that name.
    pub fn vert_layer(&self, name: &str) -> Option<&Layer> {
        let place = self.vert_names.iter().position(|own| own == name)?;
        self.arrays.vert_layers.get(place)
    }
}

/// A generated variant of a decal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Variant {
    /// The clone of this host material that draws the decal (`relief_pom_host_v2`).
    Host(u32),
    /// The variant that draws nothing, for a face over a light (`relief_pom_clear_v1`).
    Clear,
    /// Another variant, as the add-on makes for decals with no relief.
    Other,
}

/// What a material slot draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Empty,
    /// The material of this number.
    Material(u32),
    /// A variant of the decal material `decal`.
    Variant { decal: u32, variant: Variant },
}

/// A light, by how it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightKind {
    Opaque,
    /// It blends with what is behind it (a glow card), so it is no host.
    Blended,
}

/// What a material is for a relief decal over it (`cover_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cover {
    Light,
    /// A palette stencil: always a painted marking.
    Marking,
    /// A colour decal: a cover when it glows, or when its map is mostly opaque where it shows.
    Decal { glows: bool },
}

/// What the pass asks about a material.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Material {
    /// A mesh decal can blend over it (`_material_is_mesh_decal_host_candidate`): not over glass,
    /// a light that blends, or a material that draws nothing (WOR-3705).
    pub is_host: bool,
    pub light: Option<LightKind>,
    /// It is a relief-only decal (`_relief_pom_multiplies_host`), a MeshDecal or an Illum.
    pub is_relief: bool,
    pub cover: Option<Cover>,
    /// The number of its `TexSlot1` map, when it has one that is a file and does not move.
    pub alpha_map: Option<u32>,
}

/// An object with a mesh.
#[derive(Debug, Clone)]
pub struct Object {
    /// Objects that share a mesh share the `Arc`, which saves time.
    pub mesh: Arc<Mesh>,
    /// `Object.matrix_world`, in Blender's layout (by columns).
    pub matrix: Mat4,
    /// Whether this paint draws it (`not hide_render`). An object that is not drawn does nothing.
    pub is_drawn: bool,
    /// A mesh decal can lie on it: false for the card of a radar, which is light in the air.
    pub takes_decals: bool,
    /// The strength of the decal offset modifier: how far above its stored faces a decal is
    /// drawn, in the space of the object. 0 without the modifier.
    pub decal_lift: f32,
    /// The number of the vertex group of that modifier. A light in the group is lifted too.
    pub lift_group: Option<u32>,
    /// The item that the object belongs to, then the item that one is mounted on, and so on.
    /// Empty on the ship itself.
    pub items: Vec<u32>,
    pub slots: Vec<Slot>,
    /// The slots that an earlier run of the pass added; empty for a new export.
    pub added_slots: Vec<u32>,
}

/// A layer that the material graphs read, and the layer beside it that holds the values of the
/// host (`HOST_LAYER_NAMES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostLayer<'a> {
    pub graph: &'a str,
    pub host: &'a str,
    /// A colour attribute, not a UV map.
    pub is_color: bool,
}

/// One paint of a package. See the text of the parent module.
pub struct Scene<'a> {
    pub objects: &'a [Object],
    pub materials: &'a [Material],
    /// The pairs (decal, host) of which no clone can be made. A face with such a pair stays unbound.
    pub refused: &'a BTreeSet<(u32, u32)>,
    /// The map of an `alpha_map` number; `None` when the file is missing or empty. Only the maps that
    /// matter are asked for, some of them more than once.
    pub alpha_map: &'a (dyn Fn(u32) -> Option<Arc<AlphaMap>> + Sync),
    /// The first one is the UV map that the `TexSlot1` map of a decal reads.
    pub layers: &'a [HostLayer<'a>],
}

impl Scene<'_> {
    /// The relief-only decal that a slot draws, itself or as a variant.
    pub(super) fn relief_decal(&self, slot: &Slot) -> Option<u32> {
        let number = match slot {
            Slot::Empty => return None,
            Slot::Material(number) => *number,
            Slot::Variant { decal, .. } => *decal,
        };
        self.materials[number as usize].is_relief.then_some(number)
    }

    /// The map of a material.
    pub(super) fn map_of(&self, material: u32) -> Option<Arc<AlphaMap>> {
        self.materials[material as usize].alpha_map.and_then(self.alpha_map)
    }
}
